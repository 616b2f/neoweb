---
{
  "id": "ISSUE-002",
  "title": "In-page and SPA navigation history synchronization via upstream Servo session history delegate",
  "status": "completed",
  "priority": "high",
  "dependencies": [],
  "decisions": [],
  "labels": ["bug", "engine", "history"],
  "estimation": {
    "size": "S",
    "points": 2,
    "blast_radius_files": 2,
    "max_turns": 2,
    "projected_tokens": 8000,
    "recommended_topology": "worker"
  }
}
---

### Objective & Requirements
Replace embedder-side heuristic traversal tracking (`is_traversing_history`) with native synchronization against Servo's upstream session history architecture:
- Utilize Servo's native `WebViewDelegate::notify_history_changed(webview, entries, current)` and `WebViewDelegate::notify_traversal_complete(webview, traversal_id)` callbacks introduced in Servo 0.7.0.
- Eliminate embedder-side guesswork and asynchronous race conditions when handling Single Page Application navigations (`history.pushState()`, `history.replaceState()`) and multi-step history traversals (`<C-o>`, `<C-i>`, numeric counts like `2<C-o>`).
- Preserve Rule 6 (Chromium-style linear `NavigationEntry` with instant cached title feedback and zero-flicker UI updates).

### Upstream Servo Architecture Findings
Investigation of the `servo 0.7.0` embedder API and `constellation.rs` confirms that Servo already tracks the WHATWG session history stack internally and provides dedicated embedder callbacks:
1. **`notify_history_changed(&self, _webview: WebView, entries: Vec<Url>, current: usize)`**:
   - Dispatched by Servo's Constellation on `pushState`, `replaceState`, standard page navigations, and history traversals.
   - Provides the complete back-forward list (`entries`) and the authoritative active index (`current`).
2. **`notify_traversal_complete(&self, _webview: WebView, traversal_id: TraversalId)`**:
   - `webview.go_back(amount)` and `webview.go_forward(amount)` return a `TraversalId`.
   - Constellation signals `notify_traversal_complete` when the asynchronous traversal finishes across all live pipelines.

### Detailed Implementation Plan
1. **Extend `ServoTabState` & `ServoTabDelegate` (`src/engine/servo/delegate.rs`)**:
   - Add `pending_history: Option<(Vec<url::Url>, usize)>` and `completed_traversals: Vec<servo::TraversalId>` to `ServoTabState`.
   - Implement `notify_history_changed` in `ServoTabDelegate` to stage incoming history updates.
   - Implement `notify_traversal_complete` in `ServoTabDelegate` to stage completed traversal IDs.
2. **Native History Reconciliation in `ServoEngine::poll_events` (`src/engine/servo/engine.rs`)**:
   - When `pending_history` arrives:
     - Map `entries: Vec<Url>` into `self.history: Vec<NavigationEntry>`, reusing cached `title` and `favicon` from existing matching entries in `self.history`.
     - Directly synchronize `self.current_index = current`.
     - Update `self.uri = entries[current].to_string()` and emit `EngineEvent::UriChanged`.
     - Remove the heuristic `is_traversing_history` flag and trailing-slash guessing logic.
3. **Traversal Lifecycle in `go_back` / `go_forward`**:
   - Command `let traversal_id = wv.go_back(1);` (or `go_forward(1)`).
   - Track `pending_traversal: Option<TraversalId>` on `ServoEngine`.
   - When `completed_traversals` contains `pending_traversal`, clear the in-flight traversal state.
   - For internal `about:` pages (`about:blank`, `about:help`, `about:neoweb`), continue resolving synchronously on the local thread.
4. **Behavioral Testing (`src/engine/servo/tests.rs`)**:
   - Extend `test_servo_engine_in_page_and_spa_history_recording_and_traversal` to verify `notify_history_changed` synchronization, cached title preservation across back/forward traversal, and traversal ID lifecycle.
   - Verify 100% test pass rate with zero compiler/clippy warnings.

### Acceptance Criteria
- [x] Phase 1: Immediate fix preventing in-place URI overwrite on `notify_url_changed` (completed).
- [x] Phase 2: Implement `notify_history_changed` and `notify_traversal_complete` in `ServoTabDelegate`.
- [x] Phase 2: Reconcile `self.history` and `self.current_index` against Constellation's authoritative `Vec<Url>` and `current` index in `poll_events`.
- [x] Phase 2: Remove obsolete heuristic flags and trailing-slash manual guessing in favor of upstream notifications.
- [x] Phase 2: Preserve cached titles and favicons in `NavigationEntry` for zero-latency `<C-o>` / `<C-i>` UI feedback.
- [x] Phase 2: Passing automated tests covering `notify_history_changed` and `notify_traversal_complete`.
