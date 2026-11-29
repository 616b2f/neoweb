//! Advanced WebAuthn authenticator drivers and frontend-agnostic router:
//! - Driver B: XDG Desktop Portal (`org.freedesktop.portal.Fido`) via `zbus`
//! - Driver C: Local ES256 Software Passkeys (`p256`) backed by Secret Service (`org.freedesktop.secrets`)
//! - `WebAuthnRouterBackend`: Modal picker & automatic portal fallback coordinator

use std::collections::HashMap;
use std::fmt;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Sender};
use std::sync::{Arc, Mutex};
use std::time::{SystemTime, UNIX_EPOCH};

use base64::Engine as _;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use p256::ecdsa::signature::Signer as _;
use p256::ecdsa::{Signature, SigningKey};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use zeroize::{Zeroize, ZeroizeOnDrop, Zeroizing};

use crate::engine::servo::webauthn::{
    AuthenticatorRsBackend, WebAuthnAssertionResult, WebAuthnAttestationResult, WebAuthnBackend,
    WebAuthnCancelHandle, WebAuthnError, WebAuthnHardwareStatus, WebAuthnPickerChoice,
    WebAuthnRegisterRequest, WebAuthnSignRequest,
};

// ============================================================================
// Driver B: XDG Desktop Portal (`org.freedesktop.portal.Fido`)
// ============================================================================

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PortalError {
    Unavailable(String),
    NotSupported(String),
    NotAllowed(String),
    Failed(String),
}

impl PortalError {
    fn into_webauthn_error(self) -> WebAuthnError {
        match self {
            Self::Unavailable(m) | Self::NotSupported(m) => WebAuthnError::not_supported(m),
            Self::NotAllowed(m) => WebAuthnError::not_allowed(m),
            Self::Failed(m) => WebAuthnError::unknown(m),
        }
    }
}

pub trait PortalTransport: Send + Sync {
    fn is_available(&self) -> bool;
    fn make_credential(
        &self,
        timeout_ms: u64,
        req: &WebAuthnRegisterRequest,
    ) -> Result<WebAuthnAttestationResult, PortalError>;
    fn get_assertion(
        &self,
        timeout_ms: u64,
        req: &WebAuthnSignRequest,
    ) -> Result<WebAuthnAssertionResult, PortalError>;
}

/// Pure-Rust `zbus` client for `org.freedesktop.portal.Desktop` / `org.freedesktop.portal.Fido`.
pub struct DbusPortalTransport;

impl DbusPortalTransport {
    const DEST: &'static str = "org.freedesktop.portal.Desktop";
    const PATH: &'static str = "/org/freedesktop/portal/desktop";
    const IFACE: &'static str = "org.freedesktop.portal.Fido";

    fn map_zbus_err(err: zbus::Error) -> PortalError {
        let msg = err.to_string();
        if msg.contains("ServiceUnknown")
            || msg.contains("UnknownInterface")
            || msg.contains("UnknownObject")
            || msg.contains("NameHasNoOwner")
        {
            PortalError::Unavailable(format!("XDG Desktop Portal FIDO unavailable: {msg}"))
        } else if msg.contains("UnknownMethod") || msg.contains("NotSupported") {
            PortalError::NotSupported(format!("XDG Desktop Portal FIDO unsupported: {msg}"))
        } else if msg.contains("Cancelled") || msg.contains("NotAllowed") {
            PortalError::NotAllowed(format!("XDG Desktop Portal cancelled: {msg}"))
        } else {
            PortalError::Failed(format!("XDG Desktop Portal D-Bus error: {msg}"))
        }
    }

    fn build_make_credential_options<'a>(
        timeout_ms: u64,
        req: &'a WebAuthnRegisterRequest,
    ) -> HashMap<&'a str, zbus::zvariant::Value<'a>> {
        let mut options: HashMap<&'a str, zbus::zvariant::Value<'a>> = HashMap::new();
        options.insert("rpId", zbus::zvariant::Value::from(req.rp_id.as_str()));
        if let Some(name) = &req.rp_name {
            options.insert("rpName", zbus::zvariant::Value::from(name.as_str()));
        }
        options.insert("origin", zbus::zvariant::Value::from(req.origin.as_str()));
        options.insert(
            "clientDataHash",
            zbus::zvariant::Value::from(req.client_data_hash.to_vec()),
        );
        options.insert("userId", zbus::zvariant::Value::from(req.user_id.clone()));
        if let Some(uname) = &req.user_name {
            options.insert("userName", zbus::zvariant::Value::from(uname.as_str()));
        }
        let exclude_ids: Vec<Vec<u8>> = req
            .exclude_credentials
            .iter()
            .map(|(id, _)| id.clone())
            .collect();
        options.insert("excludeCredentials", zbus::zvariant::Value::from(exclude_ids));
        options.insert(
            "pubKeyCredParams",
            zbus::zvariant::Value::from(req.pub_cred_params.clone()),
        );

        let mut auth_sel: HashMap<&'a str, zbus::zvariant::Value<'a>> = HashMap::new();
        auth_sel.insert(
            "requireResidentKey",
            zbus::zvariant::Value::from(req.require_resident_key),
        );
        if let Some(rk) = &req.resident_key {
            auth_sel.insert("residentKey", zbus::zvariant::Value::from(rk.as_str()));
        }
        if let Some(uv) = &req.user_verification {
            auth_sel.insert("userVerification", zbus::zvariant::Value::from(uv.as_str()));
            options.insert("userVerification", zbus::zvariant::Value::from(uv.as_str()));
        }
        options.insert(
            "authenticatorSelection",
            zbus::zvariant::Value::from(auth_sel),
        );
        options.insert("timeout", zbus::zvariant::Value::from(timeout_ms));
        options
    }

    fn build_get_assertion_options<'a>(
        timeout_ms: u64,
        req: &'a WebAuthnSignRequest,
    ) -> HashMap<&'a str, zbus::zvariant::Value<'a>> {
        let mut options: HashMap<&'a str, zbus::zvariant::Value<'a>> = HashMap::new();
        options.insert("rpId", zbus::zvariant::Value::from(req.rp_id.as_str()));
        options.insert("origin", zbus::zvariant::Value::from(req.origin.as_str()));
        options.insert(
            "clientDataHash",
            zbus::zvariant::Value::from(req.client_data_hash.to_vec()),
        );
        let allow_ids: Vec<Vec<u8>> = req
            .allow_credentials
            .iter()
            .map(|(id, _)| id.clone())
            .collect();
        options.insert("allowCredentials", zbus::zvariant::Value::from(allow_ids));
        if let Some(uv) = &req.user_verification {
            options.insert("userVerification", zbus::zvariant::Value::from(uv.as_str()));
        }
        options.insert("timeout", zbus::zvariant::Value::from(timeout_ms));
        options
    }
}

