---
{
  "id": "ISSUE-002",
  "title": "In-page and SPA navigation does not record history, breaking <C-o> back navigation",
  "status": "ready_to_build",
  "priority": "high",
  "dependencies": [],
  "decisions": [],
  "labels": ["bug", "engine", "history"],
  "estimation": {
    "size": "S",
    "points": 2,
    "blast_radius_files": 2,
    "max_turns": 2,
    "projected_tokens": 10000,
    "recommended_topology": "worker"
  }
}
---

### Objective & Requirements
When navigating on single-page applications or repositories (such as GitHub folder and file browsing via Turbo/History API), moving backward in session history with `<C-o>` does nothing.

### Root Cause
1. In `src/engine/servo/delegate.rs`, when the web content changes URL (via link clicks or `history.pushState`), Servo fires `WebViewDelegate::notify_url_changed`, setting `state.pending_url`.
2. In `src/engine/servo/engine.rs::poll_events`:
   ```rust
   if let Some(url) = state.pending_url.take() {
       self.uri = url.clone();
       if let Some(entry) = self.history.get_mut(self.current_index) {
           entry.uri = url.clone();
       }
       self.events.push(EngineEvent::UriChanged(url));
   }
   ```
   This overwrites the current entry's URI in-place instead of appending a new `NavigationEntry` to `self.history`.
3. Consequently, `self.history.len()` remains 1 and `self.current_index` remains 0. `can_go_back()` evaluates to `self.current_index > 0` (false), causing `<C-o>` (`go_back()`) to be a no-op.

### Acceptance Criteria
- [ ] Distinguish explicit history traversal (`go_back()` / `go_forward()`) from new in-page/SPA navigation.
- [ ] On new navigation signaled by `notify_url_changed`, if `url != self.history[self.current_index].uri`:
  - Truncate any forward history (`self.history.truncate(self.current_index + 1)`).
  - Push a new `NavigationEntry` and advance `self.current_index = self.history.len() - 1`.
- [ ] Ensure `<C-o>` decrements `current_index`, signals `UriChanged` and `TitleChanged`, and commands `wv.go_back(1)`.
- [ ] Ensure `<C-i>` increments `current_index` and commands `wv.go_forward(1)`.
- [ ] Unit tests verifying multi-step in-page navigation history recording and `<C-o>` / `<C-i>` traversal.
