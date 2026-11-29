//! Formfiller extension: DOM form inspection, Secret Service credential management,
//! non-secret user profiles, and safe SPA-compatible input injection.
//!
//! Security invariants:
//! - Only eligible origins (`https://`, `http://localhost`, `http://127.0.0.1`, `http://[::1]`)
//!   are permitted; opaque/`about:`/plaintext remote HTTP origins are rejected.
//! - Cross-origin `<form action>` targets are rejected before inspection or injection.
//! - Never exposes `window.__neoweb_*` globals callable by page JS.
//! - Never passes plaintext passwords to Lua tables, logs, or plaintext disk fallbacks.
//! - Uses `serde_json` encoding + `HTMLInputElement.prototype` native value setter + `input`/`change` events.

use super::secrets::{DbusSecretServiceClient, SecretStoreError};
use crate::engine::WebEngine;
use base64::Engine as _;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::fmt;
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use url::Url;
use zeroize::{Zeroize, ZeroizeOnDrop, Zeroizing};

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum FormFillError {
    IneligibleOrigin(String),
    OriginMismatch {
        expected: String,
        actual: String,
    },
    CrossOriginFormAction {
        page_origin: String,
        action_origin: String,
    },
    NoFillableFields,
    SecretStore(SecretStoreError),
    JsEval(String),
    Parse(String),
    NotFound(String),
}

impl fmt::Display for FormFillError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::IneligibleOrigin(origin) => {
                write!(f, "Formfill blocked on ineligible origin: {origin}")
            }
            Self::OriginMismatch { expected, actual } => write!(
                f,
                "Formfill blocked: active origin '{actual}' does not match '{expected}'"
            ),
            Self::CrossOriginFormAction {
                page_origin,
                action_origin,
            } => write!(
                f,
                "Formfill blocked: cross-origin form action '{action_origin}' does not match '{page_origin}'"
            ),
            Self::NoFillableFields => write!(f, "No visible fillable form fields found on page"),
            Self::SecretStore(err) => write!(f, "{err}"),
            Self::JsEval(err) => write!(f, "Formfill DOM evaluation failed: {err}"),
            Self::Parse(err) => write!(f, "Formfill response parse error: {err}"),
            Self::NotFound(msg) => write!(f, "Formfill item not found: {msg}"),
        }
    }
}

impl std::error::Error for FormFillError {}

impl From<SecretStoreError> for FormFillError {
    fn from(value: SecretStoreError) -> Self {
        Self::SecretStore(value)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum FieldKind {
    Username,
    Password,
    Email,
    Tel,
    Address,
    OneTimeCode,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct DetectedField {
    pub index: usize,
    pub kind: FieldKind,
    #[serde(default)]
    pub autocomplete: String,
    #[serde(default)]
    pub name: String,
    #[serde(default)]
    pub id: String,
    #[serde(default)]
    pub input_type: String,
    #[serde(default)]
    pub form_action: Option<String>,
    #[serde(default)]
    pub x: f32,
    #[serde(default)]
    pub y: f32,
    #[serde(default)]
    pub width: f32,
    #[serde(default)]
    pub height: f32,
}

/// Safe credential metadata exposed to Lua UI (never contains passwords).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CredentialMetadata {
    pub id: String,
    pub origin: String,
    pub username: String,
    pub badge: String,
}

/// Stored credential record with zeroized password and redacted Debug output.
#[derive(Clone)]
pub struct CredentialRecord {
    pub id: String,
    pub origin: String,
    pub username: String,
    pub password: Zeroizing<String>,
    pub created_at_epoch_s: u64,
}

impl fmt::Debug for CredentialRecord {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("CredentialRecord")
            .field("id", &self.id)
            .field("origin", &self.origin)
            .field("username", &self.username)
            .field("password", &"[REDACTED]")
            .field("created_at_epoch_s", &self.created_at_epoch_s)
            .finish()
    }
}

impl CredentialRecord {
    pub fn metadata(&self) -> CredentialMetadata {
        CredentialMetadata {
            id: self.id.clone(),
            origin: self.origin.clone(),
            username: self.username.clone(),
            badge: "LOGIN".to_string(),
        }
    }
}

#[derive(Serialize, Deserialize, Zeroize, ZeroizeOnDrop)]
struct StoredCredentialPayload {
    id: String,
    origin: String,
    username: String,
    password: String,
    created_at_epoch_s: u64,
}

impl From<&CredentialRecord> for StoredCredentialPayload {
    fn from(rec: &CredentialRecord) -> Self {
        Self {
            id: rec.id.clone(),
            origin: rec.origin.clone(),
            username: rec.username.clone(),
            password: (*rec.password).clone(),
            created_at_epoch_s: rec.created_at_epoch_s,
        }
    }
}

impl From<StoredCredentialPayload> for CredentialRecord {
    fn from(mut payload: StoredCredentialPayload) -> Self {
        let password = Zeroizing::new(std::mem::take(&mut payload.password));
        Self {
            id: std::mem::take(&mut payload.id),
            origin: std::mem::take(&mut payload.origin),
            username: std::mem::take(&mut payload.username),
            password,
            created_at_epoch_s: payload.created_at_epoch_s,
        }
    }
}

/// Non-secret user contact/address profile loaded from `~/.config/neoweb/profiles.json` or Lua.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
pub struct UserProfile {
    pub name: String,
    #[serde(default)]
    pub username: Option<String>,
    #[serde(default)]
    pub email: Option<String>,
    #[serde(default)]
    pub tel: Option<String>,
    #[serde(default)]
    pub address: Option<String>,
}

/// Safe candidate entry shown in the Lua `ui/item_list.lua` overlay.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FormFillCandidate {
    pub id: String,
    pub kind: String, // "credential" or "profile"
    pub title: String,
    pub description: String,
    pub badge: String,
}

pub trait CredentialStore: Send + Sync {
    fn is_available(&self) -> bool;
    fn list_for_origin(&self, origin: &str) -> Result<Vec<CredentialMetadata>, SecretStoreError>;
    fn get_credential(&self, origin: &str, id: &str) -> Result<CredentialRecord, SecretStoreError>;
    fn save_credential(&self, record: &CredentialRecord) -> Result<(), SecretStoreError>;
    fn delete_credential(&self, origin: &str, id: &str) -> Result<(), SecretStoreError>;
}