impl PortalTransport for DbusPortalTransport {
    fn is_available(&self) -> bool {
        let Ok(conn) = zbus::blocking::Connection::session() else {
            return false;
        };
        let Ok(dbus_proxy) = zbus::blocking::Proxy::new(
            &conn,
            "org.freedesktop.DBus",
            "/org/freedesktop/DBus",
            "org.freedesktop.DBus",
        ) else {
            return false;
        };
        let has_owner: bool = dbus_proxy
            .call("NameHasOwner", &(Self::DEST,))
            .unwrap_or(false);
        if !has_owner {
            return false;
        }
        let Ok(fido_proxy) = zbus::blocking::Proxy::new(&conn, Self::DEST, Self::PATH, Self::IFACE)
        else {
            return false;
        };
        fido_proxy.get_property::<u32>("version").is_ok()
    }

    fn make_credential(
        &self,
        timeout_ms: u64,
        req: &WebAuthnRegisterRequest,
    ) -> Result<WebAuthnAttestationResult, PortalError> {
        let conn = zbus::blocking::Connection::session().map_err(Self::map_zbus_err)?;
        let proxy = zbus::blocking::Proxy::new(&conn, Self::DEST, Self::PATH, Self::IFACE)
            .map_err(Self::map_zbus_err)?;

        let options = Self::build_make_credential_options(timeout_ms, req);

        let (credential_id, attestation_object): (Vec<u8>, Vec<u8>) = proxy
            .call("MakeCredential", &("", options))
            .map_err(Self::map_zbus_err)?;

        Ok(WebAuthnAttestationResult {
            credential_id,
            attestation_object,
        })
    }

    fn get_assertion(
        &self,
        timeout_ms: u64,
        req: &WebAuthnSignRequest,
    ) -> Result<WebAuthnAssertionResult, PortalError> {
        let conn = zbus::blocking::Connection::session().map_err(Self::map_zbus_err)?;
        let proxy = zbus::blocking::Proxy::new(&conn, Self::DEST, Self::PATH, Self::IFACE)
            .map_err(Self::map_zbus_err)?;

        let options = Self::build_get_assertion_options(timeout_ms, req);

        let (credential_id, authenticator_data, signature, user_handle): (
            Vec<u8>,
            Vec<u8>,
            Vec<u8>,
            Vec<u8>,
        ) = proxy
            .call("GetAssertion", &("", options))
            .map_err(Self::map_zbus_err)?;

        Ok(WebAuthnAssertionResult {
            credential_id,
            authenticator_data,
            signature,
            user_handle: if user_handle.is_empty() {
                None
            } else {
                Some(user_handle)
            },
        })
    }
}

// ============================================================================
// Driver C: Software Passkeys (ES256 / P-256) + Secret Service
// ============================================================================

pub use super::secrets::SecretStoreError;
use super::secrets::DbusSecretServiceClient;

#[derive(Clone, Serialize, Deserialize, Zeroize, ZeroizeOnDrop)]
pub struct SoftwarePasskeyRecord {
    pub rp_id: String,
    pub credential_id: Vec<u8>,
    pub user_id: Vec<u8>,
    pub user_name: Option<String>,
    pub user_display_name: Option<String>,
    pub sign_count: u32,
    /// Base64url-encoded 32-byte P-256 private scalar.
    /// Zeroized on drop, never logged, never stored in plaintext on disk.
    pub private_key_b64: String,
    pub created_at_epoch_s: u64,
}

impl fmt::Debug for SoftwarePasskeyRecord {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("SoftwarePasskeyRecord")
            .field("rp_id", &self.rp_id)
            .field("credential_id_len", &self.credential_id.len())
            .field("user_name", &self.user_name)
            .field("sign_count", &self.sign_count)
            .field("private_key_b64", &"[REDACTED]")
            .finish()
    }
}

pub trait SecretStore: Send + Sync {
    fn is_available(&self) -> bool;
    fn list_passkeys(&self, rp_id: &str) -> Result<Vec<SoftwarePasskeyRecord>, SecretStoreError>;
    fn save_passkey(&self, record: &SoftwarePasskeyRecord) -> Result<(), SecretStoreError>;
    fn update_sign_count(
        &self,
        rp_id: &str,
        credential_id: &[u8],
        new_sign_count: u32,
    ) -> Result<(), SecretStoreError>;
}

/// Secret Service (`org.freedesktop.secrets`) store over `zbus`.
/// Never falls back to plaintext private key storage on disk if Secret Service is unavailable.
pub struct DbusSecretServiceStore;

impl SecretStore for DbusSecretServiceStore {
    fn is_available(&self) -> bool {
        DbusSecretServiceClient::is_available()
    }

    fn list_passkeys(&self, rp_id: &str) -> Result<Vec<SoftwarePasskeyRecord>, SecretStoreError> {
        let mut attrs = HashMap::new();
        attrs.insert("application", "neoweb-passkey");
        attrs.insert("rp_id", rp_id);

        let items = DbusSecretServiceClient::search_items(attrs)?;
        let mut out = Vec::new();
        for secret_bytes in items {
            if let Ok(rec) = serde_json::from_slice::<SoftwarePasskeyRecord>(&secret_bytes) {
                out.push(rec);
            }
        }
        Ok(out)
    }

    fn save_passkey(&self, record: &SoftwarePasskeyRecord) -> Result<(), SecretStoreError> {
        let cred_b64 = URL_SAFE_NO_PAD.encode(&record.credential_id);
        let label = format!(
            "Neoweb Passkey: {} ({})",
            record.rp_id,
            record.user_name.as_deref().unwrap_or("user")
        );

        let mut attrs = HashMap::new();
        attrs.insert("application", "neoweb-passkey");
        attrs.insert("rp_id", record.rp_id.as_str());
        attrs.insert("credential_id", cred_b64.as_str());

        let json_bytes = Zeroizing::new(
            serde_json::to_vec(record).map_err(|e| SecretStoreError::Io(e.to_string()))?,
        );
        DbusSecretServiceClient::create_item(
            &label,
            attrs,
            json_bytes.as_slice(),
            "application/json",
            true,
        )
    }

    fn update_sign_count(
        &self,
        rp_id: &str,
        credential_id: &[u8],
        new_sign_count: u32,
    ) -> Result<(), SecretStoreError> {
        let mut records = self.list_passkeys(rp_id)?;
        let Some(rec) = records
            .iter_mut()
            .find(|r| r.credential_id.as_slice() == credential_id)
        else {
            return Err(SecretStoreError::NotFound);
        };
        rec.sign_count = new_sign_count;
        self.save_passkey(rec)
    }
}

/// In-memory `SecretStore` for deterministic testing.
pub struct InMemorySecretStore {
    available: AtomicBool,
    records: Mutex<Vec<SoftwarePasskeyRecord>>,
}

impl Default for InMemorySecretStore {
    fn default() -> Self {
        Self::new(true)
    }
}

impl InMemorySecretStore {
    pub fn new(available: bool) -> Self {
        Self {
            available: AtomicBool::new(available),
            records: Mutex::new(Vec::new()),
        }
    }

    pub fn set_available(&self, available: bool) {
        self.available.store(available, Ordering::SeqCst);
    }
}

impl SecretStore for InMemorySecretStore {
    fn is_available(&self) -> bool {
        self.available.load(Ordering::SeqCst)
    }

