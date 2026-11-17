---
{
  "id": "ISSUE-013",
  "title": "WebAuthn hardware security key support via preload polyfill and direct CTAP2 HID",
  "status": "completed",
  "priority": "medium",
  "milestone": null,
  "dependencies": [],
  "decisions": [],
  "target_projects": [],
  "summary": "",
  "labels": [
    "auth",
    "security",
    "engine"
  ],
  "estimation": {
    "size": "M",
    "points": 3,
    "blast_radius_files": 4,
    "max_turns": 3,
    "projected_tokens": 10000,
    "recommended_topology": "worker",
    "recommended_model": null,
    "risk_level": null
  }
}
---

### Objective & Overview
Implement first-phase WebAuthn (W3C Web Authentication / FIDO2) hardware token support for Neoweb on Wayland. This phase fast-tracks immediate hardware security key authentication (YubiKey, Nitrokey, SoloKeys) by pairing an isolated preload script polyfill (Option 2) with direct CTAP2 USB HID communication via `authenticator-rs` (Driver A).

---

### Architectural Design: Option 2 + Driver A

```mermaid
flowchart LR
    subgraph BrowserEngine["Servo Web View"]
        Page["Web Page Content<br/>navigator.credentials.create() / get()"]
        Poly["Preload Script Polyfill<br/>(Option 2: window.__neoweb_webauthn)"]
        Page --> Poly
    end

    subgraph RustHost["Neoweb Host (Rust)"]
        Bridge["WebAuthn Host Bridge<br/>(RPC deserializer)"]
        Validator["Security Validator<br/>(Strict Origin, RP ID, ClientDataJSON)"]
        UI["Wayland UI Dialogs<br/>(Touch-to-verify & PIN prompt)"]
        CTAP["authenticator-rs<br/>(Driver A: CTAP2 / CTAP1 engine)"]
        
        Poly -->|IPC RPC| Bridge
        Bridge --> Validator
        Validator --> UI
        Validator --> CTAP
    end

    subgraph Hardware["USB Subsystem"]
        USB["Hardware Security Key<br/>(/dev/hidraw*, YubiKey, Nitrokey)"]
        CTAP -->|USB HID| USB
    end
```

#### 1. Frontend Tier: Preload Script Polyfill (Option 2)
* Injected into the page execution environment prior to page scripts.
* Defines or polyfills `window.navigator.credentials.create({ publicKey: ... })` and `window.navigator.credentials.get({ publicKey: ... })`.
* Serializes ArrayBuffers (challenge, rawId, user.id, allowCredentials) to Base64/JSON and dispatches to Neoweb Rust host via JavaScript bridge RPC.
* Suspends execution on a JavaScript `Promise` until the Rust host resolves or rejects the authentication flow.

#### 2. Host Security & Validation Layer
* **Strict Origin Validation**: Rust host independently checks the calling tab's real `document.origin` to ensure the Relying Party (RP ID) matches the domain, preventing cross-origin credential theft.
* **ClientDataJSON Construction**: Assembles standard W3C `clientDataJSON` containing the real origin, type (`webauthn.create` or `webauthn.get`), and cryptographic challenge.

#### 3. Backend Tier: Direct CTAP2 USB HID via `authenticator-rs` (Driver A)
* Uses Mozilla's battle-tested `authenticator-rs` library (the same engine used in Firefox on Linux).
* Communicates directly with FIDO2 / U2F devices over Linux `/dev/hidraw*`.
* Handles:
  * Device enumeration and user presence detection ("touch to verify").
  * PIN authentication for keys with user verification enabled.
  * Attestation generation (`makeCredential`) and assertion generation (`getAssertion`).

#### 4. User Experience & Wayland UI
* When user presence is required, Neoweb displays a touch notification in the bottom status/notification bar: `"🔑 Touch your security key to authenticate..."`.
* If a PIN is requested, Neoweb displays a modal Wayland password input overlay (following the Neovim command-line aesthetic).

---

### Implementation Scope
1. **Preload Polyfill (`lua/lib/webauthn.lua` & `src/engine/servo/webauthn.rs`)**:
   - Construct standard `navigator.credentials` JavaScript shim with `ArrayBuffer` $\leftrightarrow$ Base64 serialization.