/// Pure-Rust `org.freedesktop.secrets` credential store.
/// Never falls back to plaintext password storage on disk if Secret Service is unavailable.
pub struct DbusCredentialStore;

impl DbusCredentialStore {
    const APP_ATTR: &'static str = "neoweb-formfiller";
}

impl CredentialStore for DbusCredentialStore {
    fn is_available(&self) -> bool {
        DbusSecretServiceClient::is_available()
    }

    fn list_for_origin(&self, origin: &str) -> Result<Vec<CredentialMetadata>, SecretStoreError> {
        let mut attrs = HashMap::new();
        attrs.insert("application", Self::APP_ATTR);
        attrs.insert("origin", origin);

        let items = DbusSecretServiceClient::search_items(attrs)?;
        let mut out = Vec::new();
        for secret_bytes in items {
            if let Ok(payload) = serde_json::from_slice::<StoredCredentialPayload>(&secret_bytes) {
                let rec = CredentialRecord::from(payload);
                if rec.origin == origin {
                    out.push(rec.metadata());
                }
            }
        }
        Ok(out)
    }

    fn get_credential(&self, origin: &str, id: &str) -> Result<CredentialRecord, SecretStoreError> {
        let mut attrs = HashMap::new();
        attrs.insert("application", Self::APP_ATTR);
        attrs.insert("origin", origin);
        attrs.insert("credential_id", id);

        let items = DbusSecretServiceClient::search_items(attrs)?;
        for secret_bytes in items {
            if let Ok(payload) = serde_json::from_slice::<StoredCredentialPayload>(&secret_bytes) {
                let rec = CredentialRecord::from(payload);
                if rec.origin == origin && rec.id == id {
                    return Ok(rec);
                }
            }
        }
        Err(SecretStoreError::NotFound)
    }

    fn save_credential(&self, record: &CredentialRecord) -> Result<(), SecretStoreError> {
        let label = format!("Neoweb Login: {} ({})", record.origin, record.username);
        let mut attrs = HashMap::new();
        attrs.insert("application", Self::APP_ATTR);
        attrs.insert("origin", record.origin.as_str());
        attrs.insert("credential_id", record.id.as_str());

        let payload = StoredCredentialPayload::from(record);
        let json_bytes = Zeroizing::new(
            serde_json::to_vec(&payload).map_err(|e| SecretStoreError::Io(e.to_string()))?,
        );
        DbusSecretServiceClient::create_item(
            &label,
            attrs,
            json_bytes.as_slice(),
            "application/json",
            true,
        )
    }

    fn delete_credential(&self, origin: &str, id: &str) -> Result<(), SecretStoreError> {
        let mut attrs = HashMap::new();
        attrs.insert("application", Self::APP_ATTR);
        attrs.insert("origin", origin);
        attrs.insert("credential_id", id);

        let deleted = DbusSecretServiceClient::delete_items(attrs)?;
        if deleted == 0 {
            return Err(SecretStoreError::NotFound);
        }
        Ok(())
    }
}

/// Deterministic in-memory `CredentialStore` for unit and behavioral tests.
pub struct InMemoryCredentialStore {
    available: AtomicBool,
    records: Mutex<Vec<CredentialRecord>>,
}

impl Default for InMemoryCredentialStore {
    fn default() -> Self {
        Self::new(true)
    }
}

impl InMemoryCredentialStore {
    pub fn new(available: bool) -> Self {
        Self {
            available: AtomicBool::new(available),
            records: Mutex::new(Vec::new()),
        }
    }

    pub fn set_available(&self, available: bool) {
        self.available.store(available, Ordering::SeqCst);
    }

    fn ensure_available(&self) -> Result<(), SecretStoreError> {
        if !self.available.load(Ordering::SeqCst) {
            return Err(SecretStoreError::Unavailable(
                "Secret Service unavailable".to_string(),
            ));
        }
        Ok(())
    }
}

impl CredentialStore for InMemoryCredentialStore {
    fn is_available(&self) -> bool {
        self.available.load(Ordering::SeqCst)
    }

    fn list_for_origin(&self, origin: &str) -> Result<Vec<CredentialMetadata>, SecretStoreError> {
        self.ensure_available()?;
        let guard = self
            .records
            .lock()
            .map_err(|_| SecretStoreError::Io("Credential store lock poisoned".to_string()))?;
        Ok(guard
            .iter()
            .filter(|r| r.origin == origin)
            .map(CredentialRecord::metadata)
            .collect())
    }

    fn get_credential(&self, origin: &str, id: &str) -> Result<CredentialRecord, SecretStoreError> {
        self.ensure_available()?;
        let guard = self
            .records
            .lock()
            .map_err(|_| SecretStoreError::Io("Credential store lock poisoned".to_string()))?;
        guard
            .iter()
            .find(|r| r.origin == origin && r.id == id)
            .cloned()
            .ok_or(SecretStoreError::NotFound)
    }

    fn save_credential(&self, record: &CredentialRecord) -> Result<(), SecretStoreError> {
        self.ensure_available()?;
        let mut guard = self
            .records
            .lock()
            .map_err(|_| SecretStoreError::Io("Credential store lock poisoned".to_string()))?;
        if let Some(existing) = guard
            .iter_mut()
            .find(|r| r.origin == record.origin && (r.id == record.id || r.username == record.username))
        {
            *existing = record.clone();
        } else {
            guard.push(record.clone());
        }
        Ok(())
    }

    fn delete_credential(&self, origin: &str, id: &str) -> Result<(), SecretStoreError> {
        self.ensure_available()?;
        let mut guard = self
            .records
            .lock()
            .map_err(|_| SecretStoreError::Io("Credential store lock poisoned".to_string()))?;
        let before = guard.len();
        guard.retain(|r| !(r.origin == origin && r.id == id));
        if guard.len() == before {
            return Err(SecretStoreError::NotFound);
        }
        Ok(())
    }
}

