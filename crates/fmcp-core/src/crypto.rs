//! Secret-key resolution, AES-256-GCM secret encryption, and argon2 passwords.
//!
//! Secrets at rest use AES-256-GCM with a fresh 12-byte nonce per encryption.
//! Legacy tokens are `v1:<nonce_b64>:<ct_b64>` (no additional authenticated
//! data). Contextual tokens from [`Crypto::encrypt_ctx`] are
//! `v2:<nonce_b64>:<ct_b64>` and bind the context string as AAD, so a token
//! sealed for one row/column cannot be transplanted to another. Passwords use
//! argon2id. Error messages never carry key material or plaintext.

use std::fs;
use std::io::Write;
use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};
use std::path::Path;

use aes_gcm::aead::OsRng as AeadOsRng;
use aes_gcm::aead::{Aead, KeyInit, Payload};
use aes_gcm::{Aes256Gcm, Nonce};
use argon2::Argon2;
use argon2::password_hash::{PasswordHash, PasswordHasher, PasswordVerifier, SaltString};
use base64::Engine as _;
use base64::engine::general_purpose::STANDARD as B64;
use base64::engine::general_purpose::URL_SAFE_NO_PAD as B64_URL;
use sha2::{Digest, Sha256};

use crate::config::SecretKeyValue;
use crate::error::FmcpError;

/// 256-bit AES-GCM cipher bound to a resolved secret key.
pub struct Crypto {
    cipher: Aes256Gcm,
    /// Decrypt-attempt counter for boot-cost fixtures. Compiled out of
    /// production builds (test seam under `test-fixtures`).
    #[cfg(any(test, feature = "test-fixtures"))]
    decrypts: std::sync::atomic::AtomicUsize,
}

impl std::fmt::Debug for Crypto {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Crypto")
            .field("cipher", &"[REDACTED]")
            .finish()
    }
}

impl Crypto {
    /// Build from a raw 32-byte key (tests, and callers that already decoded one).
    pub fn from_raw_key(key: [u8; 32]) -> Self {
        Self {
            cipher: Aes256Gcm::new_from_slice(&key).expect("32-byte key is valid for AES-256"),
            #[cfg(any(test, feature = "test-fixtures"))]
            decrypts: std::sync::atomic::AtomicUsize::new(0),
        }
    }

    /// Number of decrypt attempts made with this key (test seam; compiled
    /// out of production builds).
    #[cfg(any(test, feature = "test-fixtures"))]
    pub fn decrypt_count(&self) -> usize {
        self.decrypts.load(std::sync::atomic::Ordering::Relaxed)
    }

    /// Resolve the key: an explicit value (env or inline base64), an existing key
    /// file, or a freshly generated `data_dir/secret.key` with mode `0600`.
    ///
    /// A pre-existing key file with looser permissions is tightened to `0600`
    /// rather than rejected.
    pub fn resolve(value: Option<&SecretKeyValue>, data_dir: &Path) -> Result<Self, FmcpError> {
        match value {
            Some(SecretKeyValue::EnvWithValue(raw)) => Self::from_base64(raw),
            Some(SecretKeyValue::Env) => match std::env::var("FMCP_SECRET_KEY") {
                Ok(raw) => Self::from_base64(&raw),
                Err(_) => Err(FmcpError::Config(
                    "FMCP_SECRET_KEY is referenced but not set".into(),
                )),
            },
            Some(SecretKeyValue::File(path)) => Self::resolve_file(path),
            None => Self::resolve_file(&data_dir.join("secret.key")),
        }
    }

    /// Encrypt UTF-8 plaintext to `v1:<nonce_b64>:<ct_b64>` with a fresh nonce
    /// and no additional authenticated data (legacy compatibility).
    ///
    /// Test-fixture construction only: production writes must use
    /// [`Crypto::encrypt_ctx`] (v2, AAD-bound). This exists solely so tests
    /// can fabricate pre-AAD rows for the legacy re-seal migration; it is
    /// compiled out of production builds via the `test-fixtures` feature
    /// (enabled by dependent crates' dev-dependencies).
    #[cfg(any(test, feature = "test-fixtures"))]
    pub fn encrypt(&self, plaintext: &str) -> Result<String, FmcpError> {
        self.encrypt_with_aad(plaintext, "", "v1")
    }

    /// Encrypt with `context` bound as additional authenticated data, producing
    /// a `v2:<nonce_b64>:<ct_b64>` token. The context must identify the row and
    /// column (e.g. `mcp_server:{id}:auth_config`); decryption under any other
    /// context fails.
    pub fn encrypt_ctx(&self, plaintext: &str, context: &str) -> Result<String, FmcpError> {
        self.encrypt_with_aad(plaintext, context, "v2")
    }

