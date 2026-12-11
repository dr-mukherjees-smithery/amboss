//! The Wi-Fi Aware contract on the device the app runs on: iOS 26
//! (`apple.rs`, `swift/WifiAware.swift`) and Android (`android.rs`,
//! `WifiAwareTransfer.kt`). Elsewhere — macOS, Mac Catalyst, Linux, CI —
//! the radio is unavailable and every transfer is
//! [`WifiAwareError::NotSupported`]. The [`WifiAwareConfig`] the capability
//! is built with goes into every platform call as arguments.

use crate::{WifiAwareConfig, WifiAwareEffects, WifiAwareError, WifiAwareReceivedFile};

/// [`WifiAwareEffects`] of the device the app runs on.
pub struct WifiAwareCapability {
    wire: Wire<DeviceRadio>,
}

impl WifiAwareCapability {
    /// The capability publishing and subscribing to `config`'s service.
    pub fn new(config: WifiAwareConfig) -> Self {
        Self {
            wire: Wire {
                config,
                radio: DeviceRadio,
            },
        }
    }

    /// Shows the platform's Wi-Fi Aware pairing — iOS 26 only (its
    /// DeviceDiscoveryUI sheet): `find` picks a nearby phone to pair with,
    /// else this phone waits to be found. Android pairs inside its data
    /// path ([`WifiAwareError::NotSupported`]).
    pub fn present_pairing(&self, find: bool) -> Result<(), WifiAwareError> {
        self.wire.present_pairing(find)
    }
}

impl WifiAwareEffects for WifiAwareCapability {
    fn is_available(&self) -> Result<bool, WifiAwareError> {
        self.wire.is_available()
    }

    fn send_file(
        &self,
        own_id: String,
        peer_id: String,
        file_name: String,
        data: Vec<u8>,
    ) -> Result<(), WifiAwareError> {
        self.wire.send_file(own_id, peer_id, file_name, data)
    }

    fn receive_file(
        &self,
        own_id: String,
        timeout_ms: u64,
    ) -> Result<WifiAwareReceivedFile, WifiAwareError> {
        self.wire.receive_file(own_id, timeout_ms)
    }
}

/// The platform calls, each handed the configuration.
trait Radio {
    fn is_available(&self, config: &WifiAwareConfig) -> Result<bool, WifiAwareError>;

    fn send_file(
        &self,
        config: &WifiAwareConfig,
        own_id: &str,
        peer_id: &str,
        file_name: &str,
        data: &[u8],
    ) -> Result<(), WifiAwareError>;

    /// The received file, framed `[sender][fileName][data]`.
    fn receive_file(
        &self,
        config: &WifiAwareConfig,
        own_id: &str,
        timeout_ms: u64,
    ) -> Result<Vec<u8>, WifiAwareError>;

    fn present_pairing(&self, config: &WifiAwareConfig, find: bool) -> Result<(), WifiAwareError>;
}

/// The capability's logic over a [`Radio`]: the device's, or a test's.
struct Wire<R> {
    config: WifiAwareConfig,
    radio: R,
}

impl<R: Radio> Wire<R> {
    fn present_pairing(&self, find: bool) -> Result<(), WifiAwareError> {
        self.radio.present_pairing(&self.config, find)
    }
}

impl<R: Radio> WifiAwareEffects for Wire<R> {
    fn is_available(&self) -> Result<bool, WifiAwareError> {
        self.radio.is_available(&self.config)
    }

    fn send_file(
        &self,
        own_id: String,
        peer_id: String,
        file_name: String,
        data: Vec<u8>,
    ) -> Result<(), WifiAwareError> {
        self.radio.send_file(
            &self.config,
            own_id.as_str(),
            peer_id.as_str(),
            file_name.as_str(),
            data.as_slice(),
        )
    }

    fn receive_file(
        &self,
        own_id: String,
        timeout_ms: u64,
    ) -> Result<WifiAwareReceivedFile, WifiAwareError> {
        let bytes = self
            .radio
            .receive_file(&self.config, own_id.as_str(), timeout_ms)?;
        decode_received_file(bytes.as_slice())
    }
}

/// The radio of the device the app runs on.
struct DeviceRadio;

#[cfg(all(target_os = "ios", not(target_abi = "macabi")))]
impl Radio for DeviceRadio {
    fn is_available(&self, config: &WifiAwareConfig) -> Result<bool, WifiAwareError> {
        crate::apple::is_available(config.service_name())
    }

    fn send_file(
        &self,
        config: &WifiAwareConfig,
        own_id: &str,
        peer_id: &str,
        file_name: &str,
        data: &[u8],
    ) -> Result<(), WifiAwareError> {
        crate::apple::send_file(config.service_name(), own_id, peer_id, file_name, data)
    }

    fn receive_file(
        &self,
        config: &WifiAwareConfig,
        own_id: &str,
        timeout_ms: u64,
    ) -> Result<Vec<u8>, WifiAwareError> {
        crate::apple::receive_file(config.service_name(), own_id, timeout_ms)
    }

