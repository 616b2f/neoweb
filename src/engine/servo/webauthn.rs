//! WebAuthn hardware security key support via isolated top-frame polyfill and CTAP2 HID.

use std::collections::HashMap;
use std::net::IpAddr;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};

use authenticator::authenticatorservice::{AuthenticatorService, RegisterArgs, SignArgs};
use authenticator::ctap2::commands::client_pin::Pin;
use authenticator::ctap2::server::{
    AuthenticationExtensionsClientInputs, PublicKeyCredentialDescriptor,
    PublicKeyCredentialParameters, PublicKeyCredentialUserEntity, RelyingParty,
    ResidentKeyRequirement, Transport, UserVerificationRequirement,
};
use authenticator::statecallback::StateCallback;
use authenticator::{RegisterResult, SignResult, StatusPinUv, StatusUpdate};
use base64::Engine as _;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use http::{HeaderMap, HeaderValue, Method, StatusCode};
use publicsuffix::{List as PslList, Psl as _};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use servo::{WebResourceLoad, WebResourceResponse, WebViewId};
use sha2::{Digest, Sha256};
use url::{Host, Url};
use zeroize::Zeroizing;

pub const RPC_PREFIX: &str = "/__neoweb_webauthn_rpc__";
pub const RPC_START_PATH: &str = "/__neoweb_webauthn_rpc__/start";
pub const RPC_POLL_PATH: &str = "/__neoweb_webauthn_rpc__/poll";
pub const RPC_CANCEL_PATH: &str = "/__neoweb_webauthn_rpc__/cancel";

pub const HEADER_TOKEN: &str = "x-neoweb-webauthn-token";
pub const HEADER_PAYLOAD: &str = "x-neoweb-webauthn-payload";
pub const MAX_RPC_PAYLOAD_BYTES: usize = 64 * 1024;
pub const DEFAULT_COOLDOWN: Duration = Duration::from_secs(3);
pub const DEFAULT_TIMEOUT_MS: u64 = 60_000;

static GLOBAL_COORDINATOR: OnceLock<Arc<WebAuthnCoordinator>> = OnceLock::new();
static NEXT_PIN_DIALOG_ID: AtomicU64 = AtomicU64::new(100_000);
static NEXT_CEREMONY_SEQ: AtomicU64 = AtomicU64::new(1);

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WebAuthnError {
    pub dom_name: &'static str,
    pub message: String,
}

impl WebAuthnError {
    pub fn new(dom_name: &'static str, message: impl Into<String>) -> Self {
        Self {
            dom_name,
            message: message.into(),
        }
    }

    pub fn security(msg: impl Into<String>) -> Self {
        Self::new("SecurityError", msg)
    }

    pub fn not_allowed(msg: impl Into<String>) -> Self {
        Self::new("NotAllowedError", msg)
    }

    pub fn invalid_state(msg: impl Into<String>) -> Self {
        Self::new("InvalidStateError", msg)
    }

    pub fn abort(msg: impl Into<String>) -> Self {
        Self::new("AbortError", msg)
    }

    pub fn not_supported(msg: impl Into<String>) -> Self {
        Self::new("NotSupportedError", msg)
    }

