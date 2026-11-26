---
{
  "id": "ISSUE-014",
  "title": "WebAuthn advanced authenticators: upstream Servo delegate, XDG Desktop Portal, and software passkeys",
  "status": "completed",
  "priority": "medium",
  "milestone": null,
  "dependencies": [
    "ISSUE-013"
  ],
  "decisions": [],
  "target_projects": [],
  "summary": "",
  "labels": [
    "auth",
    "security",
    "engine",
    "compatibility"
  ],
  "estimation": {
    "size": "L",
    "points": 5,
    "blast_radius_files": 5,
    "max_turns": 4,
    "projected_tokens": 14000,
    "recommended_topology": "worker",
    "recommended_model": null,
    "risk_level": null
  }
}
---

### Objective & Overview
Expand Neoweb's WebAuthn support beyond direct USB HID hardware keys (established in [#13](file:///home/ak/devel/neoweb/plan/issues/ISSUE-013.md)) by adopting native upstream Servo delegates (Option 1), desktop environment integration via XDG Desktop Portal (Driver B), and software-backed local Passkeys synchronized with Secret Service (Driver C).

---

### Architectural Design: Upstream Delegate + Drivers B & C

```mermaid
flowchart TD
    subgraph Web["Web Content Layer"]
        Page["Web Page Content<br/>navigator.credentials"]
    end

    subgraph Frontend["Frontend Tier: Upstream Native"]
        Del["Option 1: Upstream Servo Credential Delegate<br/>(Servo #38788 / #37148 WebViewDelegate)"]
        Page --> Del
    end

    subgraph Host["Neoweb Host Router"]
        Router["Authenticator Router & Credential Picker<br/>(Prompt user if multiple authenticators available)"]
        Del --> Router
    end

    subgraph Backends["Advanced Backend Drivers"]
        DriverB["Driver B: XDG Desktop Portal<br/>(org.freedesktop.portal.Fido via D-Bus)"]
        DriverC["Driver C: Local Software Passkeys<br/>(ECDSA P-256 / Ed25519 in libsecret #8)"]
        
        Router --> DriverB
        Router --> DriverC
    end
```

---

### Architectural Components