    fn encrypt_with_aad(
        &self,
        plaintext: &str,
        aad: &str,
        version: &str,
    ) -> Result<String, FmcpError> {
        let nonce_bytes: [u8; 12] = rand::random();
        let nonce = Nonce::from_slice(&nonce_bytes);
        let ciphertext = self
            .cipher
            .encrypt(
                nonce,
                Payload {
                    msg: plaintext.as_bytes(),
                    aad: aad.as_bytes(),
                },
            )
            .map_err(|_| FmcpError::Crypto("encryption failed".into()))?;
        Ok(format!(
            "{version}:{}:{}",
            B64.encode(nonce_bytes),
            B64.encode(ciphertext)
        ))
    }

    /// Decrypt a legacy v1 token (empty context) or a contextual
    /// [`Crypto::decrypt_ctx`] token.
    pub fn decrypt(&self, token: &str) -> Result<String, FmcpError> {
        self.decrypt_ctx(token, "")
    }

    /// Decrypt a contextual token, verifying `context` as AAD.
    ///
    /// Contract: a `v2` token decrypts only under the exact context it was
    /// sealed with. A legacy `v1` token (no AAD) decrypts only when `context`
    /// is empty; with a non-empty context it is rejected, forcing call sites
    /// that pass a context to re-seal migrated values instead of silently
    /// accepting an unbound token.
    pub fn decrypt_ctx(&self, token: &str, context: &str) -> Result<String, FmcpError> {
        #[cfg(any(test, feature = "test-fixtures"))]
        self.decrypts
            .fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let mut parts = token.split(':');
        let (Some(version), Some(nonce_b64), Some(ct_b64), None) =
            (parts.next(), parts.next(), parts.next(), parts.next())
        else {
            return Err(FmcpError::Crypto("malformed secret token".into()));
        };
        if version != "v1" && version != "v2" {
            return Err(FmcpError::Crypto("malformed secret token".into()));
        }
        if version == "v1" && !context.is_empty() {
            return Err(FmcpError::Crypto(
                "legacy v1 token rejected for non-empty context".into(),
            ));
        }
        let aad: &[u8] = if version == "v2" {
            context.as_bytes()
        } else {
            b""
        };
        let nonce_bytes = B64
            .decode(nonce_b64)
            .map_err(|_| FmcpError::Crypto("malformed secret nonce".into()))?;
        if nonce_bytes.len() != 12 {
            return Err(FmcpError::Crypto("malformed secret nonce".into()));
        }
        let ciphertext = B64
            .decode(ct_b64)
            .map_err(|_| FmcpError::Crypto("malformed secret ciphertext".into()))?;
        let plaintext = self
            .cipher
            .decrypt(
                Nonce::from_slice(&nonce_bytes),
                Payload {
                    msg: ciphertext.as_ref(),
                    aad,
                },
            )
            .map_err(|_| FmcpError::Crypto("decryption failed".into()))?;
        String::from_utf8(plaintext)
            .map_err(|_| FmcpError::Crypto("decrypted secret is not valid UTF-8".into()))
    }

    fn from_base64(raw: &str) -> Result<Self, FmcpError> {
        let bytes = B64
            .decode(raw.trim())
            .map_err(|_| FmcpError::Config("secret key is not valid base64".into()))?;
        let key: [u8; 32] = bytes.try_into().map_err(|bytes: Vec<u8>| {
            FmcpError::Config(format!(
                "secret key must decode to 32 bytes, got {}",
                bytes.len()
            ))
        })?;
        Ok(Self::from_raw_key(key))
    }

    fn resolve_file(path: &Path) -> Result<Self, FmcpError> {
        if path.exists() {
            tighten_permissions(path)?;
            let raw = fs::read_to_string(path).map_err(|e| {
                FmcpError::Config(format!("cannot read secret key {}: {e}", path.display()))
            })?;
            return Self::from_base64(&raw);
        }

        refuse_if_database_exists(path)?;
        if let Some(parent) = path.parent().filter(|p| !p.as_os_str().is_empty()) {
            fs::create_dir_all(parent).map_err(|e| {
                FmcpError::Config(format!("cannot create {}: {e}", parent.display()))
            })?;
        }
        let key: [u8; 32] = rand::random();
        write_private_file(path, B64.encode(key).as_bytes())?;
        Ok(Self::from_raw_key(key))
    }
}

