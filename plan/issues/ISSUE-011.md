---
{
  "id": "ISSUE-011",
  "title": "Investigate Servo v0.8.0 upgrade: API diff, simplifications, and new feature adoption",
  "status": "completed",
  "priority": "medium",
  "milestone": null,
  "dependencies": [],
  "decisions": [],
  "target_projects": [],
  "summary": "",
  "labels": [
    "engine",
    "upgrade",
    "compatibility"
  ],
  "estimation": {
    "size": "M",
    "points": 3,
    "blast_radius_files": 4,
    "max_turns": 3,
    "projected_tokens": 12000,
    "recommended_topology": "worker",
    "recommended_model": null,
    "risk_level": null
  }
}
---

### Objective & Overview
Analyze the architectural delta between `servo 0.7.0` and `servo 0.8.0`, identify what can be simplified or removed from Neoweb's embedder layer, plan adoption of new web platform features and embedder delegates, and execute the dependency upgrade.

---

### Upstream Servo v0.8.0 Investigation & Diff Analysis

Direct crate and source diff analysis of `servo 0.7.0` vs `servo 0.8.0` (and `servo-embedder-traits`) reveals the following architectural changes:

#### 1. Core Dependencies & Toolchain Alignment
- **Crate Version Bumps**:
  - `servo`: `0.7.0` $\to$ `0.8.0`
  - `servo-allocator`: `0.7.0` $\to$ `0.8.0`
  - `servo-embedder-traits`: `0.7.0` $\to$ `0.8.0`
  - `stylo`: `0.22` $\to$ `0.23.0`
  - `webrender`: `0.70` $\to$ `0.70.1`
  - `arboard`: `3.6.1` $\to$ `3.7.0` (matching Neoweb's clipboard dependencies)
  - `default_tooling = ["devtools"]`: Devtools server and traits are now enabled by default.

#### 2. What Can Be Removed or Simplified
- **Graduation of CSS Grid to Standard Core**:
  - In Servo 0.7.0, CSS Grid was gated behind `layout_grid_enabled: true`. In Servo 0.8.0, CSS Grid is fully integrated into the default Stylo/layout pipeline; the toggle preference has been removed.
  - Obsolete layout toggles removed upstream: `layout_unimplemented`, `layout_flexbox_balance`, and `layout_css_progress_function_enabled`.
- **Feature Flag Normalization**:
  - In `Cargo.toml`, feature `webcrypto` has been standardized to `subtlecrypto` (`script/subtlecrypto` and `servo-constellation-traits/subtlecrypto`). Neoweb's `dom_crypto_subtle_enabled: true` in `Preferences` remains fully compatible.
- **Synchronous Script Execution Default**:
  - `dom_script_asynch` defaults to `false` in 0.8.0 (previously `true`), eliminating asynchronous race conditions during DOM evaluation and inline script execution.

#### 3. New Web Platform Features Ready for Adoption
- **`layout_css_backdrop_filter_enabled`**:
  - Enables CSS `backdrop-filter: blur(...)` and modern translucent glassmorphism/acrylic effects on web pages.
- **`mathml_core_enabled`**:
  - Enables native MathML Core standard rendering (`#49078`) without requiring MathJax polyfills.
- **Refined Layout Capabilities**:
  - Container queries: `layout_css_container_queries_enabled` (renamed from `layout_container_queries_enabled`).
  - Variable fonts: `layout_css_font_variations_enabled` (renamed from `layout_variable_fonts_enabled`).
  - CSS writing modes: `layout_css_writing_mode_enabled` (renamed from `layout_writing_mode_enabled`).
  - Multicolumn layout: `layout_css_columns_enabled` (renamed from `layout_columns_enabled`).
  - Container timing: `container_timing_enabled` (`#48490`).

#### 4. New Embedder Capabilities & Delegates
- **`GeolocationDelegate`**:
  - Servo 0.8.0 introduces a dedicated `GeolocationDelegate` (`geolocation_delegate.rs`) with `request_position(webview, PositionRequest)`, `start_watch(webview, PositionWatch)`, and `stop_watch(webview, id)`.
  - Enables Neoweb to provide native Wayland Geoclue location integration or user-configured coordinate spoofing for privacy.
- **Network Online/Offline Control**:
  - `NetworkManager::set_online_state(&self, online: bool)` exposes runtime toggling of `navigator.onLine` and fires WHATWG `online` / `offline` events in web content.
- **Clean Halt Lifecycle (`ReadyState::Stopped`)**:
  - Servo 0.8.0 adds `ReadyState::Stopped` to embedder traits. Triggered when page load is halted (e.g. by `<Esc>` in Normal mode or `:stop`), allowing Neoweb to cleanly transition `LoadStatus` from `Provisional` to idle rather than stalling in a loading state.
- **JavaScript Unminification (`Opts::unminify_js`)**:
  - Startup option `unminify_js: true` automatically unminifies JavaScript bundles for debugging and developer inspection.
- **Input Method Editor (IME) Composition**:
  - Upstream adds first-class IME composition support (`InputEvent::Ime(CompositionStart | CompositionUpdate | CompositionEnd)` and `EditingAction::StartComposition | EndComposition`), paving the way for Wayland `text-input-v3` / Fcitx5 / IBus integration.

---

### Implementation Plan

#### Phase 1: Dependency Upgrade & Clean Build
- Update `Cargo.toml` dependencies:
  - `servo = "0.8.0"`
  - `servo-allocator = { version = "0.8.0", features = ["use-jemalloc"] }`
- Run `cargo check` and fix any trait or type signature adjustments across `src/engine/servo/`.
- Verify clean compilation with 0 warnings (`cargo clippy --all-targets`).

#### Phase 2: Host Preference & Opts Modernization
- In `src/engine/servo/host.rs`:
  - Adopt new modern layout preferences: `layout_css_backdrop_filter_enabled`, `mathml_core_enabled`, `layout_css_columns_enabled`, `layout_css_container_queries_enabled`, `layout_css_font_variations_enabled`, `layout_css_writing_mode_enabled`.
  - Remove obsolete preferences that were removed upstream.
  - Wire `Opts::unminify_js` to remote debugging / devtools CLI flags if active.

#### Phase 3: Embedder Lifecycle Integration
- In `src/engine/servo/delegate.rs`:
  - Handle `ReadyState::Stopped` in `notify_load_status_changed`, signaling `LoadStatus::Idle` and stopping the tab spinner immediately.
- In `src/engine/servo/engine.rs`:
  - Expose `set_online_state(bool)` on `ServoEngine` to support `:set offline` or offline toggle commands.

#### Phase 4: Geolocation Delegate & Tests
- Implement a privacy-aware `NeowebGeolocationDelegate` adhering to `GeolocationDelegate` contract (defaulting to permission prompt or spoofed coordinates).
- Add regression tests verifying:
  - Servo 0.8.0 engine initialization and preference loading.
  - `ReadyState::Stopped` load status handling.
  - `set_online_state` event emission.

---

### Acceptance Criteria
- [x] Upgrade `Cargo.toml` to `servo = "0.8.0"` and `servo-allocator = "0.8.0"`.
- [x] Update `src/engine/servo/host.rs` with Servo 0.8.0 layout preferences (`backdrop-filter`, `mathml`, `container-queries`, `font-variations`).
- [x] Handle `ReadyState::Stopped` in `ServoTabDelegate::notify_load_status_changed`.
- [x] Expose `set_online_state` on `ServoEngine` leveraging upstream `NetworkManager`.
- [x] Implement or stub `GeolocationDelegate` on `WebViewBuilder` with privacy defaults.
- [x] 100% test pass rate with zero compiler warnings (`cargo clippy --all-targets`).

### Architectural Discussion

> **Verification**: Criterion #1 (Upgrade `Cargo.toml` to `servo = "0.8.0"` and `servo-allocator = "0.8.0"`.) verified at 2026-11-14T11:43:16.882854315+00:00: Cargo.toml upgraded to servo = 0.8.0 and servo-allocator = 0.8.0 (lines 24-25); clean compilation

> **Verification**: Criterion #2 (Update `src/engine/servo/host.rs` with Servo 0.8.0 layout preferences (`backdrop-filter`, `mathml`, `container-queries`, `font-variations`).) verified at 2026-11-14T11:43:44.612134530+00:00: Updated src/engine/servo/host.rs preferences (layout_css_backdrop_filter_enabled, mathml_core_enabled, layout_css_container_queries_enabled, layout_css_font_variations_enabled, etc.)

> **Verification**: Criterion #3 (Handle `ReadyState::Stopped` in `ServoTabDelegate::notify_load_status_changed`.) verified at 2026-11-14T11:44:13.831838690+00:00: Handled servo::LoadStatus::Stopped in ServoTabDelegate::notify_load_status_changed and ServoEngine::poll_events; verified in test_servo_load_status_stopped_transition and test_live_servo_load.

> **Verification**: Criterion #4 (Expose `set_online_state` on `ServoEngine` leveraging upstream `NetworkManager`.) verified at 2026-11-14T11:44:43.911171826+00:00: Exposed ServoEngine::set_online_state delegating to host.servo.network_manager().set_online_state(online); verified live via navigator.onLine in test_live_servo_load section 7.

> **Verification**: Criterion #5 (Implement or stub `GeolocationDelegate` on `WebViewBuilder` with privacy defaults.) verified at 2026-11-14T11:45:17.457549908+00:00: Implemented NeowebGeolocationDelegate with privacy defaults in src/engine/servo/delegate.rs and attached to WebViewBuilder in engine.rs.

> **Verification**: Criterion #6 (100% test pass rate with zero compiler warnings (`cargo clippy --all-targets`).) verified at 2026-11-14T11:46:12.628260218+00:00: cargo clippy --all-targets -- -D warnings passed with 0 warnings and cargo test passed 87/87 tests.

#### Completion — ✔ COMPLETED (2026-11-14T11:47:43.513745192+00:00)
- **Summary**: feat(engine): upgrade to Servo v0.8.0 and adopt new delegates (#11)
