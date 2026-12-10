//! Secret-key resolution, AES-256-GCM secret encryption, and argon2 passwords.
//!
//! Secrets at rest use AES-256-GCM with a fresh 12-byte nonce per encryption;
//! the token format is `v1:<nonce_b64>:<ct_b64>`. Passwords use argon2id.
//! Error messages never carry key material or plaintext.

use std::fs;
use std::io::Write;
use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};
use std::path::Path;

use aes_gcm::aead::OsRng as AeadOsRng;
use aes_gcm::aead::{Aead, KeyInit};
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
}

impl Crypto {
    /// Build from a raw 32-byte key (tests, and callers that already decoded one).
    pub fn from_raw_key(key: [u8; 32]) -> Self {
        Self {
            cipher: Aes256Gcm::new_from_slice(&key).expect("32-byte key is valid for AES-256"),
        }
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

    /// Encrypt UTF-8 plaintext to `v1:<nonce_b64>:<ct_b64>` with a fresh nonce.
    pub fn encrypt(&self, plaintext: &str) -> Result<String, FmcpError> {
        let nonce_bytes: [u8; 12] = rand::random();
        let nonce = Nonce::from_slice(&nonce_bytes);
        let ciphertext = self
            .cipher
            .encrypt(nonce, plaintext.as_bytes())
            .map_err(|_| FmcpError::Crypto("encryption failed".into()))?;
        Ok(format!(
            "v1:{}:{}",
            B64.encode(nonce_bytes),
            B64.encode(ciphertext)
        ))
    }

    /// Decrypt a token produced by [`Crypto::encrypt`].
    pub fn decrypt(&self, token: &str) -> Result<String, FmcpError> {
        let mut parts = token.split(':');
        let (Some("v1"), Some(nonce_b64), Some(ct_b64), None) =
            (parts.next(), parts.next(), parts.next(), parts.next())
        else {
            return Err(FmcpError::Crypto("malformed secret token".into()));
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
            .decrypt(Nonce::from_slice(&nonce_bytes), ciphertext.as_ref())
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