    pub fn unknown(msg: impl Into<String>) -> Self {
        Self::new("UnknownError", msg)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ClientDataType {
    Create,
    Get,
}

impl ClientDataType {
    fn as_str(self) -> &'static str {
        match self {
            Self::Create => "webauthn.create",
            Self::Get => "webauthn.get",
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct CollectedClientData {
    #[serde(rename = "type")]
    pub kind: String,
    pub challenge: String,
    pub origin: String,
    pub cross_origin: bool,
}

/// Checks if a URL string is an eligible top-level WebAuthn origin (`https://` or `http://localhost` / `http://127.0.0.1`)
/// and returns its canonical serialized origin (`scheme://host[:port]`).
pub fn canonical_eligible_origin(url_str: &str) -> Option<String> {
    let parsed = Url::parse(url_str).ok()?;
    let scheme = parsed.scheme();
    let host = parsed.host_str()?;
    if host.is_empty() {
        return None;
    }

    let is_eligible = match scheme {
        "https" => true,
        "http" => host.eq_ignore_ascii_case("localhost") || host == "127.0.0.1",
        _ => false,
    };

    if !is_eligible {
        return None;
    }

    let origin = parsed.origin();
    if !origin.is_tuple() {
        return None;
    }
    let ascii = origin.ascii_serialization();
    if ascii == "null" {
        return None;
    }
    Some(ascii)
}

/// Validates and normalizes `origin` and `rpId` using `url::Host` ASCII/punycode normalization,
/// `servo::is_reg_domain` (built-in Mozilla PSL), and `publicsuffix`.
///
/// Returns `(canonical_origin, normalized_rp_id)` on success.
pub fn validate_origin_and_rp_id(
    origin_str: &str,
    requested_rp_id: Option<&str>,
) -> Result<(String, String), WebAuthnError> {
    let canonical_origin = canonical_eligible_origin(origin_str)
        .ok_or_else(|| WebAuthnError::security("Origin is not a secure WebAuthn context"))?;

    let origin_url = Url::parse(&canonical_origin)
        .map_err(|_| WebAuthnError::security("Invalid origin URL"))?;
    let origin_host_raw = origin_url
        .host_str()
        .ok_or_else(|| WebAuthnError::security("Origin missing host"))?;

    let rp_raw = match requested_rp_id {
        Some(rp) => {
            if rp.is_empty() {
                return Err(WebAuthnError::security("rpId must not be empty"));
            }
            rp
        }
        None => origin_host_raw,
    };

    if rp_raw.ends_with('.') || rp_raw.starts_with('.') {
        return Err(WebAuthnError::security("rpId must not have leading or trailing dots"));
    }

    // Reject raw IPv4/IPv6 literals (including bracketed IPv6).
    let trimmed_brackets = rp_raw.trim_start_matches('[').trim_end_matches(']');
    if trimmed_brackets.parse::<IpAddr>().is_ok() {
        return Err(WebAuthnError::security("rpId must not be an IP address literal"));
    }

    let rp_host = Host::parse(rp_raw)
        .map_err(|_| WebAuthnError::security("rpId is not a valid domain host"))?;
    let rp_ascii = match rp_host {
        Host::Domain(d) => d.to_ascii_lowercase(),
        Host::Ipv4(_) | Host::Ipv6(_) => {
            return Err(WebAuthnError::security("rpId must not be an IP address literal"));
        }
    };

    if rp_ascii.is_empty() || rp_ascii.ends_with('.') {
        return Err(WebAuthnError::security("Invalid normalized rpId"));
    }

    let origin_host = Host::parse(origin_host_raw)
        .map_err(|_| WebAuthnError::security("Invalid origin host"))?;
    let origin_ascii = match origin_host {
        Host::Domain(d) => d.to_ascii_lowercase(),
        Host::Ipv4(_) | Host::Ipv6(_) => {
            return Err(WebAuthnError::security(
                "rpId cannot be bound to an IP-literal origin",
            ));
        }
    };

    // Reject bare public suffixes (e.g. "com", "co.uk", "github.io") via Mozilla PSL.
    // "localhost" is explicitly allowed when origin host is "localhost".
    if rp_ascii != "localhost" && !is_registrable_or_subdomain(&rp_ascii) {
        return Err(WebAuthnError::security(
            "rpId cannot be a public suffix or non-registrable domain",
        ));
    }

    let is_same_or_subdomain =
        rp_ascii == origin_ascii || origin_ascii.ends_with(&format!(".{rp_ascii}"));
    if !is_same_or_subdomain {
        return Err(WebAuthnError::security(format!(
            "rpId '{rp_ascii}' is not a registrable domain suffix of origin '{origin_ascii}'"
        )));
    }

    Ok((canonical_origin, rp_ascii))
}

fn is_registrable_or_subdomain(domain: &str) -> bool {
    let psl = PslList::new();
    if psl.domain(domain.as_bytes()).is_none() {
        return false;
    }
    if servo::is_reg_domain(domain) {
        return true;
    }
    let mut rest = domain;
    while let Some((_, parent)) = rest.split_once('.') {
        if servo::is_reg_domain(parent) {
            return true;
        }
        rest = parent;
    }
    false
}

/// Authoritatively constructs W3C `CollectedClientData` JSON and its SHA-256 hash in Rust.
pub fn build_client_data(
    kind: ClientDataType,
    challenge_b64url: &str,
    canonical_origin: &str,
) -> Result<(Vec<u8>, [u8; 32]), WebAuthnError> {
    if challenge_b64url.is_empty() {
        return Err(WebAuthnError::not_allowed("Missing WebAuthn challenge"));
    }
    let data = CollectedClientData {
        kind: kind.as_str().to_string(),
        challenge: challenge_b64url.to_string(),
        origin: canonical_origin.to_string(),
        cross_origin: false,
    };
    let json_bytes = serde_json::to_vec(&data)
        .map_err(|e| WebAuthnError::unknown(format!("Failed to serialize clientDataJSON: {e}")))?;
    let hash: [u8; 32] = Sha256::digest(&json_bytes).into();
    Ok((json_bytes, hash))
}

/// Generates a 256-bit CSPRNG per-navigation RPC token.
pub fn generate_csprng_token() -> Result<String, WebAuthnError> {
    let mut bytes = [0u8; 32];
    getrandom::getrandom(&mut bytes)
        .map_err(|e| WebAuthnError::unknown(format!("CSPRNG failure: {e}")))?;
    Ok(URL_SAFE_NO_PAD.encode(bytes))
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RpcStartCreatePayload {
    pub challenge: String,
    pub rp: RpcRpEntity,
    pub user: RpcUserEntity,
    #[serde(default)]
    pub pub_key_cred_params: Vec<RpcCredParam>,
    #[serde(default)]
    pub exclude_credentials: Vec<RpcCredDescriptor>,
    #[serde(default)]
    pub authenticator_selection: Option<RpcAuthSelection>,
    #[serde(default)]
    pub timeout: Option<u64>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RpcRpEntity {
    #[serde(default)]
    pub id: Option<String>,
    #[serde(default)]
    pub name: Option<String>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RpcUserEntity {
    pub id: String,
    #[serde(default)]
    pub name: Option<String>,
    #[serde(default)]
    pub display_name: Option<String>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RpcCredParam {
    #[serde(rename = "type")]
    pub kind: String,
    pub alg: i32,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RpcCredDescriptor {
    #[serde(rename = "type")]
    pub kind: String,
    pub id: String,
    #[serde(default)]
    pub transports: Vec<String>,
}

#[derive(Debug, Clone, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct RpcAuthSelection {
    #[serde(default)]
    pub resident_key: Option<String>,
    #[serde(default)]
    pub require_resident_key: Option<bool>,
    #[serde(default)]
    pub user_verification: Option<String>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RpcStartGetPayload {
    pub challenge: String,
    #[serde(default)]
    pub rp_id: Option<String>,
    #[serde(default)]
    pub allow_credentials: Vec<RpcCredDescriptor>,
    #[serde(default)]
    pub user_verification: Option<String>,
    #[serde(default)]
    pub timeout: Option<u64>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(tag = "op", rename_all = "camelCase")]
pub enum RpcStartRequest {
    Create(RpcStartCreatePayload),
    Get(RpcStartGetPayload),
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RpcCeremonyIdPayload {
    pub ceremony_id: String,
}

#[derive(Debug, Clone)]
pub struct WebAuthnRegisterRequest {
    pub client_data_hash: [u8; 32],
    pub rp_id: String,
    pub rp_name: Option<String>,
    pub origin: String,
    pub user_id: Vec<u8>,
    pub user_name: Option<String>,
    pub user_display_name: Option<String>,
    pub pub_cred_params: Vec<i32>,
    pub exclude_credentials: Vec<(Vec<u8>, Vec<String>)>,
    pub user_verification: Option<String>,
    pub resident_key: Option<String>,
    pub require_resident_key: bool,
}

#[derive(Debug, Clone)]
pub struct WebAuthnSignRequest {
    pub client_data_hash: [u8; 32],
    pub rp_id: String,
    pub origin: String,
    pub allow_credentials: Vec<(Vec<u8>, Vec<String>)>,
    pub user_verification: Option<String>,
}

#[derive(Debug, Clone)]
pub struct WebAuthnAttestationResult {
    pub credential_id: Vec<u8>,
    pub attestation_object: Vec<u8>,
}

#[derive(Debug, Clone)]
pub struct WebAuthnAssertionResult {
    pub credential_id: Vec<u8>,
    pub authenticator_data: Vec<u8>,
    pub signature: Vec<u8>,
    pub user_handle: Option<Vec<u8>>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WebAuthnPickerChoice {
    pub index: usize,
    pub label: String,
    pub detail: String,
    pub driver_kind: String,
}

pub enum WebAuthnHardwareStatus {
    PresenceRequired,
    PinRequired {
        retries_left: Option<u8>,
        responder: Box<dyn FnOnce(Zeroizing<String>) + Send>,
    },
    InvalidPin {
        retries_left: Option<u8>,
        responder: Box<dyn FnOnce(Zeroizing<String>) + Send>,
    },
    PinBlocked,
    SelectionRequired {
        rp_id: String,
        origin: String,
        prompt: String,
        choices: Vec<WebAuthnPickerChoice>,
        responder: Box<dyn FnOnce(Option<usize>) + Send>,
    },
}

pub trait WebAuthnCancelHandle: Send + Sync {
    fn cancel(&self);
}

pub trait WebAuthnBackend: Send + Sync {
    fn emits_selection_prompt(&self) -> bool {
        false
    }

    fn start_register(
        &self,
        timeout_ms: u64,
        req: WebAuthnRegisterRequest,
        status_tx: Sender<WebAuthnHardwareStatus>,
        done_tx: Sender<Result<WebAuthnAttestationResult, WebAuthnError>>,
    ) -> Result<Box<dyn WebAuthnCancelHandle>, WebAuthnError>;

    fn start_sign(
        &self,
        timeout_ms: u64,
        req: WebAuthnSignRequest,
        status_tx: Sender<WebAuthnHardwareStatus>,
        done_tx: Sender<Result<WebAuthnAssertionResult, WebAuthnError>>,
    ) -> Result<Box<dyn WebAuthnCancelHandle>, WebAuthnError>;
}

struct ServiceCancelHandle {
    service: Arc<Mutex<AuthenticatorService>>,
}

impl WebAuthnCancelHandle for ServiceCancelHandle {
    fn cancel(&self) {
        if let Ok(mut svc) = self.service.lock() {
            // AuthenticatorService doesn't expose a direct cancel_all, dropping/cancelling transports
            // is handled by dropping the service or timeout; keep best-effort hook.
            let _ = &mut *svc;
        }
    }
}

/// Production CTAP2 USB HID backend using `authenticator-rs`.
pub struct AuthenticatorRsBackend;

impl AuthenticatorRsBackend {
    fn create_service() -> Result<Arc<Mutex<AuthenticatorService>>, WebAuthnError> {
        let mut service = AuthenticatorService::new()
            .map_err(|e| WebAuthnError::unknown(format!("CTAP2 init failed: {e}")))?;
        service.add_u2f_usb_hid_platform_transports();
        Ok(Arc::new(Mutex::new(service)))
    }

    fn map_uv(uv: Option<&str>) -> UserVerificationRequirement {
        match uv {
            Some("required") => UserVerificationRequirement::Required,
            Some("discouraged") => UserVerificationRequirement::Discouraged,
            _ => UserVerificationRequirement::Preferred,
        }
    }

    fn map_rk(rk: Option<&str>, require_rk: bool) -> ResidentKeyRequirement {
        if require_rk {
            return ResidentKeyRequirement::Required;
        }
        match rk {
            Some("required") => ResidentKeyRequirement::Required,
            Some("preferred") => ResidentKeyRequirement::Preferred,
            _ => ResidentKeyRequirement::Discouraged,
        }
    }

    fn map_transports(list: &[String]) -> Vec<Transport> {
        list.iter()
            .filter_map(|t| match t.as_str() {
                "usb" => Some(Transport::USB),
                "nfc" => Some(Transport::NFC),
                "ble" => Some(Transport::BLE),
                "internal" => Some(Transport::Internal),
                _ => None,
            })
            .collect()
    }

    fn forward_status_loop(
        raw_rx: Receiver<StatusUpdate>,
        out_tx: Sender<WebAuthnHardwareStatus>,
    ) {
        while let Ok(update) = raw_rx.recv() {
            match update {
                StatusUpdate::PresenceRequired => {
                    let _ = out_tx.send(WebAuthnHardwareStatus::PresenceRequired);
                }
                StatusUpdate::PinUvError(StatusPinUv::PinRequired(pin_tx)) => {
                    let responder = Box::new(move |pin: Zeroizing<String>| {
                        let ctap_pin = Pin::new(&pin);
                        let _ = pin_tx.send(ctap_pin);
                    });
                    let _ = out_tx.send(WebAuthnHardwareStatus::PinRequired {
                        retries_left: None,
                        responder,
                    });
                }
                StatusUpdate::PinUvError(StatusPinUv::InvalidPin(pin_tx, retries)) => {
                    // NEVER auto-retry a wrong PIN; surface retries_left and wait for explicit user re-entry.
                    let responder = Box::new(move |pin: Zeroizing<String>| {
                        let ctap_pin = Pin::new(&pin);
                        let _ = pin_tx.send(ctap_pin);
                    });
                    let _ = out_tx.send(WebAuthnHardwareStatus::InvalidPin {
                        retries_left: retries,
                        responder,
                    });
                }
                StatusUpdate::PinUvError(
                    StatusPinUv::PinAuthBlocked | StatusPinUv::PinBlocked | StatusPinUv::UvBlocked,
                ) => {
                    let _ = out_tx.send(WebAuthnHardwareStatus::PinBlocked);
                }
                _ => {}
            }
        }
    }
}

impl WebAuthnBackend for AuthenticatorRsBackend {
    fn start_register(
        &self,
        timeout_ms: u64,
        req: WebAuthnRegisterRequest,
        status_tx: Sender<WebAuthnHardwareStatus>,
        done_tx: Sender<Result<WebAuthnAttestationResult, WebAuthnError>>,
    ) -> Result<Box<dyn WebAuthnCancelHandle>, WebAuthnError> {
        let service = Self::create_service()?;
        let pub_cred_params: Vec<PublicKeyCredentialParameters> = req
            .pub_cred_params
            .iter()
            .filter_map(|alg| PublicKeyCredentialParameters::try_from(*alg).ok())
            .collect();
        if pub_cred_params.is_empty() {
            return Err(WebAuthnError::not_supported(
                "No supported publicKeyCredentialParameters algorithms",
            ));
        }

        let exclude_list: Vec<PublicKeyCredentialDescriptor> = req
            .exclude_credentials
            .into_iter()
            .map(|(id, transports)| PublicKeyCredentialDescriptor {
                id,
                transports: Self::map_transports(&transports),
            })
            .collect();

        let args = RegisterArgs {
            client_data_hash: req.client_data_hash,
            relying_party: RelyingParty {
                id: req.rp_id,
                name: req.rp_name,
            },
            origin: req.origin,
            user: PublicKeyCredentialUserEntity {
                id: req.user_id,
                name: req.user_name,
                display_name: req.user_display_name,
            },
            pub_cred_params,
            exclude_list,
            user_verification_req: Self::map_uv(req.user_verification.as_deref()),
            resident_key_req: Self::map_rk(req.resident_key.as_deref(), req.require_resident_key),
            extensions: AuthenticationExtensionsClientInputs::default(),
            pin: None,
            use_ctap1_fallback: true,
        };

        let (raw_status_tx, raw_status_rx) = mpsc::channel();
        std::thread::spawn(move || Self::forward_status_loop(raw_status_rx, status_tx));

        let callback = StateCallback::new(Box::new(move |res: authenticator::Result<RegisterResult>| {
            let mapped = match res {
                Ok(reg) => {
                    let cred_id = reg
                        .att_obj
                        .auth_data
                        .credential_data
                        .as_ref()
                        .map(|c| c.credential_id.clone())
                        .unwrap_or_default();
                    match serde_cbor::to_vec(&reg.att_obj) {
                        Ok(attestation_object) => Ok(WebAuthnAttestationResult {
                            credential_id: cred_id,
                            attestation_object,
                        }),
                        Err(e) => Err(WebAuthnError::unknown(format!(
                            "Attestation CBOR serialization failed: {e}"
                        ))),
                    }
                }
                Err(e) => Err(WebAuthnError::not_allowed(format!("Authenticator error: {e}"))),
            };
            let _ = done_tx.send(mapped);
        }));

        {
            let mut guard = service
                .lock()
                .map_err(|_| WebAuthnError::unknown("Authenticator service lock poisoned"))?;
            guard
                .register(timeout_ms, args, raw_status_tx, callback)
                .map_err(|e| WebAuthnError::not_allowed(format!("CTAP2 register failed: {e}")))?;
        }

        Ok(Box::new(ServiceCancelHandle { service }))
    }

    fn start_sign(
        &self,
        timeout_ms: u64,
        req: WebAuthnSignRequest,
        status_tx: Sender<WebAuthnHardwareStatus>,
        done_tx: Sender<Result<WebAuthnAssertionResult, WebAuthnError>>,
    ) -> Result<Box<dyn WebAuthnCancelHandle>, WebAuthnError> {
        let service = Self::create_service()?;
        let allow_list: Vec<PublicKeyCredentialDescriptor> = req
            .allow_credentials
            .into_iter()
            .map(|(id, transports)| PublicKeyCredentialDescriptor {
                id,
                transports: Self::map_transports(&transports),
            })
            .collect();

        let args = SignArgs {
            client_data_hash: req.client_data_hash,
            origin: req.origin,
            relying_party_id: req.rp_id,
            allow_list,
            user_verification_req: Self::map_uv(req.user_verification.as_deref()),
            user_presence_req: true,
            extensions: AuthenticationExtensionsClientInputs::default(),
            pin: None,
            use_ctap1_fallback: true,
        };

        let (raw_status_tx, raw_status_rx) = mpsc::channel();
        std::thread::spawn(move || Self::forward_status_loop(raw_status_rx, status_tx));

        let callback = StateCallback::new(Box::new(move |res: authenticator::Result<SignResult>| {
            let mapped = match res {
                Ok(sign) => {
                    let cred_id = sign
                        .assertion
                        .credentials
                        .as_ref()
                        .map(|c| c.id.clone())
                        .unwrap_or_default();
                    let user_handle = sign.assertion.user.as_ref().map(|u| u.id.clone());
                    let auth_data_raw = match serde_cbor::value::to_value(&sign.assertion.auth_data) {
                        Ok(serde_cbor::Value::Bytes(raw)) => raw,
                        _ => Vec::new(),
                    };
                    if auth_data_raw.is_empty() {
                        Err(WebAuthnError::unknown("Failed to serialize authenticatorData"))
                    } else {
                        Ok(WebAuthnAssertionResult {
                            credential_id: cred_id,
                            authenticator_data: auth_data_raw,
                            signature: sign.assertion.signature,
                            user_handle,
                        })
                    }
                }
                Err(e) => Err(WebAuthnError::not_allowed(format!("Authenticator error: {e}"))),
            };
            let _ = done_tx.send(mapped);
        }));

        {
            let mut guard = service
                .lock()
                .map_err(|_| WebAuthnError::unknown("Authenticator service lock poisoned"))?;
            guard
                .sign(timeout_ms, args, raw_status_tx, callback)
                .map_err(|e| WebAuthnError::not_allowed(format!("CTAP2 sign failed: {e}")))?;
        }

        Ok(Box::new(ServiceCancelHandle { service }))
    }
}

#[derive(Debug, Clone)]
pub enum WebAuthnCeremonyRequest {
    Create(WebAuthnRegisterRequest),
    Get(WebAuthnSignRequest),
}

#[derive(Debug, Clone)]
pub enum WebAuthnCeremonyPoll {
    Pending,
    Resolved(Value),
    Rejected(WebAuthnError),
}

#[derive(Debug, Clone)]
pub enum WebAuthnUiEvent {
    TouchRequired {
        rp_id: String,
        origin: String,
    },
    PinPrompt {
        dialog_id: u64,
        rp_id: String,
        origin: String,
        retries_left: Option<u8>,
    },
    DismissPinDialog(u64),
    PickerPrompt {
        dialog_id: u64,
        rp_id: String,
        origin: String,
        message: String,
        choices: Vec<WebAuthnPickerChoice>,
    },
    DismissPickerDialog(u64),
    DismissTouchNotice,
}

#[derive(Debug, Clone)]
struct TabTokenBinding {
    token: String,
    locked_origin: String,
}

#[derive(Debug, Clone)]
enum CeremonyOutcome {
    Pending,
    Resolved(Value),
    Rejected(WebAuthnError),
}

struct ActiveCeremony {
    ceremony_id: String,
    webview_id: String,
    rp_id: String,
    origin: String,
    cancelled: Arc<AtomicBool>,
    cancel_handle: Option<Box<dyn WebAuthnCancelHandle>>,
    pin_dialog_id: Option<u64>,
    pin_responder: Option<Box<dyn FnOnce(Zeroizing<String>) + Send>>,
    picker_dialog_id: Option<u64>,
    picker_responder: Option<Box<dyn FnOnce(Option<usize>) + Send>>,
}

struct CoordinatorState {
    active_tab: Option<String>,
    tokens: HashMap<String, TabTokenBinding>,
    active_ceremony: Option<ActiveCeremony>,
    ceremonies: HashMap<String, CeremonyOutcome>,
    ceremony_owners: HashMap<String, String>,
    last_cancel_at: Option<Instant>,
    ui_events: HashMap<String, Vec<WebAuthnUiEvent>>,
}

pub struct WebAuthnCoordinator {
    state: Arc<Mutex<CoordinatorState>>,
    backend: Arc<dyn WebAuthnBackend>,
    cooldown: Duration,
}

impl WebAuthnCoordinator {
    pub fn new(backend: Arc<dyn WebAuthnBackend>) -> Self {
        Self::with_cooldown(backend, DEFAULT_COOLDOWN)
    }

    pub fn with_cooldown(backend: Arc<dyn WebAuthnBackend>, cooldown: Duration) -> Self {
        Self {
            state: Arc::new(Mutex::new(CoordinatorState {
                active_tab: None,
                tokens: HashMap::new(),
                active_ceremony: None,
                ceremonies: HashMap::new(),
                ceremony_owners: HashMap::new(),
                last_cancel_at: None,
                ui_events: HashMap::new(),
            })),
            backend,
            cooldown,
        }
    }

    pub fn with_default_backend() -> Self {
        Self::new(Arc::new(
            crate::engine::servo::webauthn_drivers::WebAuthnRouterBackend::default(),
        ))
    }

    pub fn with_router(
        router: Arc<crate::engine::servo::webauthn_drivers::WebAuthnRouterBackend>,
    ) -> Self {
        Self::new(router)
    }

    pub fn global() -> Arc<Self> {
        GLOBAL_COORDINATOR
            .get_or_init(|| Arc::new(Self::with_default_backend()))
            .clone()
    }

    pub fn has_active_modal(&self) -> bool {
        self.state.lock().ok().is_some_and(|st| {
            st.active_ceremony
                .as_ref()
                .is_some_and(|c| c.pin_dialog_id.is_some() || c.picker_dialog_id.is_some())
        })
    }

    pub fn set_active_tab(&self, webview_id: Option<&str>) {
        if let Ok(mut st) = self.state.lock() {
            st.active_tab = webview_id.map(str::to_string);
        }
    }

    pub fn deactivate_tab(&self, webview_id: &str) {
        self.cancel_for_webview(webview_id, false, WebAuthnError::abort("Tab deactivated"));
        if let Ok(mut st) = self.state.lock()
            && st.active_tab.as_deref() == Some(webview_id)
        {
            st.active_tab = None;
        }
    }

    pub fn invalidate_navigation(&self, webview_id: &str) {
        self.cancel_for_webview(webview_id, false, WebAuthnError::abort("Page navigated"));
        if let Ok(mut st) = self.state.lock() {
            st.tokens.remove(webview_id);
        }
    }

    pub fn issue_token_for_url(&self, webview_id: &str, url_str: &str) -> Option<String> {
        let origin = canonical_eligible_origin(url_str)?;
        let token = generate_csprng_token().ok()?;
        if let Ok(mut st) = self.state.lock() {
            st.tokens.insert(
                webview_id.to_string(),
                TabTokenBinding {
                    token: token.clone(),
                    locked_origin: origin,
                },
            );
        }
        Some(token)
    }

    pub fn get_token_for_test(&self, webview_id: &str) -> Option<(String, String)> {
        self.state.lock().ok().and_then(|st| {
            st.tokens
                .get(webview_id)
                .map(|b| (b.token.clone(), b.locked_origin.clone()))
        })
    }

    pub fn cancel_active_with_cooldown(&self, webview_id: Option<&str>) {
        let target = {
            let Ok(st) = self.state.lock() else {
                return;
            };
            match (webview_id, st.active_ceremony.as_ref()) {
                (Some(id), Some(c)) if c.webview_id == id => Some(id.to_string()),
                (None, Some(c)) => Some(c.webview_id.clone()),
                _ => None,
            }
        };
        if let Some(id) = target {
            self.cancel_for_webview(&id, true, WebAuthnError::not_allowed("Cancelled by user"));
        }
    }

    fn cancel_for_webview(
        &self,
        webview_id: &str,
        apply_cooldown: bool,
        err: WebAuthnError,
    ) {
        let mut cancel_handle = None;
        let mut picker_responder = None;
        if let Ok(mut st) = self.state.lock() {
            let matches = st
                .active_ceremony
                .as_ref()
                .is_some_and(|c| c.webview_id == webview_id);
            if matches {
                if let Some(mut active) = st.active_ceremony.take() {
                    active.cancelled.store(true, Ordering::SeqCst);
                    cancel_handle = active.cancel_handle.take();
                    picker_responder = active.picker_responder.take();
                    if let Some(dlg_id) = active.pin_dialog_id {
                        st.ui_events
                            .entry(webview_id.to_string())
                            .or_default()
                            .push(WebAuthnUiEvent::DismissPinDialog(dlg_id));
                    }
                    if let Some(dlg_id) = active.picker_dialog_id {
                        st.ui_events
                            .entry(webview_id.to_string())
                            .or_default()
                            .push(WebAuthnUiEvent::DismissPickerDialog(dlg_id));
                    }
                    st.ui_events
                        .entry(webview_id.to_string())
                        .or_default()
                        .push(WebAuthnUiEvent::DismissTouchNotice);
                    st.ceremonies
                        .insert(active.ceremony_id, CeremonyOutcome::Rejected(err));
                }
                if apply_cooldown {
                    st.last_cancel_at = Some(Instant::now());
                }
            }
        }
        if let Some(resp) = picker_responder {
            resp(None);
        }
        if let Some(handle) = cancel_handle {
            handle.cancel();
        }
    }

    pub fn submit_pin(&self, dialog_id: u64, pin: Zeroizing<String>) -> bool {
        let responder = {
            let Ok(mut st) = self.state.lock() else {
                return false;
            };
            let Some(active) = st.active_ceremony.as_mut() else {
                return false;
            };
            if active.pin_dialog_id != Some(dialog_id) {
                return false;
            }
            active.pin_dialog_id = None;
            let wv_id = active.webview_id.clone();
            let rp_id = active.rp_id.clone();
            let origin = active.origin.clone();
            let resp = active.pin_responder.take();
            st.ui_events
                .entry(wv_id)
                .or_default()
                .push(WebAuthnUiEvent::TouchRequired { rp_id, origin });
            resp
        };

        if let Some(send_pin) = responder {
            send_pin(pin);
            true
        } else {
            false
        }
    }

    pub fn cancel_pin(&self, dialog_id: u64) -> bool {
        let target_wv = {
            let Ok(st) = self.state.lock() else {
                return false;
            };
            st.active_ceremony
                .as_ref()
                .filter(|c| c.pin_dialog_id == Some(dialog_id))
                .map(|c| c.webview_id.clone())
        };
        if let Some(wv_id) = target_wv {
            self.cancel_for_webview(&wv_id, true, WebAuthnError::not_allowed("PIN entry cancelled"));
            true
        } else {
            false
        }
    }

    pub fn submit_picker_choice(&self, dialog_id: u64, choice: usize) -> bool {
        let responder = {
            let Ok(mut st) = self.state.lock() else {
                return false;
            };
            let Some(active) = st.active_ceremony.as_mut() else {
                return false;
            };
            if active.picker_dialog_id != Some(dialog_id) {
                return false;
            }
            active.picker_dialog_id = None;
            active.picker_responder.take()
        };

        if let Some(send_choice) = responder {
            send_choice(Some(choice));
            true
        } else {
            false
        }
    }

    pub fn cancel_picker(&self, dialog_id: u64) -> bool {
        let target_wv = {
            let Ok(st) = self.state.lock() else {
                return false;
            };
            st.active_ceremony
                .as_ref()
                .filter(|c| c.picker_dialog_id == Some(dialog_id))
                .map(|c| c.webview_id.clone())
        };
        if let Some(wv_id) = target_wv {
            self.cancel_for_webview(
                &wv_id,
                true,
                WebAuthnError::not_allowed("Authenticator selection cancelled"),
            );
            true
        } else {
            false
        }
    }

    pub fn drain_ui_events(&self, webview_id: &str) -> Vec<WebAuthnUiEvent> {
        if let Ok(mut st) = self.state.lock() {
            st.ui_events.remove(webview_id).unwrap_or_default()
        } else {
            Vec::new()
        }
    }

    /// Validates and executes a WebAuthn RPC request synchronously in <1ms.
    #[allow(clippy::too_many_arguments)]
    pub fn handle_rpc_request(
        &self,
        webview_id: &str,
        path: &str,
        method: &Method,
        destination_is_empty: bool,
        request_origin: Option<&str>,
        token_header: Option<&str>,
        payload_bytes: Option<&[u8]>,
    ) -> (u16, String) {
        if !matches!(path, RPC_START_PATH | RPC_POLL_PATH | RPC_CANCEL_PATH) {
            return rpc_error(403, "NotAllowedError", "Forbidden WebAuthn RPC endpoint");
        }
        if *method != Method::POST {
            return rpc_error(403, "NotAllowedError", "WebAuthn RPC requires POST");
        }
        if !destination_is_empty {
            return rpc_error(403, "NotAllowedError", "WebAuthn RPC requires Destination::Empty");
        }
        let Some(raw_payload) = payload_bytes else {
            return rpc_error(403, "NotAllowedError", "Missing WebAuthn RPC payload");
        };
        if raw_payload.len() > MAX_RPC_PAYLOAD_BYTES {
            return rpc_error(403, "NotAllowedError", "WebAuthn RPC payload exceeds 64 KiB");
        }
        let Some(token) = token_header else {
            return rpc_error(403, "SecurityError", "Missing WebAuthn RPC token");
        };
        let Some(req_origin) = request_origin else {
            return rpc_error(403, "SecurityError", "Invalid WebAuthn RPC origin");
        };

        let locked_origin = {
            let Ok(st) = self.state.lock() else {
                return rpc_error(500, "UnknownError", "Coordinator lock poisoned");
            };
            let Some(binding) = st.tokens.get(webview_id) else {
                return rpc_error(403, "SecurityError", "No active WebAuthn navigation token");
            };
            if binding.token != token || binding.locked_origin != req_origin {
                return rpc_error(403, "SecurityError", "WebAuthn token or origin mismatch");
            }
            binding.locked_origin.clone()
        };

        let decoded_json = match URL_SAFE_NO_PAD.decode(raw_payload) {
            Ok(bytes) => {
                if bytes.len() > MAX_RPC_PAYLOAD_BYTES {
                    return rpc_error(403, "NotAllowedError", "Decoded payload exceeds 64 KiB");
                }
                bytes
            }
            Err(_) => return rpc_error(403, "NotAllowedError", "Malformed base64url RPC payload"),
        };

        match path {
            RPC_START_PATH => self.handle_rpc_start(webview_id, &locked_origin, &decoded_json),
            RPC_POLL_PATH => self.handle_rpc_poll(webview_id, &decoded_json),
            RPC_CANCEL_PATH => self.handle_rpc_cancel(webview_id, &decoded_json),
            _ => rpc_error(403, "NotAllowedError", "Forbidden WebAuthn RPC endpoint"),
        }
    }

    fn handle_rpc_start(
        &self,
        webview_id: &str,
        locked_origin: &str,
        json_bytes: &[u8],
    ) -> (u16, String) {
        let req: RpcStartRequest = match serde_json::from_slice(json_bytes) {
            Ok(r) => r,
            Err(e) => {
                return rpc_error(
                    400,
                    "TypeError",
                    &format!("Invalid WebAuthn start payload: {e}"),
                );
            }
        };

        // Check active-tab focus lock, single global ceremony lock, and post-cancel cooldown.
        {
            let Ok(st) = self.state.lock() else {
                return rpc_error(500, "UnknownError", "Coordinator lock poisoned");
            };
            if st.active_tab.as_deref() != Some(webview_id) {
                return rpc_error(
                    403,
                    "NotAllowedError",
                    "WebAuthn ceremony rejected for non-active or unfocused tab",
                );
            }
            if st.active_ceremony.is_some() {
                return rpc_error(
                    409,
                    "InvalidStateError",
                    "Another WebAuthn ceremony is already in progress",
                );
            }
            if let Some(cancelled_at) = st.last_cancel_at
                && cancelled_at.elapsed() < self.cooldown
            {
                return rpc_error(
                    429,
                    "NotAllowedError",
                    "WebAuthn prompt cooldown active after cancellation",
                );
            }
        }

        let (ceremony_req, rp_id, canonical_origin, timeout_ms, client_data_json) = match req {
            RpcStartRequest::Create(create) => {
                let (canonical_origin, rp_id) =
                    match validate_origin_and_rp_id(locked_origin, create.rp.id.as_deref()) {
                        Ok(v) => v,
                        Err(e) => return rpc_error(403, e.dom_name, &e.message),
                    };
                let (client_data_json, client_data_hash) =
                    match build_client_data(ClientDataType::Create, &create.challenge, &canonical_origin) {
                        Ok(v) => v,
                        Err(e) => return rpc_error(400, e.dom_name, &e.message),
                    };
                let Ok(user_id) = URL_SAFE_NO_PAD.decode(&create.user.id) else {
                    return rpc_error(400, "TypeError", "Invalid user.id base64url");
                };
                let mut exclude_credentials = Vec::with_capacity(create.exclude_credentials.len());
                for desc in create.exclude_credentials {
                    if desc.kind != "public-key" {
                        continue;
                    }
                    let Ok(id) = URL_SAFE_NO_PAD.decode(&desc.id) else {
                        return rpc_error(400, "TypeError", "Invalid excludeCredentials id");
                    };
                    exclude_credentials.push((id, desc.transports));
                }
                let pub_cred_params = if create.pub_key_cred_params.is_empty() {
                    vec![-7, -257]
                } else {
                    create
                        .pub_key_cred_params
                        .into_iter()
                        .filter(|p| p.kind == "public-key")
                        .map(|p| p.alg)
                        .collect()
                };
                let auth_sel = create.authenticator_selection.unwrap_or_default();
                let timeout_ms = create.timeout.unwrap_or(DEFAULT_TIMEOUT_MS).clamp(5_000, 300_000);

                let hw_req = WebAuthnRegisterRequest {
                    client_data_hash,
                    rp_id: rp_id.clone(),
                    rp_name: create.rp.name,
                    origin: canonical_origin.clone(),
                    user_id,
                    user_name: create.user.name,
                    user_display_name: create.user.display_name,
                    pub_cred_params,
                    exclude_credentials,
                    user_verification: auth_sel.user_verification,
                    resident_key: auth_sel.resident_key,
                    require_resident_key: auth_sel.require_resident_key.unwrap_or(false),
                };

                (
                    WebAuthnCeremonyRequest::Create(hw_req),
                    rp_id,
                    canonical_origin,
                    timeout_ms,
                    client_data_json,
                )
            }
            RpcStartRequest::Get(get) => {
                let (canonical_origin, rp_id) =
                    match validate_origin_and_rp_id(locked_origin, get.rp_id.as_deref()) {
                        Ok(v) => v,
                        Err(e) => return rpc_error(403, e.dom_name, &e.message),
                    };
                let (client_data_json, client_data_hash) =
                    match build_client_data(ClientDataType::Get, &get.challenge, &canonical_origin) {
                        Ok(v) => v,
                        Err(e) => return rpc_error(400, e.dom_name, &e.message),
                    };
                let mut allow_credentials = Vec::with_capacity(get.allow_credentials.len());
                for desc in get.allow_credentials {
                    if desc.kind != "public-key" {
                        continue;
                    }
                    let Ok(id) = URL_SAFE_NO_PAD.decode(&desc.id) else {
                        return rpc_error(400, "TypeError", "Invalid allowCredentials id");
                    };
                    allow_credentials.push((id, desc.transports));
                }
                let timeout_ms = get.timeout.unwrap_or(DEFAULT_TIMEOUT_MS).clamp(5_000, 300_000);
                let hw_req = WebAuthnSignRequest {
                    client_data_hash,
                    rp_id: rp_id.clone(),
                    origin: canonical_origin.clone(),
                    allow_credentials,
                    user_verification: get.user_verification,
                };
                (
                    WebAuthnCeremonyRequest::Get(hw_req),
                    rp_id,
                    canonical_origin,
                    timeout_ms,
                    client_data_json,
                )
            }
        };

        match self.start_ceremony(
            webview_id,
            &rp_id,
            &canonical_origin,
            timeout_ms,
            ceremony_req,
            &client_data_json,
        ) {
            Ok(ceremony_id) => (200, json!({ "ceremony_id": ceremony_id }).to_string()),
            Err(e) => rpc_error(400, e.dom_name, &e.message),
        }
    }

    /// Frontend-agnostic WebAuthn ceremony entry point.
    ///
    /// Both the `#13` top-frame JS polyfill RPC and future upstream Servo `WebViewDelegate`
    /// credential hooks (`#38788`) dispatch through this method without touching the router
    /// or authenticator drivers.
    pub fn start_ceremony(
        &self,
        webview_id: &str,
        rp_id: &str,
        canonical_origin: &str,
        timeout_ms: u64,
        req: WebAuthnCeremonyRequest,
        client_data_json: &[u8],
    ) -> Result<String, WebAuthnError> {
        let csprng_suffix = generate_csprng_token()?;
        let ceremony_id = format!(
            "wa-{}-{}",
            NEXT_CEREMONY_SEQ.fetch_add(1, Ordering::Relaxed),
            csprng_suffix
        );

        let cancelled = Arc::new(AtomicBool::new(false));
        let (status_tx, status_rx) = mpsc::channel();
        let (done_tx, done_rx) = mpsc::channel();

        let cancel_handle = match req {
            WebAuthnCeremonyRequest::Create(hw_req) => self
                .backend
                .start_register_unified(timeout_ms, hw_req, status_tx, done_tx)?,
            WebAuthnCeremonyRequest::Get(hw_req) => self
                .backend
                .start_sign_unified(timeout_ms, hw_req, status_tx, done_tx)?,
        };

        let client_data_b64 = URL_SAFE_NO_PAD.encode(client_data_json);
        let rp_id = rp_id.to_string();
        let canonical_origin = canonical_origin.to_string();
        let wv_id_owned = webview_id.to_string();
        {
            let Ok(mut st) = self.state.lock() else {
                cancel_handle.cancel();
                return Err(WebAuthnError::unknown("Coordinator lock poisoned"));
            };
            st.ceremonies
                .insert(ceremony_id.clone(), CeremonyOutcome::Pending);
            st.ceremony_owners
                .insert(ceremony_id.clone(), wv_id_owned.clone());
            st.active_ceremony = Some(ActiveCeremony {
                ceremony_id: ceremony_id.clone(),
                webview_id: wv_id_owned.clone(),
                rp_id: rp_id.clone(),
                origin: canonical_origin.clone(),
                cancelled: cancelled.clone(),
                cancel_handle: Some(cancel_handle),
                pin_dialog_id: None,
                pin_responder: None,
                picker_dialog_id: None,
                picker_responder: None,
            });
            if !self.backend.emits_selection_prompt() {
                st.ui_events
                    .entry(wv_id_owned.clone())
                    .or_default()
                    .push(WebAuthnUiEvent::TouchRequired {
                        rp_id: rp_id.clone(),
                        origin: canonical_origin.clone(),
                    });
            }
        }

        // Spawn non-blocking monitor thread for hardware status, timeout, and completion.
        let state_ref = self.state.clone();
        let cid_clone = ceremony_id.clone();
        std::thread::spawn(move || {
            let deadline = Instant::now() + Duration::from_millis(timeout_ms);
            loop {
                if cancelled.load(Ordering::SeqCst) {
                    break;
                }

                while let Ok(status) = status_rx.try_recv() {
                    if let Ok(mut st) = state_ref.lock() {
                        match status {
                            WebAuthnHardwareStatus::PresenceRequired => {
                                st.ui_events
                                    .entry(wv_id_owned.clone())
                                    .or_default()
                                    .push(WebAuthnUiEvent::TouchRequired {
                                        rp_id: rp_id.clone(),
                                        origin: canonical_origin.clone(),
                                    });
                            }
                            WebAuthnHardwareStatus::PinRequired {
                                retries_left,
                                responder,
                            }
                            | WebAuthnHardwareStatus::InvalidPin {
                                retries_left,
                                responder,
                            } => {
                                let dlg_id = NEXT_PIN_DIALOG_ID.fetch_add(1, Ordering::Relaxed);
                                if let Some(active) = st.active_ceremony.as_mut()
                                    && active.ceremony_id == cid_clone
                                {
                                    active.pin_dialog_id = Some(dlg_id);
                                    active.pin_responder = Some(responder);
                                    st.ui_events.entry(wv_id_owned.clone()).or_default().push(
                                        WebAuthnUiEvent::PinPrompt {
                                            dialog_id: dlg_id,
                                            rp_id: rp_id.clone(),
                                            origin: canonical_origin.clone(),
                                            retries_left,
                                        },
                                    );
                                }
                            }
                            WebAuthnHardwareStatus::PinBlocked => {
                                if let Some(active) = st.active_ceremony.take() {
                                    active.cancelled.store(true, Ordering::SeqCst);
                                    if let Some(dlg_id) = active.pin_dialog_id {
                                        st.ui_events
                                            .entry(wv_id_owned.clone())
                                            .or_default()
                                            .push(WebAuthnUiEvent::DismissPinDialog(dlg_id));
                                    }
                                    if let Some(dlg_id) = active.picker_dialog_id {
                                        st.ui_events
                                            .entry(wv_id_owned.clone())
                                            .or_default()
                                            .push(WebAuthnUiEvent::DismissPickerDialog(dlg_id));
                                    }
                                    st.ui_events
                                        .entry(wv_id_owned.clone())
                                        .or_default()
                                        .push(WebAuthnUiEvent::DismissTouchNotice);
                                    st.ceremonies.insert(
                                        cid_clone.clone(),
                                        CeremonyOutcome::Rejected(WebAuthnError::not_allowed(
                                            "Security key PIN is blocked",
                                        )),
                                    );
                                }
                                return;
                            }
                            WebAuthnHardwareStatus::SelectionRequired {
                                rp_id: sel_rp_id,
                                origin: sel_origin,
                                prompt,
                                choices,
                                responder,
                            } => {
                                let dlg_id = NEXT_PIN_DIALOG_ID.fetch_add(1, Ordering::Relaxed);
                                if let Some(active) = st.active_ceremony.as_mut()
                                    && active.ceremony_id == cid_clone
                                {
                                    active.picker_dialog_id = Some(dlg_id);
                                    active.picker_responder = Some(responder);
                                    st.ui_events.entry(wv_id_owned.clone()).or_default().push(
                                        WebAuthnUiEvent::PickerPrompt {
                                            dialog_id: dlg_id,
                                            rp_id: sel_rp_id,
                                            origin: sel_origin,
                                            message: prompt,
                                            choices,
                                        },
                                    );
                                }
                            }
                        }
                    }
                }

                match done_rx.recv_timeout(Duration::from_millis(25)) {
                    Ok(res) => {
                        if let Ok(mut st) = state_ref.lock() {
                            if let Some(active) = st.active_ceremony.take() {
                                if let Some(dlg_id) = active.pin_dialog_id {
                                    st.ui_events
                                        .entry(wv_id_owned.clone())
                                        .or_default()
                                        .push(WebAuthnUiEvent::DismissPinDialog(dlg_id));
                                }
                                if let Some(dlg_id) = active.picker_dialog_id {
                                    st.ui_events
                                        .entry(wv_id_owned.clone())
                                        .or_default()
                                        .push(WebAuthnUiEvent::DismissPickerDialog(dlg_id));
                                }
                                st.ui_events
                                    .entry(wv_id_owned.clone())
                                    .or_default()
                                    .push(WebAuthnUiEvent::DismissTouchNotice);
                            }
                            let outcome = match res {
                                Ok(val) => match val {
                                    HardwareResult::Register(reg) => {
                                        let id_b64 = URL_SAFE_NO_PAD.encode(&reg.credential_id);
                                        CeremonyOutcome::Resolved(json!({
                                            "id": id_b64,
                                            "rawId": id_b64,
                                            "type": "public-key",
                                            "response": {
                                                "clientDataJSON": client_data_b64,
                                                "attestationObject": URL_SAFE_NO_PAD.encode(&reg.attestation_object),
                                            }
                                        }))
                                    }
                                    HardwareResult::Sign(sign) => {
                                        let id_b64 = URL_SAFE_NO_PAD.encode(&sign.credential_id);
                                        CeremonyOutcome::Resolved(json!({
                                            "id": id_b64,
                                            "rawId": id_b64,
                                            "type": "public-key",
                                            "response": {
                                                "clientDataJSON": client_data_b64,
                                                "authenticatorData": URL_SAFE_NO_PAD.encode(&sign.authenticator_data),
                                                "signature": URL_SAFE_NO_PAD.encode(&sign.signature),
                                                "userHandle": sign.user_handle.map(|u| URL_SAFE_NO_PAD.encode(u)),
                                            }
                                        }))
                                    }
                                },
                                Err(e) => CeremonyOutcome::Rejected(e),
                            };
                            if !cancelled.load(Ordering::SeqCst) {
                                st.ceremonies.insert(cid_clone.clone(), outcome);
                            }
                        }
                        break;
                    }
                    Err(mpsc::RecvTimeoutError::Timeout) => {
                        if Instant::now() >= deadline {
                            let mut cancel_h = None;
                            if let Ok(mut st) = state_ref.lock() {
                                if let Some(mut active) = st.active_ceremony.take() {
                                    active.cancelled.store(true, Ordering::SeqCst);
                                    cancel_h = active.cancel_handle.take();
                                    if let Some(dlg_id) = active.pin_dialog_id {
                                        st.ui_events
                                            .entry(wv_id_owned.clone())
                                            .or_default()
                                            .push(WebAuthnUiEvent::DismissPinDialog(dlg_id));
                                    }
                                    if let Some(dlg_id) = active.picker_dialog_id {
                                        st.ui_events
                                            .entry(wv_id_owned.clone())
                                            .or_default()
                                            .push(WebAuthnUiEvent::DismissPickerDialog(dlg_id));
                                    }
                                    st.ui_events
                                        .entry(wv_id_owned.clone())
                                        .or_default()
                                        .push(WebAuthnUiEvent::DismissTouchNotice);
                                }
                                st.ceremonies.insert(
                                    cid_clone.clone(),
                                    CeremonyOutcome::Rejected(WebAuthnError::not_allowed(
                                        "WebAuthn ceremony timed out",
                                    )),
                                );
                            }
                            if let Some(h) = cancel_h {
                                h.cancel();
                            }
                            break;
                        }
                    }
                    Err(mpsc::RecvTimeoutError::Disconnected) => break,
                }
            }
        });

        Ok(ceremony_id)
    }

    pub fn poll_ceremony(&self, ceremony_id: &str) -> Option<WebAuthnCeremonyPoll> {
        let Ok(mut st) = self.state.lock() else {
            return Some(WebAuthnCeremonyPoll::Rejected(WebAuthnError::unknown(
                "Coordinator lock poisoned",
            )));
        };
        let outcome = st.ceremonies.get(ceremony_id).cloned()?;
        match outcome {
            CeremonyOutcome::Pending => Some(WebAuthnCeremonyPoll::Pending),
            CeremonyOutcome::Resolved(cred) => {
                st.ceremonies.remove(ceremony_id);
                st.ceremony_owners.remove(ceremony_id);
                Some(WebAuthnCeremonyPoll::Resolved(cred))
            }
            CeremonyOutcome::Rejected(err) => {
                st.ceremonies.remove(ceremony_id);
                st.ceremony_owners.remove(ceremony_id);
                Some(WebAuthnCeremonyPoll::Rejected(err))
            }
        }
    }

    fn handle_rpc_poll(&self, webview_id: &str, json_bytes: &[u8]) -> (u16, String) {
        let req: RpcCeremonyIdPayload = match serde_json::from_slice(json_bytes) {
            Ok(r) => r,
            Err(_) => return rpc_error(400, "TypeError", "Invalid poll payload"),
        };

        let Ok(mut st) = self.state.lock() else {
            return rpc_error(500, "UnknownError", "Coordinator lock poisoned");
        };
        let Some(outcome) = st.ceremonies.get(&req.ceremony_id).cloned() else {
            return rpc_error(404, "NotAllowedError", "Unknown ceremony_id");
        };
        if st
            .ceremony_owners
            .get(&req.ceremony_id)
            .is_some_and(|owner| owner != webview_id)
        {
            return rpc_error(
                403,
                "SecurityError",
                "WebAuthn ceremony_id does not belong to this webview",
            );
        }
        match outcome {
            CeremonyOutcome::Pending => (200, json!({ "status": "pending" }).to_string()),
            CeremonyOutcome::Resolved(cred) => {
                st.ceremonies.remove(&req.ceremony_id);
                st.ceremony_owners.remove(&req.ceremony_id);
                (
                    200,
                    json!({ "status": "resolved", "credential": cred }).to_string(),
                )
            }
            CeremonyOutcome::Rejected(err) => {
                st.ceremonies.remove(&req.ceremony_id);
                st.ceremony_owners.remove(&req.ceremony_id);
                (
                    200,
                    json!({
                        "status": "rejected",
                        "error": err.dom_name,
                        "message": err.message
                    })
                    .to_string(),
                )
            }
        }
    }

    fn handle_rpc_cancel(&self, webview_id: &str, json_bytes: &[u8]) -> (u16, String) {
        let req: RpcCeremonyIdPayload = match serde_json::from_slice(json_bytes) {
            Ok(r) => r,
            Err(_) => return rpc_error(400, "TypeError", "Invalid cancel payload"),
        };

        let matches_active = {
            let Ok(st) = self.state.lock() else {
                return rpc_error(500, "UnknownError", "Coordinator lock poisoned");
            };
            st.active_ceremony
                .as_ref()
                .is_some_and(|c| c.ceremony_id == req.ceremony_id && c.webview_id == webview_id)
        };
        if matches_active {
            self.cancel_for_webview(
                webview_id,
                false,
                WebAuthnError::abort("Ceremony aborted by caller"),
            );
        }
        (200, json!({ "status": "cancelled" }).to_string())
    }
}

enum HardwareResult {
    Register(WebAuthnAttestationResult),
    Sign(WebAuthnAssertionResult),
}

// Adapter trait to unify register/sign done channels in the monitor thread.
trait BackendExt {
    fn start_register_unified(
        &self,
        timeout_ms: u64,
        req: WebAuthnRegisterRequest,
        status_tx: Sender<WebAuthnHardwareStatus>,
        done_tx: Sender<Result<HardwareResult, WebAuthnError>>,
    ) -> Result<Box<dyn WebAuthnCancelHandle>, WebAuthnError>;

    fn start_sign_unified(
        &self,
        timeout_ms: u64,
        req: WebAuthnSignRequest,
        status_tx: Sender<WebAuthnHardwareStatus>,
        done_tx: Sender<Result<HardwareResult, WebAuthnError>>,
    ) -> Result<Box<dyn WebAuthnCancelHandle>, WebAuthnError>;
}

impl BackendExt for dyn WebAuthnBackend {
    fn start_register_unified(
        &self,
        timeout_ms: u64,
        req: WebAuthnRegisterRequest,
        status_tx: Sender<WebAuthnHardwareStatus>,
        done_tx: Sender<Result<HardwareResult, WebAuthnError>>,
    ) -> Result<Box<dyn WebAuthnCancelHandle>, WebAuthnError> {
        let (tx, rx) = mpsc::channel::<Result<WebAuthnAttestationResult, WebAuthnError>>();
        std::thread::spawn(move || {
            if let Ok(res) = rx.recv() {
                let _ = done_tx.send(res.map(HardwareResult::Register));
            }
        });
        self.start_register(timeout_ms, req, status_tx, tx)
    }

    fn start_sign_unified(
        &self,
        timeout_ms: u64,
        req: WebAuthnSignRequest,
        status_tx: Sender<WebAuthnHardwareStatus>,
        done_tx: Sender<Result<HardwareResult, WebAuthnError>>,
    ) -> Result<Box<dyn WebAuthnCancelHandle>, WebAuthnError> {
        let (tx, rx) = mpsc::channel::<Result<WebAuthnAssertionResult, WebAuthnError>>();
        std::thread::spawn(move || {
            if let Ok(res) = rx.recv() {
                let _ = done_tx.send(res.map(HardwareResult::Sign));
            }
        });
        self.start_sign(timeout_ms, req, status_tx, tx)
    }
}

fn rpc_error(status: u16, dom_name: &str, message: &str) -> (u16, String) {
    (
        status,
        json!({
            "status": "rejected",
            "error": dom_name,
            "message": message
        })
        .to_string(),
    )
}

/// Intercepts `/__neoweb_webauthn_rpc__/*` requests in `WebViewDelegate::load_web_resource`.
/// Always returns immediately (<1ms) with `Cache-Control: no-store` and NEVER falls through to `DoNotIntercept`.
pub fn handle_web_resource_load(
    coordinator: &WebAuthnCoordinator,
    webview_id: WebViewId,
    load: WebResourceLoad,
) -> bool {
    let req_url = load.request().url.clone();
    let path = req_url.path().to_string();
    if !path.starts_with(RPC_PREFIX) {
        return false;
    }

    let method = load.request().method.clone();
    let destination_is_empty = format!("{:?}", load.request().destination) == "Empty";
    let request_origin = canonical_eligible_origin(req_url.as_str());

    let token_header = load
        .request()
        .headers
        .get(HEADER_TOKEN)
        .and_then(|v| v.to_str().ok())
        .map(str::to_string);

    let content_len_too_large = load
        .request()
        .headers
        .get(http::header::CONTENT_LENGTH)
        .and_then(|v| v.to_str().ok())
        .and_then(|s| s.parse::<usize>().ok())
        .is_some_and(|len| len > MAX_RPC_PAYLOAD_BYTES);

    let payload_bytes = if content_len_too_large {
        None
    } else {
        load.request()
            .headers
            .get(HEADER_PAYLOAD)
            .map(|v| v.as_bytes().to_vec())
    };

    let wv_key = webview_id.to_string();
    let (status_u16, body) = if content_len_too_large {
        rpc_error(403, "NotAllowedError", "Request exceeds 64 KiB limit")
    } else {
        coordinator.handle_rpc_request(
            &wv_key,
            &path,
            &method,
            destination_is_empty,
            request_origin.as_deref(),
            token_header.as_deref(),
            payload_bytes.as_deref(),
        )
    };

    let status_code = StatusCode::from_u16(status_u16).unwrap_or(StatusCode::FORBIDDEN);
    let mut headers = HeaderMap::new();
    headers.insert(
        http::header::CONTENT_TYPE,
        HeaderValue::from_static("application/json"),
    );
    headers.insert(
        http::header::CACHE_CONTROL,
        HeaderValue::from_static("no-store"),
    );

    let resp = WebResourceResponse::new(req_url.into_url())
        .status_code(status_code)
        .headers(headers);
    let mut intercepted = load.intercept(resp);
    intercepted.send_body_data(body.into_bytes());
    intercepted.finish();
    true
}

/// Builds the top-frame-only isolated WebAuthn polyfill IIFE with captured primordial JS builtins,
/// null-prototype internal state, and a closure-scoped per-navigation CSPRNG token.
pub fn build_webauthn_polyfill_script(token: &str) -> String {
    let token_json = serde_json::to_string(token).unwrap_or_else(|_| "\"\"".to_string());
    format!(
        r#"(function() {{
  "use strict";
  const RPC_TOKEN = {token_json};
  const defineProp = Object.defineProperty;
  const objCreate = Object.create;
  const jsonStringify = JSON.stringify;
  const jsonParse = JSON.parse;
  const PromiseCtor = Promise;
  const DOMExceptionCtor = DOMException;
  const TypeErrorCtor = TypeError;
  const Uint8ArrayCtor = Uint8Array;
  const ArrayBufferCtor = ArrayBuffer;
  const ArrayBufferIsView = ArrayBuffer.isView;
  const ArrayIsArray = Array.isArray;
  const btoaFn = btoa;
  const atobFn = atob;
  const fetchFn = fetch;
  const HeadersCtor = Headers;
  const fnCall = Function.prototype.call;
  const callPrim = fnCall.bind(fnCall);
  const headersSet = Headers.prototype.set;
  const responseText = Response.prototype.text;
  const textEncoderEncode = TextEncoder.prototype.encode;
  const textEncoderInst = new TextEncoder();
  const setTimeoutFn = setTimeout;
  const clearTimeoutFn = clearTimeout;
  const fromCharCode = String.fromCharCode;
  const encodeUtf8 = (str) => callPrim(textEncoderEncode, textEncoderInst, str);

  function makeErr(name, msg) {{
    try {{
      return new DOMExceptionCtor(msg, name);
    }} catch (_e) {{
      const e = new Error(msg);
      e.name = name;
      return e;
    }}
  }}

  function isSecureOrigin() {{
    try {{
      if (window !== window.top) return false;
      const origin = window.location.origin;
      if (!origin || origin === "null") return false;
      const proto = window.location.protocol;
      const host = window.location.hostname;
      if (proto === "https:") return true;
      if (proto === "http:" && (host === "localhost" || host === "127.0.0.1")) return true;
      return false;
    }} catch (_e) {{
      return false;
    }}
  }}

  function toBase64Url(buf) {{
    let bytes;
    if (buf instanceof Uint8ArrayCtor) {{
      bytes = buf;
    }} else if (buf instanceof ArrayBufferCtor) {{
      bytes = new Uint8ArrayCtor(buf);
    }} else if (ArrayBufferIsView(buf)) {{
      bytes = new Uint8ArrayCtor(buf.buffer, buf.byteOffset, buf.byteLength);
    }} else {{
      throw new TypeErrorCtor("Expected BufferSource");
    }}
    let bin = "";
    for (let i = 0; i < bytes.length; i++) {{
      bin += fromCharCode(bytes[i]);
    }}
    return btoaFn(bin).replace(/\+/g, "-").replace(/\//g, "_").replace(/=+$/, "");
  }}

  function fromBase64Url(str) {{
    if (typeof str !== "string") return new ArrayBufferCtor(0);
    const pad = (4 - (str.length % 4)) % 4;
    const b64 = str.replace(/-/g, "+").replace(/_/g, "/") + "=".repeat(pad);
    const bin = atobFn(b64);
    const out = new Uint8ArrayCtor(bin.length);
    for (let i = 0; i < bin.length; i++) {{
      out[i] = bin.charCodeAt(i);
    }}
    return out.buffer;
  }}

  function encodePayloadHeader(obj) {{
    const jsonStr = jsonStringify(obj);
    const bytes = encodeUtf8(jsonStr);
    if (bytes.length > 65536) {{
      throw makeErr("NotAllowedError", "WebAuthn payload exceeds 64 KiB limit");
    }}
    return toBase64Url(bytes);
  }}

  async function rpcCall(endpoint, payloadObj) {{
    const headers = new HeadersCtor();
    callPrim(headersSet, headers, "X-Neoweb-WebAuthn-Token", RPC_TOKEN);
    callPrim(headersSet, headers, "X-Neoweb-WebAuthn-Payload", encodePayloadHeader(payloadObj));
    const fetchInit = objCreate(null);
    fetchInit.method = "POST";
    fetchInit.credentials = "omit";
    fetchInit.cache = "no-store";
    fetchInit.headers = headers;
    const resp = await fetchFn(endpoint, fetchInit);
    const text = await callPrim(responseText, resp);
    let data = null;
    try {{
      data = jsonParse(text);
    }} catch (_e) {{
      throw makeErr("UnknownError", "Invalid RPC JSON response");
    }}
    if (!resp.ok) {{
      throw makeErr((data && data.error) || "NotAllowedError", (data && data.message) || "WebAuthn RPC rejected");
    }}
    return data;
  }}

  function mapDescriptors(list) {{
    const out = [];
    if (!ArrayIsArray(list)) return out;
    for (let i = 0; i < list.length; i++) {{
      const d = list[i];
      if (!d || d.type !== "public-key") continue;
      const item = objCreate(null);
      item.type = "public-key";
      item.id = toBase64Url(d.id);
      if (ArrayIsArray(d.transports)) item.transports = d.transports.slice();
      out.push(item);
    }}
    return out;
  }}

  function runCeremony(startPayload, signal, transformCred) {{
    return new PromiseCtor((resolve, reject) => {{
      if (window !== window.top) {{
        reject(makeErr("SecurityError", "WebAuthn is not allowed in cross-origin or sub-frame contexts"));
        return;
      }}
      if (!isSecureOrigin()) {{
        reject(makeErr("SecurityError", "WebAuthn requires an HTTPS or localhost origin"));
        return;
      }}
      if (signal && signal.aborted) {{
        reject(makeErr("AbortError", "WebAuthn operation aborted"));
        return;
      }}

      let ceremonyId = null;
      let settled = false;
      let timerId = null;

      function finishReject(err) {{
        if (settled) return;
        settled = true;
        if (timerId !== null) clearTimeoutFn(timerId);
        if (signal && onAbort) signal.removeEventListener("abort", onAbort);
        reject(err);
      }}

      function finishResolve(val) {{
        if (settled) return;
        settled = true;
        if (timerId !== null) clearTimeoutFn(timerId);
        if (signal && onAbort) signal.removeEventListener("abort", onAbort);
        resolve(val);
      }}

      function onAbort() {{
        if (ceremonyId) {{
          const cancelObj = objCreate(null);
          cancelObj.ceremonyId = ceremonyId;
          rpcCall("/__neoweb_webauthn_rpc__/cancel", cancelObj).catch(() => {{}});
        }}
        finishReject(makeErr("AbortError", "WebAuthn operation aborted by AbortSignal"));
      }}

      if (signal) {{
        signal.addEventListener("abort", onAbort, {{ once: true }});
      }}

      rpcCall("/__neoweb_webauthn_rpc__/start", startPayload)
        .then((startRes) => {{
          if (settled) return;
          ceremonyId = startRes && startRes.ceremony_id;
          if (!ceremonyId) {{
            finishReject(makeErr("UnknownError", "Missing ceremony_id"));
            return;
          }}
          if (signal && signal.aborted) {{
            onAbort();
            return;
          }}

          const poll = () => {{
            if (settled) return;
            const pollObj = objCreate(null);
            pollObj.ceremonyId = ceremonyId;
            rpcCall("/__neoweb_webauthn_rpc__/poll", pollObj)
              .then((res) => {{
                if (settled) return;
                if (res.status === "pending") {{
                  timerId = setTimeoutFn(poll, 50);
                }} else if (res.status === "resolved") {{
                  finishResolve(transformCred(res.credential));
                }} else {{
                  finishReject(makeErr(res.error || "NotAllowedError", res.message || "WebAuthn failed"));
                }}
              }})
              .catch((err) => finishReject(err));
          }};
          timerId = setTimeoutFn(poll, 50);
        }})
        .catch((err) => finishReject(err));
    }});
  }}

  function buildCredentialObject(raw, isCreate) {{
    const resp = objCreate(null);
    resp.clientDataJSON = fromBase64Url(raw.response.clientDataJSON);
    if (isCreate) {{
      resp.attestationObject = fromBase64Url(raw.response.attestationObject);
      resp.getTransports = () => ["usb"];
    }} else {{
      resp.authenticatorData = fromBase64Url(raw.response.authenticatorData);
      resp.signature = fromBase64Url(raw.response.signature);
      resp.userHandle = raw.response.userHandle ? fromBase64Url(raw.response.userHandle) : null;
    }}
    const cred = {{
      id: raw.id,
      rawId: fromBase64Url(raw.rawId),
      type: "public-key",
      authenticatorAttachment: "cross-platform",
      response: resp,
      getClientExtensionResults: () => ({{}})
    }};
    return cred;
  }}

  const credentialsApi = {{
    create(options) {{
      if (!options || !options.publicKey) {{
        return PromiseCtor.reject(makeErr("NotSupportedError", "Only publicKey credentials are supported"));
      }}
      const pk = options.publicKey;
      const payload = objCreate(null);
      payload.op = "create";
      payload.challenge = toBase64Url(pk.challenge);
      const rp = objCreate(null);
      if (pk.rp && pk.rp.id !== undefined) rp.id = pk.rp.id;
      if (pk.rp && pk.rp.name !== undefined) rp.name = pk.rp.name;
      payload.rp = rp;
      const user = objCreate(null);
      user.id = toBase64Url(pk.user.id);
      if (pk.user && pk.user.name !== undefined) user.name = pk.user.name;
      if (pk.user && pk.user.displayName !== undefined) user.displayName = pk.user.displayName;
      payload.user = user;
      payload.pubKeyCredParams = ArrayIsArray(pk.pubKeyCredParams) ? pk.pubKeyCredParams.slice() : [];
      payload.excludeCredentials = mapDescriptors(pk.excludeCredentials);
      if (pk.authenticatorSelection) payload.authenticatorSelection = pk.authenticatorSelection;
      if (typeof pk.timeout === "number") payload.timeout = pk.timeout;
      return runCeremony(payload, options.signal, (raw) => buildCredentialObject(raw, true));
    }},
    get(options) {{
      if (!options || !options.publicKey) {{
        return PromiseCtor.reject(makeErr("NotSupportedError", "Only publicKey credentials are supported"));
      }}
      const pk = options.publicKey;
      const payload = objCreate(null);
      payload.op = "get";
      payload.challenge = toBase64Url(pk.challenge);
      if (pk.rpId !== undefined) payload.rpId = pk.rpId;
      payload.allowCredentials = mapDescriptors(pk.allowCredentials);
      if (pk.userVerification !== undefined) payload.userVerification = pk.userVerification;
      if (typeof pk.timeout === "number") payload.timeout = pk.timeout;
      return runCeremony(payload, options.signal, (raw) => buildCredentialObject(raw, false));
    }}
  }};

  if (typeof navigator !== "undefined") {{
    try {{
      defineProp(navigator, "credentials", {{
        value: credentialsApi,
        configurable: true,
        enumerable: true
      }});
    }} catch (_e) {{
      // Fallback if navigator.credentials is non-configurable in this environment
    }}
  }}
}})();"#,
        token_json = token_json
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_eligible_origins_and_rp_id_validation() {
        // Valid HTTPS and localhost origins
        assert_eq!(
            canonical_eligible_origin("https://app.example.com:8443/login").as_deref(),
            Some("https://app.example.com:8443")
        );
        assert_eq!(
            canonical_eligible_origin("http://localhost:3000/auth").as_deref(),
            Some("http://localhost:3000")
        );
        assert_eq!(
            canonical_eligible_origin("http://127.0.0.1:8080/").as_deref(),
            Some("http://127.0.0.1:8080")
        );

        // Rejected origins
        assert!(canonical_eligible_origin("http://example.com").is_none());
        assert!(canonical_eligible_origin("about:blank").is_none());
        assert!(canonical_eligible_origin("file:///tmp/test.html").is_none());
        assert!(canonical_eligible_origin("null").is_none());

        // Valid rpId: exact, parent registrable domain, localhost, punycode IDN
        assert_eq!(
            validate_origin_and_rp_id("https://login.example.com", Some("example.com")).unwrap(),
            ("https://login.example.com".to_string(), "example.com".to_string())
        );
        assert_eq!(
            validate_origin_and_rp_id("https://login.example.com", None).unwrap(),
            (
                "https://login.example.com".to_string(),
                "login.example.com".to_string()
            )
        );
        assert_eq!(
            validate_origin_and_rp_id("http://localhost:3000", Some("localhost")).unwrap(),
            ("http://localhost:3000".to_string(), "localhost".to_string())
        );
        assert_eq!(
            validate_origin_and_rp_id("https://bücher.example.com", Some("xn--bcher-kva.example.com"))
                .unwrap(),
            (
                "https://xn--bcher-kva.example.com".to_string(),
                "xn--bcher-kva.example.com".to_string()
            )
        );

        // Rejected rpIds: bare public suffixes, trailing dot, IP literals, cross-origin
        assert!(validate_origin_and_rp_id("https://example.com", Some("com")).is_err());
        assert!(validate_origin_and_rp_id("https://example.co.uk", Some("co.uk")).is_err());
        assert!(validate_origin_and_rp_id("https://foo.github.io", Some("github.io")).is_err());
        assert!(validate_origin_and_rp_id("https://example.com", Some("example.com.")).is_err());
        assert!(validate_origin_and_rp_id("https://example.com", Some("127.0.0.1")).is_err());
        assert!(validate_origin_and_rp_id("https://example.com", Some("[::1]")).is_err());
        assert!(validate_origin_and_rp_id("http://127.0.0.1:8080", None).is_err());
        assert!(validate_origin_and_rp_id("https://evil.com", Some("example.com")).is_err());
    }

    #[test]
    fn test_authoritative_client_data_and_polyfill_isolation() {
        let (bytes, hash) =
            build_client_data(ClientDataType::Create, "AQID", "https://example.com").unwrap();
        let parsed: CollectedClientData = serde_json::from_slice(&bytes).unwrap();
        assert_eq!(parsed.kind, "webauthn.create");
        assert_eq!(parsed.challenge, "AQID");
        assert_eq!(parsed.origin, "https://example.com");
        assert!(!parsed.cross_origin);
        assert_eq!(hash.len(), 32);

        let script = build_webauthn_polyfill_script("secret-nav-token-123");
        assert!(script.contains("window !== window.top"));
        assert!(script.contains("Object.defineProperty"));
        assert!(script.contains("Object.create(null)") || script.contains("objCreate(null)"));
        assert!(script.contains("Headers.prototype.set"));
        assert!(script.contains("Response.prototype.text"));
        assert!(script.contains("TextEncoder.prototype.encode"));
        assert!(script.contains("Function.prototype.call"));
        assert!(!script.contains("window.__neoweb_webauthn"));
    }

    #[test]
    fn test_handle_rpc_poll_rejects_mismatched_webview_id_with_403() {
        let coord = WebAuthnCoordinator::with_default_backend();
        coord.set_active_tab(Some("tab-1"));
        let tok1 = coord
            .issue_token_for_url("tab-1", "https://example.com")
            .unwrap();
        let tok2 = coord
            .issue_token_for_url("tab-2", "https://example.com")
            .unwrap();

        let start_payload = URL_SAFE_NO_PAD.encode(
            br#"{"op":"get","challenge":"AQID","rpId":"example.com"}"#,
        );
        let (status, body) = coord.handle_rpc_request(
            "tab-1",
            RPC_START_PATH,
            &Method::POST,
            true,
            Some("https://example.com"),
            Some(&tok1),
            Some(start_payload.as_bytes()),
        );
        assert_eq!(status, 200, "start_ceremony failed: {body}");
        let start_json: Value = serde_json::from_str(&body).unwrap();
        let ceremony_id = start_json["ceremony_id"].as_str().unwrap();

        let poll_payload =
            URL_SAFE_NO_PAD.encode(format!(r#"{{"ceremonyId":"{ceremony_id}"}}"#).as_bytes());
        let (poll_status, poll_body) = coord.handle_rpc_request(
            "tab-2",
            RPC_POLL_PATH,
            &Method::POST,
            true,
            Some("https://example.com"),
            Some(&tok2),
            Some(poll_payload.as_bytes()),
        );
        assert_eq!(poll_status, 403, "Expected 403 for mismatched webview_id: {poll_body}");
    }
}

