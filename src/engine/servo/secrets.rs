//! Shared pure-Rust `org.freedesktop.secrets` D-Bus Secret Service client.
//!
//! Used by both WebAuthn Driver C (`webauthn_drivers.rs`) and Formfiller (`formfiller.rs`).
//! Never falls back to plaintext secret storage on disk when Secret Service is unavailable.

use std::collections::HashMap;
use std::fmt;

use aes::Aes128;
use cipher::block_padding::Pkcs7;
use cipher::{BlockDecryptMut, BlockEncryptMut, KeyIvInit};
use hkdf::Hkdf;
use num_bigint::BigUint;
use sha2::Sha256;
use zeroize::Zeroizing;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SecretStoreError {
    Unavailable(String),
    Locked(String),
    Io(String),
    NotFound,
}

impl fmt::Display for SecretStoreError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Unavailable(msg) => write!(f, "Secret Service unavailable: {msg}"),
            Self::Locked(msg) => write!(f, "Secret item/collection locked: {msg}"),
            Self::Io(msg) => write!(f, "Secret Service I/O error: {msg}"),
            Self::NotFound => write!(f, "Secret item not found"),
        }
    }
}

impl std::error::Error for SecretStoreError {}

/// RFC 2409 Section 6.2 Second Oakley Group (1024-bit MODP Group 2) prime `p`,
/// mandated by the `org.freedesktop.secrets` `dh-ietf1024-sha256-aes128-cbc-pkcs7` algorithm.
const DH_GROUP2_PRIME_HEX: &[u8] = b"\
    FFFFFFFFFFFFFFFFC90FDAA22168C234C4C6628B80DC1CD1\
    29024E088A67CC74020BBEA63B139B22514A08798E3404DD\
    EF9519B3CD3A431B302B0A6DF25F14374FE1356D6D51C245\
    E485B576625E7EC6F44C42E9A637ED6B0BFF5CB6F406B7ED\
    EE386BFB5A899FA5AE9F24117C4B1FE649286651ECE65381\
    FFFFFFFFFFFFFFFF";

fn dh_group2_prime() -> BigUint {
    BigUint::parse_bytes(DH_GROUP2_PRIME_HEX, 16).expect("valid RFC 2409 MODP Group 2 prime")
}

/// Ephemeral Diffie-Hellman keypair for `dh-ietf1024-sha256-aes128-cbc-pkcs7`.
struct DhKeyPair {
    private_bytes: Zeroizing<[u8; 128]>,
    public_bytes: Vec<u8>,
}

impl DhKeyPair {
    fn generate() -> Result<Self, SecretStoreError> {
        let mut private_bytes = Zeroizing::new([0u8; 128]);
        getrandom::getrandom(&mut *private_bytes)
            .map_err(|e| SecretStoreError::Io(format!("CSPRNG failure: {e}")))?;
        Ok(Self::from_private_bytes(private_bytes))
    }

    fn from_private_bytes(private_bytes: Zeroizing<[u8; 128]>) -> Self {
        let p = dh_group2_prime();
        let priv_int = BigUint::from_bytes_be(&*private_bytes);
        let pub_int = BigUint::from(2u32).modpow(&priv_int, &p);
        let public_bytes = pub_int.to_bytes_be();
        Self {
            private_bytes,
            public_bytes,
        }
    }

    fn derive_aes128_key(&self, peer_pub_bytes: &[u8]) -> Result<Zeroizing<[u8; 16]>, SecretStoreError> {
        if peer_pub_bytes.is_empty() {
            return Err(SecretStoreError::Unavailable(
                "Secret Service DH peer public key is empty".to_string(),
            ));
        }
        let p = dh_group2_prime();
        let peer_pub = BigUint::from_bytes_be(peer_pub_bytes);
        let one = BigUint::from(1u32);
        let p_minus_one = &p - &one;
        if peer_pub <= one || peer_pub >= p_minus_one {
            return Err(SecretStoreError::Unavailable(
                "Secret Service DH peer public key out of valid subgroup range".to_string(),
            ));
        }

        let priv_int = BigUint::from_bytes_be(&*self.private_bytes);
        let shared_int = peer_pub.modpow(&priv_int, &p);
        let raw_shared = Zeroizing::new(shared_int.to_bytes_be());

        // Per org.freedesktop.secrets spec: 1024-bit (128-byte) big-endian integer, left-padded with 0x00.
        let mut shared_padded = Zeroizing::new(vec![0u8; 128]);
        let copy_len = raw_shared.len().min(128);
        let dst_offset = 128 - copy_len;
        let src_offset = raw_shared.len() - copy_len;
        shared_padded[dst_offset..].copy_from_slice(&raw_shared[src_offset..]);

        let mut aes_key = Zeroizing::new([0u8; 16]);
        Hkdf::<Sha256>::new(None, &shared_padded)
            .expand(&[], &mut *aes_key)
            .map_err(|e| SecretStoreError::Io(format!("HKDF-SHA256 expand failed: {e}")))?;
        Ok(aes_key)
    }
}

