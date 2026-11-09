---
{
  "id": "ISSUE-013",
  "title": "WebAuthn hardware security key support via preload polyfill and direct CTAP2 HID",
  "status": "ready_to_build",
  "priority": "medium",
  "dependencies": [],
  "decisions": [],
  "labels": ["auth", "security", "engine"],
  "estimation": {
    "size": "M",
    "points": 3,
    "blast_radius_files": 4,
    "max_turns": 3,
    "projected_tokens": 10000,
    "recommended_topology": "worker"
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
- [ ] Implement isolated WebAuthn preload polyfill for `navigator.credentials.create` and `navigator.credentials.get`.
- [ ] Enforce strict Origin and Relying Party (RP ID) validation in Rust host to guard against origin spoofing.
- [ ] Integrate `authenticator-rs` for CTAP2 USB HID device discovery and communication over `/dev/hidraw*`.
- [ ] Modal PIN prompt and touch-to-verify user presence notification in UI.
- [ ] Handle token timeout and user cancellation (`<Esc>`) cleanly without hanging JavaScript promises.
- [ ] Automated mock behavioral tests covering registration and assertion flows.