    fn list_passkeys(&self, rp_id: &str) -> Result<Vec<SoftwarePasskeyRecord>, SecretStoreError> {
        if !self.is_available() {
            return Err(SecretStoreError::Unavailable(
                "Secret Service unavailable".to_string(),
            ));
        }
        let guard = self
            .records
            .lock()
            .map_err(|_| SecretStoreError::Io("Secret store lock poisoned".to_string()))?;
        Ok(guard
            .iter()
            .filter(|r| r.rp_id == rp_id)
            .cloned()
            .collect())
    }

    fn save_passkey(&self, record: &SoftwarePasskeyRecord) -> Result<(), SecretStoreError> {
        if !self.is_available() {
            return Err(SecretStoreError::Unavailable(
                "Secret Service unavailable".to_string(),
            ));
        }
        let mut guard = self
            .records
            .lock()
            .map_err(|_| SecretStoreError::Io("Secret store lock poisoned".to_string()))?;
        if let Some(existing) = guard
            .iter_mut()
            .find(|r| r.rp_id == record.rp_id && r.credential_id == record.credential_id)
        {
            *existing = record.clone();
        } else {
            guard.push(record.clone());
        }
        Ok(())
    }

    fn update_sign_count(
        &self,
        rp_id: &str,
        credential_id: &[u8],
        new_sign_count: u32,
    ) -> Result<(), SecretStoreError> {
        if !self.is_available() {
            return Err(SecretStoreError::Unavailable(
                "Secret Service unavailable".to_string(),
            ));
        }
        let mut guard = self
            .records
            .lock()
            .map_err(|_| SecretStoreError::Io("Secret store lock poisoned".to_string()))?;
        let Some(rec) = guard
            .iter_mut()
            .find(|r| r.rp_id == rp_id && r.credential_id.as_slice() == credential_id)
        else {
            return Err(SecretStoreError::NotFound);
        };
        rec.sign_count = new_sign_count;
        Ok(())
    }
}

/// W3C WebAuthn Software Passkey Authenticator (COSE ES256 / P-256).
pub struct SoftwarePasskeyDriver {
    store: Arc<dyn SecretStore>,
}

impl SoftwarePasskeyDriver {
    pub fn new(store: Arc<dyn SecretStore>) -> Self {
        Self { store }
    }

    fn generate_p256_key() -> Result<(SigningKey, Zeroizing<[u8; 32]>), WebAuthnError> {
        for _ in 0..16 {
            let mut scalar = Zeroizing::new([0u8; 32]);
            getrandom::getrandom(&mut *scalar)
                .map_err(|e| WebAuthnError::unknown(format!("CSPRNG failure: {e}")))?;
            if let Ok(key) = SigningKey::from_bytes((&*scalar).into()) {
                return Ok((key, scalar));
            }
        }
        Err(WebAuthnError::unknown(
            "Failed to generate valid P-256 private key",
        ))
    }

    fn encode_cose_ec2_public_key(signing_key: &SigningKey) -> Result<Vec<u8>, WebAuthnError> {
        let verifying = signing_key.verifying_key();
        let point = verifying.to_encoded_point(false);
        let x = point
            .x()
            .ok_or_else(|| WebAuthnError::unknown("Missing P-256 X coordinate"))?;
        let y = point
            .y()
            .ok_or_else(|| WebAuthnError::unknown("Missing P-256 Y coordinate"))?;

        use serde_cbor::Value as Cbor;
        let mut map = std::collections::BTreeMap::new();
        map.insert(Cbor::Integer(1), Cbor::Integer(2)); // kty: EC2
        map.insert(Cbor::Integer(3), Cbor::Integer(-7)); // alg: ES256
        map.insert(Cbor::Integer(-1), Cbor::Integer(1)); // crv: P-256
        map.insert(Cbor::Integer(-2), Cbor::Bytes(x.as_slice().to_vec()));
        map.insert(Cbor::Integer(-3), Cbor::Bytes(y.as_slice().to_vec()));

        serde_cbor::to_vec(&Cbor::Map(map))
            .map_err(|e| WebAuthnError::unknown(format!("COSE public key CBOR error: {e}")))
    }

    fn ensure_uv_supported(user_verification: Option<&str>) -> Result<(), WebAuthnError> {
        if user_verification == Some("required") {
            return Err(WebAuthnError::not_allowed(
                "Software passkey cannot satisfy required user verification",
            ));
        }
        Ok(())
    }

    pub fn create_passkey(
        &self,
        req: &WebAuthnRegisterRequest,
    ) -> Result<WebAuthnAttestationResult, WebAuthnError> {
        Self::ensure_uv_supported(req.user_verification.as_deref())?;
        if !req.pub_cred_params.is_empty() && !req.pub_cred_params.contains(&-7) {
            return Err(WebAuthnError::not_supported(
                "Software passkey only supports ES256 (-7)",
            ));
        }

        let existing = self.store.list_passkeys(&req.rp_id).map_err(|e| {
            WebAuthnError::not_allowed(format!("Secret Service unavailable: {e:?}"))
        })?;
        for (excluded_id, _) in &req.exclude_credentials {
            if existing.iter().any(|r| r.credential_id == *excluded_id) {
                return Err(WebAuthnError::invalid_state(
                    "Credential already registered in software passkey store",
                ));
            }
        }

        let mut credential_id = vec![0u8; 32];
        getrandom::getrandom(&mut credential_id)
            .map_err(|e| WebAuthnError::unknown(format!("CSPRNG failure: {e}")))?;

        let (signing_key, scalar_bytes) = Self::generate_p256_key()?;
        let cose_pub = Self::encode_cose_ec2_public_key(&signing_key)?;

        let rp_id_hash: [u8; 32] = Sha256::digest(req.rp_id.as_bytes()).into();
        // Flags: UP (0x01) | BE (0x08) | BS (0x10) | AT (0x40) = 0x59 (UV=0, no local biometric/PIN verification)
        let flags: u8 = 0x01 | 0x08 | 0x10 | 0x40;
        let sign_count: u32 = 0;

        let mut auth_data = Vec::with_capacity(37 + 18 + credential_id.len() + cose_pub.len());
        auth_data.extend_from_slice(&rp_id_hash);
        auth_data.push(flags);
        auth_data.extend_from_slice(&sign_count.to_be_bytes());
        // attestedCredentialData: zero AAGUID (16B) + credIdLen (2B BE) + credId + COSE key
        auth_data.extend_from_slice(&[0u8; 16]);
        auth_data.extend_from_slice(&(credential_id.len() as u16).to_be_bytes());
        auth_data.extend_from_slice(&credential_id);
        auth_data.extend_from_slice(&cose_pub);

        use serde_cbor::Value as Cbor;
        let mut att_map = std::collections::BTreeMap::new();
        att_map.insert(Cbor::Text("fmt".to_string()), Cbor::Text("none".to_string()));
        att_map.insert(
            Cbor::Text("attStmt".to_string()),
            Cbor::Map(std::collections::BTreeMap::new()),
        );
        att_map.insert(Cbor::Text("authData".to_string()), Cbor::Bytes(auth_data));
        let attestation_object = serde_cbor::to_vec(&Cbor::Map(att_map))
            .map_err(|e| WebAuthnError::unknown(format!("Attestation CBOR error: {e}")))?;

        let now_s = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_secs())
            .unwrap_or(0);