/// Negotiated `dh-ietf1024-sha256-aes128-cbc-pkcs7` session state.
struct SecretSession {
    path: zbus::zvariant::OwnedObjectPath,
    aes_key: Zeroizing<[u8; 16]>,
}

impl SecretSession {
    fn encrypt(&self, plaintext: &[u8]) -> Result<(Vec<u8>, Vec<u8>), SecretStoreError> {
        let mut iv = [0u8; 16];
        getrandom::getrandom(&mut iv)
            .map_err(|e| SecretStoreError::Io(format!("CSPRNG failure for AES IV: {e}")))?;
        let encryptor = cbc::Encryptor::<Aes128>::new(&(*self.aes_key).into(), &iv.into());
        let ciphertext = encryptor.encrypt_padded_vec_mut::<Pkcs7>(plaintext);
        Ok((iv.to_vec(), ciphertext))
    }

    fn decrypt(&self, iv: &[u8], ciphertext: &[u8]) -> Result<Zeroizing<Vec<u8>>, SecretStoreError> {
        if iv.len() != 16 {
            return Err(SecretStoreError::Io(format!(
                "Invalid AES-128-CBC IV length: {} (expected 16)",
                iv.len()
            )));
        }
        let decryptor = cbc::Decryptor::<Aes128>::new_from_slices(&*self.aes_key, iv)
            .map_err(|e| SecretStoreError::Io(format!("AES-128-CBC init failed: {e}")))?;
        let plaintext = decryptor
            .decrypt_padded_vec_mut::<Pkcs7>(ciphertext)
            .map_err(|e| SecretStoreError::Io(format!("AES-128-CBC PKCS#7 decrypt failed: {e}")))?;
        Ok(Zeroizing::new(plaintext))
    }
}

/// Pure-Rust `zbus` client for `org.freedesktop.secrets`.
pub struct DbusSecretServiceClient;