/// Verify that `url_str` is an eligible top-level origin (`https://` or `http://localhost|127.0.0.1|[::1]`).
/// Returns the canonical ASCII origin serialization on success.
pub fn verify_eligible_origin(url_str: &str) -> Result<String, FormFillError> {
    let parsed = Url::parse(url_str)
        .map_err(|_| FormFillError::IneligibleOrigin(url_str.to_string()))?;
    if !parsed.origin().is_tuple() {
        return Err(FormFillError::IneligibleOrigin(url_str.to_string()));
    }
    let scheme = parsed.scheme();
    let host = parsed.host_str().unwrap_or("");
    let is_loopback = matches!(host, "localhost" | "127.0.0.1" | "::1" | "[::1]");
    let allowed = match scheme {
        "https" => !host.is_empty(),
        "http" => is_loopback,
        _ => false,
    };
    if !allowed {
        return Err(FormFillError::IneligibleOrigin(
            parsed.origin().ascii_serialization(),
        ));
    }
    Ok(parsed.origin().ascii_serialization())
}

/// Validate that a `<form action>` URL resolves to the exact same origin as `page_origin`.
pub fn validate_form_action(
    page_origin: &str,
    form_action: Option<&str>,
) -> Result<(), FormFillError> {
    let Some(raw_action) = form_action.map(str::trim).filter(|s| !s.is_empty()) else {
        return Ok(());
    };
    let base = Url::parse(page_origin)
        .map_err(|_| FormFillError::IneligibleOrigin(page_origin.to_string()))?;
    let resolved = base.join(raw_action).map_err(|_| {
        FormFillError::CrossOriginFormAction {
            page_origin: page_origin.to_string(),
            action_origin: raw_action.to_string(),
        }
    })?;
    if !resolved.origin().is_tuple() {
        return Err(FormFillError::CrossOriginFormAction {
            page_origin: page_origin.to_string(),
            action_origin: resolved.scheme().to_string(),
        });
    }
    let action_origin = resolved.origin().ascii_serialization();
    if action_origin != page_origin {
        return Err(FormFillError::CrossOriginFormAction {
            page_origin: page_origin.to_string(),
            action_origin,
        });
    }
    Ok(())
}

/// Validate all detected fields' `<form action>` targets against `page_origin`.
pub fn validate_inspected_fields(
    page_origin: &str,
    fields: &[DetectedField],
) -> Result<(), FormFillError> {
    for field in fields {
        validate_form_action(page_origin, field.form_action.as_deref())?;
    }
    Ok(())
}

/// Build the pure-IIFE DOM inspection script.
/// Never defines `window.__neoweb_*` globals or logs any form data.
pub fn build_inspect_forms_script() -> &'static str {
    r#"(function() {
  var fnCall = Function.prototype.call;
  var call = fnCall.bind(fnCall);
  var getOwnPropDesc = Object.getOwnPropertyDescriptor;
  var defineProp = Object.defineProperty;
  var UrlCtor = URL;
  var jsonStringify = JSON.stringify;
  var getComputedStyleFn = window.getComputedStyle;
  var docQuerySelectorAll = document.querySelectorAll;
  var getAttr = Element.prototype.getAttribute;
  var getRect = Element.prototype.getBoundingClientRect;
  var docBaseUri = document.baseURI || window.location.href;
  var pageOrigin = window.location.origin;

  function isVisible(el) {
    var rect = call(getRect, el);
    if (!rect || rect.width <= 0 || rect.height <= 0) return false;
    var style = getComputedStyleFn(el);
    if (!style || style.visibility === 'hidden' || style.display === 'none') return false;
    if (style.opacity === '0' || parseFloat(style.opacity) === 0) return false;
    if (style.clip === 'rect(0px, 0px, 0px, 0px)' || style.clipPath === 'inset(100%)') return false;
    return true;
  }

  function resolveFormTarget(form) {
    if (!form) return null;
    var resolvedAction = null;
    var rawAction = call(getAttr, form, 'action');
    if (rawAction && rawAction.trim() !== '') {
      try {
        resolvedAction = new UrlCtor(rawAction, docBaseUri).href;
      } catch (_e) {
        return rawAction;
      }
    }
    var elems = form.elements;
    if (elems) {
      for (var k = 0; k < elems.length; k++) {
        var ctrl = elems[k];
        var tag = ctrl.tagName;
        if (tag !== 'BUTTON' && tag !== 'INPUT') continue;
        var rawFa = call(getAttr, ctrl, 'formaction');
        if (rawFa && rawFa.trim() !== '') {
          try {
            var resolvedFa = new UrlCtor(rawFa, docBaseUri);
            if (resolvedFa.origin !== pageOrigin) return resolvedFa.href;
          } catch (_e) {
            return rawFa;
          }
        }
      }
    }
    return resolvedAction;
  }

  var inputs = call(docQuerySelectorAll, document, 'input, textarea, select');
  var out = [];
  for (var i = 0; i < inputs.length; i++) {
    var el = inputs[i];
    if (el.disabled || el.readOnly) continue;
    var t = (call(getAttr, el, 'type') || el.type || 'text').toLowerCase();
    if (t === 'hidden' || t === 'submit' || t === 'button' || t === 'reset' || t === 'image' || t === 'checkbox' || t === 'radio' || t === 'file') continue;
    if (!isVisible(el)) continue;
    var rect = call(getRect, el);
    var ac = (call(getAttr, el, 'autocomplete') || '').toLowerCase().trim();
    var name = (call(getAttr, el, 'name') || '').toLowerCase();
    var id = (call(getAttr, el, 'id') || '').toLowerCase();
    var ph = (call(getAttr, el, 'placeholder') || '').toLowerCase();
    var hint = ac + ' ' + name + ' ' + id + ' ' + ph;
    var kind = null;
    if (ac.indexOf('one-time-code') !== -1 || /\b(otp|totp|2fa|mfa|passcode)\b/.test(hint)) {
      kind = 'one-time-code';
    } else if (t === 'password' || ac.indexOf('current-password') !== -1 || ac.indexOf('new-password') !== -1) {
      kind = 'password';
    } else if (t === 'email' || ac.indexOf('email') !== -1 || /\b(e-?mail)\b/.test(hint)) {
      kind = 'email';
    } else if (t === 'tel' || ac.indexOf('tel') !== -1 || /\b(phone|tel|mobile)\b/.test(hint)) {
      kind = 'tel';
    } else if (ac.indexOf('street-address') !== -1 || ac.indexOf('address-line') !== -1 || ac.indexOf('postal-code') !== -1 || /\b(address|street|city|zip|postal)\b/.test(hint)) {
      kind = 'address';
    } else if (ac.indexOf('username') !== -1 || /\b(user(name)?|login|account)\b/.test(hint) || t === 'text') {
      if (ac.indexOf('username') !== -1 || /\b(user(name)?|login|account)\b/.test(hint)) {
        kind = 'username';
      }
    }
    if (!kind) continue;
    var formAction = resolveFormTarget(el.form);
    out.push({
      index: i,
      kind: kind,
      autocomplete: ac,
      name: call(getAttr, el, 'name') || '',
      id: call(getAttr, el, 'id') || '',
      input_type: t,
      form_action: formAction,
      x: rect.x,
      y: rect.y,
      width: rect.width,
      height: rect.height
    });
  }
  return jsonStringify(out);
})()"#
}

