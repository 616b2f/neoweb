---
{
  "id": "ISSUE-004",
  "title": "Content blocking and Adblock rule engine via network request interception",
  "status": "ready_to_build",
  "priority": "medium",
  "dependencies": [],
  "decisions": [],
  "labels": ["engine", "security"],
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
Implement efficient content blocking and tracker prevention directly in Neoweb's navigation and resource loading pipelines:
- Intercept outgoing network requests and subresource loads before network dispatch.
- Match request URLs against EasyList / EasyPrivacy filter rules, host blocklists, or user-defined regex rules stored in `~/.config/neoweb/adblock.txt`.
- Block tracking domains, third-party analytics scripts, and intrusive advertising resources.
- Expose toggle command `:adblock <enable|disable|toggle>` and Lua bindings `luakit.adblock`.

### Acceptance Criteria
- [ ] Implement fast URL prefix / substring / domain matcher for blocklist entries.
- [ ] Integrate request cancellation / denial in `ServoTabDelegate::request_navigation` and resource load hooks.
- [ ] Load local blocklist from `$XDG_CONFIG_HOME/neoweb/adblock.txt` if present.
- [ ] Expose Lua command `:adblock toggle` with status indicator in status bar.
- [ ] Automated unit test verifying blocked domains return denied/cancelled status without breaking legitimate page assets.
