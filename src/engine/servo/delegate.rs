//! Servo WebView delegate and per-tab navigation state.

use crate::engine::servo::dampening::SharedJsLogDampener;
use crate::engine::servo::webauthn::WebAuthnCoordinator;
use servo::{
    EmbedderControl, EmbedderControlId, GeolocationDelegate, GeolocationError,
    GeolocationPositionData, GeolocationWatchId, LoadStatus, NavigationRequest, PositionRequest,
    PositionWatch, SimpleDialog, WebResourceLoad, WebView, WebViewDelegate,
};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use tracing::{error, warn};

#[derive(Default)]
pub struct ServoTabState {
    pub pending_url: Option<String>,
    pub pending_title: Option<String>,
    pub pending_status: Option<LoadStatus>,
    pub needs_webauthn_reinject: bool,
    pub pending_favicon: Option<crate::engine::Favicon>,
    pub favicon_generation: u64,
    pub has_custom_favicon: bool,
    pub has_dom_favicon: bool,
    pub pending_form_active: Option<bool>,
    pub pending_downloads: Vec<(String, Option<String>)>,
    pub pending_dialog: Option<(u64, EmbedderControlId, SimpleDialog)>,
    pub hide_control_id: Option<EmbedderControlId>,
    pub crashed: bool,
    pub pending_history: Option<(Vec<url::Url>, usize)>,
    pub completed_traversals: Vec<servo::TraversalId>,
}

pub struct ServoTabDelegate {
    pub state: Arc<Mutex<ServoTabState>>,
    pub needs_paint: Arc<AtomicBool>,
    pub dampener: SharedJsLogDampener,
    pub webauthn: Arc<WebAuthnCoordinator>,
}

impl ServoTabDelegate {
    /// Creates a new `ServoTabDelegate` with a default JavaScript exception dampener.
    pub fn new(state: Arc<Mutex<ServoTabState>>, needs_paint: Arc<AtomicBool>) -> Self {
        Self {
            state,
            needs_paint,
            dampener: crate::engine::servo::dampening::JsLogDampener::new_shared(),
            webauthn: WebAuthnCoordinator::global(),
        }
    }

    /// Creates a `ServoTabDelegate` using a specific shared exception dampener.
    pub fn with_dampener(
        state: Arc<Mutex<ServoTabState>>,
        needs_paint: Arc<AtomicBool>,
        dampener: SharedJsLogDampener,
    ) -> Self {
        Self {
            state,
            needs_paint,
            dampener,
            webauthn: WebAuthnCoordinator::global(),
        }
    }

    /// Creates a `ServoTabDelegate` with an explicit WebAuthn coordinator.
    pub fn with_webauthn(
        state: Arc<Mutex<ServoTabState>>,
        needs_paint: Arc<AtomicBool>,
        webauthn: Arc<WebAuthnCoordinator>,
    ) -> Self {
        Self {
            state,
            needs_paint,
            dampener: crate::engine::servo::dampening::JsLogDampener::new_shared(),
            webauthn,
        }
    }
}

impl WebViewDelegate for ServoTabDelegate {
    fn notify_url_changed(&self, webview: WebView, url: url::Url) {
        self.webauthn
            .invalidate_navigation(&webview.id().to_string());
        if let Ok(mut state) = self.state.lock() {
            state.needs_webauthn_reinject = true;
            state.pending_url = Some(url.to_string());
        }
    }

    fn notify_page_title_changed(&self, _webview: WebView, title: Option<String>) {
        if let Ok(mut state) = self.state.lock() {
            state.pending_title = title;
        }
    }

    fn notify_load_status_changed(&self, webview: WebView, status: LoadStatus) {
        let is_started = matches!(status, LoadStatus::Started);
        if is_started {
            self.webauthn
                .invalidate_navigation(&webview.id().to_string());
        }
        if let Ok(mut state) = self.state.lock() {
            if is_started {
                state.needs_webauthn_reinject = true;
            }
            state.pending_status = Some(status);
        }
        if matches!(status, LoadStatus::Complete | LoadStatus::Stopped) {
            self.needs_paint.store(true, Ordering::SeqCst);
        }
    }

    fn notify_favicon_changed(&self, webview: WebView) {
        if let Some(img_ref) = webview.favicon()
            && let Some(fav) = crate::engine::icons::favicon_from_servo_image(&img_ref)
        {
            if let Ok(mut state) = self.state.lock()
                && !state.has_dom_favicon
            {
                state.pending_favicon = Some(fav);
                state.has_custom_favicon = true;
            }
            self.needs_paint.store(true, Ordering::SeqCst);
        }
    }

    fn notify_animating_changed(&self, _webview: WebView, animating: bool) {
        if animating {
            self.needs_paint.store(true, Ordering::SeqCst);
        }
    }

