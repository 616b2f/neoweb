---
{
  "id": "ISSUE-016",
  "title": "Security hardening for WebAuthn (#13/#14) and Formfiller (#8)",
  "status": "completed",
  "priority": "medium",
  "milestone": null,
  "dependencies": [],
  "decisions": [],
  "target_projects": [
    "ants"
  ],
  "summary": "Security hardening for WebAuthn (#13/#14) and Formfiller (#8)",
  "labels": [],
  "estimation": {
    "size": "M",
    "points": 5,
    "blast_radius_files": 3,
    "max_turns": 5,
    "projected_tokens": 45000,
    "recommended_topology": "speculative_race",
    "recommended_model": "gemini-3.8-flash",
    "risk_level": "low"
  }
}
---

### Requirements
Security hardening for WebAuthn (#13/#14) and Formfiller (#8)

### Acceptance Criteria
- [x] Use dh-ietf1024-sha256-aes128-cbc-pkcs7 encrypted Secret Service sessions (fail-closed, never falling back to plain), handle non-'/' Prompt objects and locked collections in DbusSecretServiceClient, and deduplicate repeated :formfill-save items (verified by tests in src/engine/servo/secrets.rs and src/engine/servo/formfiller.rs)
- [x] Capture primordial prototypes and Object.create(null) init objects in WebAuthn polyfill rpcCall, bind ceremony_id to webview_id in handle_rpc_poll, fix first-tab set_active_tab and pending_status reload re-injection, propagate CSPRNG errors, and fix RouterCancelHandle race (verified by tests in src/engine/servo/webauthn.rs and src/engine/servo/tests.rs)
- [x] Buffer WebAuthn PIN keystrokes in Rust-owned Zeroizing<String> without passing PIN characters through Lua interned strings or unzeroized DialogResponse, isolate trusted Pin/Picker modals from page SimpleDialog clobbering, and gate <Esc> WebAuthn cancellation by mode (verified by tests in src/engine/servo/tests.rs)
- [x] Set UV=0 on SoftwarePasskeyDriver unless real user verification occurred (rejecting user_verification=='required'), enforce req.allow_credentials in sign_with_passkey, forward full options in DbusPortalTransport, and eliminate silent cross-driver fallback after explicit user selection (verified by tests in src/engine/servo/webauthn_drivers.rs and src/engine/servo/tests.rs)
- [x] Harden Formfiller DOM inspection/fill for button/input[formaction], document.baseURI (<base href>), HTMLTextAreaElement.prototype setter, opacity:0/clip visibility, primordial protection, navigation/tab-switch overlay dismissal, and origin-bound fill_profile (verified by tests in src/engine/servo/formfiller.rs and src/engine/servo/tests.rs)

### Architectural Discussion & Provenance Audit Trail

#### Turn 1 — Issue Scaffolding & Initial Specification
- **Timestamp**: `2026-11-29T10:06:25.544643786+00:00`
- **Participants**: `AI Supervisor`
- **Summary**: Scaffolded issue ISSUE-016 (Security hardening for WebAuthn (#13/#14) and Formfiller (#8)) via `ants plan new`.

#### Turn 2 — Architectural Refinement
- **Timestamp**: `2026-11-29T10:06:33.157337260+00:00`
- **Participants**: Human & AI Architect

> **Human**: Remediate all High, Medium, and Low security & correctness findings from the #14/#8 adversarial audit: (1) Secret Service DH encrypted session (dh-ietf1024-sha256-aes128-cbc-pkcs7 failing closed if negotiation fails), handle non-'/' Prompt objects and locked collections in DbusSecretServiceClient, and deduplicate repeated :formfill-save items. (2) WebAuthn polyfill primordial capture (Headers.prototype.set, Response.prototype.text, TextEncoder.prototype.encode, Function.prototype.call, Object.create(null) init objects), handle_rpc_poll webview_id binding, first-tab active focus bug (TabManager::new & load_url set_active_tab) and pending_status queue/needs_webauthn_reinject on reload, plus CSPRNG error propagation and RouterCancelHandle race fix. (3) Rust-owned Zeroizing<String> PIN buffer (never passing PIN characters through Lua interned strings or unzeroized DialogResponse), and isolate trusted WebAuthn Pin/Picker dialogs from page SimpleDialog (window.prompt) clobbering, plus mode-aware <Esc> handling. (4) SoftwarePasskeyDriver UV=0 unless real UV performed (reject user_verification=='required'), enforce req.allow_credentials in sign_with_passkey, forward excludeCredentials/pubKeyCredParams/authenticatorSelection/userVerification in DbusPortalTransport, and eliminate silent cross-driver downgrade on explicit user choice. (5) Formfiller hardening: check button/input[formaction] and document.baseURI (<base href>), use HTMLTextAreaElement.prototype setter for <textarea>, check opacity:0/clip visibility, capture/protect primordials, dismiss formfill overlay on navigation/tab switch, bind fill_profile to origin.
> **AI Architect**: Architectural analysis for 'Security hardening for WebAuthn (#13/#14) and Formfiller (#8)': requirements evaluated. Complexity tier assessed as M (5 story points).

> **Scope Change**: Added criterion (Use dh-ietf1024-sha256-aes128-cbc-pkcs7 encrypted Secret Service sessions (fail-closed, never falling back to plain), handle non-'/' Prompt objects and locked collections in DbusSecretServiceClient, and deduplicate repeated :formfill-save items (verified by tests in src/engine/servo/secrets.rs and src/engine/servo/formfiller.rs)) at 2026-11-29T10:06:40.548478155+00:00: Eliminate plaintext D-Bus secret transmission, silent Prompt failures, and duplicate credential entries

> **Scope Change**: Added criterion (Capture primordial prototypes and Object.create(null) init objects in WebAuthn polyfill rpcCall, bind ceremony_id to webview_id in handle_rpc_poll, fix first-tab set_active_tab and pending_status reload re-injection, propagate CSPRNG errors, and fix RouterCancelHandle race (verified by tests in src/engine/servo/webauthn.rs and src/engine/servo/tests.rs)) at 2026-11-29T10:06:40.558408636+00:00: Prevent RPC_TOKEN theft via prototype hooks and fix first-tab/reload WebAuthn regressions

> **Scope Change**: Added criterion (Buffer WebAuthn PIN keystrokes in Rust-owned Zeroizing<String> without passing PIN characters through Lua interned strings or unzeroized DialogResponse, isolate trusted Pin/Picker modals from page SimpleDialog clobbering, and gate <Esc> WebAuthn cancellation by mode (verified by tests in src/engine/servo/tests.rs)) at 2026-11-29T10:06:40.566955717+00:00: Eliminate Lua heap PIN exposure, window.prompt dialog spoofing, and accidental background cooldowns

> **Scope Change**: Added criterion (Set UV=0 on SoftwarePasskeyDriver unless real user verification occurred (rejecting user_verification=='required'), enforce req.allow_credentials in sign_with_passkey, forward full options in DbusPortalTransport, and eliminate silent cross-driver fallback after explicit user selection (verified by tests in src/engine/servo/webauthn_drivers.rs and src/engine/servo/tests.rs)) at 2026-11-29T10:06:40.575087034+00:00: Enforce W3C WebAuthn UV, allowCredentials, and explicit authenticator choice invariants

> **Scope Change**: Added criterion (Harden Formfiller DOM inspection/fill for button/input[formaction], document.baseURI (<base href>), HTMLTextAreaElement.prototype setter, opacity:0/clip visibility, primordial protection, navigation/tab-switch overlay dismissal, and origin-bound fill_profile (verified by tests in src/engine/servo/formfiller.rs and src/engine/servo/tests.rs)) at 2026-11-29T10:06:40.582975225+00:00: Prevent cross-origin formaction/base exfiltration, textarea TypeError, and stale tab/navigation profile fill

> **Scope Change**: Removed criterion #1 (Define and verify behavioral acceptance criteria for ISSUE-016) at 2026-11-29T10:06:51.294973784+00:00: Replaced by specific security hardening criteria

> **Verification**: Criterion #1 (Use dh-ietf1024-sha256-aes128-cbc-pkcs7 encrypted Secret Service sessions (fail-closed, never falling back to plain), handle non-'/' Prompt objects and locked collections in DbusSecretServiceClient, and deduplicate repeated :formfill-save items (verified by tests in src/engine/servo/secrets.rs and src/engine/servo/formfiller.rs)) verified at 2026-11-29T10:55:06.191126089+00:00: Verified by test_dh_key_exchange_hkdf_and_aes_cbc_pkcs7_round_trip, test_dh_rejects_invalid_peer_keys_and_aes_rejects_wrong_key_or_iv, and test_save_from_page_deduplicates_by_origin_and_username

> **Verification**: Criterion #2 (Capture primordial prototypes and Object.create(null) init objects in WebAuthn polyfill rpcCall, bind ceremony_id to webview_id in handle_rpc_poll, fix first-tab set_active_tab and pending_status reload re-injection, propagate CSPRNG errors, and fix RouterCancelHandle race (verified by tests in src/engine/servo/webauthn.rs and src/engine/servo/tests.rs)) verified at 2026-11-29T10:55:06.255937176+00:00: Verified by test_authoritative_client_data_and_polyfill_isolation, test_handle_rpc_poll_rejects_mismatched_webview_id_with_403, and test_first_tab_active_focus_and_reload_webauthn_reinject

> **Verification**: Criterion #3 (Buffer WebAuthn PIN keystrokes in Rust-owned Zeroizing<String> without passing PIN characters through Lua interned strings or unzeroized DialogResponse, isolate trusted Pin/Picker modals from page SimpleDialog clobbering, and gate <Esc> WebAuthn cancellation by mode (verified by tests in src/engine/servo/tests.rs)) verified at 2026-11-29T10:55:06.302007328+00:00: Verified by test_rust_owned_pin_buffer_and_trusted_modal_isolation and test_mode_aware_escape_webauthn_cancellation

> **Verification**: Criterion #4 (Set UV=0 on SoftwarePasskeyDriver unless real user verification occurred (rejecting user_verification=='required'), enforce req.allow_credentials in sign_with_passkey, forward full options in DbusPortalTransport, and eliminate silent cross-driver fallback after explicit user selection (verified by tests in src/engine/servo/webauthn_drivers.rs and src/engine/servo/tests.rs)) verified at 2026-11-29T10:55:06.343832728+00:00: Verified by test_software_passkey_rejects_required_uv_and_enforces_allow_credentials, test_portal_options_forward_credentials_params_selection_and_uv, and test_router_no_silent_cross_driver_fallback_after_portal_selection

> **Verification**: Criterion #5 (Harden Formfiller DOM inspection/fill for button/input[formaction], document.baseURI (<base href>), HTMLTextAreaElement.prototype setter, opacity:0/clip visibility, primordial protection, navigation/tab-switch overlay dismissal, and origin-bound fill_profile (verified by tests in src/engine/servo/formfiller.rs and src/engine/servo/tests.rs)) verified at 2026-11-29T10:55:06.392815796+00:00: Verified by test_formfiller_scripts_harden_formaction_baseuri_textarea_opacity_and_primordials, test_fill_profile_rejects_origin_mismatch, and test_formfiller_overlay_dismissal_on_navigation_and_tab_switch

#### Completion — ✔ COMPLETED (2026-11-29T10:56:45.595375042+00:00)
- **Summary**: fix(security): harden WebAuthn, Secret Service, and Formfiller (#16)
