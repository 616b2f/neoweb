---
{
  "id": "ISSUE-010",
  "title": "Automated CI headless regression test matrix and workflow coverage expansion",
  "status": "ready_to_build",
  "priority": "medium",
  "dependencies": [],
  "decisions": [],
  "labels": ["testing", "engine"],
  "estimation": {
    "size": "M",
    "points": 3,
    "blast_radius_files": 3,
    "max_turns": 2,
    "projected_tokens": 12000,
    "recommended_topology": "worker"
  }
}
---

### Objective & Requirements
Imported from `~/devel/dotfiles/plan/neoweb.md` (Section 2: Behavioral Test Coverage & Regression Prevention):
- Expand end-to-end user journey tests across modal transitions (`normal` ↔ `insert` ↔ `command` ↔ `follow`), session persistence across multi-tab scenarios, download interceptor events, and JavaScript dialogs.
- Create automated GitHub Actions / Forge CI workflow executing headless WebDriver regression runs (`neoweb --headless`) without requiring an active Wayland display server.
- Ensure 100% test pass rate with zero flaky tests under concurrent CI runners.

### Acceptance Criteria
- [ ] Add CI workflow configuration (`.github/workflows/ci.yml` or equivalent forge config) running `cargo test --lib -- --test-threads=1`.
- [ ] Verify headless mode runs completely in display-less CI environments using software rasterization (`LIBGL_ALWAYS_SOFTWARE=1`).
- [ ] Add multi-tab session restoration stress test with 10+ tabs.
- [ ] Automated check ensuring zero compiler warnings and zero clippy warnings in CI.
