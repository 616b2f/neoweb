//! SpiderMonkey uncaught JavaScript exception throttling and log dampening.
//!
//! Rate limits and deduplicates repetitive JS exception logging from Servo content processes
//! and SpiderMonkey script execution to prevent console log flood and frame responsiveness degradation.

use servo::ConsoleLogLevel;
use std::collections::VecDeque;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

/// Default sliding window duration for dampening repetitive JavaScript errors.
pub const DEFAULT_DAMPENING_WINDOW: Duration = Duration::from_millis(1500);

/// Maximum number of distinct exception signatures tracked before evicting the oldest entry.
pub const DEFAULT_MAX_CAPACITY: usize = 64;

/// Strongly-typed copyable log level mirror of [`servo::ConsoleLogLevel`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum DampenLogLevel {
    Log,
    Debug,
    Info,
    Warn,
    Error,
    Trace,
    Dir,
    Table,
}

impl From<ConsoleLogLevel> for DampenLogLevel {
    fn from(level: ConsoleLogLevel) -> Self {
        match level {
            ConsoleLogLevel::Log => DampenLogLevel::Log,
            ConsoleLogLevel::Debug => DampenLogLevel::Debug,
            ConsoleLogLevel::Info => DampenLogLevel::Info,
            ConsoleLogLevel::Warn => DampenLogLevel::Warn,
            ConsoleLogLevel::Error => DampenLogLevel::Error,
            ConsoleLogLevel::Trace => DampenLogLevel::Trace,
            ConsoleLogLevel::Dir => DampenLogLevel::Dir,
            ConsoleLogLevel::Table => DampenLogLevel::Table,
        }
    }
}

impl PartialEq<ConsoleLogLevel> for DampenLogLevel {
    fn eq(&self, other: &ConsoleLogLevel) -> bool {
        matches!(
            (self, other),
            (DampenLogLevel::Log, ConsoleLogLevel::Log)
                | (DampenLogLevel::Debug, ConsoleLogLevel::Debug)
                | (DampenLogLevel::Info, ConsoleLogLevel::Info)
                | (DampenLogLevel::Warn, ConsoleLogLevel::Warn)
                | (DampenLogLevel::Error, ConsoleLogLevel::Error)
                | (DampenLogLevel::Trace, ConsoleLogLevel::Trace)
                | (DampenLogLevel::Dir, ConsoleLogLevel::Dir)
                | (DampenLogLevel::Table, ConsoleLogLevel::Table)
        )
    }
}

impl PartialEq<DampenLogLevel> for ConsoleLogLevel {
    fn eq(&self, other: &DampenLogLevel) -> bool {
        other == self
    }
}

/// Resulting log action emitted by the dampening engine.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DampenOutput {
    /// Console log level.
    pub level: DampenLogLevel,
    /// Formatted log message text.
    pub message: String,
    /// Whether this message is a periodic rollup summary of suppressed occurrences.
    pub is_rollup: bool,
}

#[derive(Debug, Clone)]
struct DampenerEntry {
    key: String,
    summary: String,
    level: DampenLogLevel,
    window_start: Instant,
    last_seen: Instant,
    suppressed_count: usize,
}

/// Thread-safe shared handle to [`JsLogDampener`].
pub type SharedJsLogDampener = Arc<Mutex<JsLogDampener>>;

/// Sliding-window rate limiter and deduplicator for JavaScript console messages and uncaught exceptions.
#[derive(Debug)]
pub struct JsLogDampener {
    window: Duration,
    max_capacity: usize,
    trace_mode: Option<bool>,
    entries: VecDeque<DampenerEntry>,
}

impl Default for JsLogDampener {
    fn default() -> Self {
        Self::new(DEFAULT_DAMPENING_WINDOW, DEFAULT_MAX_CAPACITY)
    }
}

impl JsLogDampener {
    /// Creates a new `JsLogDampener` with the specified sliding window duration and entry capacity.
    pub fn new(window: Duration, max_capacity: usize) -> Self {
        Self {
            window,
            max_capacity: max_capacity.max(1),
            trace_mode: None,
            entries: VecDeque::new(),
        }
    }