        let private_key_b64 = Zeroizing::new(URL_SAFE_NO_PAD.encode(*scalar_bytes));
        let record = SoftwarePasskeyRecord {
            rp_id: req.rp_id.clone(),
            credential_id: credential_id.clone(),
            user_id: req.user_id.clone(),
            user_name: req.user_name.clone(),
            user_display_name: req.user_display_name.clone(),
            sign_count,
            private_key_b64: private_key_b64.to_string(),
            created_at_epoch_s: now_s,
        };

        self.store.save_passkey(&record).map_err(|e| {
            WebAuthnError::not_allowed(format!(
                "Failed to persist software passkey to Secret Service: {e:?}"
            ))
        })?;

        Ok(WebAuthnAttestationResult {
            credential_id,
            attestation_object,
        })
    }

    pub fn sign_with_passkey(
        &self,
        req: &WebAuthnSignRequest,
        credential_id: &[u8],
    ) -> Result<WebAuthnAssertionResult, WebAuthnError> {
        Self::ensure_uv_supported(req.user_verification.as_deref())?;
        if !req.allow_credentials.is_empty()
            && !req
                .allow_credentials
                .iter()
                .any(|(id, _)| id.as_slice() == credential_id)
        {
            return Err(WebAuthnError::not_allowed(
                "Credential not permitted by allowCredentials",
            ));
        }

        let records = self.store.list_passkeys(&req.rp_id).map_err(|e| {
            WebAuthnError::not_allowed(format!("Secret Service unavailable: {e:?}"))
        })?;
        let record = records
            .into_iter()
            .find(|r| r.credential_id.as_slice() == credential_id)
            .ok_or_else(|| WebAuthnError::not_allowed("Selected passkey not found"))?;

        let next_count = record.sign_count.saturating_add(1);
        self.store
            .update_sign_count(&req.rp_id, &record.credential_id, next_count)
            .map_err(|e| {
                WebAuthnError::not_allowed(format!("Failed to update passkey signCount: {e:?}"))
            })?;

        let decoded = Zeroizing::new(
            URL_SAFE_NO_PAD
                .decode(&record.private_key_b64)
                .map_err(|_| WebAuthnError::unknown("Corrupt passkey secret encoding"))?,
        );
        if decoded.len() != 32 {
            return Err(WebAuthnError::unknown("Invalid P-256 private key length"));
        }
        let mut scalar = Zeroizing::new([0u8; 32]);
        scalar.copy_from_slice(&decoded);
        let signing_key = SigningKey::from_bytes((&*scalar).into())
            .map_err(|_| WebAuthnError::unknown("Invalid P-256 private scalar"))?;

        let rp_id_hash: [u8; 32] = Sha256::digest(req.rp_id.as_bytes()).into();
        // Flags: UP (0x01) | BE (0x08) | BS (0x10) = 0x19 (UV=0, no local biometric/PIN verification)
        let flags: u8 = 0x01 | 0x08 | 0x10;
        let mut auth_data = Vec::with_capacity(37);
        auth_data.extend_from_slice(&rp_id_hash);
        auth_data.push(flags);
        auth_data.extend_from_slice(&next_count.to_be_bytes());

        let mut signed_data = Vec::with_capacity(auth_data.len() + 32);
        signed_data.extend_from_slice(&auth_data);
        signed_data.extend_from_slice(&req.client_data_hash);

        let sig: Signature = signing_key.sign(&signed_data);
        let der_sig = sig.to_der().as_bytes().to_vec();

        Ok(WebAuthnAssertionResult {
            credential_id: record.credential_id.clone(),
            authenticator_data: auth_data,
            signature: der_sig,
            user_handle: Some(record.user_id.clone()),
        })
    }
}

// ============================================================================
// WebAuthnRouterBackend: Modal Picker + Driver Routing & Fallback
// ============================================================================

#[derive(Clone)]
enum ResolvedChoiceAction {
    Portal,
    SoftwareCreate,
    SoftwareSign { credential_id: Vec<u8> },
    Hid,
}

struct RouterCancelHandle {
    cancelled: Arc<AtomicBool>,
    inner: Mutex<Option<Box<dyn WebAuthnCancelHandle>>>,
}

impl RouterCancelHandle {
    fn set_inner(&self, h: Box<dyn WebAuthnCancelHandle>) {
        if self.cancelled.load(Ordering::SeqCst) {
            h.cancel();
            return;
        }
        if let Ok(mut guard) = self.inner.lock() {
            *guard = Some(h);
        }
        if self.cancelled.load(Ordering::SeqCst)
            && let Ok(mut guard) = self.inner.lock()
            && let Some(h) = guard.take()
        {
            h.cancel();
        }
    }
}

impl WebAuthnCancelHandle for RouterCancelHandle {
    fn cancel(&self) {
        self.cancelled.store(true, Ordering::SeqCst);
        if let Ok(mut guard) = self.inner.lock()
            && let Some(h) = guard.take()
        {
            h.cancel();
        }
    }
}

/// Frontend-agnostic WebAuthn router orchestrating:
/// - Driver B: XDG Desktop Portal (`org.freedesktop.portal.Fido`)
/// - Driver C: Local ES256 Software Passkeys (`org.freedesktop.secrets`)
/// - Driver A: Direct USB HID (`AuthenticatorRsBackend`)
pub struct WebAuthnRouterBackend {
    portal: Arc<dyn PortalTransport>,
    secret_store: Arc<dyn SecretStore>,
    hid_backend: Arc<dyn WebAuthnBackend>,
    hid_available: bool,
}

impl Default for WebAuthnRouterBackend {
    fn default() -> Self {
        Self::new(
            Arc::new(DbusPortalTransport),
            Arc::new(DbusSecretServiceStore),
            Arc::new(AuthenticatorRsBackend),
            true,
        )
    }
}

impl WebAuthnRouterBackend {
    pub fn new(
        portal: Arc<dyn PortalTransport>,
        secret_store: Arc<dyn SecretStore>,
        hid_backend: Arc<dyn WebAuthnBackend>,
        hid_available: bool,
    ) -> Self {
        Self {
            portal,
            secret_store,
            hid_backend,
            hid_available,
        }
    }

