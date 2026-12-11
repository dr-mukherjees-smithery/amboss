use amboss_generator::effect;
use serde::{Deserialize, Serialize};
use thiserror::Error;

/// One file that arrived over Wi-Fi Aware; `peer_id` is the sender's id
/// as its frame named it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct WifiAwareReceivedFile {
    pub peer_id: String,
    pub file_name: String,
    pub data: Vec<u8>,
}

#[derive(Debug, Error)]
pub enum WifiAwareError {
    #[error("Wi-Fi Aware not supported on this device")]
    NotSupported,
    #[error("Wi-Fi Aware not available: {0}")]
    NotAvailable(String),
    #[error("Permission denied")]
    PermissionDenied,
    #[error("Connection failed: {0}")]
    ConnectionFailed(String),
    #[error("Transfer failed: {0}")]
    TransferFailed(String),
    #[error("Operation timed out")]
    Timeout,
    #[error("Underlying API call failed: {0}")]
    ApiCall(String),
}

/// What two phones must agree on to reach each other over Wi-Fi Aware: the
/// service each publishes and subscribes to, and the passphrase of the data
/// path between two Android phones. The iOS app declares the same service
/// in its `Info.plist` (`WiFiAwareServices`); iPhones reach only paired
/// devices and use no passphrase. An app holds its values as constants, so
/// a configuration is checked while the app compiles
/// ([`wifi_aware_config!`](crate::wifi_aware_config)).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct WifiAwareConfig {
    service_name: &'static str,
    passphrase: &'static str,
}

/// Why a [`WifiAwareConfig`] was refused.
#[derive(Debug, Error, Clone, Copy, PartialEq, Eq)]
pub enum WifiAwareConfigError {
    #[error("the Wi-Fi Aware service name is empty")]
    EmptyServiceName,
    #[error("the Wi-Fi Aware service name has {bytes} bytes; at most 255 fit")]
    ServiceNameTooLong { bytes: usize },
    #[error("the Wi-Fi Aware service name holds a NUL byte")]
    NulInServiceName,
    #[error("the Wi-Fi Aware passphrase has {length} characters; it needs 8 to 63")]
    PassphraseLength { length: usize },
    #[error("the Wi-Fi Aware passphrase holds a character outside printable ASCII")]
    PassphraseNotPrintableAscii,
}

impl WifiAwareConfigError {
    /// The rule broken, for a compile-time refusal (`wifi_aware_config!`),
    /// where no `Display` runs.
    pub const fn reason(&self) -> &'static str {
        match self {
            Self::EmptyServiceName => "the Wi-Fi Aware service name is empty",
            Self::ServiceNameTooLong { .. } => {
                "the Wi-Fi Aware service name has more than 255 bytes"
            }
            Self::NulInServiceName => "the Wi-Fi Aware service name holds a NUL byte",
            Self::PassphraseLength { .. } => "the Wi-Fi Aware passphrase needs 8 to 63 characters",
            Self::PassphraseNotPrintableAscii => {
                "the Wi-Fi Aware passphrase holds a character outside printable ASCII"
            }
        }
    }
}

impl WifiAwareConfig {
    /// The longest service name Wi-Fi Aware carries, in UTF-8 bytes.
    const MAX_SERVICE_NAME_BYTES: usize = 255;
    /// A WPA2 passphrase's length bounds, which the Android data path's
    /// PSK follows.
    const PASSPHRASE_MIN: usize = 8;
    const PASSPHRASE_MAX: usize = 63;

    /// A configuration both platforms accept: a service name of 1 to 255
    /// bytes without a NUL, and a passphrase of 8 to 63 printable ASCII
    /// characters. A `const fn`, so a constant configuration is checked
    /// while the app compiles ([`wifi_aware_config!`](crate::wifi_aware_config)).
    ///
    /// # Errors
    /// The first rule the values break.
    pub const fn try_new(
        service_name: &'static str,
        passphrase: &'static str,
    ) -> Result<Self, WifiAwareConfigError> {
        let service = service_name.as_bytes();
        if service.is_empty() {
            return Err(WifiAwareConfigError::EmptyServiceName);
        }
        if service.len() > Self::MAX_SERVICE_NAME_BYTES {
            return Err(WifiAwareConfigError::ServiceNameTooLong {
                bytes: service.len(),
            });
        }
        if holds_nul(service) {
            return Err(WifiAwareConfigError::NulInServiceName);
        }
        if !printable_ascii(passphrase.as_bytes()) {
            return Err(WifiAwareConfigError::PassphraseNotPrintableAscii);
        }
        if passphrase.len() < Self::PASSPHRASE_MIN || passphrase.len() > Self::PASSPHRASE_MAX {
            return Err(WifiAwareConfigError::PassphraseLength {
                length: passphrase.len(),
            });
        }
        Ok(Self {
            service_name,
            passphrase,
        })
    }