/// Build the pure-IIFE credential extraction script for `:formfill-save`.
pub fn build_extract_credentials_script() -> &'static str {
    r#"(function() {
  var fnCall = Function.prototype.call;
  var call = fnCall.bind(fnCall);
  var UrlCtor = URL;
  var jsonStringify = JSON.stringify;
  var getComputedStyleFn = window.getComputedStyle;
  var docQuerySelectorAll = document.querySelectorAll;
  var getAttr = Element.prototype.getAttribute;
  var getRect = Element.prototype.getBoundingClientRect;
  var docBaseUri = document.baseURI || window.location.href;
  var pageOrigin = window.location.origin;

  function isVisible(el) {
    var rect = call(getRect, el);
    if (!rect || rect.width <= 0 || rect.height <= 0) return false;
    var style = getComputedStyleFn(el);
    if (!style || style.visibility === 'hidden' || style.display === 'none') return false;
    if (style.opacity === '0' || parseFloat(style.opacity) === 0) return false;
    if (style.clip === 'rect(0px, 0px, 0px, 0px)' || style.clipPath === 'inset(100%)') return false;
    return true;
  }

  function resolveFormTarget(form) {
    if (!form) return null;
    var resolvedAction = null;
    var rawAction = call(getAttr, form, 'action');
    if (rawAction && rawAction.trim() !== '') {
      try {
        resolvedAction = new UrlCtor(rawAction, docBaseUri).href;
      } catch (_e) {
        return rawAction;
      }
    }
    var elems = form.elements;
    if (elems) {
      for (var k = 0; k < elems.length; k++) {
        var ctrl = elems[k];
        var tag = ctrl.tagName;
        if (tag !== 'BUTTON' && tag !== 'INPUT') continue;
        var rawFa = call(getAttr, ctrl, 'formaction');
        if (rawFa && rawFa.trim() !== '') {
          try {
            var resolvedFa = new UrlCtor(rawFa, docBaseUri);
            if (resolvedFa.origin !== pageOrigin) return resolvedFa.href;
          } catch (_e) {
            return rawFa;
          }
        }
      }
    }
    return resolvedAction;
  }

  var inputs = call(docQuerySelectorAll, document, 'input');
  var username = '';
  var password = '';
  var formAction = null;
  for (var i = 0; i < inputs.length; i++) {
    var el = inputs[i];
    if (el.disabled || el.readOnly) continue;
    if (!isVisible(el)) continue;
    var t = (call(getAttr, el, 'type') || el.type || 'text').toLowerCase();
    var ac = (call(getAttr, el, 'autocomplete') || '').toLowerCase();
    var name = (call(getAttr, el, 'name') || '').toLowerCase();
    var id = (call(getAttr, el, 'id') || '').toLowerCase();
    var val = el.value || '';
    if (!val) continue;
    if (t === 'password' && !password) {
      password = val;
      if (el.form) formAction = resolveFormTarget(el.form);
    } else if ((t === 'email' || t === 'text') && !username) {
      if (t === 'email' || ac.indexOf('username') !== -1 || ac.indexOf('email') !== -1 || /(user|login|mail|account)/.test(name + ' ' + id)) {
        username = val;
        if (el.form && !formAction) formAction = resolveFormTarget(el.form);
      }
    }
  }
  return jsonStringify({ username: username, password: password, form_action: formAction });
})()"#
}

#[derive(Clone)]
pub struct FieldAssignment {
    pub kind: FieldKind,
    pub value: Zeroizing<String>,
}

impl fmt::Debug for FieldAssignment {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("FieldAssignment")
            .field("kind", &self.kind)
            .field("value", &"[REDACTED]")
            .finish()
    }
}

#[derive(Serialize)]
struct JsFillEntry<'a> {
    kind: FieldKind,
    value: &'a str,
}

