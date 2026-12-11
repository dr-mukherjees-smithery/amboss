use amboss_generator::effect;
use serde::{Deserialize, Serialize};
use thiserror::Error;

/// One file that arrived over Apple's peer-to-peer Wi-Fi.
/// `peer_id` is the sender's id as its frame named it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ApplePeerWifiReceivedFile {
    pub peer_id: String,
    pub file_name: String,
    pub data: Vec<u8>,
}

#[derive(Debug, Error)]
pub enum ApplePeerWifiError {
    #[error("Apple peer-to-peer Wi-Fi not supported on this device")]
    NotSupported,
    #[error("Apple peer-to-peer Wi-Fi not available: {0}")]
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

/// What the phones of one app agree on to find each other: the Bonjour
/// service type each listens under and each send looks for. The app's
/// `Info.plist` declares the same type (`NSBonjourServices`). An app holds
/// it as a constant, so it is checked while the app compiles
/// ([`apple_peer_wifi_config!`](crate::apple_peer_wifi_config)).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ApplePeerWifiConfig {
    service_type: &'static str,
}

/// Why a Bonjour service type was refused.
#[derive(Debug, Error, Clone, Copy, PartialEq, Eq)]
pub enum ApplePeerWifiConfigError {
    #[error("the service type is not `_<name>._tcp`")]
    NotTcp,
    #[error("the service name is not 1 to 15 characters long")]
    NameLength,
    #[error("the service name holds a character other than a letter, a digit or `-`")]
    InvalidCharacter,
    #[error("the service name starts or ends with `-`, or holds `--`")]
    MisplacedHyphen,
    #[error("the service name holds no letter")]
    NoLetter,
}

impl ApplePeerWifiConfigError {
    /// The rule broken, for a compile-time refusal
    /// (`apple_peer_wifi_config!`), where no `Display` runs.
    pub const fn reason(&self) -> &'static str {
        match self {
            Self::NotTcp => "the service type is not `_<name>._tcp`",
            Self::NameLength => "the service name is not 1 to 15 characters long",
            Self::InvalidCharacter => {
                "the service name holds a character other than a letter, a digit or `-`"
            }
            Self::MisplacedHyphen => "the service name starts or ends with `-`, or holds `--`",
            Self::NoLetter => "the service name holds no letter",
        }
    }
}

impl ApplePeerWifiConfig {
    /// A Bonjour TCP service type, `_<name>._tcp`, e.g. `_example._tcp`:
    /// the name 1 to 15 letters, digits and single hyphens, with at least
    /// one letter, starting and ending with a letter or digit (RFC 6335).
    /// A `const fn`, so a constant type is checked while the app compiles
    /// ([`apple_peer_wifi_config!`](crate::apple_peer_wifi_config)).
    ///
    /// # Errors
    /// The first rule the type breaks.
    pub const fn try_new(service_type: &'static str) -> Result<Self, ApplePeerWifiConfigError> {
        let [b'_', name @ .., b'.', b'_', b't', b'c', b'p'] = service_type.as_bytes() else {
            return Err(ApplePeerWifiConfigError::NotTcp);
        };
        if name.is_empty() || name.len() > 15 {
            return Err(ApplePeerWifiConfigError::NameLength);
        }
        if !letters_digits_hyphens(name) {
            return Err(ApplePeerWifiConfigError::InvalidCharacter);
        }
        if matches!(name, [b'-', ..] | [.., b'-']) || holds_double_hyphen(name) {
            return Err(ApplePeerWifiConfigError::MisplacedHyphen);
        }
        if !holds_letter(name) {
            return Err(ApplePeerWifiConfigError::NoLetter);
        }
        Ok(Self { service_type })
    }

    /// The Bonjour service type, e.g. `_example._tcp`.
    pub const fn service_type(&self) -> &'static str {
        self.service_type
    }
}

const fn letters_digits_hyphens(bytes: &[u8]) -> bool {
    match bytes {
        [] => true,
        [b'a'..=b'z' | b'A'..=b'Z' | b'0'..=b'9' | b'-', rest @ ..] => letters_digits_hyphens(rest),
        _ => false,
    }
}

const fn holds_double_hyphen(bytes: &[u8]) -> bool {
    match bytes {
        [b'-', b'-', ..] => true,
        [_, rest @ ..] => holds_double_hyphen(rest),
        [] => false,
    }
}

