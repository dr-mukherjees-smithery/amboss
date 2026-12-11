//! P-256 keys in the Secure Enclave (`swift/SecureEnclave.swift`), by tag.
//! Public keys come back as uncompressed SEC1.

use std::ffi::c_char;

use amboss_ffi_apple::{SwiftFailure, c_text, call, required, yes};

use crate::EphemeralKeyPrefix;
use crate::ephemeral_keys::tags_of;
use crate::key_names::{NamedKeys, StoreError};

/// Swift's typed failure `lockedFailure` – the keychain not readable before
/// the first unlock – is a locked store; anything else a failure.
impl From<SwiftFailure> for StoreError {
    fn from(failure: SwiftFailure) -> Self {
        match failure {
            SwiftFailure::Typed { code, message } => StoreError::typed(i64::from(code), message),
            SwiftFailure::Failed(message) => StoreError::Failed(message),
        }
    }
}

unsafe extern "C" {
    fn amboss_secure_hardware_generate_key_pair(
        group: *const c_char,
        tag: *const c_char,
        out: *mut *mut u8,
        out_len: *mut usize,
        err: *mut *mut c_char,
    ) -> i32;
    fn amboss_secure_hardware_public_key(
        tag: *const c_char,
        out: *mut *mut u8,
        out_len: *mut usize,
        err: *mut *mut c_char,
    ) -> i32;
    fn amboss_secure_hardware_sign(
        tag: *const c_char,
        payload: *const u8,
        payload_length: usize,
        out: *mut *mut u8,
        out_len: *mut usize,
        err: *mut *mut c_char,
    ) -> i32;
    fn amboss_secure_hardware_shared_secret(
        tag: *const c_char,
        peer: *const u8,
        peer_length: usize,
        out: *mut *mut u8,
        out_len: *mut usize,
        err: *mut *mut c_char,
    ) -> i32;
    fn amboss_secure_hardware_delete_key(
        tag: *const c_char,
        out: *mut *mut u8,
        out_len: *mut usize,
        err: *mut *mut c_char,
    ) -> i32;
    fn amboss_secure_hardware_own_access_group(
        probe: *const c_char,
        out: *mut *mut u8,
        out_len: *mut usize,
        err: *mut *mut c_char,
    ) -> i32;
    fn amboss_secure_hardware_own_tags(
        group: *const c_char,
        prefix: *const c_char,
        out: *mut *mut u8,
        out_len: *mut usize,
        err: *mut *mut c_char,
    ) -> i32;
    fn amboss_secure_hardware_own_key_stands(
        group: *const c_char,
        tag: *const c_char,
        out: *mut *mut u8,
        out_len: *mut usize,
        err: *mut *mut c_char,
    ) -> i32;
    fn amboss_secure_hardware_delete_own_key(
        group: *const c_char,
        tag: *const c_char,
        out: *mut *mut u8,
        out_len: *mut usize,
        err: *mut *mut c_char,
    ) -> i32;
    fn amboss_secure_hardware_is_available(
        out: *mut *mut u8,
        out_len: *mut usize,
        err: *mut *mut c_char,
    ) -> i32;
}

/// Makes a new key under `tag`, refused where one of `group` stands; its
/// public key.
fn generate_key_pair(group: &str, tag: &str) -> Result<Vec<u8>, StoreError> {
    let (group, tag) = (c_text(group)?, c_text(tag)?);
    Ok(required(call(|out, out_len, err| unsafe {
        amboss_secure_hardware_generate_key_pair(group.as_ptr(), tag.as_ptr(), out, out_len, err)
    }))?)
}

/// The public key under `tag`; `None` when there is no key.
pub fn public_key(tag: &str) -> Result<Option<Vec<u8>>, StoreError> {
    let tag = c_text(tag)?;
    Ok(call(|out, out_len, err| unsafe {
        amboss_secure_hardware_public_key(tag.as_ptr(), out, out_len, err)
    })?)
}

/// An ECDSA P-256 / SHA-256 signature of `payload`, DER encoded; `None` when
/// there is no key.
pub fn sign(tag: &str, payload: &[u8]) -> Result<Option<Vec<u8>>, StoreError> {
    let tag = c_text(tag)?;
    Ok(call(|out, out_len, err| unsafe {
        amboss_secure_hardware_sign(
            tag.as_ptr(),
            payload.as_ptr(),
            payload.len(),
            out,
            out_len,
            err,
        )
    })?)
}

