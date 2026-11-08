---
{
  "id": "ISSUE-005",
  "title": "Dynamic theme customization for colors, fonts, and widget styling via Lua",
  "status": "ready_to_build",
  "priority": "low",
  "dependencies": [],
  "decisions": [],
  "labels": ["ui", "theming"],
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
Allow full customization of the browser chrome aesthetics (tab strip, status bar, prompt bar, completion menus, notification banners) through user-configurable Lua tables:
- Expose theme configuration table `lousy.theme` and `~/.config/neoweb/theme.lua`.
- Support custom background colors, foreground colors, accent colors (active tab, selection highlight), fonts, font sizes, and border radii.
- Re-render the declarative UI AST instantaneously when themes are modified or switched via command `:theme <name>`.
- Built-in themes: TokyoNight (default), Catppuccin Mocha, Solarized Dark, Nord, and High Contrast.

### Acceptance Criteria
- [ ] Define declarative theme schema in `lua/lib/lousy/theme.lua` with fallback defaults.
- [ ] Wire AST color and font resolutions in `lua/lib/ui/*.lua` to read from the active theme table instead of hardcoded hex constants.
- [ ] Add `:theme [name]` command to switch themes dynamically at runtime.
- [ ] Provide TokyoNight, Catppuccin Mocha, and Nord theme presets in `lua/lib/themes/`.
- [ ] Automated test verifying `:theme` updates UI AST color properties cleanly.