const fn holds_letter(bytes: &[u8]) -> bool {
    match bytes {
        [] => false,
        [b'a'..=b'z' | b'A'..=b'Z', ..] => true,
        [_, rest @ ..] => holds_letter(rest),
    }
}

/// Apple's own peer-to-peer Wi-Fi (AWDL, reached through Network.framework
/// with `includePeerToPeer`): every iPhone has it, no Android does, and it
/// needs no pairing. The direct wire between two iPhones. One sender to
/// one receiver: each phone listens under its own id, a send names the
/// peer it goes to.
/// Every method takes `&self`: a receive is held open for the wire's
/// whole wait, and a write lock on the radio for that long would stall
/// every caller that merely asks `is_available`.
pub trait ApplePeerWifiEffects {
    #[effect(read)]
    fn is_available(&self) -> Result<bool, ApplePeerWifiError>;

    /// Delivers one file to the phone listening as `peer_id`; returns once
    /// that phone acknowledged it.
    #[effect(action, by_id = (own_id, peer_id, file_name))]
    fn send_file(
        &self,
        own_id: String,
        peer_id: String,
        file_name: String,
        data: Vec<u8>,
    ) -> Result<(), ApplePeerWifiError>;

    /// The oldest file that arrived for `own_id`, waiting up to
    /// `timeout_ms` for one ([`ApplePeerWifiError::Timeout`] if none came).
    #[effect(action, by_id = own_id)]
    fn receive_file(
        &self,
        own_id: String,
        timeout_ms: u64,
    ) -> Result<ApplePeerWifiReceivedFile, ApplePeerWifiError>;
}

#[cfg(test)]
mod tests {
    use super::*;

    // Scenario: a Bonjour TCP service type as an app declares it is a
    // config; it reads back exactly as given.
    #[test]
    fn a_tcp_service_type_is_accepted() {
        assert_eq!(
            ApplePeerWifiConfig::try_new("_example._tcp")
                .as_ref()
                .map(ApplePeerWifiConfig::service_type),
            Ok("_example._tcp")
        );
        assert!(ApplePeerWifiConfig::try_new("_example-app._tcp").is_ok());
        assert!(ApplePeerWifiConfig::try_new("_a1._tcp").is_ok());
        assert!(ApplePeerWifiConfig::try_new("_abcdefghijklmno._tcp").is_ok());
    }

    // Scenario: every type Bonjour refuses, or that is not a TCP service,
    // is refused with its reason.
    #[test]
    fn what_bonjour_refuses_is_refused() {
        use ApplePeerWifiConfigError::*;
        let refused = |service_type| ApplePeerWifiConfig::try_new(service_type).err();
        assert_eq!(refused("example._tcp"), Some(NotTcp));
        assert_eq!(refused("_example._udp"), Some(NotTcp));
        assert_eq!(refused("_example"), Some(NotTcp));
        assert_eq!(refused(""), Some(NotTcp));
        assert_eq!(refused("__tcp"), Some(NotTcp));
        assert_eq!(refused("_._tcp"), Some(NameLength));
        assert_eq!(refused("_abcdefghijklmnop._tcp"), Some(NameLength));
        assert_eq!(refused("_exa_mple._tcp"), Some(InvalidCharacter));
        assert_eq!(refused("_exa.mple._tcp"), Some(InvalidCharacter));
        assert_eq!(refused("_exä._tcp"), Some(InvalidCharacter));
        assert_eq!(refused("_-example._tcp"), Some(MisplacedHyphen));
        assert_eq!(refused("_example-._tcp"), Some(MisplacedHyphen));
        assert_eq!(refused("_exa--mple._tcp"), Some(MisplacedHyphen));
        assert_eq!(refused("_123._tcp"), Some(NoLetter));
    }

    // Scenario: an app holds its service type as a constant; a valid one
    // compiles (an invalid one is a build error, not a runtime one).
    #[test]
    fn a_constant_service_type_is_checked_while_compiling() {
        const CONFIG: ApplePeerWifiConfig = crate::apple_peer_wifi_config!("_example._tcp");
        assert_eq!(CONFIG.service_type(), "_example._tcp");
        assert_eq!(
            ApplePeerWifiConfig::try_new("_example._udp").map_err(|error| error.reason()),
            Err("the service type is not `_<name>._tcp`")
        );
    }
}
