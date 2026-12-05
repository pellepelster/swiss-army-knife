//! where a desktop app keeps a secret: a session token of a SAK instance (SECURITY-4), a password of
//! a repository of sakbackup (BACKUP-3). Every secret goes through `write_checked`: it counts as
//! kept only when it was read back and is the same. `Secrets` does it for the keychain of the
//! system, one entry per account, and leaves what was there when it fails

#[cfg(feature = "sign-in")]
mod keychain;
#[cfg(feature = "sign-in")]
pub use keychain::*;

use zeroize::Zeroizing;

/// whether two secrets are the same, in constant time for secrets of the same length (SEC-36)
pub fn same(one: &[u8], other: &[u8]) -> bool {
    use subtle::ConstantTimeEq;
    one.ct_eq(other).into()
}

/// the one way a secret is kept, wherever it goes: `write`, then `read_back`, which must give
/// `secret`. What was there before is up to the caller
pub fn write_checked(
    secret: &[u8],
    write: impl FnOnce() -> Result<(), String>,
    read_back: impl FnOnce() -> Result<Option<Zeroizing<Vec<u8>>>, String>,
) -> Result<(), String> {
    write()?;
    match read_back()? {
        Some(read) if same(&read, secret) => Ok(()),
        Some(_) => Err("another secret was read back than the one written".to_string()),
        None => Err("the secret written was not there when read back".to_string()),
    }
}

