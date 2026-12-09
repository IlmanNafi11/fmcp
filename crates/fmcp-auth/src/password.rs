//! Password hashing/verification, delegated to `fmcp-core` so there is one
//! argon2 source in the workspace.

pub use fmcp_core::crypto::{hash_password, verify_password};

/// Valid argon2id PHC string used when the email has no admin, so a failed
/// login costs the same argon2 verification whether or not the account exists.
/// A literal (not a runtime-computed `LazyLock`) keeps boot infallible.
const DUMMY_HASH: &str = "$argon2id$v=19$m=19456,t=2,p=1$8K2Rvrwb2Z/Wp2VtRpd9mg$U4EILLJWunI7NQJLRGA5e+WhPWb6VU8/ndmNnYpMqss";

/// Verify against the dummy hash; result is always discarded by the caller.
pub fn verify_dummy(password: &str) -> Result<bool, fmcp_core::error::FmcpError> {
    verify_password(password, DUMMY_HASH)
}