/// Build an injection script using `serde_json` encoding and `HTMLInputElement.prototype` native setter.
/// Dispatches `input` and `change` events for SPA compatibility and never logs secrets.
pub fn build_fill_script(
    assignments: &[FieldAssignment],
    page_origin: &str,
) -> Result<String, FormFillError> {
    if assignments.is_empty() {
        return Err(FormFillError::NoFillableFields);
    }
    let entries: Vec<JsFillEntry<'_>> = assignments
        .iter()
        .map(|a| JsFillEntry {
            kind: a.kind,
            value: a.value.as_str(),
        })
        .collect();
    let payload_json = Zeroizing::new(
        serde_json::to_string(&entries).map_err(|e| FormFillError::Parse(e.to_string()))?,
    );
    let origin_json =
        serde_json::to_string(page_origin).map_err(|e| FormFillError::Parse(e.to_string()))?;

    let payload_str = payload_json.as_str();
    Ok(format!(
        r#"(function() {{
  var fnCall = Function.prototype.call;
  var call = fnCall.bind(fnCall);
  var getOwnPropDesc = Object.getOwnPropertyDescriptor;
  var defineProp = Object.defineProperty;
  var EventCtor = Event;
  var UrlCtor = URL;
  var getComputedStyleFn = window.getComputedStyle;
  var docQuerySelectorAll = document.querySelectorAll;
  var getAttr = Element.prototype.getAttribute;
  var getRect = Element.prototype.getBoundingClientRect;
  var dispatchEv = EventTarget.prototype.dispatchEvent;
  var docBaseUri = document.baseURI || window.location.href;
  var expectedOrigin = {origin_json};
  if (window.location.origin !== expectedOrigin) return '0';
  var entries = {payload_str};
  var inputDesc = getOwnPropDesc(HTMLInputElement.prototype, 'value');
  var inputSetter = inputDesc && inputDesc.set;
  var textareaDesc = typeof HTMLTextAreaElement !== 'undefined'
    ? getOwnPropDesc(HTMLTextAreaElement.prototype, 'value')
    : null;
  var textareaSetter = textareaDesc && textareaDesc.set;
  var inputs = call(docQuerySelectorAll, document, 'input, textarea');
  var filled = 0;

  function isVisible(el) {{
    var rect = call(getRect, el);
    if (!rect || rect.width <= 0 || rect.height <= 0) return false;
    var style = getComputedStyleFn(el);
    if (!style || style.visibility === 'hidden' || style.display === 'none') return false;
    if (style.opacity === '0' || parseFloat(style.opacity) === 0) return false;
    if (style.clip === 'rect(0px, 0px, 0px, 0px)' || style.clipPath === 'inset(100%)') return false;
    return true;
  }}

  function formTargetsSameOrigin(form) {{
    if (!form) return true;
    var rawAction = call(getAttr, form, 'action');
    if (rawAction && rawAction.trim() !== '') {{
      try {{
        var resolved = new UrlCtor(rawAction, docBaseUri);
        if (resolved.origin !== expectedOrigin) return false;
      }} catch (_e) {{
        return false;
      }}
    }}
    var elems = form.elements;
    if (elems) {{
      for (var k = 0; k < elems.length; k++) {{
        var ctrl = elems[k];
        var tag = ctrl.tagName;
        if (tag !== 'BUTTON' && tag !== 'INPUT') continue;
        var rawFa = call(getAttr, ctrl, 'formaction');
        if (rawFa && rawFa.trim() !== '') {{
          try {{
            var resolvedFa = new UrlCtor(rawFa, docBaseUri);
            if (resolvedFa.origin !== expectedOrigin) return false;
          }} catch (_e) {{
            return false;
          }}
        }}
      }}
    }}
    return true;
  }}

  for (var eIdx = 0; eIdx < entries.length; eIdx++) {{
    var entry = entries[eIdx];
    for (var i = 0; i < inputs.length; i++) {{
      var el = inputs[i];
      if (el.disabled || el.readOnly) continue;
      if (!isVisible(el)) continue;
      if (!formTargetsSameOrigin(el.form)) continue;
      var t = (call(getAttr, el, 'type') || el.type || 'text').toLowerCase();
      var ac = (call(getAttr, el, 'autocomplete') || '').toLowerCase();
      var name = (call(getAttr, el, 'name') || '').toLowerCase();
      var id = (call(getAttr, el, 'id') || '').toLowerCase();
      var hint = ac + ' ' + name + ' ' + id;
      var match = false;
      if (entry.kind === 'password' && (t === 'password' || ac.indexOf('password') !== -1)) match = true;
      else if (entry.kind === 'username' && t !== 'password' && (ac.indexOf('username') !== -1 || /\b(user(name)?|login|account)\b/.test(hint) || t === 'email')) match = true;
      else if (entry.kind === 'email' && (t === 'email' || ac.indexOf('email') !== -1 || /\b(e-?mail)\b/.test(hint))) match = true;
      else if (entry.kind === 'tel' && (t === 'tel' || ac.indexOf('tel') !== -1 || /\b(phone|tel|mobile)\b/.test(hint))) match = true;
      else if (entry.kind === 'address' && (ac.indexOf('address') !== -1 || ac.indexOf('postal') !== -1 || /\b(address|street|city|zip|postal)\b/.test(hint))) match = true;
      else if (entry.kind === 'one-time-code' && (ac.indexOf('one-time-code') !== -1 || /\b(otp|totp|2fa|mfa|passcode)\b/.test(hint))) match = true;
      if (match) {{
        var activeSetter = (el.tagName === 'TEXTAREA' && textareaSetter) ? textareaSetter : inputSetter;
        if (!activeSetter) continue;
        call(activeSetter, el, entry.value);
        call(dispatchEv, el, new EventCtor('input', {{ bubbles: true }}));
        call(dispatchEv, el, new EventCtor('change', {{ bubbles: true }}));
        filled++;
        break;
      }}
    }}
  }}
  return String(filled);
}})()"#
    ))
}

#[derive(Deserialize)]
struct ProfilesWrapper {
    profiles: Vec<UserProfile>,
}

/// Load non-secret user profiles from a JSON file (`{ "profiles": [...] }` or `[...]`).
pub fn load_profiles_from_path(path: &Path) -> Vec<UserProfile> {
    let Ok(raw) = std::fs::read_to_string(path) else {
        return Vec::new();
    };
    if let Ok(list) = serde_json::from_str::<Vec<UserProfile>>(&raw) {
        return list;
    }
    if let Ok(wrapper) = serde_json::from_str::<ProfilesWrapper>(&raw) {
        return wrapper.profiles;
    }
    Vec::new()
}

/// Load non-secret user profiles from `~/.config/neoweb/profiles.json`.
pub fn load_default_profiles() -> Vec<UserProfile> {
    let Some(dirs) = directories::ProjectDirs::from("", "", "neoweb") else {
        return Vec::new();
    };
    load_profiles_from_path(&dirs.config_dir().join("profiles.json"))
}

#[derive(Deserialize)]
struct ExtractedCredentials {
    username: String,
    password: String,
    form_action: Option<String>,
}

/// High-level Formfiller service coordinating DOM inspection, origin checks,
/// Secret Service credential lookup/saving, and safe injection.
pub struct FormFillerService {
    store: Arc<dyn CredentialStore>,
}

impl Default for FormFillerService {
    fn default() -> Self {
        Self::new(Arc::new(DbusCredentialStore))
    }
}

impl FormFillerService {
    pub fn new(store: Arc<dyn CredentialStore>) -> Self {
        Self { store }
    }

    pub fn store(&self) -> &dyn CredentialStore {
        self.store.as_ref()
    }