/// The raw ECDH secret with `peer`, an uncompressed SEC1 key; `None` when
/// there is no key.
pub fn shared_secret(tag: &str, peer: &[u8]) -> Result<Option<Vec<u8>>, StoreError> {
    let tag = c_text(tag)?;
    Ok(call(|out, out_len, err| unsafe {
        amboss_secure_hardware_shared_secret(
            tag.as_ptr(),
            peer.as_ptr(),
            peer.len(),
            out,
            out_len,
            err,
        )
    })?)
}

/// Deletes the key under `tag`; no key counts as deleted.
pub fn delete_key(tag: &str) -> Result<(), StoreError> {
    let tag = c_text(tag)?;
    call(|out, out_len, err| unsafe {
        amboss_secure_hardware_delete_key(tag.as_ptr(), out, out_len, err)
    })?;
    Ok(())
}

/// The access group the app's keys are made in: asked of an item stored
/// under the service `probe` and deleted again.
fn own_access_group(probe: &str) -> Result<String, StoreError> {
    let probe = c_text(probe)?;
    let group = required(call(|out, out_len, err| unsafe {
        amboss_secure_hardware_own_access_group(probe.as_ptr(), out, out_len, err)
    }))?;
    String::from_utf8(group)
        .map_err(|error| StoreError::Failed(format!("the access group is no UTF-8: {error}")))
}

/// The tags of the private keys of `group` that begin with `prefix`, each
/// ended by a zero byte.
fn own_tags(group: &str, prefix: &str) -> Result<Vec<u8>, StoreError> {
    let (group, prefix) = (c_text(group)?, c_text(prefix)?);
    Ok(required(call(|out, out_len, err| unsafe {
        amboss_secure_hardware_own_tags(group.as_ptr(), prefix.as_ptr(), out, out_len, err)
    }))?)
}

/// Whether a key stands under `tag` in `group`.
fn own_key_stands(group: &str, tag: &str) -> Result<bool, StoreError> {
    let (group, tag) = (c_text(group)?, c_text(tag)?);
    let answer = required(call(|out, out_len, err| unsafe {
        amboss_secure_hardware_own_key_stands(group.as_ptr(), tag.as_ptr(), out, out_len, err)
    }))?;
    Ok(yes(&answer))
}

/// Deletes the key under `tag` in `group` alone; no key counts as deleted.
fn delete_own_key(group: &str, tag: &str) -> Result<(), StoreError> {
    let (group, tag) = (c_text(group)?, c_text(tag)?);
    call(|out, out_len, err| unsafe {
        amboss_secure_hardware_delete_own_key(group.as_ptr(), tag.as_ptr(), out, out_len, err)
    })?;
    Ok(())
}

/// Whether this device makes keys in a Secure Enclave.
pub fn is_available() -> Result<bool, StoreError> {
    let answer = required(call(|out, out_len, err| unsafe {
        amboss_secure_hardware_is_available(out, out_len, err)
    }))?;
    Ok(yes(&answer))
}

/// The keys of the access group this app's are made in. A group it shares
/// with another app is not its own, though a query without a group reaches
/// it.
pub struct OwnKeys {
    group: String,
}

impl OwnKeys {
    /// `probe`: the service of the item the group is asked of.
    pub fn of(probe: &str) -> Result<Self, StoreError> {
        own_access_group(probe).map(|group| Self { group })
    }
}

impl NamedKeys for OwnKeys {
    fn stands(&self, name: &str) -> Result<bool, StoreError> {
        own_key_stands(&self.group, name)
    }

    fn make(&self, name: &str) -> Result<(), StoreError> {
        generate_key_pair(&self.group, name).map(|_| ())
    }

    fn delete(&self, names: &[String]) -> Vec<(String, StoreError)> {
        names
            .iter()
            .filter_map(|name| {
                let why = delete_own_key(&self.group, name).err()?;
                Some((name.clone(), why))
            })
            .collect()
    }

    fn names(&self, prefix: EphemeralKeyPrefix) -> Result<Vec<String>, StoreError> {
        tags_of(&own_tags(&self.group, &prefix.to_string())?).map_err(StoreError::Failed)
    }
}
