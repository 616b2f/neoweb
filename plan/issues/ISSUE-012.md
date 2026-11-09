---
{
  "id": "ISSUE-012",
  "title": "Follow mode hint prefix collision prevents selecting multi-character hints",
  "status": "ready_to_build",
  "priority": "high",
  "dependencies": [],
  "decisions": [],
  "labels": ["bug", "ui", "engine"],
  "estimation": {
    "size": "S",
    "points": 2,
    "blast_radius_files": 3,
    "max_turns": 2,
    "projected_tokens": 7000,
    "recommended_topology": "worker"
  }
}
---

### Objective & Bug Description
When follow mode (`f`, `F`, `;d`) is activated on pages with numerous links, hint keys of different lengths share common prefixes (e.g. `"a"` alongside `"aa"`, `"ab"`, `"ac"`). Typing the first character (`"a"`) immediately triggers the single-letter hint, closes follow mode, and navigates away. This prevents the user from ever typing subsequent characters to select `"ab"`, `"ac"`, or other multi-character hints.

### Root Cause Analysis
1. **Non-Prefix-Free Hint Generation (`src/engine/servo/hints.rs`)**:
   In `HINT_EXTRACTION_SCRIPT`:
   ```javascript
   if (visibleIdx < alphabet.length) {
       key = alphabet[visibleIdx]; // e.g. "a", "s", "d"...
   } else {
       var first = alphabet[Math.floor(visibleIdx / alphabet.length) - 1];
       var second = alphabet[visibleIdx % alphabet.length];
       key = first + second; // e.g. "aa", "as", "ad"...
   }
   ```
   For 27+ links, items 0–25 receive single-character hints (`"a"`, `"s"`...), while subsequent items receive two-character hints starting with `"a"`, `"s"`, etc. This violates the **prefix-free code property** (no valid codeword may be a proper prefix of any other codeword).

2. **Greedy Immediate Activation (`src/engine/servo/engine.rs` & `src/app.rs`)**:
   In `ServoEngine::follow_hint(&mut self, key: &str)`:
   ```rust
   let matching = self.hints.iter().find(|h| h.key.eq_ignore_ascii_case(key)).cloned();
   ```
   When the user types `"a"`, `follow_hint` finds the single-letter hint immediately. In `app.rs`, `LuaToRustMsg::FollowHint` sees `Some(target_url)`, immediately resets the mode to `normal`, executes the click/navigation, and clears all hints. The user never gets the opportunity to input the second character.

### Proposed Architecture & Solution
1. **Strictly Prefix-Free Hint Key Generation**:
   Implement standard prefix-free hint generation (following Vimium / Luakit):
   - If total visible elements $N \le |\Sigma|$ (where $\Sigma$ is the hint alphabet, e.g. 26 characters), all hints are uniform single-character codes.
   - If $N > |\Sigma|$, hints are generated as uniform fixed-length codes (e.g. 2 characters: `"aa"` through `"zz"` for up to 676 links), OR a prefix-partitioned tree where branch characters are never assigned to terminal leaves.
   - Guarantee that NO hint key is a prefix of another hint key.

2. **Non-Greedy Matcher Guard & Visual Dynamic Filtering**:
   - In `ServoEngine::follow_hint`:
     Do NOT return `Some(target_url)` if other active hints start with the typed query (`hints.iter().any(|h| h.key.len() > query.len() && h.key.starts_with(query))`).
   - Dynamically update hint badge DOM/overlay:
     - Dim or hide hints that no longer match the query.
     - Highlight the matched prefix characters on remaining candidates.
   - Allow `<BS>` / `<C-h>` to pop the query buffer and restore previous candidate badges.

### Acceptance Criteria
- [ ] Implement strictly prefix-free hint generation in `src/engine/servo/hints.rs` (no hint key is a prefix of another).
- [ ] Guard `follow_hint` matching so multi-character hints with shared prefixes are not preempted by single-character matches.
- [ ] Dynamic visual filtering of badges during query typing (dimming non-matching badges, highlighting prefix matches).
- [ ] Backspace (`<BS>`) cleanly pops the typed query character and restores candidate badges without exiting follow mode.
- [ ] Automated tests covering:
  - Prefix-free key generation for counts $N \le 26$ and $N > 26$.
  - Disambiguation when multiple keys share prefixes.
  - Full typing sequence `"a"` $\to$ `"ab"` successfully selecting the two-character hint.