/// Refuse to mint a fresh key when a non-empty database already sits next to
/// the (missing) key file: the sealed secrets in it were encrypted with the
/// lost key, and a new key would make them silently undecryptable.
fn refuse_if_database_exists(key_path: &Path) -> Result<(), FmcpError> {
    let Some(dir) = key_path.parent().filter(|p| !p.as_os_str().is_empty()) else {
        return Ok(());
    };
    for name in ["fmcp.sqlite", "fmcp.db"] {
        let db_path = dir.join(name);
        if let Ok(meta) = fs::metadata(&db_path)
            && meta.is_file()
            && meta.len() > 0
        {
            return Err(FmcpError::Config(format!(
                "secret key {} is missing but database {} already contains encrypted data; \
                 refusing to generate a new key. Restore the original secret.key, \
                 or start fresh with an empty data directory.",
                key_path.display(),
                db_path.display()
            )));
        }
    }
    Ok(())
}

/// Create `path` with mode `0600` (owner read/write only) and write `contents`.
fn write_private_file(path: &Path, contents: &[u8]) -> Result<(), FmcpError> {
    let mut file = fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(path)
        .map_err(|e| {
            FmcpError::Config(format!("cannot create secret key {}: {e}", path.display()))
        })?;
    file.write_all(contents)
        .map_err(|e| FmcpError::Config(format!("cannot write secret key {}: {e}", path.display())))
}

/// Force an existing key file to `0600`.
fn tighten_permissions(path: &Path) -> Result<(), FmcpError> {
    let perms = fs::Permissions::from_mode(0o600);
    fs::set_permissions(path, perms).map_err(|e| {
        FmcpError::Config(format!(
            "cannot restrict permissions on {}: {e}",
            path.display()
        ))
    })
}

/// Hash a password with argon2id and a random salt; output is a PHC string.
pub fn hash_password(password: &str) -> Result<String, FmcpError> {
    let salt = SaltString::generate(&mut AeadOsRng);
    Argon2::default()
        .hash_password(password.as_bytes(), &salt)
        .map(|hash| hash.to_string())
        .map_err(|e| FmcpError::Crypto(format!("password hashing failed: {e}")))
}

/// Verify a password against a PHC hash. A malformed hash yields `Ok(false)`,
/// never a panic.
pub fn verify_password(password: &str, hash: &str) -> Result<bool, FmcpError> {
    let Ok(parsed) = PasswordHash::new(hash) else {
        return Ok(false);
    };
    Ok(Argon2::default()
        .verify_password(password.as_bytes(), &parsed)
        .is_ok())
}

/// Hex-encoded SHA-256 digest of `input` (lowercase). Virtual key tokens are
/// stored as this hash only; the plaintext token is never persisted.
pub fn sha256_hex(input: &str) -> String {
    use std::fmt::Write as _;
    let digest = Sha256::digest(input.as_bytes());
    let mut hex = String::with_capacity(digest.len() * 2);
    for byte in digest {
        let _ = write!(hex, "{byte:02x}");
    }
    hex
}

/// Generate a fresh virtual key token: `fmk_` + 32 random bytes as unpadded
/// base64url (43 chars) → 47 chars total. The caller returns it once; the
/// store persists only [`sha256_hex`] of it.
pub fn generate_virtual_key() -> String {
    let bytes: [u8; 32] = rand::random();
    format!("fmk_{}", B64_URL.encode(bytes))
}