    /// Creates a new thread-safe shared `JsLogDampener` wrapped in `Arc<Mutex<...>>`.
    pub fn new_shared() -> SharedJsLogDampener {
        Arc::new(Mutex::new(Self::default()))
    }

    /// Configured sliding window duration.
    pub fn window(&self) -> Duration {
        self.window
    }

    /// Configured maximum entry capacity.
    pub fn max_capacity(&self) -> usize {
        self.max_capacity
    }

    /// Current number of tracked exception signatures.
    pub fn entry_count(&self) -> usize {
        self.entries.len()
    }

    /// Overrides trace mode detection for deterministic testing or explicit CLI debugging flags.
    pub fn set_trace_mode(&mut self, enabled: bool) {
        self.trace_mode = Some(enabled);
    }

    /// Clears any explicit trace mode override, reverting to `tracing::enabled!(Level::TRACE)`.
    pub fn clear_trace_mode(&mut self) {
        self.trace_mode = None;
    }

    /// Checks whether verbose multi-line backtraces should be preserved.
    pub fn is_trace_enabled(&self) -> bool {
        self.trace_mode
            .unwrap_or_else(|| tracing::enabled!(tracing::Level::TRACE))
    }

    /// Extracts a compact single-line summary from a potentially multi-line JavaScript exception.
    ///
    /// Takes the first non-empty line of the error message, omitting stack frames and backtraces.
    pub fn compact_summary(message: &str) -> String {
        message
            .lines()
            .map(str::trim)
            .find(|line| !line.is_empty())
            .unwrap_or("")
            .to_string()
    }

    /// Formats a JavaScript error message according to the active tracing level.
    ///
    /// If trace-level logging is enabled, preserves the full multi-line backtrace;
    /// otherwise, returns the compact single-line summary.
    pub fn format_message(&self, message: &str) -> String {
        if self.is_trace_enabled() {
            message.to_string()
        } else {
            Self::compact_summary(message)
        }
    }

    fn format_output_message(
        &self,
        raw_message: &str,
        summary: &str,
    ) -> String {
        let text = if self.is_trace_enabled() {
            raw_message
        } else {
            summary
        };
        if text.starts_with("[Neoweb JS]") {
            text.to_string()
        } else {
            format!("[Neoweb JS] {text}")
        }
    }

    /// Processes an incoming console message at a specific timestamp, returning any immediate or rollup logs.
    pub fn process_message_at(
        &mut self,
        level: impl Into<DampenLogLevel>,
        message: &str,
        now: Instant,
    ) -> Vec<DampenOutput> {
        let level = level.into();
        let summary = Self::compact_summary(message);
        let key = format!("{:?}:{}", level, summary);
        let mut outputs = Vec::new();

        // 1. Check if we already track this exact exception signature
        if let Some(pos) = self.entries.iter().position(|e| e.key == key) {
            let entry = &mut self.entries[pos];
            if now.duration_since(entry.window_start) < self.window {
                // Within sliding window: suppress duplicate and increment counter
                entry.suppressed_count += 1;
                entry.last_seen = now;
                return outputs;
            }

            // Sliding window elapsed: emit rollup for previous window if duplicates occurred
            if entry.suppressed_count > 0 {
                outputs.push(DampenOutput {
                    level: entry.level,
                    message: format!(
                        "[Neoweb JS] (suppressed {} identical occurrences: {})",
                        entry.suppressed_count, entry.summary
                    ),
                    is_rollup: true,
                });
            }

            // Start a new window for this message and emit immediately
            entry.window_start = now;
            entry.last_seen = now;
            entry.suppressed_count = 0;

            let formatted = self.format_output_message(message, &summary);
            outputs.push(DampenOutput {
                level,
                message: formatted,
                is_rollup: false,
            });
            return outputs;
        }

        // 2. Not currently tracked: first clean up any expired entries to free capacity
        let mut i = 0;
        while i < self.entries.len() {
            if now.duration_since(self.entries[i].window_start) >= self.window {
                let entry = self.entries.remove(i).unwrap();
                if entry.suppressed_count > 0 {
                    outputs.push(DampenOutput {
                        level: entry.level,
                        message: format!(
                            "[Neoweb JS] (suppressed {} identical occurrences: {})",
                            entry.suppressed_count, entry.summary
                        ),
                        is_rollup: true,
                    });
                }
            } else {
                i += 1;
            }
        }

        // 3. Bound capacity: evict oldest entry if at maximum capacity
        if self.entries.len() >= self.max_capacity
            && let Some(oldest) = self.entries.pop_front()
            && oldest.suppressed_count > 0
        {
            outputs.push(DampenOutput {
                level: oldest.level,
                message: format!(
                    "[Neoweb JS] (suppressed {} identical occurrences: {})",
                    oldest.suppressed_count, oldest.summary
                ),
                is_rollup: true,
            });
        }

        // 4. Record new entry and emit first occurrence immediately
        self.entries.push_back(DampenerEntry {
            key,
            summary: summary.clone(),
            level,
            window_start: now,
            last_seen: now,
            suppressed_count: 0,
        });

        let formatted = self.format_output_message(message, &summary);
        outputs.push(DampenOutput {
            level,
            message: formatted,
            is_rollup: false,
        });

        outputs
    }

