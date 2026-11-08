---
{
  "id": "ISSUE-007",
  "title": "SpiderMonkey uncaught JS exception throttling and log dampening",
  "status": "ready_to_build",
  "priority": "low",
  "dependencies": [],
  "decisions": [],
  "labels": ["engine", "performance"],
  "estimation": {
    "size": "S",
    "points": 1,
    "blast_radius_files": 2,
    "max_turns": 1,
    "projected_tokens": 5000,
    "recommended_topology": "worker"
  }
}
---

### Objective & Requirements
Prevent console log flood and performance degradation caused by high-frequency uncaught JavaScript exceptions in modern SPAs:
- When complex web applications execute scripts with benign uncaught exceptions, backtrace generation and log serialization can saturate stdout/stderr and degrade browser frame responsiveness.
- Introduce rate limiting and deduping for JS error logs in development and production runs.
- Gate detailed SpiderMonkey backtraces behind `RUST_LOG=servo=trace` or an explicit `--debug-js` CLI flag.

### Acceptance Criteria
- [ ] Implement rate-limited / deduplicated JS exception logging in Servo embedder callbacks.
- [ ] Suppress verbose multi-line backtraces by default unless `RUST_LOG` explicitly requests trace-level logging.
- [ ] Unit test verifying repetitive JS exceptions are throttled without spamming logs.