    fn prompt_user_selection(
        rp_id: &str,
        origin: &str,
        prompt: &str,
        choices: Vec<WebAuthnPickerChoice>,
        status_tx: &Sender<WebAuthnHardwareStatus>,
        cancelled: &AtomicBool,
    ) -> Result<usize, WebAuthnError> {
        let (resp_tx, resp_rx) = mpsc::channel::<Option<usize>>();
        let responder = Box::new(move |choice: Option<usize>| {
            let _ = resp_tx.send(choice);
        });
        status_tx
            .send(WebAuthnHardwareStatus::SelectionRequired {
                rp_id: rp_id.to_string(),
                origin: origin.to_string(),
                prompt: prompt.to_string(),
                choices,
                responder,
            })
            .map_err(|_| WebAuthnError::abort("WebAuthn status channel closed"))?;

        loop {
            if cancelled.load(Ordering::SeqCst) {
                return Err(WebAuthnError::not_allowed("Cancelled by user"));
            }
            match resp_rx.recv_timeout(std::time::Duration::from_millis(25)) {
                Ok(Some(idx)) => return Ok(idx),
                Ok(None) => return Err(WebAuthnError::not_allowed("Cancelled by user")),
                Err(mpsc::RecvTimeoutError::Timeout) => continue,
                Err(mpsc::RecvTimeoutError::Disconnected) => {
                    return Err(WebAuthnError::not_allowed("Selection prompt disconnected"));
                }
            }
        }
    }

    fn build_register_choices(
        &self,
    ) -> (Vec<WebAuthnPickerChoice>, Vec<ResolvedChoiceAction>) {
        let mut choices = Vec::new();
        let mut actions = Vec::new();

        if self.portal.is_available() {
            choices.push(WebAuthnPickerChoice {
                index: choices.len() + 1,
                label: "Desktop Portal (FIDO2)".to_string(),
                detail: "System authenticator / biometrics".to_string(),
                driver_kind: "portal".to_string(),
            });
            actions.push(ResolvedChoiceAction::Portal);
        }

        if self.secret_store.is_available() {
            choices.push(WebAuthnPickerChoice {
                index: choices.len() + 1,
                label: "Create new Software Passkey".to_string(),
                detail: "ES256 in Secret Service".to_string(),
                driver_kind: "software".to_string(),
            });
            actions.push(ResolvedChoiceAction::SoftwareCreate);
        }

        if self.hid_available {
            choices.push(WebAuthnPickerChoice {
                index: choices.len() + 1,
                label: "Security Key (USB HID)".to_string(),
                detail: "CTAP2 hardware token".to_string(),
                driver_kind: "hid".to_string(),
            });
            actions.push(ResolvedChoiceAction::Hid);
        }

        (choices, actions)
    }

    fn build_sign_choices(
        &self,
        req: &WebAuthnSignRequest,
    ) -> (Vec<WebAuthnPickerChoice>, Vec<ResolvedChoiceAction>) {
        let mut choices = Vec::new();
        let mut actions = Vec::new();

        if self.secret_store.is_available()
            && let Ok(passkeys) = self.secret_store.list_passkeys(&req.rp_id)
        {
            for pk in passkeys {
                let allowed = req.allow_credentials.is_empty()
                    || req
                        .allow_credentials
                        .iter()
                        .any(|(id, _)| id.as_slice() == pk.credential_id.as_slice());
                if !allowed {
                    continue;
                }
                let account = pk
                    .user_name
                    .clone()
                    .or(pk.user_display_name.clone())
                    .unwrap_or_else(|| "Passkey".to_string());
                choices.push(WebAuthnPickerChoice {
                    index: choices.len() + 1,
                    label: format!("Software Passkey ({account})"),
                    detail: format!("uses: {}", pk.sign_count),
                    driver_kind: "software".to_string(),
                });
                actions.push(ResolvedChoiceAction::SoftwareSign {
                    credential_id: pk.credential_id.clone(),
                });
            }
        }

        if self.portal.is_available() {
            choices.push(WebAuthnPickerChoice {
                index: choices.len() + 1,
                label: "Desktop Portal (FIDO2)".to_string(),
                detail: "System authenticator / biometrics".to_string(),
                driver_kind: "portal".to_string(),
            });
            actions.push(ResolvedChoiceAction::Portal);
        }

        if self.hid_available {
            choices.push(WebAuthnPickerChoice {
                index: choices.len() + 1,
                label: "Security Key (USB HID)".to_string(),
                detail: "CTAP2 hardware token".to_string(),
                driver_kind: "hid".to_string(),
            });
            actions.push(ResolvedChoiceAction::Hid);
        }

        (choices, actions)
    }
}

impl WebAuthnBackend for WebAuthnRouterBackend {
    fn emits_selection_prompt(&self) -> bool {
        true
    }

    fn start_register(
        &self,
        timeout_ms: u64,
        req: WebAuthnRegisterRequest,
        status_tx: Sender<WebAuthnHardwareStatus>,
        done_tx: Sender<Result<WebAuthnAttestationResult, WebAuthnError>>,
    ) -> Result<Box<dyn WebAuthnCancelHandle>, WebAuthnError> {
        let cancelled = Arc::new(AtomicBool::new(false));
        let handle = Arc::new(RouterCancelHandle {
            cancelled: cancelled.clone(),
            inner: Mutex::new(None),
        });

        let portal = self.portal.clone();
        let secret_store = self.secret_store.clone();
        let hid_backend = self.hid_backend.clone();
        let (choices, actions) = self.build_register_choices();
        let handle_ref = handle.clone();

        std::thread::spawn(move || {
            if choices.is_empty() {
                let _ = done_tx.send(Err(WebAuthnError::not_allowed(
                    "No WebAuthn authenticators available",
                )));
                return;
            }

            let prompt = format!("Create passkey for {} ({})", req.rp_id, req.origin);
            let selected_idx = match Self::prompt_user_selection(
                &req.rp_id,
                &req.origin,
                &prompt,
                choices,
                &status_tx,
                &cancelled,
            ) {
                Ok(i) => i,
                Err(e) => {
                    let _ = done_tx.send(Err(e));
                    return;
                }
            };

            let Some(action) = selected_idx.checked_sub(1).and_then(|i| actions.get(i)) else {
                let _ = done_tx.send(Err(WebAuthnError::not_allowed(
                    "Invalid authenticator selection",
                )));
                return;
            };

            match action {
                ResolvedChoiceAction::SoftwareCreate => {
                    let driver = SoftwarePasskeyDriver::new(secret_store);
                    let _ = done_tx.send(driver.create_passkey(&req));
                }
                ResolvedChoiceAction::Portal => match portal.make_credential(timeout_ms, &req) {
                    Ok(res) => {
                        let _ = done_tx.send(Ok(res));
                    }
                    Err(err) => {
                        let _ = done_tx.send(Err(err.into_webauthn_error()));
                    }
                },
                ResolvedChoiceAction::Hid => {
                    match hid_backend.start_register(timeout_ms, req, status_tx, done_tx.clone()) {
                        Ok(h) => {
                            handle_ref.set_inner(h);
                        }
                        Err(e) => {
                            let _ = done_tx.send(Err(e));
                        }
                    }
                }
                ResolvedChoiceAction::SoftwareSign { .. } => {
                    let _ = done_tx.send(Err(WebAuthnError::unknown("Invalid register action")));
                }
            }
        });

        Ok(Box::new(RouterCancelHandleWrapper(handle)))
    }