#### 1. Frontend Tier: Upstream Servo Native Credential Delegate (Option 1)
* Track upstream Servo progress on W3C Credential Management Level 1 (`#38788`) and WebAuthn Passkeys (`#37148`).
* When Servo exposes native embedder traits (e.g. `WebViewDelegate::request_credential_creation` and `request_credential_assertion`), transition from the preload polyfill in [#13](file:///home/ak/devel/neoweb/plan/issues/ISSUE-013.md) to native WebIDL delegate callbacks.
* **Benefits**: Origin verification, RP ID checks, and `iframe` Permissions Policy are enforced authoritatively in Servo core; zero DOM script injection overhead.

#### 2. Driver B: XDG Desktop Portal FIDO Integration (`org.freedesktop.portal.Fido`)
* Connect to the system D-Bus portal interface `org.freedesktop.portal.Fido`.
* Delegates hardware token discovery, biometric prompts (fingerprint, Touch ID equivalent), and PIN dialogs to the host Wayland compositor / desktop environment (e.g. GNOME, KDE, or desktop portals on Sway).
* **Benefits**: Full process sandboxing—Neoweb requires zero direct `/dev/hidraw*` access or elevated permissions.

#### 3. Driver C: Local Software Passkey Provider (backed by `libsecret` / Secret Service)
* Provide a local software authenticator generating ECDSA P-256 (ES256) and Ed25519 keypairs for passwordless passkey login on devices without physical hardware tokens.
* Co-locate and synchronize key storage with the credential store developed in [#8](file:///home/ak/devel/neoweb/plan/issues/ISSUE-008.md) (`libsecret` / GNOME Keyring / KeePassXC).
* Provide a prompt/selection menu when a website supports multiple registered passkeys.

---

### Acceptance Criteria
- [x] Implement Driver B: pure-Rust zbus client for XDG Desktop Portal (org.freedesktop.portal.Desktop / org.freedesktop.portal.Fido) behind an injectable PortalTransport trait, probing D-Bus availability and automatically falling back to Driver C or Direct HID (Driver A) on ServiceUnknown or unsupported responses (verified by mock portal D-Bus behavioral tests in src/engine/servo/tests.rs)
- [x] Implement Driver C: Local ES256 (p256, COSE alg -7) Software Passkey authenticator generating W3C authenticatorData (UP|UV|BE|BS + attestedCredentialData), none attestation CBOR, ECDSA-SHA256 assertions, and monotonic signCount; store credential secrets via org.freedesktop.secrets D-Bus (SecretStore trait + in-memory mock, zeroize::Zeroizing key handling, no plaintext disk fallback, no secret logging) (verified by cryptographic and SecretStore behavioral tests in src/engine/servo/webauthn_drivers.rs and src/engine/servo/tests.rs)
- [x] Implement modal authenticator & passkey picker / explicit user confirmation UI in Iced/Lua showing verified rpId, origin, and driver/account choices (never silently signing with software passkeys), with <Esc> cancel triggering cooldown (verified by behavioral tests in src/engine/servo/tests.rs)
- [x] Decouple WebAuthnCoordinator and WebAuthnRouterBackend cleanly behind a frontend-agnostic entry point so native Servo WebViewDelegate credential hooks (#38788) can replace the top-frame polyfill when available upstream beyond Servo 0.8.0 (verified by router tests in src/engine/servo/webauthn_drivers.rs)
- [x] Automated behavioral test suite in src/engine/servo/webauthn_drivers.rs and src/engine/servo/tests.rs covering ES256 passkey registration, ECDSA signature verification, SecretStore persistence/zeroization, mock Portal D-Bus success and ServiceUnknown fallback, picker selection, and <Esc> cancellation

### Architectural Discussion

#### Turn 1 — Architectural Refinement
- **Timestamp**: `2026-11-26T17:11:18.638678262+00:00`
- **Participants**: Human & AI Architect

> **Human**: Align architecture with Servo 0.8.0 and Linux portal reality: (1) Servo 0.8.0 WebViewDelegate lacks WebAuthn #38788 hooks (only HTTP request_credentials exists), so retain #13 top-frame-only polyfill + WebAuthnCoordinator boundary while routing ceremonies through a WebAuthnRouterBackend trait abstraction ready for future Option 1 delegate hooks. (2) Driver B: pure-Rust zbus client for org.freedesktop.portal.Desktop / org.freedesktop.portal.Fido behind an injectable PortalTransport trait, probing D-Bus availability and automatically falling back to Driver C/A on ServiceUnknown or unsupported responses. (3) Driver C: local ES256 (p256, COSE alg -7) software passkey authenticator generating W3C authenticatorData (UP|UV|BE|BS + AT attestedCredentialData), none attestation CBOR, ECDSA-SHA256 assertions, and monotonic signCount; store credential secrets via org.freedesktop.secrets D-Bus (SecretStore trait + in-memory mock for tests, never plaintext JSON private keys on disk) with zeroize::Zeroizing key handling and no secret logging. (4) Explicit modal user confirmation & authenticator/passkey picker UI in Iced/Lua showing verified rpId, origin, and account/driver choices (never silent software passkey signing), with <Esc> cancel triggering cooldown. (5) Behavioral tests in src/engine/servo/webauthn_drivers.rs and src/engine/servo/tests.rs.
> **AI Architect**: Architectural analysis for 'WebAuthn advanced authenticators: upstream Servo delegate, XDG Desktop Portal, and software passkeys': requirements evaluated. Complexity tier assessed as M (5 story points).

> **Scope Change**: Updated criterion #1 (was: Implement Driver B: XDG Desktop Portal `org.freedesktop.portal.Fido` client over D-Bus with fallback to direct HID.; now: Implement Driver B: pure-Rust zbus client for XDG Desktop Portal (org.freedesktop.portal.Desktop / org.freedesktop.portal.Fido) behind an injectable PortalTransport trait, probing D-Bus availability and automatically falling back to Driver C or Direct HID (Driver A) on ServiceUnknown or unsupported responses (verified by mock portal D-Bus behavioral tests in src/engine/servo/tests.rs)) at 2026-11-26T17:11:31.888116264+00:00: Add injectable PortalTransport, graceful fallback, and explicit test contract

> **Scope Change**: Updated criterion #2 (was: Implement Driver C: Local Software Passkey authenticator storing encrypted private keys in Secret Service (`libsecret`).; now: Implement Driver C: Local ES256 (p256, COSE alg -7) Software Passkey authenticator generating W3C authenticatorData (UP|UV|BE|BS + attestedCredentialData), none attestation CBOR, ECDSA-SHA256 assertions, and monotonic signCount; store credential secrets via org.freedesktop.secrets D-Bus (SecretStore trait + in-memory mock, zeroize::Zeroizing key handling, no plaintext disk fallback, no secret logging) (verified by cryptographic and SecretStore behavioral tests in src/engine/servo/webauthn_drivers.rs and src/engine/servo/tests.rs)) at 2026-11-26T17:11:43.327083784+00:00: Specify ES256 format, zeroization, no plaintext fallback, and test paths

> **Scope Change**: Updated criterion #3 (was: UI authenticator picker in Iced/Lua when multiple credentials or drivers are available.; now: Implement modal authenticator & passkey picker / explicit user confirmation UI in Iced/Lua showing verified rpId, origin, and driver/account choices (never silently signing with software passkeys), with <Esc> cancel triggering cooldown (verified by behavioral tests in src/engine/servo/tests.rs)) at 2026-11-26T17:11:43.335820938+00:00: Enforce explicit user confirmation for software passkeys and picker UI test contract

> **Scope Change**: Updated criterion #4 (was: Transition from preload polyfill to native Servo `WebViewDelegate` credential hooks once upstream Servo lands `#38788`.; now: Decouple WebAuthnCoordinator and WebAuthnRouterBackend cleanly behind a frontend-agnostic entry point so native Servo WebViewDelegate credential hooks (#38788) can replace the top-frame polyfill when available upstream beyond Servo 0.8.0 (verified by router tests in src/engine/servo/webauthn_drivers.rs)) at 2026-11-26T17:11:43.344770420+00:00: Reflect verified Servo 0.8.0 WebViewDelegate capability while keeping future Option 1 compatibility

> **Scope Change**: Updated criterion #5 (was: Automated integration tests covering software passkey creation, signature generation, and portal D-Bus mock responses.; now: Automated behavioral test suite in src/engine/servo/webauthn_drivers.rs and src/engine/servo/tests.rs covering ES256 passkey registration, ECDSA signature verification, SecretStore persistence/zeroization, mock Portal D-Bus success and ServiceUnknown fallback, picker selection, and <Esc> cancellation) at 2026-11-26T17:11:43.352384087+00:00: Specify full co-located behavioral test matrix

> **Verification**: Criterion #1 (Implement Driver B: pure-Rust zbus client for XDG Desktop Portal (org.freedesktop.portal.Desktop / org.freedesktop.portal.Fido) behind an injectable PortalTransport trait, probing D-Bus availability and automatically falling back to Driver C or Direct HID (Driver A) on ServiceUnknown or unsupported responses (verified by mock portal D-Bus behavioral tests in src/engine/servo/tests.rs)) verified at 2026-11-26T17:21:42.781689687+00:00: Verified by test_webauthn_portal_success_and_service_unknown_fallback and DbusPortalTransport in src/engine/servo/webauthn_drivers.rs

> **Verification**: Criterion #2 (Implement Driver C: Local ES256 (p256, COSE alg -7) Software Passkey authenticator generating W3C authenticatorData (UP|UV|BE|BS + attestedCredentialData), none attestation CBOR, ECDSA-SHA256 assertions, and monotonic signCount; store credential secrets via org.freedesktop.secrets D-Bus (SecretStore trait + in-memory mock, zeroize::Zeroizing key handling, no plaintext disk fallback, no secret logging) (verified by cryptographic and SecretStore behavioral tests in src/engine/servo/webauthn_drivers.rs and src/engine/servo/tests.rs)) verified at 2026-11-26T17:21:42.789331589+00:00: Verified by test_software_passkey_es256_register_and_sign_verification, test_secret_store_unavailable_errors_without_plaintext_fallback, and test_software_passkey_debug_redacts_private_key

> **Verification**: Criterion #3 (Implement modal authenticator & passkey picker / explicit user confirmation UI in Iced/Lua showing verified rpId, origin, and driver/account choices (never silently signing with software passkeys), with <Esc> cancel triggering cooldown (verified by behavioral tests in src/engine/servo/tests.rs)) verified at 2026-11-26T17:21:42.796464920+00:00: Verified by test_webauthn_software_passkey_picker_multi_account_and_esc_cooldown and test_webauthn_lua_picker_dialog_selection_and_esc

> **Verification**: Criterion #4 (Decouple WebAuthnCoordinator and WebAuthnRouterBackend cleanly behind a frontend-agnostic entry point so native Servo WebViewDelegate credential hooks (#38788) can replace the top-frame polyfill when available upstream beyond Servo 0.8.0 (verified by router tests in src/engine/servo/webauthn_drivers.rs)) verified at 2026-11-26T17:21:42.802607891+00:00: Verified by test_frontend_agnostic_router_ceremony_decoupling and WebAuthnCoordinator::start_ceremony/poll_ceremony

> **Verification**: Criterion #5 (Automated behavioral test suite in src/engine/servo/webauthn_drivers.rs and src/engine/servo/tests.rs covering ES256 passkey registration, ECDSA signature verification, SecretStore persistence/zeroization, mock Portal D-Bus success and ServiceUnknown fallback, picker selection, and <Esc> cancellation) verified at 2026-11-26T17:21:42.809192359+00:00: Verified by cargo clippy --all-targets -- -D warnings (0 warnings) and cargo test (109 passed, 0 failed)

#### Completion — ✔ COMPLETED (2026-11-26T17:22:53.068445956+00:00)
- **Summary**: feat: add XDG Portal Fido, ES256 software passkeys, and picker UI (#14)