    fn present_pairing(&self, config: &WifiAwareConfig, find: bool) -> Result<(), WifiAwareError> {
        crate::apple::present_pairing(config.service_name(), find)
    }
}

#[cfg(target_os = "android")]
impl Radio for DeviceRadio {
    fn is_available(&self, _config: &WifiAwareConfig) -> Result<bool, WifiAwareError> {
        crate::android::is_available()
    }

    fn send_file(
        &self,
        config: &WifiAwareConfig,
        own_id: &str,
        peer_id: &str,
        file_name: &str,
        data: &[u8],
    ) -> Result<(), WifiAwareError> {
        crate::android::send_file(
            config.service_name(),
            config.passphrase(),
            own_id,
            peer_id,
            file_name,
            data,
        )
    }

    fn receive_file(
        &self,
        config: &WifiAwareConfig,
        own_id: &str,
        timeout_ms: u64,
    ) -> Result<Vec<u8>, WifiAwareError> {
        crate::android::receive_file(
            config.service_name(),
            config.passphrase(),
            own_id,
            timeout_ms,
        )
    }

    fn present_pairing(
        &self,
        _config: &WifiAwareConfig,
        _find: bool,
    ) -> Result<(), WifiAwareError> {
        Err(WifiAwareError::NotSupported)
    }
}

#[cfg(not(any(
    all(target_os = "ios", not(target_abi = "macabi")),
    target_os = "android"
)))]
impl Radio for DeviceRadio {
    fn is_available(&self, _config: &WifiAwareConfig) -> Result<bool, WifiAwareError> {
        Ok(false)
    }

    fn send_file(
        &self,
        _config: &WifiAwareConfig,
        _own_id: &str,
        _peer_id: &str,
        _file_name: &str,
        _data: &[u8],
    ) -> Result<(), WifiAwareError> {
        Err(WifiAwareError::NotSupported)
    }

    fn receive_file(
        &self,
        _config: &WifiAwareConfig,
        _own_id: &str,
        _timeout_ms: u64,
    ) -> Result<Vec<u8>, WifiAwareError> {
        Err(WifiAwareError::NotSupported)
    }

    fn present_pairing(
        &self,
        _config: &WifiAwareConfig,
        _find: bool,
    ) -> Result<(), WifiAwareError> {
        Err(WifiAwareError::NotSupported)
    }
}

fn decode_received_file(bytes: &[u8]) -> Result<WifiAwareReceivedFile, WifiAwareError> {
    let (peer_id, rest) = read_string(bytes)?;
    let (file_name, rest) = read_string(rest)?;
    let (data, _) = read_bytes(rest)?;
    Ok(WifiAwareReceivedFile {
        peer_id,
        file_name,
        data: data.to_vec(),
    })
}

fn truncated() -> WifiAwareError {
    WifiAwareError::TransferFailed("Wi-Fi Aware payload truncated".to_string())
}

/// One big-endian u32-length-prefixed blob off the front of `bytes`, and
/// what follows it.
fn read_bytes(bytes: &[u8]) -> Result<(&[u8], &[u8]), WifiAwareError> {
    let (length, rest) = bytes.split_first_chunk::<4>().ok_or_else(truncated)?;
    let length = usize::try_from(u32::from_be_bytes(*length)).map_err(|_| truncated())?;
    rest.split_at_checked(length).ok_or_else(truncated)
}