    fn start_sign(
        &self,
        timeout_ms: u64,
        req: WebAuthnSignRequest,
        status_tx: Sender<WebAuthnHardwareStatus>,
        done_tx: Sender<Result<WebAuthnAssertionResult, WebAuthnError>>,
    ) -> Result<Box<dyn WebAuthnCancelHandle>, WebAuthnError> {
        let cancelled = Arc::new(AtomicBool::new(false));
        let handle = Arc::new(RouterCancelHandle {
            cancelled: cancelled.clone(),
            inner: Mutex::new(None),
        });

        let portal = self.portal.clone();
        let secret_store = self.secret_store.clone();
        let hid_backend = self.hid_backend.clone();
        let (choices, actions) = self.build_sign_choices(&req);
        let handle_ref = handle.clone();

        std::thread::spawn(move || {
            if choices.is_empty() {
                let _ = done_tx.send(Err(WebAuthnError::not_allowed(
                    "No WebAuthn authenticators available",
                )));
                return;
            }

            let prompt = format!("Sign in to {} ({})", req.rp_id, req.origin);
            let selected_idx = match Self::prompt_user_selection(
                &req.rp_id,
                &req.origin,
                &prompt,
                choices,
                &status_tx,
                &cancelled,
            ) {
                Ok(i) => i,
                Err(e) => {
                    let _ = done_tx.send(Err(e));
                    return;
                }
            };

            let Some(action) = selected_idx.checked_sub(1).and_then(|i| actions.get(i)) else {
                let _ = done_tx.send(Err(WebAuthnError::not_allowed(
                    "Invalid authenticator selection",
                )));
                return;
            };

            match action {
                ResolvedChoiceAction::SoftwareSign { credential_id } => {
                    let driver = SoftwarePasskeyDriver::new(secret_store);
                    let _ = done_tx.send(driver.sign_with_passkey(&req, credential_id));
                }
                ResolvedChoiceAction::Portal => match portal.get_assertion(timeout_ms, &req) {
                    Ok(res) => {
                        let _ = done_tx.send(Ok(res));
                    }
                    Err(err) => {
                        let _ = done_tx.send(Err(err.into_webauthn_error()));
                    }
                },
                ResolvedChoiceAction::Hid => {
                    match hid_backend.start_sign(timeout_ms, req, status_tx, done_tx.clone()) {
                        Ok(h) => {
                            handle_ref.set_inner(h);
                        }
                        Err(e) => {
                            let _ = done_tx.send(Err(e));
                        }
                    }
                }
                ResolvedChoiceAction::SoftwareCreate => {
                    let _ = done_tx.send(Err(WebAuthnError::unknown("Invalid sign action")));
                }
            }
        });

        Ok(Box::new(RouterCancelHandleWrapper(handle)))
    }
}

struct RouterCancelHandleWrapper(Arc<RouterCancelHandle>);

