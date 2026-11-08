---
{
  "id": "ISSUE-008",
  "title": "Formfiller extension with credential management, Secret Service integration, and profile autofill",
  "status": "ready_to_build",
  "priority": "medium",
  "dependencies": [],
  "decisions": [],
  "labels": ["extension", "formfiller", "security"],
  "estimation": {
    "size": "L",
    "points": 5,
    "blast_radius_files": 4,
    "max_turns": 4,
    "projected_tokens": 20000,
    "recommended_topology": "worker"
  }
}
---

### Objective & Requirements
Imported from `~/devel/dotfiles/plan/neoweb.md` (Section 1: Formfiller Extension):
- Provide a secure credential and form autofilling extension for Neoweb.
- Form field detection: Detect input types (`username`, `password`, `email`, `tel`, `address`, `one-time-code`) using DOM heuristics and link hinting coordinates.
- Credential storage & secret management: Securely store and query logins/secrets using Linux Secret Service API (`libsecret` / `secret-service` crate) with an optional encrypted JSON fallback.
- Profile autofill: Provide pre-configured user profiles (addresses, contact info) fillable with a modal command `:formfill [profile]` or shortcut in insert mode.
- Modal UI: Show interactive suggestion popup menu (`ui/item_list.lua`) for matching credentials on login pages.

### Acceptance Criteria
- [ ] Implement DOM form inspection via `eval_js` identifying form fields, actions, and autocomplete hints.
- [ ] Integrate Secret Service / D-Bus secret storage for saving and retrieving website credentials by domain.
- [ ] Add `:formfill` command and keybinding in insert mode to trigger credential or profile completion.
- [ ] Display matching accounts in a declarative completion popup overlay.
- [ ] Automated integration test verifying form inputs are populated cleanly without leaking plaintext secrets into logs.
