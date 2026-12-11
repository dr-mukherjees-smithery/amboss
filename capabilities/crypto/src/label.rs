//! The derivations' label – the fingerprint's and the keys' alike.

use amboss_device_info::AppId;

/// A derivation's label: `<app id>:<purpose>` — the purpose carries its
/// version (`fs-init:v1:`).
pub(crate) fn label(app_id: AppId, purpose: &str) -> Vec<u8> {
    format!("{app_id}:{purpose}").into_bytes()
}

/// The app id of this crate's tests.
#[cfg(test)]
pub(crate) const TEST_APP: AppId = match AppId::try_new("app.example") {
    Ok(id) => id,
    Err(_) => panic!("app.example is an app id"),
};