impl WebAuthnCancelHandle for RouterCancelHandleWrapper {
    fn cancel(&self) {
        self.0.cancel();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use p256::ecdsa::signature::Verifier as _;
    use p256::ecdsa::VerifyingKey;
    use p256::EncodedPoint;

    #[test]
    fn test_software_passkey_es256_register_and_sign_verification() {
        let store = Arc::new(InMemorySecretStore::new(true));
        let driver = SoftwarePasskeyDriver::new(store.clone());

        let reg_req = WebAuthnRegisterRequest {
            client_data_hash: [0x11; 32],
            rp_id: "example.com".to_string(),
            rp_name: Some("Example".to_string()),
            origin: "https://example.com".to_string(),
            user_id: vec![1, 2, 3, 4],
            user_name: Some("alice@example.com".to_string()),
            user_display_name: Some("Alice".to_string()),
            pub_cred_params: vec![-7],
            exclude_credentials: vec![],
            user_verification: Some("preferred".to_string()),
            resident_key: Some("required".to_string()),
            require_resident_key: true,
        };

        let att = driver.create_passkey(&reg_req).expect("register passkey");
        assert_eq!(att.credential_id.len(), 32);

        // Validate CBOR "none" attestation object and authData structure
        let att_val: serde_cbor::Value =
            serde_cbor::from_slice(&att.attestation_object).expect("CBOR attestation");
        let serde_cbor::Value::Map(map) = att_val else {
            panic!("Expected CBOR map");
        };
        assert_eq!(
            map.get(&serde_cbor::Value::Text("fmt".into())),
            Some(&serde_cbor::Value::Text("none".into()))
        );
        let Some(serde_cbor::Value::Bytes(auth_data)) =
            map.get(&serde_cbor::Value::Text("authData".into()))
        else {
            panic!("Missing authData");
        };

        let expected_rp_hash: [u8; 32] = Sha256::digest(b"example.com").into();
        assert_eq!(&auth_data[0..32], &expected_rp_hash);
        // Flags: UP|BE|BS|AT = 0x59 (UV=0)
        assert_eq!(auth_data[32], 0x59);
        // Zero AAGUID
        assert_eq!(&auth_data[37..53], &[0u8; 16]);
        let cred_len = u16::from_be_bytes([auth_data[53], auth_data[54]]) as usize;
        assert_eq!(cred_len, 32);
        assert_eq!(&auth_data[55..87], att.credential_id.as_slice());

        // Extract COSE public key and build VerifyingKey
        let cose_val: serde_cbor::Value =
            serde_cbor::from_slice(&auth_data[87..]).expect("COSE public key");
        let serde_cbor::Value::Map(cose_map) = cose_val else {
            panic!("Expected COSE map");
        };
        assert_eq!(
            cose_map.get(&serde_cbor::Value::Integer(3)),
            Some(&serde_cbor::Value::Integer(-7))
        );
        let Some(serde_cbor::Value::Bytes(x)) = cose_map.get(&serde_cbor::Value::Integer(-2))
        else {
            panic!("Missing x");
        };
        let Some(serde_cbor::Value::Bytes(y)) = cose_map.get(&serde_cbor::Value::Integer(-3))
        else {
            panic!("Missing y");
        };
        let mut sec1 = vec![0x04u8];
        sec1.extend_from_slice(x);
        sec1.extend_from_slice(y);
        let point = EncodedPoint::from_bytes(&sec1).expect("SEC1 point");
        let vk = VerifyingKey::from_encoded_point(&point).expect("P256 verifying key");

        // Sign and verify ECDSA-SHA256 assertion + monotonic signCount
        let sign_hash = [0x22u8; 32];
        let sign_req = WebAuthnSignRequest {
            client_data_hash: sign_hash,
            rp_id: "example.com".to_string(),
            origin: "https://example.com".to_string(),
            allow_credentials: vec![(att.credential_id.clone(), vec!["internal".to_string()])],
            user_verification: Some("preferred".to_string()),
        };

        let assertion1 = driver
            .sign_with_passkey(&sign_req, &att.credential_id)
            .expect("sign 1");
        assert_eq!(assertion1.authenticator_data[32], 0x19);
        assert_eq!(
            u32::from_be_bytes(assertion1.authenticator_data[33..37].try_into().unwrap()),
            1
        );

        let mut msg1 = assertion1.authenticator_data.clone();
        msg1.extend_from_slice(&sign_hash);
        let sig1 = Signature::from_der(&assertion1.signature).expect("DER signature");
        vk.verify(&msg1, &sig1).expect("ECDSA signature 1 valid");

        let assertion2 = driver
            .sign_with_passkey(&sign_req, &att.credential_id)
            .expect("sign 2");
        assert_eq!(
            u32::from_be_bytes(assertion2.authenticator_data[33..37].try_into().unwrap()),
            2
        );
    }

    #[test]
    fn test_secret_store_unavailable_errors_without_plaintext_fallback() {
        let store = Arc::new(InMemorySecretStore::new(false));
        let driver = SoftwarePasskeyDriver::new(store);
        let reg_req = WebAuthnRegisterRequest {
            client_data_hash: [0x33; 32],
            rp_id: "example.com".to_string(),
            rp_name: None,
            origin: "https://example.com".to_string(),
            user_id: vec![9, 9],
            user_name: Some("bob".to_string()),
            user_display_name: None,
            pub_cred_params: vec![-7],
            exclude_credentials: vec![],
            user_verification: None,
            resident_key: None,
            require_resident_key: false,
        };
        let err = driver.create_passkey(&reg_req).unwrap_err();
        assert_eq!(err.dom_name, "NotAllowedError");
        assert!(err.message.contains("Secret Service unavailable"));
    }

    #[test]
    fn test_software_passkey_debug_redacts_private_key() {
        let rec = SoftwarePasskeyRecord {
            rp_id: "example.com".to_string(),
            credential_id: vec![1, 2, 3],
            user_id: vec![4, 5],
            user_name: Some("alice".to_string()),
            user_display_name: None,
            sign_count: 1,
            private_key_b64: "SUPER_SECRET_SCALAR_VALUE".to_string(),
            created_at_epoch_s: 12345,
        };
        let dbg = format!("{rec:?}");
        assert!(!dbg.contains("SUPER_SECRET_SCALAR_VALUE"));
        assert!(dbg.contains("[REDACTED]"));
    }

    #[test]
    fn test_frontend_agnostic_router_ceremony_decoupling() {
        use crate::engine::servo::webauthn::{
            ClientDataType, WebAuthnCeremonyPoll, WebAuthnCeremonyRequest, WebAuthnCoordinator,
            WebAuthnUiEvent, build_client_data,
        };

        struct NoopPortal;
        impl PortalTransport for NoopPortal {
            fn is_available(&self) -> bool {
                false
            }
            fn make_credential(
                &self,
                _timeout_ms: u64,
                _req: &WebAuthnRegisterRequest,
            ) -> Result<WebAuthnAttestationResult, PortalError> {
                Err(PortalError::Unavailable("disabled".into()))
            }
            fn get_assertion(
                &self,
                _timeout_ms: u64,
                _req: &WebAuthnSignRequest,
            ) -> Result<WebAuthnAssertionResult, PortalError> {
                Err(PortalError::Unavailable("disabled".into()))
            }
        }

        struct NoopHid;
        impl WebAuthnBackend for NoopHid {
            fn start_register(
                &self,
                _timeout_ms: u64,
                _req: WebAuthnRegisterRequest,
                _status_tx: Sender<WebAuthnHardwareStatus>,
                _done_tx: Sender<Result<WebAuthnAttestationResult, WebAuthnError>>,
            ) -> Result<Box<dyn WebAuthnCancelHandle>, WebAuthnError> {
                Err(WebAuthnError::not_supported("no hid"))
            }
            fn start_sign(
                &self,
                _timeout_ms: u64,
                _req: WebAuthnSignRequest,
                _status_tx: Sender<WebAuthnHardwareStatus>,
                _done_tx: Sender<Result<WebAuthnAssertionResult, WebAuthnError>>,
            ) -> Result<Box<dyn WebAuthnCancelHandle>, WebAuthnError> {
                Err(WebAuthnError::not_supported("no hid"))
            }
        }

        let store = Arc::new(InMemorySecretStore::new(true));
        let router = Arc::new(WebAuthnRouterBackend::new(
            Arc::new(NoopPortal),
            store,
            Arc::new(NoopHid),
            false,
        ));
        let coord = WebAuthnCoordinator::with_router(router);
        let (cdj, cd_hash) =
            build_client_data(ClientDataType::Create, "AQID", "https://native.example.com")
                .unwrap();

        let cid = coord
            .start_ceremony(
                "native-tab",
                "native.example.com",
                "https://native.example.com",
                10_000,
                WebAuthnCeremonyRequest::Create(WebAuthnRegisterRequest {
                    client_data_hash: cd_hash,
                    rp_id: "native.example.com".to_string(),
                    rp_name: Some("Native".to_string()),
                    origin: "https://native.example.com".to_string(),
                    user_id: vec![1, 2, 3],
                    user_name: Some("native-user".to_string()),
                    user_display_name: None,
                    pub_cred_params: vec![-7],
                    exclude_credentials: vec![],
                    user_verification: None,
                    resident_key: None,
                    require_resident_key: false,
                }),
                &cdj,
            )
            .expect("start_ceremony");

        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(2);
        let mut dlg_id = None;
        while std::time::Instant::now() < deadline {
            for ev in coord.drain_ui_events("native-tab") {
                if let WebAuthnUiEvent::PickerPrompt { dialog_id, .. } = ev {
                    dlg_id = Some(dialog_id);
                }
            }
            if dlg_id.is_some() {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        assert!(coord.submit_picker_choice(dlg_id.expect("PickerPrompt"), 1));

        while std::time::Instant::now() < deadline {
            if let Some(WebAuthnCeremonyPoll::Resolved(cred)) = coord.poll_ceremony(&cid) {
                assert_eq!(cred["type"], "public-key");
                return;
            }
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        panic!("Timed out waiting for native ceremony completion");
    }

    #[test]
    fn test_software_passkey_rejects_required_uv_and_enforces_allow_credentials() {
        let store = Arc::new(InMemorySecretStore::new(true));
        let driver = SoftwarePasskeyDriver::new(store.clone());

        let required_reg = WebAuthnRegisterRequest {
            client_data_hash: [0x11; 32],
            rp_id: "example.com".to_string(),
            rp_name: None,
            origin: "https://example.com".to_string(),
            user_id: vec![1, 2],
            user_name: Some("alice".to_string()),
            user_display_name: None,
            pub_cred_params: vec![-7],
            exclude_credentials: vec![],
            user_verification: Some("required".to_string()),
            resident_key: None,
            require_resident_key: false,
        };
        let err = driver.create_passkey(&required_reg).unwrap_err();
        assert_eq!(err.dom_name, "NotAllowedError");

        // Create with UV="preferred"
        let mut preferred_reg = required_reg;
        preferred_reg.user_verification = Some("preferred".to_string());
        let att = driver.create_passkey(&preferred_reg).expect("create passkey");

        // Sign with UV="required" must be rejected
        let required_sign = WebAuthnSignRequest {
            client_data_hash: [0x22; 32],
            rp_id: "example.com".to_string(),
            origin: "https://example.com".to_string(),
            allow_credentials: vec![(att.credential_id.clone(), vec![])],
            user_verification: Some("required".to_string()),
        };
        let err = driver
            .sign_with_passkey(&required_sign, &att.credential_id)
            .unwrap_err();
        assert_eq!(err.dom_name, "NotAllowedError");

        // Sign with non-matching allowCredentials must be rejected
        let disallowed_sign = WebAuthnSignRequest {
            client_data_hash: [0x22; 32],
            rp_id: "example.com".to_string(),
            origin: "https://example.com".to_string(),
            allow_credentials: vec![(vec![0xAA, 0xBB], vec![])],
            user_verification: Some("preferred".to_string()),
        };
        let err = driver
            .sign_with_passkey(&disallowed_sign, &att.credential_id)
            .unwrap_err();
        assert_eq!(err.dom_name, "NotAllowedError");
    }

    #[test]
    fn test_portal_options_forward_credentials_params_selection_and_uv() {
        let reg_req = WebAuthnRegisterRequest {
            client_data_hash: [0x11; 32],
            rp_id: "example.com".to_string(),
            rp_name: Some("Example".to_string()),
            origin: "https://example.com".to_string(),
            user_id: vec![1, 2, 3],
            user_name: Some("alice".to_string()),
            user_display_name: None,
            pub_cred_params: vec![-7, -257],
            exclude_credentials: vec![(vec![9, 8, 7], vec!["usb".to_string()])],
            user_verification: Some("required".to_string()),
            resident_key: Some("preferred".to_string()),
            require_resident_key: true,
        };
        let reg_opts = DbusPortalTransport::build_make_credential_options(5000, &reg_req);
        assert!(reg_opts.contains_key("excludeCredentials"));
        assert!(reg_opts.contains_key("pubKeyCredParams"));
        assert!(reg_opts.contains_key("authenticatorSelection"));
        assert!(reg_opts.contains_key("userVerification"));

        let sign_req = WebAuthnSignRequest {
            client_data_hash: [0x22; 32],
            rp_id: "example.com".to_string(),
            origin: "https://example.com".to_string(),
            allow_credentials: vec![(vec![1, 2, 3], vec!["usb".to_string()])],
            user_verification: Some("required".to_string()),
        };
        let sign_opts = DbusPortalTransport::build_get_assertion_options(5000, &sign_req);
        assert!(sign_opts.contains_key("allowCredentials"));
        assert!(sign_opts.contains_key("userVerification"));
    }

    #[test]
    fn test_router_no_silent_cross_driver_fallback_after_portal_selection() {
        struct FailingPortal;
        impl PortalTransport for FailingPortal {
            fn is_available(&self) -> bool {
                true
            }
            fn make_credential(
                &self,
                _timeout_ms: u64,
                _req: &WebAuthnRegisterRequest,
            ) -> Result<WebAuthnAttestationResult, PortalError> {
                Err(PortalError::Unavailable("portal down".into()))
            }
            fn get_assertion(
                &self,
                _timeout_ms: u64,
                _req: &WebAuthnSignRequest,
            ) -> Result<WebAuthnAssertionResult, PortalError> {
                Err(PortalError::NotSupported("portal unsupported".into()))
            }
        }

        struct PanicHid;
        impl WebAuthnBackend for PanicHid {
            fn start_register(
                &self,
                _timeout_ms: u64,
                _req: WebAuthnRegisterRequest,
                _status_tx: Sender<WebAuthnHardwareStatus>,
                _done_tx: Sender<Result<WebAuthnAttestationResult, WebAuthnError>>,
            ) -> Result<Box<dyn WebAuthnCancelHandle>, WebAuthnError> {
                panic!("HID must not be invoked as silent fallback");
            }
            fn start_sign(
                &self,
                _timeout_ms: u64,
                _req: WebAuthnSignRequest,
                _status_tx: Sender<WebAuthnHardwareStatus>,
                _done_tx: Sender<Result<WebAuthnAssertionResult, WebAuthnError>>,
            ) -> Result<Box<dyn WebAuthnCancelHandle>, WebAuthnError> {
                panic!("HID must not be invoked as silent fallback");
            }
        }

        let store = Arc::new(InMemorySecretStore::new(true));
        let router = WebAuthnRouterBackend::new(
            Arc::new(FailingPortal),
            store.clone(),
            Arc::new(PanicHid),
            true,
        );

        // Register: user chooses choice #1 (Portal); must fail without falling back to Software or HID
        let (status_tx, status_rx) = mpsc::channel();
        let (done_tx, done_rx) = mpsc::channel();
        let _cancel = router
            .start_register(
                5000,
                WebAuthnRegisterRequest {
                    client_data_hash: [0x11; 32],
                    rp_id: "example.com".to_string(),
                    rp_name: None,
                    origin: "https://example.com".to_string(),
                    user_id: vec![1, 2],
                    user_name: Some("alice".to_string()),
                    user_display_name: None,
                    pub_cred_params: vec![-7],
                    exclude_credentials: vec![],
                    user_verification: None,
                    resident_key: None,
                    require_resident_key: false,
                },
                status_tx,
                done_tx,
            )
            .expect("start_register");

        if let WebAuthnHardwareStatus::SelectionRequired { responder, .. } =
            status_rx.recv().expect("selection prompt")
        {
            responder(Some(1)); // Portal is choice #1
        } else {
            panic!("Expected SelectionRequired");
        }
        let reg_res = done_rx.recv().expect("register result");
        assert_eq!(reg_res.unwrap_err().dom_name, "NotSupportedError");
        assert!(store.list_passkeys("example.com").unwrap().is_empty());

        // Sign: user chooses Portal (choice #1 since no passkeys exist); must not fall back to HID
        let (status_tx, status_rx) = mpsc::channel();
        let (done_tx, done_rx) = mpsc::channel();
        let _cancel = router
            .start_sign(
                5000,
                WebAuthnSignRequest {
                    client_data_hash: [0x22; 32],
                    rp_id: "example.com".to_string(),
                    origin: "https://example.com".to_string(),
                    allow_credentials: vec![],
                    user_verification: None,
                },
                status_tx,
                done_tx,
            )
            .expect("start_sign");
        if let WebAuthnHardwareStatus::SelectionRequired { responder, .. } =
            status_rx.recv().expect("selection prompt")
        {
            responder(Some(1));
        } else {
            panic!("Expected SelectionRequired");
        }
        let sign_res = done_rx.recv().expect("sign result");
        assert_eq!(sign_res.unwrap_err().dom_name, "NotSupportedError");
    }

    #[test]
    fn test_router_cancel_handle_cancels_late_inner_handle() {
        struct FlagCancel(Arc<AtomicBool>);
        impl WebAuthnCancelHandle for FlagCancel {
            fn cancel(&self) {
                self.0.store(true, Ordering::SeqCst);
            }
        }

        let handle = RouterCancelHandle {
            cancelled: Arc::new(AtomicBool::new(false)),
            inner: Mutex::new(None),
        };
        handle.cancel();

        let inner_cancelled = Arc::new(AtomicBool::new(false));
        handle.set_inner(Box::new(FlagCancel(inner_cancelled.clone())));
        assert!(inner_cancelled.load(Ordering::SeqCst));
    }
}