    /// The service each phone publishes and subscribes to
    /// (`_example-aware._tcp`).
    pub const fn service_name(&self) -> &'static str {
        self.service_name
    }

    /// The PSK passphrase of the data path between two Android phones.
    pub const fn passphrase(&self) -> &'static str {
        self.passphrase
    }
}

const fn holds_nul(bytes: &[u8]) -> bool {
    match bytes {
        [] => false,
        [0, ..] => true,
        [_, rest @ ..] => holds_nul(rest),
    }
}

/// Space to tilde: what a WPA2 passphrase may hold.
const fn printable_ascii(bytes: &[u8]) -> bool {
    match bytes {
        [] => true,
        [b' '..=b'~', rest @ ..] => printable_ascii(rest),
        _ => false,
    }
}

/// The Wi-Fi Aware standard (NAN): iPhones from iOS 26 on (iPhone 12+,
/// pairing through the system's DeviceDiscoveryUI first) and Android
/// phones with `android.hardware.wifi.aware` — a cross-platform direct
/// wire. One sender to one receiver: each phone listens under its own id, a
/// send names the peer it goes to.
/// Every method takes `&self`: a receive is held open for the wire's whole
/// wait, and a write lock on the radio for that long would stall every
/// caller that merely asks `is_available`.
pub trait WifiAwareEffects {
    #[effect(read)]
    fn is_available(&self) -> Result<bool, WifiAwareError>;

    /// Delivers one file to the phone listening as `peer_id`; returns once
    /// that phone acknowledged it.
    #[effect(action, by_id = (own_id, peer_id, file_name))]
    fn send_file(
        &self,
        own_id: String,
        peer_id: String,
        file_name: String,
        data: Vec<u8>,
    ) -> Result<(), WifiAwareError>;

    /// The oldest file that arrived for `own_id`, waiting up to
    /// `timeout_ms` for one ([`WifiAwareError::Timeout`] if none came).
    #[effect(action, by_id = own_id)]
    fn receive_file(
        &self,
        own_id: String,
        timeout_ms: u64,
    ) -> Result<WifiAwareReceivedFile, WifiAwareError>;
}

#[cfg(test)]
mod tests {
    use super::*;

    // Scenario: an app's service name and passphrase are kept as given;
    // an empty, over-long or NUL-holding service name, and a passphrase
    // outside 8..=63 printable ASCII characters, are refused before any
    // platform sees them.
    fn leaked(text: String) -> &'static str {
        Box::leak(text.into_boxed_str())
    }

    #[test]
    fn a_config_holds_only_values_both_platforms_accept() {
        let config =
            WifiAwareConfig::try_new("_example-aware._tcp", "example-ndp-v1").expect("valid");
        assert_eq!(config.service_name(), "_example-aware._tcp");
        assert_eq!(config.passphrase(), "example-ndp-v1");

        assert_eq!(
            WifiAwareConfig::try_new("", "example-ndp-v1"),
            Err(WifiAwareConfigError::EmptyServiceName)
        );
        assert_eq!(
            WifiAwareConfig::try_new(leaked("a".repeat(256)), "example-ndp-v1"),
            Err(WifiAwareConfigError::ServiceNameTooLong { bytes: 256 })
        );
        assert!(WifiAwareConfig::try_new(leaked("a".repeat(255)), "example-ndp-v1").is_ok());
        assert_eq!(
            WifiAwareConfig::try_new("_ex\0ample._tcp", "example-ndp-v1"),
            Err(WifiAwareConfigError::NulInServiceName)
        );
        assert_eq!(
            WifiAwareConfig::try_new("_example._tcp", "short"),
            Err(WifiAwareConfigError::PassphraseLength { length: 5 })
        );
        assert_eq!(
            WifiAwareConfig::try_new("_example._tcp", leaked("p".repeat(64))),
            Err(WifiAwareConfigError::PassphraseLength { length: 64 })
        );
        assert!(WifiAwareConfig::try_new("_example._tcp", leaked("p".repeat(8))).is_ok());
        assert!(WifiAwareConfig::try_new("_example._tcp", leaked("p".repeat(63))).is_ok());
        assert_eq!(
            WifiAwareConfig::try_new("_example._tcp", "pässphrase"),
            Err(WifiAwareConfigError::PassphraseNotPrintableAscii)
        );
    }

    // Scenario: an app holds its configuration as a constant; valid
    // values compile (invalid ones are a build error, not a runtime one).
    #[test]
    fn a_constant_configuration_is_checked_while_compiling() {
        const CONFIG: WifiAwareConfig =
            crate::wifi_aware_config!("_example-aware._tcp", "example-ndp-v1");
        assert_eq!(CONFIG.service_name(), "_example-aware._tcp");
        assert_eq!(CONFIG.passphrase(), "example-ndp-v1");
        assert_eq!(
            WifiAwareConfig::try_new("", "example-ndp-v1").map_err(|error| error.reason()),
            Err("the Wi-Fi Aware service name is empty")
        );
    }
}
