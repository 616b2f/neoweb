---
{
  "id": "ISSUE-013",
  "title": "WebAuthn and Passkeys support: architectural investigation and implementation options",
  "status": "ready_to_build",
  "priority": "medium",
  "dependencies": [],
  "decisions": [],
  "labels": ["auth", "security", "engine", "compatibility"],
  "estimation": {
    "size": "L",
    "points": 5,
    "blast_radius_files": 6,
    "max_turns": 4,
    "projected_tokens": 16000,
    "recommended_topology": "worker"
  }
}
---

### Objective & Overview
Investigate and design WebAuthn (W3C Web Authentication / FIDO2 / Passkeys) support for Neoweb on Wayland. WebAuthn enables passwordless authentication and two-factor hardware authentication using USB security keys (YubiKey, Nitrokey), platform authenticators (biometric), and software passkeys.

---

### Architectural Options & Trade-Off Analysis

Implementing WebAuthn in an embedder-based browser requires two decoupled architectural decisions:
1. **Frontend Integration Tier**: How web content scripts interact with the browser (`navigator.credentials.create()` and `navigator.credentials.get()`).
2. **Backend Authenticator Tier**: How the browser communicates with hardware tokens or local passkey stores.

```mermaid
flowchart TD
    subgraph Frontend["Frontend Tier: WebAPI Interception"]
        A["Web Content<br/>navigator.credentials"] --> B1["Option 1: Upstream Servo Delegate<br/>(Credential Management API #38788)"]
        A --> B2["Option 2: Preload Polyfill + IPC Bridge<br/>(DOM script injection & host RPC)"]
    end

    subgraph Host["Neoweb Core Host Router"]
        B1 --> R["WebAuthn Host Router<br/>(RP ID, Origin validation, ClientDataJSON)"]
        B2 --> R
    end

    subgraph Backend["Backend Tier: Authenticator Drivers"]
        R --> C1["Driver A: authenticator-rs / CTAP2 HID<br/>(Direct USB / NFC / YubiKey)"]
        R --> C2["Driver B: XDG Desktop Portal<br/>(org.freedesktop.portal.Fido)"]
        R --> C3["Driver C: Local Software Passkeys<br/>(Secret Service / libsecret #8)"]
    end
```

---

#### 1. Frontend Integration Tier (WebAPI Interception)

##### Option 1: Native Upstream Servo Credential Delegate
* **Mechanism**:
  Servo implements W3C Credential Management Level 1 (tracking issues `#38788` and `#37148`), exposing an embedder callback (e.g. `WebViewDelegate::request_credential_creation` / `request_credential_assertion`). Neoweb implements this delegate.
* **Pros**:
  - Cleanest architectural boundary: Origin verification, Relying Party (RP) ID checking, and `iframe` Permissions Policy are validated authoritatively in C++/Rust before reaching the embedder.
  - Zero DOM script tampering: sites interact directly with standard native WebIDL bindings.
  - Upstream contribution directly benefits the wider Servo ecosystem.
* **Cons**:
  - Blocked on upstream Servo completing WebIDL bindings and constellation IPC for Credential Management.
  - Inflexible if upstream API evolves slowly.

##### Option 2: Preload Script Polyfill + Neoweb Host IPC Bridge
* **Mechanism**:
  Neoweb injects an isolated preload script that defines or overrides `window.navigator.credentials`. When `.create()` or `.get()` is called, the polyfill serializes the WebAuthn options (`challenge`, `allowCredentials`, `rp`, `user`) and invokes a host bridge function (`window.__neoweb_webauthn_rpc`). The Rust host executes the request and resolves/rejects the JavaScript promise.
* **Pros**:
  - Independent of Servo release cycles: can be prototyped and deployed immediately today on Servo 0.7.0/0.8.0.
  - Adaptable: allows custom Neoweb Lua hooks and keybindings for credential selection.
