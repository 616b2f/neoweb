---
{
  "id": "ISSUE-002",
  "title": "In-page and SPA navigation does not record history, breaking <C-o> back navigation",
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
    "projected_tokens": 10000,
    "recommended_topology": "worker"
  }
}
---

### Objective & Requirements
When navigating on Single Page Applications or repositories (such as GitHub folder and file browsing via Turbo / HTML5 History API), moving backward in session history with `<C-o>` does nothing.

### Root Cause Analysis & Chromium Architectural Alignment
In Chromium, same-document navigations (`history.pushState()`, `history.replaceState()`, hash changes) trigger `RenderFrameHost::DidCommitSameDocumentNavigation` up to `NavigationControllerImpl`:
- **`pushState` (`NAVIGATION_TYPE_NEW_ENTRY`)**: `NavigationControllerImpl` prunes any forward history (`entries_.resize(current_index_ + 1)`), appends a new `NavigationEntryImpl`, and increments `current_index_`, enabling the Back button.
- **`replaceState` (`NAVIGATION_TYPE_EXISTING_ENTRY`)**: `NavigationControllerImpl` updates the current `NavigationEntryImpl` in-place without altering the list length.

In Neoweb, when Servo's constellation detects an in-page navigation, `WebViewDelegate::notify_url_changed` fires and sets `state.pending_url`.
However, in `src/engine/servo/engine.rs::poll_events`:
```rust
if let Some(url) = state.pending_url.take() {
    let is_spurious_blank = url == "about:blank" && !self.is_about_page;
    if !is_spurious_blank {
        self.uri = url.clone();
        if let Some(entry) = self.history.get_mut(self.current_index) {
            entry.uri = url.clone(); // <--- Root cause: overwrites current entry in-place!
        }
        self.events.push(EngineEvent::UriChanged(url));
    }
}
```
Because Neoweb treated every `notify_url_changed` like a `replaceState`:
1. `self.history.len()` remained `1` and `self.current_index` remained `0` indefinitely during in-repo browsing.
2. `can_go_back()` (`self.current_index > 0`) always returned `false`.
3. Pressing `<C-o>` (`go_back()`) became an immediate no-op.

### Proposed Solution
1. **History Traversal Guard**:
   - Maintain a traversal target / state flag (`is_traversing_history: bool`) in `ServoEngine`.
   - When the user triggers `<C-o>` (`go_back()`) or `<C-i>` (`go_forward()`), set `is_traversing_history = true` before commanding `webview.go_back(1)` or `webview.go_forward(1)`.
2. **`poll_events` Chromium-Aligned Entry Handling**:
   - When `pending_url` arrives:
     - If `is_traversing_history` is true and `url` matches `self.history[self.current_index].uri`: clear `is_traversing_history = false` and synchronize `self.uri = url`.
     - If `is_traversing_history` is false and `url != self.history[self.current_index].uri`:
       - This is a new forward navigation (`pushState` / link click).
       - Prune forward history: `self.history.truncate(self.current_index + 1)`.
       - Push a new `NavigationEntry { uri: url.clone(), title: self.title.clone(), favicon: self.favicon.clone() }`.
       - Advance `self.current_index = self.history.len() - 1`.
3. **Cached Title Feedback & Signal Synchronization**:
   - Preserve Rule 6: cached title displayed immediately upon traversal.
   - When `pending_title` arrives, update `self.history[self.current_index].title`.

### Acceptance Criteria
- [x] Add history traversal state tracking in `ServoEngine` to differentiate user traversal (`<C-o>` / `<C-i>`) from new in-page / SPA navigation.
- [x] On new navigation signaled by `notify_url_changed`, if `url != self.history[self.current_index].uri`:
  - Truncate any obsolete forward history (`self.history.truncate(self.current_index + 1)`).
  - Push a new `NavigationEntry` and advance `self.current_index = self.history.len() - 1`.
- [x] When traversing backward with `<C-o>`, decrement `self.current_index`, update `self.uri` and cached `self.title`, and command `wv.go_back(1)`.
- [x] When traversing forward with `<C-i>`, increment `self.current_index`, update `self.uri` and cached `self.title`, and command `wv.go_forward(1)`.
- [x] Add automated unit tests in `src/engine/servo/tests.rs` exercising multi-step SPA / in-page navigation history recording, forward history pruning, and `<C-o>` / `<C-i>` traversal.