    /// Processes an incoming console message at the current time (`Instant::now()`).
    pub fn process_message(
        &mut self,
        level: impl Into<DampenLogLevel>,
        message: &str,
    ) -> Vec<DampenOutput> {
        self.process_message_at(level, message, Instant::now())
    }

    /// Flushes and returns rollups for all entries whose sliding window has elapsed by `now`.
    pub fn flush_expired(&mut self, now: Instant) -> Vec<DampenOutput> {
        let mut outputs = Vec::new();
        let mut i = 0;
        while i < self.entries.len() {
            if now.duration_since(self.entries[i].window_start) >= self.window {
                let entry = self.entries.remove(i).unwrap();
                if entry.suppressed_count > 0 {
                    outputs.push(DampenOutput {
                        level: entry.level,
                        message: format!(
                            "[Neoweb JS] (suppressed {} identical occurrences: {})",
                            entry.suppressed_count, entry.summary
                        ),
                        is_rollup: true,
                    });
                }
            } else {
                i += 1;
            }
        }
        outputs
    }

    /// Flushes and returns rollups for all tracked entries with suppressed occurrences regardless of window.
    pub fn flush_all(&mut self) -> Vec<DampenOutput> {
        let mut outputs = Vec::new();
        while let Some(entry) = self.entries.pop_front() {
            if entry.suppressed_count > 0 {
                outputs.push(DampenOutput {
                    level: entry.level,
                    message: format!(
                        "[Neoweb JS] (suppressed {} identical occurrences: {})",
                        entry.suppressed_count, entry.summary
                    ),
                    is_rollup: true,
                });
            }
        }
        outputs
    }

    /// Logs an incoming console message through the dampening engine directly to `tracing`.
    pub fn log_console_message(&mut self, level: impl Into<DampenLogLevel>, message: &str) {
        let outputs = self.process_message(level, message);
        for out in outputs {
            Self::emit_tracing_log(out.level, &out.message);
        }
    }

    /// Flushes all expired dampening rollups directly to `tracing`.
    pub fn flush_expired_logs(&mut self) {
        let outputs = self.flush_expired(Instant::now());
        for out in outputs {
            Self::emit_tracing_log(out.level, &out.message);
        }
    }

    /// Flushes all dampening rollups directly to `tracing`.
    pub fn flush_all_logs(&mut self) {
        let outputs = self.flush_all();
        for out in outputs {
            Self::emit_tracing_log(out.level, &out.message);
        }
    }

