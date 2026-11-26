//! Shared pure-Rust `org.freedesktop.secrets` D-Bus Secret Service client.
//!
//! Used by both WebAuthn Driver C (`webauthn_drivers.rs`) and Formfiller (`formfiller.rs`).
//! Never falls back to plaintext secret storage on disk when Secret Service is unavailable.

use std::collections::HashMap;
use std::fmt;
use zeroize::Zeroizing;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SecretStoreError {
    Unavailable(String),
    Io(String),
    NotFound,
}

impl fmt::Display for SecretStoreError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Unavailable(msg) => write!(f, "Secret Service unavailable: {msg}"),
            Self::Io(msg) => write!(f, "Secret Service I/O error: {msg}"),
            Self::NotFound => write!(f, "Secret item not found"),
        }
    }
}

impl std::error::Error for SecretStoreError {}

/// Pure-Rust `zbus` client for `org.freedesktop.secrets`.
pub struct DbusSecretServiceClient;

impl DbusSecretServiceClient {
    const DEST: &'static str = "org.freedesktop.secrets";
    const SERVICE_PATH: &'static str = "/org/freedesktop/secrets";
    const SERVICE_IFACE: &'static str = "org.freedesktop.Secret.Service";
    const COLLECTION_PATH: &'static str = "/org/freedesktop/secrets/aliases/default";
    const COLLECTION_IFACE: &'static str = "org.freedesktop.Secret.Collection";
    const ITEM_IFACE: &'static str = "org.freedesktop.Secret.Item";

    /// Check whether `org.freedesktop.secrets` is currently owned on the session bus.
    pub fn is_available() -> bool {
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
        dbus_proxy
            .call::<_, _, bool>("NameHasOwner", &(Self::DEST,))
            .unwrap_or(false)
    }

    fn open_session(
        conn: &zbus::blocking::Connection,
    ) -> Result<zbus::zvariant::OwnedObjectPath, SecretStoreError> {
        let proxy = zbus::blocking::Proxy::new(
            conn,
            Self::DEST,
            Self::SERVICE_PATH,
            Self::SERVICE_IFACE,
        )
        .map_err(|e| SecretStoreError::Unavailable(e.to_string()))?;

        let (_out, session): (zbus::zvariant::OwnedValue, zbus::zvariant::OwnedObjectPath) = proxy
            .call("OpenSession", &("plain", zbus::zvariant::Value::from("")))
            .map_err(|e| SecretStoreError::Unavailable(format!("Secret Service unavailable: {e}")))?;
        Ok(session)
    }

    /// Search unlocked items matching `attrs` and return their raw secret byte payloads
    /// wrapped in `Zeroizing<Vec<u8>>`.
    pub fn search_items(
        attrs: HashMap<&str, &str>,
    ) -> Result<Vec<Zeroizing<Vec<u8>>>, SecretStoreError> {
        let conn = zbus::blocking::Connection::session()
            .map_err(|e| SecretStoreError::Unavailable(e.to_string()))?;
        let session = Self::open_session(&conn)?;
        let service = zbus::blocking::Proxy::new(
            &conn,
            Self::DEST,
            Self::SERVICE_PATH,
            Self::SERVICE_IFACE,
        )
        .map_err(|e| SecretStoreError::Unavailable(e.to_string()))?;

        let (unlocked, _locked): (
            Vec<zbus::zvariant::OwnedObjectPath>,
            Vec<zbus::zvariant::OwnedObjectPath>,
        ) = service
            .call("SearchItems", &(attrs,))
            .map_err(|e| SecretStoreError::Io(e.to_string()))?;

        if unlocked.is_empty() {
            return Ok(Vec::new());
        }

        let secrets: HashMap<
            zbus::zvariant::OwnedObjectPath,
            (
                zbus::zvariant::OwnedObjectPath,
                Vec<u8>,
                Vec<u8>,
                String,
            ),
        > = service
            .call("GetSecrets", &(unlocked, session))
            .map_err(|e| SecretStoreError::Io(e.to_string()))?;

        let mut out = Vec::with_capacity(secrets.len());
        for (_path, (_sess, _params, value_bytes, _content_type)) in secrets {
            out.push(Zeroizing::new(value_bytes));
        }
        Ok(out)
    }

    /// Create (or replace) an item in the default Secret Service collection.
    pub fn create_item(
        label: &str,
        attrs: HashMap<&str, &str>,
        secret_bytes: &[u8],
        content_type: &str,
        replace: bool,
    ) -> Result<(), SecretStoreError> {
        let conn = zbus::blocking::Connection::session()
            .map_err(|e| SecretStoreError::Unavailable(e.to_string()))?;
        let session = Self::open_session(&conn)?;
        let collection = zbus::blocking::Proxy::new(
            &conn,
            Self::DEST,
            Self::COLLECTION_PATH,
            Self::COLLECTION_IFACE,
        )
        .map_err(|e| SecretStoreError::Unavailable(e.to_string()))?;

        let mut props: HashMap<&str, zbus::zvariant::Value<'_>> = HashMap::new();
        props.insert(
            "org.freedesktop.Secret.Item.Label",
            zbus::zvariant::Value::from(label),
        );
        props.insert(
            "org.freedesktop.Secret.Item.Attributes",
            zbus::zvariant::Value::from(attrs),
        );

        let secret_tuple = (
            session.as_ref(),
            Vec::<u8>::new(),
            secret_bytes,
            content_type,
        );

        let (_item, _prompt): (
            zbus::zvariant::OwnedObjectPath,
            zbus::zvariant::OwnedObjectPath,
        ) = collection
            .call("CreateItem", &(props, secret_tuple, replace))
            .map_err(|e| SecretStoreError::Io(e.to_string()))?;

        Ok(())
    }

    /// Delete unlocked items matching `attrs`, returning the number of deleted items.
    pub fn delete_items(attrs: HashMap<&str, &str>) -> Result<usize, SecretStoreError> {
        let conn = zbus::blocking::Connection::session()
            .map_err(|e| SecretStoreError::Unavailable(e.to_string()))?;
        let service = zbus::blocking::Proxy::new(
            &conn,
            Self::DEST,
            Self::SERVICE_PATH,
            Self::SERVICE_IFACE,
        )
        .map_err(|e| SecretStoreError::Unavailable(e.to_string()))?;

        let (unlocked, _locked): (
            Vec<zbus::zvariant::OwnedObjectPath>,
            Vec<zbus::zvariant::OwnedObjectPath>,
        ) = service
            .call("SearchItems", &(attrs,))
            .map_err(|e| SecretStoreError::Io(e.to_string()))?;

        let mut deleted = 0usize;
        for path in unlocked {
            let item_proxy = zbus::blocking::Proxy::new(
                &conn,
                Self::DEST,
                path.as_str(),
                Self::ITEM_IFACE,
            )
            .map_err(|e| SecretStoreError::Io(e.to_string()))?;
            let _prompt: zbus::zvariant::OwnedObjectPath = item_proxy
                .call("Delete", &())
                .map_err(|e| SecretStoreError::Io(e.to_string()))?;
            deleted += 1;
        }
        Ok(deleted)
    }
}