impl DbusSecretServiceClient {
    const DEST: &'static str = "org.freedesktop.secrets";
    const SERVICE_PATH: &'static str = "/org/freedesktop/secrets";
    const SERVICE_IFACE: &'static str = "org.freedesktop.Secret.Service";
    const COLLECTION_PATH: &'static str = "/org/freedesktop/secrets/aliases/default";
    const COLLECTION_IFACE: &'static str = "org.freedesktop.Secret.Collection";
    const ITEM_IFACE: &'static str = "org.freedesktop.Secret.Item";
    const PROMPT_IFACE: &'static str = "org.freedesktop.Secret.Prompt";
    const DH_ALGORITHM: &'static str = "dh-ietf1024-sha256-aes128-cbc-pkcs7";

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
    ) -> Result<SecretSession, SecretStoreError> {
        let proxy = zbus::blocking::Proxy::new(
            conn,
            Self::DEST,
            Self::SERVICE_PATH,
            Self::SERVICE_IFACE,
        )
        .map_err(|e| SecretStoreError::Unavailable(e.to_string()))?;

        let keypair = DhKeyPair::generate()?;
        let (out, session_path): (zbus::zvariant::OwnedValue, zbus::zvariant::OwnedObjectPath) =
            proxy
                .call(
                    "OpenSession",
                    &(
                        Self::DH_ALGORITHM,
                        zbus::zvariant::Value::from(keypair.public_bytes.clone()),
                    ),
                )
                .map_err(|e| {
                    SecretStoreError::Unavailable(format!(
                        "Secret Service DH session negotiation failed: {e}"
                    ))
                })?;

        let peer_pub_bytes = Vec::<u8>::try_from(out).map_err(|e| {
            SecretStoreError::Unavailable(format!(
                "Invalid Secret Service DH peer public key payload: {e}"
            ))
        })?;
        let aes_key = keypair.derive_aes128_key(&peer_pub_bytes)?;
        Ok(SecretSession {
            path: session_path,
            aes_key,
        })
    }

    fn resolve_prompt(
        conn: &zbus::blocking::Connection,
        prompt_path: &zbus::zvariant::OwnedObjectPath,
    ) -> Result<(), SecretStoreError> {
        if prompt_path.as_str() == "/" {
            return Ok(());
        }
        let prompt_proxy = zbus::blocking::Proxy::new(
            conn,
            Self::DEST,
            prompt_path.as_str(),
            Self::PROMPT_IFACE,
        )
        .map_err(|e| SecretStoreError::Io(format!("Failed to bind prompt proxy: {e}")))?;

        let mut completed = prompt_proxy
            .receive_signal("Completed")
            .map_err(|e| SecretStoreError::Io(format!("Failed to subscribe to prompt signal: {e}")))?;

        prompt_proxy
            .call::<_, _, ()>("Prompt", &("",))
            .map_err(|e| SecretStoreError::Io(format!("Secret Service Prompt call failed: {e}")))?;

        let Some(msg) = completed.next() else {
            return Err(SecretStoreError::Io(
                "Secret Service prompt signal stream closed".to_string(),
            ));
        };
        let (dismissed, _result): (bool, zbus::zvariant::OwnedValue) = msg
            .body()
            .deserialize()
            .map_err(|e| SecretStoreError::Io(format!("Invalid Prompt.Completed body: {e}")))?;
        if dismissed {
            return Err(SecretStoreError::Locked(
                "Secret Service prompt dismissed by user".to_string(),
            ));
        }
        Ok(())
    }

    fn ensure_default_collection_unlocked(
        conn: &zbus::blocking::Connection,
    ) -> Result<(), SecretStoreError> {
        if let Ok(collection) = zbus::blocking::Proxy::new(
            conn,
            Self::DEST,
            Self::COLLECTION_PATH,
            Self::COLLECTION_IFACE,
        ) && let Ok(true) = collection.get_property::<bool>("Locked")
        {
            return Err(SecretStoreError::Locked(
                "Default Secret Service collection is locked".to_string(),
            ));
        }
        Ok(())
    }

    /// Search unlocked items matching `attrs` and return their decrypted secret byte payloads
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

        let (unlocked, locked): (
            Vec<zbus::zvariant::OwnedObjectPath>,
            Vec<zbus::zvariant::OwnedObjectPath>,
        ) = service
            .call("SearchItems", &(attrs,))
            .map_err(|e| SecretStoreError::Io(e.to_string()))?;

        if !locked.is_empty() {
            return Err(SecretStoreError::Locked(format!(
                "{} matching Secret Service item(s) are locked",
                locked.len()
            )));
        }

        if unlocked.is_empty() {
            Self::ensure_default_collection_unlocked(&conn)?;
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
            .call("GetSecrets", &(unlocked, session.path.as_ref()))
            .map_err(|e| SecretStoreError::Io(e.to_string()))?;

        let mut out = Vec::with_capacity(secrets.len());
        for (_path, (_sess, params_iv, ciphertext, _content_type)) in secrets {
            let plaintext = session.decrypt(&params_iv, &ciphertext)?;
            out.push(plaintext);
        }
        Ok(out)
    }

    /// Create (or replace) an encrypted item in the default Secret Service collection.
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
        let (iv, ciphertext) = session.encrypt(secret_bytes)?;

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
            session.path.as_ref(),
            iv,
            ciphertext.as_slice(),
            content_type,
        );

        let (_item, prompt): (
            zbus::zvariant::OwnedObjectPath,
            zbus::zvariant::OwnedObjectPath,
        ) = collection
            .call("CreateItem", &(props, secret_tuple, replace))
            .map_err(|e| SecretStoreError::Io(e.to_string()))?;

        Self::resolve_prompt(&conn, &prompt)?;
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

        let (unlocked, locked): (
            Vec<zbus::zvariant::OwnedObjectPath>,
            Vec<zbus::zvariant::OwnedObjectPath>,
        ) = service
            .call("SearchItems", &(attrs,))
            .map_err(|e| SecretStoreError::Io(e.to_string()))?;

        if unlocked.is_empty() && !locked.is_empty() {
            return Err(SecretStoreError::Locked(format!(
                "{} matching Secret Service item(s) are locked",
                locked.len()
            )));
        }

        let mut deleted = 0usize;
        for path in unlocked {
            let item_proxy = zbus::blocking::Proxy::new(
                &conn,
                Self::DEST,
                path.as_str(),
                Self::ITEM_IFACE,
            )
            .map_err(|e| SecretStoreError::Io(e.to_string()))?;
            let prompt: zbus::zvariant::OwnedObjectPath = item_proxy
                .call("Delete", &())
                .map_err(|e| SecretStoreError::Io(e.to_string()))?;
            Self::resolve_prompt(&conn, &prompt)?;
            deleted += 1;
        }
        Ok(deleted)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_dh_key_exchange_hkdf_and_aes_cbc_pkcs7_round_trip() {
        let client = DhKeyPair::generate().expect("client DH keypair");
        let server = DhKeyPair::generate().expect("server DH keypair");

        let client_aes = client
            .derive_aes128_key(&server.public_bytes)
            .expect("client shared key");
        let server_aes = server
            .derive_aes128_key(&client.public_bytes)
            .expect("server shared key");
        assert_eq!(*client_aes, *server_aes);

        let session_path: zbus::zvariant::OwnedObjectPath =
            "/org/freedesktop/secrets/session/s1"
                .try_into()
                .expect("valid object path");
        let client_session = SecretSession {
            path: session_path.clone(),
            aes_key: client_aes,
        };
        let server_session = SecretSession {
            path: session_path,
            aes_key: server_aes,
        };

        let payloads: &[&[u8]] = &[
            b"",
            b"a",
            b"15-byte-secret!",
            b"exact-16-bytes!!",
            b"17-byte-secret!!x",
            br#"{"username":"alice","password":"hunter2!@#$%^&*()"}"#,
        ];

        for payload in payloads {
            let (iv1, ct1) = client_session.encrypt(payload).expect("encrypt 1");
            let (iv2, ct2) = client_session.encrypt(payload).expect("encrypt 2");
            assert_eq!(iv1.len(), 16);
            assert_eq!(iv2.len(), 16);
            assert_ne!(iv1, iv2);
            assert_ne!(ct1, ct2);

            let pt = server_session
                .decrypt(&iv1, &ct1)
                .expect("decrypt with matching session key");
            assert_eq!(pt.as_slice(), *payload);
        }
    }

    #[test]
    fn test_dh_rejects_invalid_peer_keys_and_aes_rejects_wrong_key_or_iv() {
        let client = DhKeyPair::generate().expect("client DH keypair");
        let p = dh_group2_prime();
        let p_minus_one = (&p - BigUint::from(1u32)).to_bytes_be();

        for bad_peer in [
            Vec::new(),
            vec![0u8],
            vec![1u8],
            p_minus_one,
            p.to_bytes_be(),
        ] {
            let err = client.derive_aes128_key(&bad_peer).unwrap_err();
            assert!(matches!(err, SecretStoreError::Unavailable(_)));
        }

        let session = SecretSession {
            path: "/org/freedesktop/secrets/session/s2"
                .try_into()
                .expect("valid object path"),
            aes_key: Zeroizing::new([0x42; 16]),
        };
        let (iv, ct) = session.encrypt(b"top-secret").expect("encrypt");

        // Wrong IV length must fail
        assert!(matches!(
            session.decrypt(&[0u8; 8], &ct),
            Err(SecretStoreError::Io(_))
        ));

        // Wrong key must fail PKCS#7 unpadding / decryption
        let wrong_session = SecretSession {
            path: session.path.clone(),
            aes_key: Zeroizing::new([0x99; 16]),
        };
        assert!(matches!(
            wrong_session.decrypt(&iv, &ct),
            Err(SecretStoreError::Io(_))
        ));
    }
}