    fn notify_new_frame_ready(&self, _webview: WebView) {
        self.needs_paint.store(true, Ordering::SeqCst);
    }

    fn notify_crashed(&self, _webview: WebView, reason: String, _backtrace: Option<String>) {
        error!("Servo content process crashed: {}", reason);
        if let Ok(mut state) = self.state.lock() {
            state.crashed = true;
        }
    }

    fn notify_history_changed(&self, _webview: WebView, entries: Vec<url::Url>, current: usize) {
        if let Ok(mut state) = self.state.lock() {
            state.pending_history = Some((entries, current));
        }
        self.needs_paint.store(true, Ordering::SeqCst);
    }

    fn notify_traversal_complete(&self, _webview: WebView, traversal_id: servo::TraversalId) {
        if let Ok(mut state) = self.state.lock() {
            state.completed_traversals.push(traversal_id);
        }
        self.needs_paint.store(true, Ordering::SeqCst);
    }

    fn request_navigation(&self, _webview: WebView, navigation_request: NavigationRequest) {
        let scheme = navigation_request.url.scheme();
        if matches!(scheme, "http" | "https" | "about" | "data") {
            let url = navigation_request.url.clone();
            if crate::download::is_downloadable_url(&url) {
                let suggested = crate::download::suggest_filename_from_url(&url);
                tracing::info!(url = %url, suggested = %suggested, "Intercepted downloadable resource navigation");
                if let Ok(mut state) = self.state.lock() {
                    state
                        .pending_downloads
                        .push((url.to_string(), Some(suggested)));
                }
                navigation_request.deny();
                return;
            }
            navigation_request.allow();
        } else {
            warn!("Denying unsafe navigation scheme: {}", scheme);
            navigation_request.deny();
        }
    }

    fn show_embedder_control(&self, _webview: WebView, embedder_control: EmbedderControl) {
        let control_id = embedder_control.id();
        if let EmbedderControl::SimpleDialog(dialog) = embedder_control {
            static NEXT_DIALOG_ID: std::sync::atomic::AtomicU64 =
                std::sync::atomic::AtomicU64::new(1);
            let id = NEXT_DIALOG_ID.fetch_add(1, Ordering::Relaxed);
            if let Ok(mut state) = self.state.lock() {
                state.pending_dialog = Some((id, control_id, dialog));
            }
            self.needs_paint.store(true, Ordering::SeqCst);
        }
    }

    fn hide_embedder_control(&self, _webview: WebView, control_id: EmbedderControlId) {
        if let Ok(mut state) = self.state.lock() {
            state.hide_control_id = Some(control_id);
        }
        self.needs_paint.store(true, Ordering::SeqCst);
    }

    fn load_web_resource(&self, webview: WebView, load: WebResourceLoad) {
        let _ = crate::engine::servo::webauthn::handle_web_resource_load(
            &self.webauthn,
            webview.id(),
            load,
        );
    }

    fn show_console_message(&self, _webview: WebView, level: servo::ConsoleLogLevel, message: String) {
        if let Ok(mut dampener) = self.dampener.lock() {
            dampener.log_console_message(level, &message);
        }
    }
}

/// Privacy-default geolocation delegate that denies access unless coordinates are explicitly configured.
#[derive(Default, Debug, Clone)]
pub struct NeowebGeolocationDelegate {
    /// Optional user-configured coordinates `(latitude, longitude, accuracy_meters)`.
    pub configured_position: Option<(f64, f64, f64)>,
}

impl NeowebGeolocationDelegate {
    /// Creates a geolocation delegate reporting user-configured static coordinates.
    pub fn with_position(latitude: f64, longitude: f64, accuracy: f64) -> Self {
        Self {
            configured_position: Some((latitude, longitude, accuracy)),
        }
    }
}

impl GeolocationDelegate for NeowebGeolocationDelegate {
    fn request_position(&self, _webview: WebView, request: PositionRequest) {
        if let Some((lat, lon, acc)) = self.configured_position {
            request.success(GeolocationPositionData::new(lat, lon, acc));
        } else {
            request.failure(GeolocationError::permission_denied(
                "Geolocation access denied by default privacy policy",
            ));
        }
    }

    fn start_watch(&self, _webview: WebView, watch: PositionWatch) {
        if let Some((lat, lon, acc)) = self.configured_position {
            watch.update(GeolocationPositionData::new(lat, lon, acc));
        } else {
            watch.error(GeolocationError::permission_denied(
                "Geolocation access denied by default privacy policy",
            ));
        }
    }

    fn stop_watch(&self, _webview: WebView, _id: &GeolocationWatchId) {}
}