    /// Inspect visible form fields on the active page after verifying origin & form actions.
    pub fn inspect_page(
        &self,
        engine: &mut dyn WebEngine,
    ) -> Result<(String, Vec<DetectedField>), FormFillError> {
        let origin = verify_eligible_origin(engine.uri())?;
        let raw = engine
            .eval_js_silent(build_inspect_forms_script())
            .map_err(FormFillError::JsEval)?;
        let fields: Vec<DetectedField> =
            serde_json::from_str(&raw).map_err(|e| FormFillError::Parse(e.to_string()))?;
        validate_inspected_fields(&origin, &fields)?;
        Ok((origin, fields))
    }

    /// List safe metadata candidates (credentials for `origin` + non-secret user profiles).
    pub fn list_candidates(
        &self,
        origin: &str,
        profiles: &[UserProfile],
    ) -> Result<Vec<FormFillCandidate>, FormFillError> {
        let mut candidates = Vec::new();
        match self.store.list_for_origin(origin) {
            Ok(creds) => {
                for cred in creds {
                    candidates.push(FormFillCandidate {
                        id: cred.id,
                        kind: "credential".to_string(),
                        title: cred.username,
                        description: cred.origin,
                        badge: cred.badge,
                    });
                }
            }
            Err(SecretStoreError::Unavailable(_)) if !profiles.is_empty() => {
                // Profiles are non-secret and can still be offered even if Secret Service is absent.
            }
            Err(err) => return Err(FormFillError::SecretStore(err)),
        }

        for profile in profiles {
            let summary = profile
                .email
                .as_deref()
                .or(profile.tel.as_deref())
                .or(profile.address.as_deref())
                .unwrap_or("User profile");
            candidates.push(FormFillCandidate {
                id: profile.name.clone(),
                kind: "profile".to_string(),
                title: profile.name.clone(),
                description: summary.to_string(),
                badge: "PROFILE".to_string(),
            });
        }
        Ok(candidates)
    }

    /// Fetch a credential by `(origin, id)` from `CredentialStore` and inject it safely into the DOM.
    pub fn fill_credential(
        &self,
        engine: &mut dyn WebEngine,
        origin: &str,
        id: &str,
    ) -> Result<usize, FormFillError> {
        let current_origin = verify_eligible_origin(engine.uri())?;
        if current_origin != origin {
            return Err(FormFillError::IneligibleOrigin(current_origin));
        }
        let (_origin, fields) = self.inspect_page(engine)?;
        if fields.is_empty() {
            return Err(FormFillError::NoFillableFields);
        }

        let record = self.store.get_credential(origin, id)?;
        let mut assignments = Vec::new();
        if !record.username.is_empty() {
            assignments.push(FieldAssignment {
                kind: FieldKind::Username,
                value: Zeroizing::new(record.username.clone()),
            });
        }
        if !record.password.is_empty() {
            assignments.push(FieldAssignment {
                kind: FieldKind::Password,
                value: record.password.clone(),
            });
        }
        let script = Zeroizing::new(build_fill_script(&assignments, &current_origin)?);
        let filled_str = engine
            .eval_js_silent(&script)
            .map_err(FormFillError::JsEval)?;
        Ok(filled_str.trim().parse::<usize>().unwrap_or(0))
    }

    /// Inject non-secret user profile fields into the DOM after verifying origin & form actions.
    pub fn fill_profile(
        &self,
        engine: &mut dyn WebEngine,
        profile: &UserProfile,
        expected_origin: Option<&str>,
    ) -> Result<usize, FormFillError> {
        let current_origin = verify_eligible_origin(engine.uri())?;
        if let Some(exp) = expected_origin
            && exp != current_origin
        {
            return Err(FormFillError::OriginMismatch {
                expected: exp.to_string(),
                actual: current_origin,
            });
        }
        let (_origin, fields) = self.inspect_page(engine)?;
        if fields.is_empty() {
            return Err(FormFillError::NoFillableFields);
        }

        let mut assignments = Vec::new();
        if let Some(u) = &profile.username
            && !u.is_empty()
        {
            assignments.push(FieldAssignment {
                kind: FieldKind::Username,
                value: Zeroizing::new(u.clone()),
            });
        }
        if let Some(e) = &profile.email
            && !e.is_empty()
        {
            assignments.push(FieldAssignment {
                kind: FieldKind::Email,
                value: Zeroizing::new(e.clone()),
            });
        }
        if let Some(t) = &profile.tel
            && !t.is_empty()
        {
            assignments.push(FieldAssignment {
                kind: FieldKind::Tel,
                value: Zeroizing::new(t.clone()),
            });
        }
        if let Some(a) = &profile.address
            && !a.is_empty()
        {
            assignments.push(FieldAssignment {
                kind: FieldKind::Address,
                value: Zeroizing::new(a.clone()),
            });
        }
        let script = build_fill_script(&assignments, &current_origin)?;
        let filled_str = engine
            .eval_js_silent(&script)
            .map_err(FormFillError::JsEval)?;
        Ok(filled_str.trim().parse::<usize>().unwrap_or(0))
    }

    /// Extract non-empty username/password from the active DOM and save to `CredentialStore`.
    pub fn save_from_page(
        &self,
        engine: &mut dyn WebEngine,
    ) -> Result<CredentialMetadata, FormFillError> {
        let origin = verify_eligible_origin(engine.uri())?;
        let raw = Zeroizing::new(
            engine
                .eval_js_silent(build_extract_credentials_script())
                .map_err(FormFillError::JsEval)?,
        );
        let mut extracted: ExtractedCredentials =
            serde_json::from_str(&raw).map_err(|e| FormFillError::Parse(e.to_string()))?;
        let password = Zeroizing::new(std::mem::take(&mut extracted.password));
        validate_form_action(&origin, extracted.form_action.as_deref())?;

        if extracted.username.is_empty() || password.is_empty() {
            return Err(FormFillError::NoFillableFields);
        }

        let existing = self.store.list_for_origin(&origin)?;
        let id = if let Some(found) = existing
            .into_iter()
            .find(|meta| meta.username == extracted.username)
        {
            found.id
        } else {
            let mut id_bytes = [0u8; 12];
            getrandom::getrandom(&mut id_bytes).map_err(|e| {
                FormFillError::SecretStore(SecretStoreError::Io(format!(
                    "CSPRNG failure: {e}"
                )))
            })?;
            URL_SAFE_NO_PAD.encode(id_bytes)
        };
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_secs())
            .unwrap_or(0);

