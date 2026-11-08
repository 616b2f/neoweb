---
{
  "id": "ISSUE-003",
  "title": "Custom user styles (user.css) and GreaseMonkey user scripts (user.js) support",
  "status": "ready_to_build",
  "priority": "medium",
  "dependencies": [],
  "decisions": [],
  "labels": ["engine", "extension", "ui"],
  "estimation": {
    "size": "M",
    "points": 3,
    "blast_radius_files": 3,
    "max_turns": 3,
    "projected_tokens": 15000,
    "recommended_topology": "worker"
  }
}
---

### Objective & Requirements
Provide native user styling and script injection capabilities matching Luakit's custom extension model:
- Automatically load custom user stylesheets from `~/.config/neoweb/user.css` or per-domain stylesheets (`~/.config/neoweb/styles/*.css`).
- Automatically execute GreaseMonkey-compatible user scripts from `~/.config/neoweb/scripts/*.user.js` targeting matched `@match` or `@include` URL patterns.
- Inject stylesheets and scripts cleanly into Servo's document lifecycle without interfering with page load state.

### Acceptance Criteria
- [ ] Read and watch `$XDG_CONFIG_HOME/neoweb/user.css` on browser startup.
- [ ] Inject user CSS rules into the document upon committed page load.
- [ ] Parse GreaseMonkey metadata headers (`@match`, `@include`, `@run-at`) from `.user.js` files in `$XDG_CONFIG_HOME/neoweb/scripts/`.
- [ ] Inject user scripts at the configured lifecycle point (`document-start`, `document-end`, or `document-idle`).
- [ ] Automated integration test verifying that injected CSS alters target element computed styles and user scripts execute successfully.