/// Generate an opaque one-time token: 32 random bytes as unpadded base64url
/// (43 chars). Used for password reset links; callers persist only its hash.
pub fn generate_opaque_token() -> String {
    let bytes: [u8; 32] = rand::random();
    B64_URL.encode(bytes)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn encrypt_roundtrip_and_unique_nonce() {
        let c = Crypto::from_raw_key([7u8; 32]);
        let a = c.encrypt("hello").unwrap();
        let b = c.encrypt("hello").unwrap();
        assert_ne!(a, b, "nonce harus unik per panggilan");
        assert_eq!(c.decrypt(&a).unwrap(), "hello");
    }

    #[test]
    fn decrypt_rejects_garbage() {
        let c = Crypto::from_raw_key([7u8; 32]);
        assert!(c.decrypt("garbage").is_err());
        let other = Crypto::from_raw_key([8u8; 32]);
        assert!(other.decrypt(&c.encrypt("x").unwrap()).is_err());
    }

    #[test]
    fn encrypt_ctx_roundtrip_and_context_mismatch_fails() {
        let c = Crypto::from_raw_key([7u8; 32]);
        let token = c.encrypt_ctx("hello", "mcp_server:id-1:env").unwrap();
        assert!(token.starts_with("v2:"), "ctx token must be v2: {token}");
        assert_eq!(
            c.decrypt_ctx(&token, "mcp_server:id-1:env").unwrap(),
            "hello"
        );
        assert!(
            c.decrypt_ctx(&token, "mcp_server:id-2:env").is_err(),
            "wrong context must fail AAD verification"
        );
        assert!(
            c.decrypt_ctx(&token, "mcp_server:id-1:auth_config")
                .is_err(),
            "wrong column context must fail"
        );
        assert!(c.decrypt(&token).is_err(), "v2 under empty ctx must fail");
    }

    #[test]
    fn v1_token_decrypts_only_with_empty_context() {
        let c = Crypto::from_raw_key([7u8; 32]);
        let legacy = c.encrypt("hello").unwrap();
        assert!(legacy.starts_with("v1:"));
        assert_eq!(c.decrypt_ctx(&legacy, "").unwrap(), "hello");
        assert_eq!(c.decrypt(&legacy).unwrap(), "hello");
        assert!(
            c.decrypt_ctx(&legacy, "mcp_server:id-1:env").is_err(),
            "v1 must be rejected under a non-empty context"
        );
    }

    #[test]
    fn transplant_across_keys_fails_for_v1_and_v2() {
        // A token sealed under key A must never open under key B — not
        // even when the AAD context matches (v2) or is empty (v1).
        let a = Crypto::from_raw_key([7u8; 32]);
        let b = Crypto::from_raw_key([9u8; 32]);
        let v2 = a.encrypt_ctx("secret", "mcp_server:id-1:env").unwrap();
        assert!(
            b.decrypt_ctx(&v2, "mcp_server:id-1:env").is_err(),
            "v2 transplant to another key must fail even with matching AAD"
        );
        let v1 = a.encrypt("secret").unwrap();
        assert!(
            b.decrypt_ctx(&v1, "").is_err(),
            "v1 transplant to another key must fail"
        );
        // And the plain-context path agrees: v2 under empty context is
        // rejected on the SAME key (no silent downgrade to v1 rules).
        assert!(a.decrypt_ctx(&v2, "").is_err());
    }

    #[test]
    fn missing_key_with_existing_database_is_refused() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("fmcp.sqlite"), b"not-empty-db").unwrap();
        let err = Crypto::resolve(None, dir.path()).unwrap_err();
        assert!(
            matches!(&err, FmcpError::Config(m) if m.contains("encrypted data") && m.contains("secret.key")),
            "got {err:?}"
        );
        assert!(
            !dir.path().join("secret.key").exists(),
            "refusal must not mint a replacement key"
        );
        let dir2 = tempfile::tempdir().unwrap();
        std::fs::write(dir2.path().join("fmcp.db"), b"").unwrap();
        Crypto::resolve(None, dir2.path()).unwrap();
    }

    #[test]
    fn secret_key_env_bad_length_is_config_error() {
        // base64 dari 16 byte, bukan 32
        let short = base64::engine::general_purpose::STANDARD.encode([0u8; 16]);
        let err = Crypto::resolve(
            Some(&SecretKeyValue::EnvWithValue(short)),
            Path::new("/tmp/x"),
        );
        assert!(matches!(err, Err(FmcpError::Config(m)) if m.contains("32")));
    }

    #[test]
    fn password_roundtrip_and_wrong_password() {
        let h = hash_password("s3cret").unwrap();
        assert!(verify_password("s3cret", &h).unwrap());
        assert!(!verify_password("wrong", &h).unwrap());
    }

    #[test]
    fn verify_password_malformed_hash_returns_false() {
        assert!(!verify_password("x", "not-a-phc-string").unwrap());
        assert!(!verify_password("x", "").unwrap());
    }

    #[test]
    fn missing_secret_file_is_created_with_0600() {
        let dir = tempfile::tempdir().unwrap();
        let crypto = Crypto::resolve(None, dir.path()).unwrap();
        let path = dir.path().join("secret.key");
        use std::os::unix::fs::PermissionsExt;
        assert_eq!(path.metadata().unwrap().permissions().mode() & 0o777, 0o600);
        let again = Crypto::resolve(None, dir.path()).unwrap();
        assert_eq!(
            again
                .decrypt(&crypto.encrypt("roundtrip").unwrap())
                .unwrap(),
            "roundtrip",
            "boot kedua memakai key yang sama"
        );
    }
}