2. **Host RPC Handler & Security Validator (`src/engine/servo/webauthn.rs`)**:
   - Validate RP ID against `tab.uri` origin.
   - Assemble `CollectedClientData` and calculate SHA-256 hash.
3. **`authenticator-rs` Integration**:
   - Add `authenticator` crate to `Cargo.toml`.
   - Dispatch `RegisterArgs` and `SignArgs` asynchronously without blocking the UI thread.
4. **Wayland UI Notification**:
   - Trigger status bar prompt during user presence wait; handle cancellation gracefully on `<Esc>`.

---

### Acceptance Criteria
- [x] Inject isolated WebAuthn polyfill only into top-level frame via WebView::evaluate_javascript (never UserContentManager) with captured primordial JS builtins in an IIFE, null-prototype internal state, and a per-navigation CSPRNG token bound in Rust to (webview_id, locked_top_origin), invalidated on navigation/URL change; reject window !== window.top and opaque or non-HTTPS origins (except http://localhost and http://127.0.0.1)
- [x] Use non-blocking RPC over WebViewDelegate::load_web_resource (/start -> ceremony_id, /poll, /cancel) returning immediately (<1ms) so Servo's global request_interceptor mutex never blocks; enforce Method::POST, Destination::Empty, <= 64 KiB payload, Cache-Control: no-store, and fail-closed 403/cancel (never DoNotIntercept) on malformed or unauthorized RPC requests (verified by automated behavioral tests in src/engine/servo/tests.rs)
- [x] Validate rpId and construct clientDataJSON authoritatively in Rust from Rust's verified top-level origin using publicsuffix + url::Host ASCII/punycode normalization, rejecting IP literals, trailing dots, bare public suffixes, and cross-origin mismatches
- [x] Integrate authenticator-rs (0.5) for CTAP2 USB HID device discovery and registration/assertion over /dev/hidraw* behind an injectable transport/backend abstraction with active-tab focus lock, single global ceremony lock, and post-cancel cooldown
- [x] Render touch-to-verify notification and modal masked PIN prompt (● in lua/lib/ui/dialog.lua) displaying verified rpId and origin; immediately wipe Lua PIN input, hold PIN in zeroize::Zeroizing<String> in Rust without logging, display retries_left, and never auto-retry wrong CTAP2 PINs
- [x] Handle AbortSignal, hardware timeout, navigation/tab switch, and user cancellation (<Esc>) cleanly via /cancel without hanging JS promises or blocking the UI thread (verified by automated behavioral tests in src/engine/servo/tests.rs)
- [x] Automated behavioral test suite in src/engine/servo/tests.rs and src/engine/servo/webauthn.rs covering registration/assertion happy paths, cross-origin iframe and token replay/mismatch rejection, publicsuffix/IP/punycode rpId validation, fail-closed RPC header/size/method checks, active-tab/single-ceremony/cooldown locks, masked zeroized PIN no-auto-retry flow, and <Esc>/AbortSignal cancellation

### Architectural Discussion

#### Turn 1 — Architectural Refinement
- **Timestamp**: `2026-11-14T18:12:11.725109337+00:00`
- **Participants**: Human & AI Architect

> **Human**: Apply hardened security architecture based on Servo 0.8.0 audit: (1) Non-blocking RPC over load_web_resource (/start returning ceremony_id, /poll, /cancel) so Servo global context.request_interceptor mutex never deadlocks browser networking; enforce Method::POST, Destination::Empty, <= 64 KiB, Cache-Control: no-store, and fail-closed 403/cancel (never DoNotIntercept) on malformed/unauthorized RPC requests. (2) Missing-Origin and iframe isolation defense: do NOT inject polyfill via UserContentManager (which injects into cross-origin iframes); inject only into top-level frame via WebView::evaluate_javascript with captured primordial JS builtins in an IIFE + null-prototype state and a per-navigation CSPRNG token bound in Rust to (webview_id, locked_top_origin), invalidated on URL/navigation change; reject window !== window.top, opaque origins, and non-HTTPS origins (except http://localhost and http://127.0.0.1); construct clientDataJSON authoritatively in Rust from Rust's verified origin. (3) Public Suffix rpId validation using publicsuffix crate + url::Host ASCII/punycode normalization, rejecting IP literals, trailing dots, and registrable/public suffixes. (4) Active-tab lock, single global ceremony lock, UI displaying verified rpId + origin, and cooldown after <Esc> cancel. (5) Masked PIN input (●) in lua/lib/ui/dialog.lua, immediate Lua wipe, zeroize::Zeroizing<String> in Rust, no PIN logging, surface retries_left, and never auto-retry wrong CTAP2 PINs to prevent 8-attempt applet wipe.
> **AI Architect**: Architectural analysis for 'WebAuthn hardware security key support via preload polyfill and direct CTAP2 HID': requirements evaluated. Complexity tier assessed as M (5 story points).

> **Scope Change**: Updated criterion #1 (was: Implement isolated WebAuthn preload polyfill for `navigator.credentials.create` and `navigator.credentials.get`.; now: Inject isolated WebAuthn polyfill only into top-level frame via WebView::evaluate_javascript (never UserContentManager) with captured primordial JS builtins in an IIFE, null-prototype internal state, and a per-navigation CSPRNG token bound in Rust to (webview_id, locked_top_origin), invalidated on navigation/URL change; reject window !== window.top and opaque or non-HTTPS origins (except http://localhost and http://127.0.0.1)) at 2026-11-14T18:13:14.499048537+00:00: Prevent cross-origin iframe polyfill injection and token exfiltration given Servo WebResourceRequest lacks Origin/body

> **Scope Change**: Updated criterion #2 (was: Enforce strict Origin and Relying Party (RP ID) validation in Rust host to guard against origin spoofing.; now: Use non-blocking RPC over WebViewDelegate::load_web_resource (/start -> ceremony_id, /poll, /cancel) returning immediately (<1ms) so Servo's global request_interceptor mutex never blocks; enforce Method::POST, Destination::Empty, <= 64 KiB payload, Cache-Control: no-store, and fail-closed 403/cancel (never DoNotIntercept) on malformed or unauthorized RPC requests) at 2026-11-14T18:13:55.787747103+00:00: Avoid browser-wide network deadlock on Servo global request_interceptor lock and fail closed against header/token leaks

> **Scope Change**: Updated criterion #3 (was: Integrate `authenticator-rs` for CTAP2 USB HID device discovery and communication over `/dev/hidraw*`.; now: Validate rpId and construct clientDataJSON authoritatively in Rust from Rust's verified top-level origin using publicsuffix + url::Host ASCII/punycode normalization, rejecting IP literals, trailing dots, bare public suffixes, and cross-origin mismatches) at 2026-11-14T18:14:26.291135933+00:00: Prevent superdomain credential theft, IP/trailing-dot/IDN spoofing, and tampered clientDataJSON

> **Scope Change**: Updated criterion #4 (was: Modal PIN prompt and touch-to-verify user presence notification in UI.; now: Integrate authenticator-rs (0.4) for CTAP2 USB HID device discovery and registration/assertion over /dev/hidraw* behind an injectable transport/backend abstraction with active-tab focus lock, single global ceremony lock, and post-cancel cooldown) at 2026-11-14T18:14:51.619778951+00:00: Support real USB FIDO2 tokens while preventing background-tab theft, concurrent ceremony clashes, and prompt spam

> **Scope Change**: Updated criterion #5 (was: Handle token timeout and user cancellation (`<Esc>`) cleanly without hanging JavaScript promises.; now: Render touch-to-verify notification and modal masked PIN prompt (● in lua/lib/ui/dialog.lua) displaying verified rpId and origin; immediately wipe Lua PIN input, hold PIN in zeroize::Zeroizing<String> in Rust without logging, display retries_left, and never auto-retry wrong CTAP2 PINs) at 2026-11-14T18:15:19.458745929+00:00: Prevent plaintext PIN shoulder-surfing, memory/log exposure, and 8-attempt FIDO2 applet wipe

> **Scope Change**: Updated criterion #6 (was: Automated mock behavioral tests covering registration and assertion flows.; now: Handle AbortSignal, hardware timeout, navigation/tab switch, and user cancellation (<Esc>) cleanly via /cancel without hanging JS promises or blocking the UI thread) at 2026-11-14T18:15:44.490740907+00:00: Ensure responsive async cancellation across JS, UI, and authenticator hardware tasks

> **Scope Change**: Added criterion (Automated behavioral tests covering registration/assertion happy paths, cross-origin iframe and token replay/mismatch rejection, publicsuffix/IP/punycode rpId validation, fail-closed RPC header/size/method checks, active-tab/single-ceremony/cooldown locks, masked zeroized PIN no-auto-retry flow, and <Esc>/AbortSignal cancellation) at 2026-11-14T18:16:09.503441731+00:00: Enforce full behavioral test coverage for every WebAuthn security invariant

> **Scope Change**: Updated criterion #2 (was: Use non-blocking RPC over WebViewDelegate::load_web_resource (/start -> ceremony_id, /poll, /cancel) returning immediately (<1ms) so Servo's global request_interceptor mutex never blocks; enforce Method::POST, Destination::Empty, <= 64 KiB payload, Cache-Control: no-store, and fail-closed 403/cancel (never DoNotIntercept) on malformed or unauthorized RPC requests; now: Use non-blocking RPC over WebViewDelegate::load_web_resource (/start -> ceremony_id, /poll, /cancel) returning immediately (<1ms) so Servo's global request_interceptor mutex never blocks; enforce Method::POST, Destination::Empty, <= 64 KiB payload, Cache-Control: no-store, and fail-closed 403/cancel (never DoNotIntercept) on malformed or unauthorized RPC requests (verified by automated behavioral tests in src/engine/servo/tests.rs)) at 2026-11-14T18:21:47.798242425+00:00: Add explicit automated behavioral test contract and test file path per Test Engineer review

> **Scope Change**: Updated criterion #6 (was: Handle AbortSignal, hardware timeout, navigation/tab switch, and user cancellation (<Esc>) cleanly via /cancel without hanging JS promises or blocking the UI thread; now: Handle AbortSignal, hardware timeout, navigation/tab switch, and user cancellation (<Esc>) cleanly via /cancel without hanging JS promises or blocking the UI thread (verified by automated behavioral tests in src/engine/servo/tests.rs)) at 2026-11-14T18:22:09.005696344+00:00: Add explicit automated behavioral test contract and test file path per Test Engineer review

> **Scope Change**: Updated criterion #7 (was: Automated behavioral tests covering registration/assertion happy paths, cross-origin iframe and token replay/mismatch rejection, publicsuffix/IP/punycode rpId validation, fail-closed RPC header/size/method checks, active-tab/single-ceremony/cooldown locks, masked zeroized PIN no-auto-retry flow, and <Esc>/AbortSignal cancellation; now: Automated behavioral test suite in src/engine/servo/tests.rs and src/engine/servo/webauthn.rs covering registration/assertion happy paths, cross-origin iframe and token replay/mismatch rejection, publicsuffix/IP/punycode rpId validation, fail-closed RPC header/size/method checks, active-tab/single-ceremony/cooldown locks, masked zeroized PIN no-auto-retry flow, and <Esc>/AbortSignal cancellation) at 2026-11-17T20:44:39.193784417+00:00: Specify co-located Rust behavioral test file locations per Test Engineer review

> **Scope Change**: Updated criterion #4 (was: Integrate authenticator-rs (0.4) for CTAP2 USB HID device discovery and registration/assertion over /dev/hidraw* behind an injectable transport/backend abstraction with active-tab focus lock, single global ceremony lock, and post-cancel cooldown; now: Integrate authenticator-rs (0.5) for CTAP2 USB HID device discovery and registration/assertion over /dev/hidraw* behind an injectable transport/backend abstraction with active-tab focus lock, single global ceremony lock, and post-cancel cooldown) at 2026-11-17T21:32:42.395635950+00:00: Matched authenticator 0.5 pure-Rust crypto_rust feature to avoid NSS/gyp and OpenSSL header build requirements

> **Verification**: Criterion #1 (Inject isolated WebAuthn polyfill only into top-level frame via WebView::evaluate_javascript (never UserContentManager) with captured primordial JS builtins in an IIFE, null-prototype internal state, and a per-navigation CSPRNG token bound in Rust to (webview_id, locked_top_origin), invalidated on navigation/URL change; reject window !== window.top and opaque or non-HTTPS origins (except http://localhost and http://127.0.0.1)) verified at 2026-11-17T21:33:19.783223370+00:00: Verified by test_authoritative_client_data_and_polyfill_isolation and WebView::evaluate_javascript top-frame injection in src/engine/servo/engine.rs

> **Verification**: Criterion #2 (Use non-blocking RPC over WebViewDelegate::load_web_resource (/start -> ceremony_id, /poll, /cancel) returning immediately (<1ms) so Servo's global request_interceptor mutex never blocks; enforce Method::POST, Destination::Empty, <= 64 KiB payload, Cache-Control: no-store, and fail-closed 403/cancel (never DoNotIntercept) on malformed or unauthorized RPC requests (verified by automated behavioral tests in src/engine/servo/tests.rs)) verified at 2026-11-17T21:33:44.480502143+00:00: Verified by test_webauthn_fail_closed_rpc_and_token_replay_checks and test_webauthn_create_and_get_happy_paths_non_blocking

> **Verification**: Criterion #3 (Validate rpId and construct clientDataJSON authoritatively in Rust from Rust's verified top-level origin using publicsuffix + url::Host ASCII/punycode normalization, rejecting IP literals, trailing dots, bare public suffixes, and cross-origin mismatches) verified at 2026-11-17T21:34:11.553494239+00:00: Verified by test_eligible_origins_and_rp_id_validation and test_authoritative_client_data_and_polyfill_isolation

> **Verification**: Criterion #4 (Integrate authenticator-rs (0.5) for CTAP2 USB HID device discovery and registration/assertion over /dev/hidraw* behind an injectable transport/backend abstraction with active-tab focus lock, single global ceremony lock, and post-cancel cooldown) verified at 2026-11-17T21:34:45.816261869+00:00: Verified by AuthenticatorRsBackend in src/engine/servo/webauthn.rs and test_webauthn_active_tab_global_lock_and_cooldown

> **Verification**: Criterion #5 (Render touch-to-verify notification and modal masked PIN prompt (● in lua/lib/ui/dialog.lua) displaying verified rpId and origin; immediately wipe Lua PIN input, hold PIN in zeroize::Zeroizing<String> in Rust without logging, display retries_left, and never auto-retry wrong CTAP2 PINs) verified at 2026-11-17T21:35:09.602357121+00:00: Verified by test_webauthn_masked_zeroized_pin_and_no_auto_retry and test_webauthn_abort_signal_cancel_and_lua_pin_masking

> **Verification**: Criterion #6 (Handle AbortSignal, hardware timeout, navigation/tab switch, and user cancellation (<Esc>) cleanly via /cancel without hanging JS promises or blocking the UI thread (verified by automated behavioral tests in src/engine/servo/tests.rs)) verified at 2026-11-17T21:35:32.314429132+00:00: Verified by test_webauthn_abort_signal_cancel_and_lua_pin_masking

> **Verification**: Criterion #7 (Automated behavioral test suite in src/engine/servo/tests.rs and src/engine/servo/webauthn.rs covering registration/assertion happy paths, cross-origin iframe and token replay/mismatch rejection, publicsuffix/IP/punycode rpId validation, fail-closed RPC header/size/method checks, active-tab/single-ceremony/cooldown locks, masked zeroized PIN no-auto-retry flow, and <Esc>/AbortSignal cancellation) verified at 2026-11-17T21:36:04.199237833+00:00: Verified by cargo clippy --all-targets -- -D warnings (0 warnings) and cargo test (102 passed, 0 failed)

#### Completion — ✔ COMPLETED (2026-11-17T21:37:10.731682212+00:00)
- **Summary**: feat: implement hardened WebAuthn CTAP2 HID support (#13)