* **Cons**:
  - Security responsibility: Host must strictly verify the calling tab's real `document.origin` to prevent origin spoofing by malicious scripts.
  - Overhead: ArrayBuffers must be base64/JSON encoded across the script-host boundary.

---

#### 2. Backend Authenticator Tier (Hardware & Software Drivers)

##### Driver A: Direct CTAP2 over USB HID via `authenticator-rs` (Mozilla)
* **Mechanism**:
  Use `authenticator-rs` (the battle-tested pure Rust library powering Firefox) to communicate directly with FIDO2 / U2F USB security keys (YubiKey, Nitrokey, SoloKeys) over `hidraw`.
* **Pros**:
  - Direct hardware token support with full CTAP 2.0 / 2.1 features: user presence touch, PIN entry, resident keys (Passkeys), HMAC-secret extension.
  - Well-maintained, pure Rust implementation with extensive cryptographic verification.
* **Cons**:
  - Requires Linux `udev` rules granting access to `/dev/hidraw*` (`uaccess` tag or `plugdev` group).
  - Neoweb must provide its own Wayland modal PIN prompt dialog when tokens require user verification.

##### Driver B: XDG Desktop Portal (`org.freedesktop.portal.Fido`)
* **Mechanism**:
  Communicate over D-Bus with the XDG Desktop Portal FIDO interface, delegating device access, user presence prompts, and PIN entry to the desktop compositor.
* **Pros**:
  - Sandboxed: Neoweb requires zero direct device permissions or `hidraw` access.
  - Native system UI: Uses compositor's native PIN dialogs and notifications.
* **Cons**:
  - Uneven compositor support: `org.freedesktop.portal.Fido` is supported in some desktop environments (GNOME) but may be absent in minimal Wayland setups (Sway, Hyprland, River).
  - Less control over fallback behaviors.

##### Driver C: Local Software Passkey Provider (backed by `libsecret` / Secret Service)
* **Mechanism**:
  Implement a software WebAuthn authenticator in Rust that generates and stores ECDSA P-256 / Ed25519 keypairs locally, encrypting private keys via the system Secret Service (`libsecret`, GNOME Keyring, KeePassXC) as planned in [#8](file:///home/ak/devel/neoweb/plan/issues/ISSUE-008.md).
* **Pros**:
  - Passwordless Passkey authentication on devices without physical USB security keys.
  - Seamlessly bridges with Neoweb's credential manager and formfiller extension.
* **Cons**:
  - Software-only keys do not satisfy hardware-backed FIPS attestation or strict enterprise policies demanding hardware tokens.

---

### Recommended Implementation Strategy

Adopt a **Hybrid Phased Architecture**:
1. **Frontend**: Start with **Option 2 (Preload Polyfill + Host IPC Bridge)** for immediate development, designed to gracefully transition to **Option 1 (Servo Upstream Delegate)** when upstream `#38788` stabilizes.
2. **Backend**:
   - Primary: **Driver A (`authenticator-rs`)** for full hardware security key compatibility.
   - Fallback / Passkeys: **Driver C (Software Passkeys via Secret Service)** integrated with Issue [#8](file:///home/ak/devel/neoweb/plan/issues/ISSUE-008.md) for local passkey storage.

---

### Acceptance Criteria
- [ ] Implement WebAuthn script bridge polyfill supporting `navigator.credentials.create({ publicKey })` and `navigator.credentials.get({ publicKey })`.
- [ ] Enforce strict Origin and Relying Party (RP ID) validation in Rust host to guard against origin spoofing.
- [ ] Integrate CTAP2 USB HID backend (`authenticator-rs`) for hardware tokens.
- [ ] Modal PIN prompt and touch-to-verify notification bar in Iced/Lua UI.
- [ ] Software passkey storage backend integrated with Secret Service (`libsecret`).
- [ ] Automated mock behavioral tests covering registration (`create`) and assertion (`get`) flows.