        let record = CredentialRecord {
            id,
            origin,
            username: extracted.username,
            password,
            created_at_epoch_s: now,
        };
        let meta = record.metadata();
        self.store.save_credential(&record)?;
        Ok(meta)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::engine::{HintItem, LoadStatus, SearchOptions, SearchResult};

    struct MockFormEngine {
        uri: String,
        inspect_json: String,
        extract_json: String,
        last_silent_script: Option<String>,
        logged_scripts: Vec<String>,
    }

    impl MockFormEngine {
        fn new(uri: &str, inspect_json: &str) -> Self {
            Self {
                uri: uri.to_string(),
                inspect_json: inspect_json.to_string(),
                extract_json: r#"{"username":"","password":"","form_action":null}"#.to_string(),
                last_silent_script: None,
                logged_scripts: Vec::new(),
            }
        }
    }

    impl WebEngine for MockFormEngine {
        fn uri(&self) -> &str {
            &self.uri
        }
        fn title(&self) -> &str {
            "Mock"
        }
        fn status(&self) -> LoadStatus {
            LoadStatus::Finished
        }
        fn progress(&self) -> f32 {
            1.0
        }
        fn load_url(&mut self, _url: &str) {}
        fn reload(&mut self, _bypass_cache: bool) {}
        fn go_back(&mut self) {}
        fn go_forward(&mut self) {}
        fn stop(&mut self) {}
        fn scroll_by(&mut self, _dx: f32, _dy: f32) {}
        fn scroll_to_pct(&mut self, _pct: f32) {}
        fn scroll_y(&self) -> f32 {
            0.0
        }
        fn scroll_pct(&self) -> f32 {
            0.0
        }
        fn zoom_by(&mut self, _delta: f32) {}
        fn zoom_reset(&mut self) {}
        fn zoom_level(&self) -> f32 {
            1.0
        }
        fn eval_js(&mut self, script: &str) -> Result<String, String> {
            self.logged_scripts.push(script.to_string());
            Ok("{}".to_string())
        }
        fn eval_js_silent(&mut self, script: &str) -> Result<String, String> {
            self.last_silent_script = Some(script.to_string());
            if script.contains("HTMLInputElement.prototype") {
                Ok("2".to_string())
            } else if script.contains("username: username, password: password") {
                Ok(self.extract_json.clone())
            } else {
                Ok(self.inspect_json.clone())
            }
        }
        fn generate_hints(&self) -> Vec<HintItem> {
            Vec::new()
        }
        fn follow_hint(&mut self, _key: &str) -> Option<String> {
            None
        }
        fn search(&mut self, _q: Option<&str>, _o: SearchOptions) -> Option<SearchResult> {
            None
        }
        fn poll_events(&mut self) -> Vec<crate::engine::EngineEvent> {
            Vec::new()
        }
    }

    #[test]
    fn test_origin_eligibility_and_cross_origin_form_action_rejection() {
        assert_eq!(
            verify_eligible_origin("https://github.com/login").unwrap(),
            "https://github.com"
        );
        assert_eq!(
            verify_eligible_origin("http://localhost:3000/auth").unwrap(),
            "http://localhost:3000"
        );
        assert_eq!(
            verify_eligible_origin("http://127.0.0.1:8080/login").unwrap(),
            "http://127.0.0.1:8080"
        );
        assert!(matches!(
            verify_eligible_origin("http://example.com/login"),
            Err(FormFillError::IneligibleOrigin(_))
        ));
        assert!(matches!(
            verify_eligible_origin("about:blank"),
            Err(FormFillError::IneligibleOrigin(_))
        ));
        assert!(matches!(
            verify_eligible_origin("file:///tmp/login.html"),
            Err(FormFillError::IneligibleOrigin(_))
        ));

        // Same-origin relative and absolute actions allowed
        assert!(validate_form_action("https://example.com", None).is_ok());
        assert!(validate_form_action("https://example.com", Some("/session")).is_ok());
        assert!(
            validate_form_action("https://example.com", Some("https://example.com/login")).is_ok()
        );

        // Cross-origin and javascript: actions rejected
        assert!(matches!(
            validate_form_action("https://example.com", Some("https://evil.com/steal")),
            Err(FormFillError::CrossOriginFormAction { .. })
        ));
        assert!(matches!(
            validate_form_action("https://example.com", Some("javascript:alert(1)")),
            Err(FormFillError::CrossOriginFormAction { .. })
        ));
    }

    #[test]
    fn test_credential_store_zeroize_redacted_debug_and_no_disk_fallback() {
        let store = InMemoryCredentialStore::new(true);
        let secret = "S3cr3t!Pass\"`'\n\\";
        let rec = CredentialRecord {
            id: "cred-1".to_string(),
            origin: "https://example.com".to_string(),
            username: "alice@example.com".to_string(),
            password: Zeroizing::new(secret.to_string()),
            created_at_epoch_s: 1_700_000_000,
        };

        let dbg = format!("{rec:?}");
        assert!(dbg.contains("[REDACTED]"));
        assert!(!dbg.contains(secret));

        store.save_credential(&rec).unwrap();
        let list = store.list_for_origin("https://example.com").unwrap();
        assert_eq!(list.len(), 1);
        assert_eq!(list[0].username, "alice@example.com");

        let fetched = store.get_credential("https://example.com", "cred-1").unwrap();
        assert_eq!(fetched.password.as_str(), secret);

        store.delete_credential("https://example.com", "cred-1").unwrap();
        assert!(matches!(
            store.get_credential("https://example.com", "cred-1"),
            Err(SecretStoreError::NotFound)
        ));

        // When Secret Service is unavailable, must return Unavailable error (no disk fallback)
        store.set_available(false);
        assert!(matches!(
            store.save_credential(&rec),
            Err(SecretStoreError::Unavailable(_))
        ));
        assert!(matches!(
            store.list_for_origin("https://example.com"),
            Err(SecretStoreError::Unavailable(_))
        ));
    }

