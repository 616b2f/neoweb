---
{
  "id": "ISSUE-009",
  "title": "Project README visual presentation and Wayland screenshot capture",
  "status": "completed",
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
- Embed the screenshot asset and update `README.md` with an appealing hero section and modal reference.

### Acceptance Criteria
- [x] Capture clean Wayland window screenshot of Neoweb displaying tabs and active content (captured at 2558x1530).
- [x] Optimize and save image to `docs/neoweb-preview.png` (444 KB PNG).
- [x] Reference the screenshot in `README.md` alongside quick-start, architecture diagram, and modal keybinding summary.
