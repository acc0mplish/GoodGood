//! SHA-256 as Windows computes it.

use windows::Win32::Security::Cryptography::{BCRYPT_SHA256_ALG_HANDLE, BCryptHash};

/// In lower-case hexadecimal.
pub(super) fn sha256(bytes: &[u8]) -> Option<String> {
    let mut digest = [0u8; 32];
    let status = unsafe { BCryptHash(BCRYPT_SHA256_ALG_HANDLE, None, bytes, &mut digest) };
    let hex = || digest.iter().map(|byte| format!("{byte:02x}")).collect();
    status.is_ok().then(hex)
}