    fn emit_tracing_log(level: DampenLogLevel, message: &str) {
        match level {
            DampenLogLevel::Error => tracing::error!("{}", message),
            DampenLogLevel::Warn => tracing::warn!("{}", message),
            DampenLogLevel::Info | DampenLogLevel::Log | DampenLogLevel::Dir | DampenLogLevel::Table => {
                tracing::info!("{}", message)
            }
            DampenLogLevel::Debug => tracing::debug!("{}", message),
            DampenLogLevel::Trace => tracing::trace!("{}", message),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_first_error_emitted_immediately() {
        let mut dampener = JsLogDampener::default();
        let now = Instant::now();
        let outputs = dampener.process_message_at(
            ConsoleLogLevel::Error,
            "TypeError: Cannot read properties of undefined (reading 'foo')",
            now,
        );

        assert_eq!(outputs.len(), 1);
        assert_eq!(outputs[0].level, ConsoleLogLevel::Error);
        assert!(!outputs[0].is_rollup);
        assert_eq!(
            outputs[0].message,
            "[Neoweb JS] TypeError: Cannot read properties of undefined (reading 'foo')"
        );
        assert_eq!(dampener.entry_count(), 1);
    }

    #[test]
    fn test_identical_errors_throttled_with_rollup() {
        let mut dampener = JsLogDampener::new(Duration::from_millis(1000), 64);
        let t0 = Instant::now();
        let msg = "TypeError: cyclic object value";

        // 1. First error: emitted immediately
        let out1 = dampener.process_message_at(ConsoleLogLevel::Error, msg, t0);
        assert_eq!(out1.len(), 1);
        assert!(!out1[0].is_rollup);
        assert_eq!(out1[0].message, "[Neoweb JS] TypeError: cyclic object value");

        // 2. Next 99 identical occurrences in rapid succession (within 1000ms window)
        for i in 2..=100 {
            let offset = Duration::from_millis(5 * i);
            let out = dampener.process_message_at(ConsoleLogLevel::Error, msg, t0 + offset);
            assert!(
                out.is_empty(),
                "Occurrence #{i} should be throttled and return empty outputs"
            );
        }

        // 3. Sliding window expires (e.g. at 2000ms)
        let t_expired = t0 + Duration::from_millis(2000);
        let rollups = dampener.flush_expired(t_expired);

        // Verify: exactly 1 rollup count emitted summarizing the 99 suppressed duplicates
        assert_eq!(rollups.len(), 1);
        assert!(rollups[0].is_rollup);
        assert_eq!(rollups[0].level, ConsoleLogLevel::Error);
        assert_eq!(
            rollups[0].message,
            "[Neoweb JS] (suppressed 99 identical occurrences: TypeError: cyclic object value)"
        );

        // Overall: exactly 1 initial log + 1 rollup count across 100 identical errors
    }

    #[test]
    fn test_distinct_errors_not_blocked() {
        let mut dampener = JsLogDampener::default();
        let now = Instant::now();

        let out1 = dampener.process_message_at(
            ConsoleLogLevel::Error,
            "Error: Resource failed to load",
            now,
        );
        let out2 = dampener.process_message_at(
            ConsoleLogLevel::Error,
            "ReferenceError: invalid assignment left-hand side",
            now,
        );
        let out3 = dampener.process_message_at(
            ConsoleLogLevel::Warn,
            "Warning: React has detected a change in the order of Hooks",
            now,
        );

        assert_eq!(out1.len(), 1);
        assert_eq!(
            out1[0].message,
            "[Neoweb JS] Error: Resource failed to load"
        );

        assert_eq!(out2.len(), 1);
        assert_eq!(
            out2[0].message,
            "[Neoweb JS] ReferenceError: invalid assignment left-hand side"
        );

        assert_eq!(out3.len(), 1);
        assert_eq!(
            out3[0].message,
            "[Neoweb JS] Warning: React has detected a change in the order of Hooks"
        );

        assert_eq!(dampener.entry_count(), 3);
    }

    #[test]
    fn test_multiline_stack_traces_compacted_when_not_in_trace_mode() {
        let mut dampener = JsLogDampener::default();
        let multiline = "\
TypeError: Cannot read properties of null (reading 'style')
    at updateElement (https://cdn.example.com/app.js:142:25)
    at renderLoop (https://cdn.example.com/app.js:205:9)
    at requestAnimationFrame (native)";

        // 1. By default, not in trace mode: compacted to single-line summary
        dampener.set_trace_mode(false);
        let summary = JsLogDampener::compact_summary(multiline);
        assert_eq!(
            summary,
            "TypeError: Cannot read properties of null (reading 'style')"
        );
        assert!(!summary.contains('\n'));

        let formatted = dampener.format_message(multiline);
        assert_eq!(formatted, summary);
        assert!(!formatted.contains('\n'));

        let outputs = dampener.process_message_at(ConsoleLogLevel::Error, multiline, Instant::now());
        assert_eq!(outputs.len(), 1);
        assert!(!outputs[0].message.contains('\n'));
        assert_eq!(
            outputs[0].message,
            "[Neoweb JS] TypeError: Cannot read properties of null (reading 'style')"
        );

        // 2. When trace mode is explicitly enabled: full backtrace is preserved
        dampener.set_trace_mode(true);
        let trace_formatted = dampener.format_message(multiline);
        assert_eq!(trace_formatted, multiline);
        assert!(trace_formatted.contains('\n'));
        assert!(trace_formatted.contains("at updateElement"));
    }

    #[test]
    fn test_capacity_eviction_bounded() {
        let mut dampener = JsLogDampener::new(Duration::from_millis(5000), 3);
        let now = Instant::now();

        // Add 3 distinct errors filling capacity
        dampener.process_message_at(ConsoleLogLevel::Error, "Error 1", now);
        dampener.process_message_at(ConsoleLogLevel::Error, "Error 2", now);
        dampener.process_message_at(ConsoleLogLevel::Error, "Error 3", now);
        assert_eq!(dampener.entry_count(), 3);

        // Add 4th distinct error: oldest is evicted, capacity stays <= 3
        let out4 = dampener.process_message_at(ConsoleLogLevel::Error, "Error 4", now);
        assert_eq!(out4.len(), 1);
        assert_eq!(dampener.entry_count(), 3);
    }

    #[test]
    fn test_subsequent_burst_after_window_emits_rollup_and_new_immediate() {
        let mut dampener = JsLogDampener::new(Duration::from_millis(1000), 64);
        let t0 = Instant::now();
        let msg = "Error: heartbeat timeout";

        // Burst 1 at t0
        dampener.process_message_at(ConsoleLogLevel::Error, msg, t0);
        dampener.process_message_at(ConsoleLogLevel::Error, msg, t0 + Duration::from_millis(100));
        dampener.process_message_at(ConsoleLogLevel::Error, msg, t0 + Duration::from_millis(200));

        // Burst 2 at t0 + 1500ms (window has elapsed)
        let t1 = t0 + Duration::from_millis(1500);
        let outputs = dampener.process_message_at(ConsoleLogLevel::Error, msg, t1);

        // Should return 2 outputs: rollup for the 2 suppressed from burst 1, and immediate for burst 2
        assert_eq!(outputs.len(), 2);
        assert!(outputs[0].is_rollup);
        assert_eq!(
            outputs[0].message,
            "[Neoweb JS] (suppressed 2 identical occurrences: Error: heartbeat timeout)"
        );
        assert!(!outputs[1].is_rollup);
        assert_eq!(outputs[1].message, "[Neoweb JS] Error: heartbeat timeout");
    }

    #[test]
    fn test_shared_dampener_multithreaded() {
        let shared = JsLogDampener::new_shared();
        let mut handles = Vec::new();

        for thread_idx in 0..4 {
            let dampener_clone = shared.clone();
            handles.push(std::thread::spawn(move || {
                for i in 0..25 {
                    let mut d = dampener_clone.lock().unwrap();
                    let msg = format!("Thread error {thread_idx} #{i}");
                    d.log_console_message(ConsoleLogLevel::Error, &msg);
                }
            }));
        }

        for h in handles {
            h.join().unwrap();
        }

        let d = shared.lock().unwrap();
        assert!(d.entry_count() > 0);
    }
}
