---
{
  "id": "ISSUE-014",
  "title": "WebAuthn advanced authenticators: upstream Servo delegate, XDG Desktop Portal, and software passkeys",
  "status": "ready_to_build",
  "priority": "medium",
  "dependencies": ["ISSUE-013"],
  "decisions": [],
  "labels": ["auth", "security", "engine", "compatibility"],
  "estimation": {
    "size": "L",
    "points": 5,
    "blast_radius_files": 5,
    "max_turns": 4,
    "projected_tokens": 14000,
    "recommended_topology": "worker"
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
- [ ] Implement Driver B: XDG Desktop Portal `org.freedesktop.portal.Fido` client over D-Bus with fallback to direct HID.
- [ ] Implement Driver C: Local Software Passkey authenticator storing encrypted private keys in Secret Service (`libsecret`).
- [ ] UI authenticator picker in Iced/Lua when multiple credentials or drivers are available.
- [ ] Transition from preload polyfill to native Servo `WebViewDelegate` credential hooks once upstream Servo lands `#38788`.
- [ ] Automated integration tests covering software passkey creation, signature generation, and portal D-Bus mock responses.