fn read_string(bytes: &[u8]) -> Result<(String, &[u8]), WifiAwareError> {
    let (raw, rest) = read_bytes(bytes)?;
    String::from_utf8(raw.to_vec())
        .map(|text| (text, rest))
        .map_err(|err| WifiAwareError::TransferFailed(err.to_string()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Mutex;

    fn blob(out: &mut Vec<u8>, bytes: &[u8]) {
        out.extend_from_slice(&u32::try_from(bytes.len()).unwrap().to_be_bytes());
        out.extend_from_slice(bytes);
    }

    fn config() -> WifiAwareConfig {
        crate::wifi_aware_config!("_example-aware._tcp", "example-ndp-v1")
    }

    // Scenario: Android's `WifiAwareFrames.received` and the iOS wire hand
    // a received file over as `[sender][fileName][data]`, big-endian
    // u32-length-prefixed: decoded, the sender's id is the file's peer; a
    // cut-off payload is an error, not a short file.
    #[test]
    fn a_received_file_decodes_from_the_platforms_framing() {
        let mut framed = Vec::new();
        blob(&mut framed, b"sender-transfer-id");
        blob(&mut framed, b"manifest.bin");
        blob(&mut framed, &[1, 2, 3, 0, 255]);
        assert_eq!(
            decode_received_file(&framed).unwrap(),
            WifiAwareReceivedFile {
                peer_id: "sender-transfer-id".to_string(),
                file_name: "manifest.bin".to_string(),
                data: vec![1, 2, 3, 0, 255],
            }
        );
        framed.truncate(framed.len() - 1);
        assert!(matches!(
            decode_received_file(&framed),
            Err(WifiAwareError::TransferFailed(_))
        ));
    }

    /// A radio that notes the configuration and arguments of each call and
    /// answers a receive with `received`.
    #[derive(Default)]
    struct Recorder {
        calls: Mutex<Vec<String>>,
        received: Vec<u8>,
    }

    impl Recorder {
        fn note(&self, config: &WifiAwareConfig, call: String) {
            self.calls.lock().unwrap().push(format!(
                "{call} on {} with {}",
                config.service_name(),
                config.passphrase()
            ));
        }
    }

    impl Radio for Recorder {
        fn is_available(&self, config: &WifiAwareConfig) -> Result<bool, WifiAwareError> {
            self.note(config, "is_available".to_string());
            Ok(true)
        }

        fn send_file(
            &self,
            config: &WifiAwareConfig,
            own_id: &str,
            peer_id: &str,
            file_name: &str,
            data: &[u8],
        ) -> Result<(), WifiAwareError> {
            self.note(
                config,
                format!("send {file_name} {data:?} from {own_id} to {peer_id}"),
            );
            Ok(())
        }

        fn receive_file(
            &self,
            config: &WifiAwareConfig,
            own_id: &str,
            timeout_ms: u64,
        ) -> Result<Vec<u8>, WifiAwareError> {
            self.note(config, format!("receive as {own_id} for {timeout_ms} ms"));
            Ok(self.received.clone())
        }

        fn present_pairing(
            &self,
            config: &WifiAwareConfig,
            find: bool,
        ) -> Result<(), WifiAwareError> {
            self.note(config, format!("pairing find={find}"));
            Ok(())
        }
    }

    // Scenario: the configuration the capability was built with reaches
    // every platform call unchanged, next to the call's own arguments; the
    // platform's framed answer to a receive comes back decoded.
    #[test]
    fn the_config_reaches_every_platform_call_unchanged() {
        let mut received = Vec::new();
        blob(&mut received, b"peer");
        blob(&mut received, b"image.jpg");
        blob(&mut received, &[9]);
        let wire = Wire {
            config: config(),
            radio: Recorder {
                received,
                ..Recorder::default()
            },
        };

        assert!(wire.is_available().unwrap());
        wire.send_file(
            "me".to_string(),
            "peer".to_string(),
            "image.jpg".to_string(),
            vec![1, 2],
        )
        .unwrap();
        assert_eq!(
            wire.receive_file("me".to_string(), 500).unwrap(),
            WifiAwareReceivedFile {
                peer_id: "peer".to_string(),
                file_name: "image.jpg".to_string(),
                data: vec![9],
            }
        );
        wire.present_pairing(true).unwrap();

        assert_eq!(
            *wire.radio.calls.lock().unwrap(),
            vec![
                "is_available on _example-aware._tcp with example-ndp-v1",
                "send image.jpg [1, 2] from me to peer on _example-aware._tcp with example-ndp-v1",
                "receive as me for 500 ms on _example-aware._tcp with example-ndp-v1",
                "pairing find=true on _example-aware._tcp with example-ndp-v1",
            ]
        );
    }

    // Scenario: on an iPhone or the simulator, a build without the
    // entitlement's Info.plist key (a test binary has none) reports Wi-Fi
    // Aware unavailable through Swift, and a send or receive fails without
    // touching the framework.
    #[cfg(all(target_os = "ios", not(target_abi = "macabi")))]
    #[test]
    fn an_unentitled_ios_build_has_no_wifi_aware() {
        let capability = WifiAwareCapability::new(config());
        assert!(!capability.is_available().unwrap());
        assert!(matches!(
            capability.send_file("me".into(), "peer".into(), "f".into(), vec![1]),
            Err(WifiAwareError::TransferFailed(_))
        ));
        assert!(matches!(
            capability.receive_file("me".into(), 1),
            Err(WifiAwareError::TransferFailed(_))
        ));
        assert!(matches!(
            capability.present_pairing(true),
            Err(WifiAwareError::NotAvailable(_))
        ));
    }

    // Scenario: off iOS and Android the radio is not there: unavailable,
    // and every transfer is not supported.
    #[cfg(not(any(target_os = "ios", target_os = "android")))]
    #[test]
    fn a_host_has_no_wifi_aware() {
        let capability = WifiAwareCapability::new(config());
        assert!(!capability.is_available().unwrap());
        assert!(matches!(
            capability.send_file("me".into(), "peer".into(), "f".into(), vec![]),
            Err(WifiAwareError::NotSupported)
        ));
        assert!(matches!(
            capability.receive_file("me".into(), 1),
            Err(WifiAwareError::NotSupported)
        ));
        assert!(matches!(
            capability.present_pairing(false),
            Err(WifiAwareError::NotSupported)
        ));
    }
}
