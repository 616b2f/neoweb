//! Servo WebEngine backend embedding the Servo browser engine.

pub mod dampening;
pub mod delegate;
pub mod engine;
pub mod formfiller;
pub mod hints;
pub mod host;
pub mod polyfills;
pub mod search;
pub mod secrets;
pub mod webauthn;
pub mod webauthn_drivers;
pub mod webdriver;

#[cfg(test)]
mod tests;

pub use dampening::{JsLogDampener, SharedJsLogDampener};
pub use delegate::{NeowebGeolocationDelegate, ServoTabDelegate, ServoTabState};
pub use engine::{ServoEngine, ServoWebPage};
pub use host::{
    ServoEventLoopWaker, ServoHost, register_servo_waker, set_process_mode, set_unminify_js,
    shutdown_servo,
};
pub use polyfills::{COMPAT_POLYFILL_SCRIPT, default_compat_script, default_compat_user_script};
pub use webdriver::{
    DEFAULT_REMOTE_DEBUGGING_PORT, DEFAULT_WEBDRIVER_PORT, ELEMENT_KEY, ServoWebDriverClient,
    WebDriverAppRequest, WebDriverBiDiClient, WebDriverBridgeMessage, WebDriverCookie,
    WebDriverErrorResponse, WebDriverServer, WebDriverTestHarness, register_webdriver_bridge,
};