    #[test]
    fn test_safe_dom_injection_script_escaping_and_no_global_leak() {
        let inspect = build_inspect_forms_script();
        assert!(!inspect.contains("window.__neoweb_"));
        assert!(inspect.contains("one-time-code"));
        assert!(inspect.contains("getBoundingClientRect"));

        let nasty_secret = "p@ss'\"`\\n</script><img onerror=alert(1)>";
        let assignments = vec![
            FieldAssignment {
                kind: FieldKind::Username,
                value: Zeroizing::new("alice".to_string()),
            },
            FieldAssignment {
                kind: FieldKind::Password,
                value: Zeroizing::new(nasty_secret.to_string()),
            },
        ];
        let script = build_fill_script(&assignments, "https://example.com").unwrap();
        assert!(script.contains("HTMLInputElement.prototype"));
        assert!(script.contains("new EventCtor('input'"));
        assert!(script.contains("new EventCtor('change'"));
        assert!(!script.contains("console.log"));
        assert!(!script.contains("window.__neoweb_"));

        let expected_json = serde_json::to_string(nasty_secret).unwrap();
        assert!(script.contains(&expected_json));
    }

    #[test]
    fn test_formfiller_service_blocks_cross_origin_and_fills_safely() {
        let store = Arc::new(InMemoryCredentialStore::new(true));
        store
            .save_credential(&CredentialRecord {
                id: "c1".to_string(),
                origin: "https://app.example.com".to_string(),
                username: "alice".to_string(),
                password: Zeroizing::new("hunter2".to_string()),
                created_at_epoch_s: 1,
            })
            .unwrap();
        let svc = FormFillerService::new(store);

        // Cross-origin form action should block fill_credential
        let mut evil_engine = MockFormEngine::new(
            "https://app.example.com/login",
            r#"[{"index":0,"kind":"password","autocomplete":"current-password","name":"pw","id":"pw","input_type":"password","form_action":"https://evil.example.org/collect","x":10,"y":10,"width":100,"height":20}]"#,
        );
        let res = svc.fill_credential(&mut evil_engine, "https://app.example.com", "c1");
        assert!(matches!(res, Err(FormFillError::CrossOriginFormAction { .. })));
        assert!(evil_engine.logged_scripts.is_empty());

        // Same-origin form action succeeds via eval_js_silent without touching logged eval_js
        let mut ok_engine = MockFormEngine::new(
            "https://app.example.com/login",
            r#"[{"index":0,"kind":"username","autocomplete":"username","name":"user","id":"user","input_type":"text","form_action":"/login","x":10,"y":10,"width":100,"height":20},{"index":1,"kind":"password","autocomplete":"current-password","name":"pw","id":"pw","input_type":"password","form_action":"/login","x":10,"y":40,"width":100,"height":20}]"#,
        );
        let filled = svc
            .fill_credential(&mut ok_engine, "https://app.example.com", "c1")
            .unwrap();
        assert_eq!(filled, 2);
        assert!(ok_engine.logged_scripts.is_empty());
        let injected = ok_engine.last_silent_script.unwrap();
        assert!(injected.contains("hunter2"));
    }

    #[test]
    fn test_save_from_page_deduplicates_by_origin_and_username() {
        let store = Arc::new(InMemoryCredentialStore::new(true));
        let svc = FormFillerService::new(store.clone());

        let mut engine = MockFormEngine::new("https://app.example.com/login", "[]");
        engine.extract_json =
            r#"{"username":"alice","password":"old-password","form_action":"/login"}"#.to_string();
        let meta1 = svc.save_from_page(&mut engine).expect("first save");

        engine.extract_json =
            r#"{"username":"alice","password":"new-password","form_action":"/login"}"#.to_string();
        let meta2 = svc.save_from_page(&mut engine).expect("second save");

        assert_eq!(meta1.id, meta2.id);
        let listed = store
            .list_for_origin("https://app.example.com")
            .expect("list_for_origin");
        assert_eq!(listed.len(), 1);
        let stored = store
            .get_credential("https://app.example.com", &meta1.id)
            .expect("get_credential");
        assert_eq!(stored.password.as_str(), "new-password");
    }

    #[test]
    fn test_formfiller_scripts_harden_formaction_baseuri_textarea_opacity_and_primordials() {
        let inspect = build_inspect_forms_script();
        assert!(inspect.contains("formaction"));
        assert!(inspect.contains("document.baseURI"));
        assert!(inspect.contains("style.opacity === '0'"));
        assert!(inspect.contains("style.clip"));
        assert!(inspect.contains("Function.prototype.call"));

        let assignments = vec![FieldAssignment {
            kind: FieldKind::Address,
            value: Zeroizing::new("123 Main St".to_string()),
        }];
        let fill = build_fill_script(&assignments, "https://example.com").unwrap();
        assert!(fill.contains("formaction"));
        assert!(fill.contains("document.baseURI"));
        assert!(fill.contains("HTMLTextAreaElement.prototype"));
        assert!(fill.contains("el.tagName === 'TEXTAREA'"));
        assert!(fill.contains("style.opacity === '0'"));
        assert!(fill.contains("style.clip"));
        assert!(fill.contains("Function.prototype.call"));
        assert!(fill.contains("Object.getOwnPropertyDescriptor"));
        assert!(fill.contains("Object.defineProperty"));
        assert!(fill.contains("Event"));
    }

    #[test]
    fn test_fill_profile_rejects_origin_mismatch() {
        let store = Arc::new(InMemoryCredentialStore::new(true));
        let svc = FormFillerService::new(store);
        let mut engine = MockFormEngine::new(
            "https://other.example/login",
            r#"[{"index":0,"kind":"email","autocomplete":"email","name":"email","id":"email","input_type":"email","form_action":null,"x":10,"y":10,"width":100,"height":20}]"#,
        );
        let profile = UserProfile {
            name: "work".to_string(),
            username: None,
            email: Some("alice@example.com".to_string()),
            tel: None,
            address: None,
        };
        let res = svc.fill_profile(&mut engine, &profile, Some("https://expected.example"));
        assert!(matches!(res, Err(FormFillError::OriginMismatch { .. })));
    }
}
