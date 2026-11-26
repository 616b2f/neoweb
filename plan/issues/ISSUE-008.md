---
{
  "id": "ISSUE-008",
  "title": "Formfiller extension with credential management, Secret Service integration, and profile autofill",
  "status": "completed",
  "priority": "medium",
  "milestone": null,
  "dependencies": [],
  "decisions": [],
  "target_projects": [],
  "summary": "",
  "labels": [
    "extension",
    "formfiller",
    "security"
  ],
  "estimation": {
    "size": "L",
    "points": 5,
    "blast_radius_files": 4,
    "max_turns": 4,
    "projected_tokens": 20000,
    "recommended_topology": "worker",
    "recommended_model": null,
    "risk_level": null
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
- [x] Implement DOM form inspection via eval_js identifying visible username, password, email, tel, address, and one-time-code fields, autocomplete hints, and form actions, rejecting cross-origin form actions and insecure non-localhost HTTP origins (verified by behavioral tests in src/engine/servo/formfiller.rs)
- [x] Integrate shared pure-Rust org.freedesktop.secrets D-Bus Secret Service client (CredentialStore trait + InMemoryCredentialStore mock) for saving and retrieving website credentials by verified top-level origin with Zeroizing<String> secrets and no plaintext disk password fallback (verified by tests in src/engine/servo/formfiller.rs)
- [x] Add :formfill [profile], :formfill-save, and insert-mode keybinding (<C-f>) to explicitly trigger credential or non-secret user profile completion without silent page-load autofill (verified by behavioral tests in src/engine/servo/tests.rs)
- [x] Display matching accounts and profiles in a declarative Lua completion popup overlay (ui/item_list.lua) containing only safe metadata (never plaintext passwords in Lua); retrieve and inject secrets via serde_json-encoded HTMLInputElement setter directly from Rust on selection (verified by tests in src/engine/servo/tests.rs)
- [x] Automated behavioral tests in src/engine/servo/formfiller.rs and src/engine/servo/tests.rs verifying DOM inspection, cross-origin form action blocking, Secret Service storage/zeroization, safe input population without leaking plaintext secrets into logs or Lua, and popup selection

### Architectural Discussion

#### Turn 1 — Architectural Refinement
- **Timestamp**: `2026-11-26T19:45:11.373456661+00:00`
- **Participants**: Human & AI Architect

> **Human**: Apply hardened security architecture for Formfiller: (1) Reuse pure-Rust org.freedesktop.secrets D-Bus client (shared with WebAuthn Driver C) behind a CredentialStore trait + InMemoryCredentialStore for tests; refuse plaintext password fallback on disk if Secret Service is unavailable (only non-secret user contact/address profiles stored in JSON/Lua). (2) Never pass plaintext passwords into Lua tables or logs: expose only safe account metadata (id, origin, username, badge) to ui/item_list.lua; retrieve Zeroizing<String> passwords in Rust on selection and inject via serde_json-encoded HTMLInputElement native value setter + input/change events in eval_js. (3) Bind credential lookup strictly to Rust verified top-level origin (https:// or http://localhost / http://127.0.0.1), never auto-fill silently on page load, and inspect/block cross-origin <form action> targets. (4) Co-located behavioral tests in src/engine/servo/formfiller.rs and src/engine/servo/tests.rs.
> **AI Architect**: Architectural analysis for 'Formfiller extension with credential management, Secret Service integration, and profile autofill': requirements evaluated. Complexity tier assessed as M (5 story points).

> **Scope Change**: Updated criterion #1 (was: Implement DOM form inspection via `eval_js` identifying form fields, actions, and autocomplete hints.; now: Implement DOM form inspection via eval_js identifying visible username, password, email, tel, address, and one-time-code fields, autocomplete hints, and form actions, rejecting cross-origin form actions and insecure non-localhost HTTP origins (verified by behavioral tests in src/engine/servo/formfiller.rs)) at 2026-11-26T19:45:17.781856629+00:00: Enforce origin, visibility, and cross-origin form action checks with explicit test contract

> **Scope Change**: Updated criterion #2 (was: Integrate Secret Service / D-Bus secret storage for saving and retrieving website credentials by domain.; now: Integrate shared pure-Rust org.freedesktop.secrets D-Bus Secret Service client (CredentialStore trait + InMemoryCredentialStore mock) for saving and retrieving website credentials by verified top-level origin with Zeroizing<String> secrets and no plaintext disk password fallback (verified by tests in src/engine/servo/formfiller.rs)) at 2026-11-26T19:45:17.792460535+00:00: Share Secret Service client with #14, enforce Zeroizing, and forbid plaintext password disk fallback

> **Scope Change**: Updated criterion #3 (was: Add `:formfill` command and keybinding in insert mode to trigger credential or profile completion.; now: Add :formfill [profile], :formfill-save, and insert-mode keybinding (<C-f>) to explicitly trigger credential or non-secret user profile completion without silent page-load autofill (verified by behavioral tests in src/engine/servo/tests.rs)) at 2026-11-26T19:45:17.799355642+00:00: Enforce explicit user trigger and profile support

> **Scope Change**: Updated criterion #4 (was: Display matching accounts in a declarative completion popup overlay.; now: Display matching accounts and profiles in a declarative Lua completion popup overlay (ui/item_list.lua) containing only safe metadata (never plaintext passwords in Lua); retrieve and inject secrets via serde_json-encoded HTMLInputElement setter directly from Rust on selection (verified by tests in src/engine/servo/tests.rs)) at 2026-11-26T19:45:17.808932230+00:00: Ensure zero plaintext password exposure to Lua state

> **Scope Change**: Updated criterion #5 (was: Automated integration test verifying form inputs are populated cleanly without leaking plaintext secrets into logs.; now: Automated behavioral tests in src/engine/servo/formfiller.rs and src/engine/servo/tests.rs verifying DOM inspection, cross-origin form action blocking, Secret Service storage/zeroization, safe input population without leaking plaintext secrets into logs or Lua, and popup selection) at 2026-11-26T19:45:17.816338790+00:00: Specify full co-located behavioral test matrix

> **Verification**: Criterion #1 (Implement DOM form inspection via eval_js identifying visible username, password, email, tel, address, and one-time-code fields, autocomplete hints, and form actions, rejecting cross-origin form actions and insecure non-localhost HTTP origins (verified by behavioral tests in src/engine/servo/formfiller.rs)) verified at 2026-11-26T19:56:39.890773693+00:00: Verified by test_origin_eligibility_and_cross_origin_form_action_rejection and build_inspect_forms_script in src/engine/servo/formfiller.rs

> **Verification**: Criterion #2 (Integrate shared pure-Rust org.freedesktop.secrets D-Bus Secret Service client (CredentialStore trait + InMemoryCredentialStore mock) for saving and retrieving website credentials by verified top-level origin with Zeroizing<String> secrets and no plaintext disk password fallback (verified by tests in src/engine/servo/formfiller.rs)) verified at 2026-11-26T19:56:39.900466486+00:00: Verified by test_credential_store_zeroize_redacted_debug_and_no_disk_fallback and src/engine/servo/secrets.rs

> **Verification**: Criterion #3 (Add :formfill [profile], :formfill-save, and insert-mode keybinding (<C-f>) to explicitly trigger credential or non-secret user profile completion without silent page-load autofill (verified by behavioral tests in src/engine/servo/tests.rs)) verified at 2026-11-26T19:56:39.907711737+00:00: Verified by test_formfiller_lua_commands_insert_keybind_and_safe_overlay_selection

> **Verification**: Criterion #4 (Display matching accounts and profiles in a declarative Lua completion popup overlay (ui/item_list.lua) containing only safe metadata (never plaintext passwords in Lua); retrieve and inject secrets via serde_json-encoded HTMLInputElement setter directly from Rust on selection (verified by tests in src/engine/servo/tests.rs)) verified at 2026-11-26T19:56:39.915903984+00:00: Verified by test_safe_dom_injection_script_escaping_and_no_global_leak and test_formfiller_lua_commands_insert_keybind_and_safe_overlay_selection

> **Verification**: Criterion #5 (Automated behavioral tests in src/engine/servo/formfiller.rs and src/engine/servo/tests.rs verifying DOM inspection, cross-origin form action blocking, Secret Service storage/zeroization, safe input population without leaking plaintext secrets into logs or Lua, and popup selection) verified at 2026-11-26T19:56:39.922863220+00:00: Verified by cargo clippy --all-targets -- -D warnings (0 warnings) and cargo test (114 passed, 0 failed)

#### Completion — ✔ COMPLETED (2026-11-26T19:58:01.321206184+00:00)
- **Summary**: feat: implement hardened formfiller with Secret Service and profiles (#8)
