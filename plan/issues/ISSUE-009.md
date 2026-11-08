---
{
  "id": "ISSUE-009",
  "title": "Project README visual presentation and Wayland screenshot capture",
  "status": "ready_to_build",
  "priority": "low",
  "dependencies": [],
  "decisions": [],
  "labels": ["docs", "ui"],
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
Imported from `~/devel/dotfiles/plan/neoweb.md` (Section 6: Documentation & Project Assets):
- Capture a high-resolution, pixel-perfect visual screenshot of Neoweb running under a Wayland compositor (e.g. Sway / Hyprland).
- Show the TokyoNight UI theme: multi-tab tab strip with favicons, Neovim-style command/prompt line, status bar, and active web page rendering.
- Embed the screenshot asset into `assets/neoweb-screenshot.png` and update `README.md` with an appealing hero section.

### Acceptance Criteria
- [ ] Capture clean 1280x840 Wayland window screenshot of Neoweb displaying tabs and active content.
- [ ] Optimize and save image to `assets/neoweb-screenshot.png`.
- [ ] Reference the screenshot in `README.md` alongside quick-start and modal keybinding summary.
