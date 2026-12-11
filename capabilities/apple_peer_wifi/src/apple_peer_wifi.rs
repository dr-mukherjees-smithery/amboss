//! [`ApplePeerWifiEffects`] of the device the app runs on: AWDL through
//! Network.framework on iOS (`apple.rs`). Elsewhere — Android, which has no
//! AWDL, macOS, Linux, CI — it is unavailable.

use crate::{
    ApplePeerWifiConfig, ApplePeerWifiEffects, ApplePeerWifiError, ApplePeerWifiReceivedFile,
};

#[cfg(target_os = "ios")]
use crate::apple as platform;

/// [`ApplePeerWifiEffects`] of the device the app runs on, listening and
/// looking for peers under the configured Bonjour service type.
pub struct ApplePeerWifiCapability {
    config: ApplePeerWifiConfig,
}

impl ApplePeerWifiCapability {
    /// The capability whose phones find each other under `config`'s
    /// service type.
    pub fn new(config: ApplePeerWifiConfig) -> Self {
        Self { config }
    }
}

impl ApplePeerWifiEffects for ApplePeerWifiCapability {
    fn is_available(&self) -> Result<bool, ApplePeerWifiError> {
        platform::is_available()
    }

    fn send_file(
        &self,
        own_id: String,
        peer_id: String,
        file_name: String,
        data: Vec<u8>,
    ) -> Result<(), ApplePeerWifiError> {
        platform::send_file(
            self.config.service_type(),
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
    ) -> Result<ApplePeerWifiReceivedFile, ApplePeerWifiError> {
        let bytes =
            platform::receive_file(self.config.service_type(), own_id.as_str(), timeout_ms)?;
        decode_received_file(bytes.as_slice())
    }
}

/// The platform hands a received file over as `[sender][fileName][data]`,
/// each big-endian u32-length-prefixed.
fn decode_received_file(bytes: &[u8]) -> Result<ApplePeerWifiReceivedFile, ApplePeerWifiError> {
    let mut cursor = 0usize;
    let peer_id = read_string(bytes, &mut cursor)?;
    let file_name = read_string(bytes, &mut cursor)?;
    let data = read_bytes(bytes, &mut cursor)?;
    Ok(ApplePeerWifiReceivedFile {
        peer_id,
        file_name,
        data,
    })
}

fn truncated() -> ApplePeerWifiError {
    ApplePeerWifiError::TransferFailed("Apple peer-to-peer payload truncated".to_string())
}

/// The `len` bytes at `cursor`, which moves past them.
fn take<'a>(
    bytes: &'a [u8],
    cursor: &mut usize,
    len: usize,
) -> Result<&'a [u8], ApplePeerWifiError> {
    let end = cursor.checked_add(len).ok_or_else(truncated)?;
    let taken = bytes.get(*cursor..end).ok_or_else(truncated)?;
    *cursor = end;
    Ok(taken)
}

fn read_u32(bytes: &[u8], cursor: &mut usize) -> Result<u32, ApplePeerWifiError> {
    let raw: [u8; 4] = take(bytes, cursor, 4)?
        .try_into()
        .map_err(|_| truncated())?;
    Ok(u32::from_be_bytes(raw))
}

fn read_bytes(bytes: &[u8], cursor: &mut usize) -> Result<Vec<u8>, ApplePeerWifiError> {
    let len = usize::try_from(read_u32(bytes, cursor)?).map_err(|_| truncated())?;
    take(bytes, cursor, len).map(<[u8]>::to_vec)
}

fn read_string(bytes: &[u8], cursor: &mut usize) -> Result<String, ApplePeerWifiError> {
    let raw = read_bytes(bytes, cursor)?;
    String::from_utf8(raw).map_err(|err| ApplePeerWifiError::TransferFailed(err.to_string()))
}

#[cfg(not(target_os = "ios"))]
mod platform {
    use crate::ApplePeerWifiError;

    pub fn is_available() -> Result<bool, ApplePeerWifiError> {
        Ok(false)
    }

    pub fn send_file(
        service_type: &str,
        _own_id: &str,
        _peer_id: &str,
        _file_name: &str,
        _data: &[u8],
    ) -> Result<(), ApplePeerWifiError> {
        asked_under(service_type);
        Err(ApplePeerWifiError::NotSupported)
    }

    pub fn receive_file(
        service_type: &str,
        _own_id: &str,
        _timeout_ms: u64,
    ) -> Result<Vec<u8>, ApplePeerWifiError> {
        asked_under(service_type);
        Err(ApplePeerWifiError::NotSupported)
    }

    #[cfg(test)]
    thread_local! {
        /// The service types this thread's platform calls were made under.
        pub static ASKED_UNDER: std::cell::RefCell<Vec<String>> =
            const { std::cell::RefCell::new(Vec::new()) };
    }

    #[cfg(test)]
    fn asked_under(service_type: &str) {
        ASKED_UNDER.with_borrow_mut(|asked| asked.push(service_type.to_owned()));
    }

    #[cfg(not(test))]
    fn asked_under(_service_type: &str) {}
}

#[cfg(test)]
mod tests {
    use super::*;

    fn blob(out: &mut Vec<u8>, bytes: &[u8]) {
        out.extend_from_slice(&u32::try_from(bytes.len()).unwrap().to_be_bytes());
        out.extend_from_slice(bytes);
    }

    // Scenario: the Swift wire hands a received file over as `[sender]
    // [fileName][data]`, big-endian u32-length-prefixed: decoded, the
    // sender's id is the file's peer; a cut-off payload is an error, not a
    // short file.
    #[test]
    fn a_received_file_decodes_from_the_platforms_framing() {
        let mut framed = Vec::new();
        blob(&mut framed, b"sender-transfer-id");
        blob(&mut framed, b"manifest.bin");
        blob(&mut framed, &[1, 2, 3, 0, 255]);
        assert_eq!(
            decode_received_file(&framed).unwrap(),
            ApplePeerWifiReceivedFile {
                peer_id: "sender-transfer-id".to_string(),
                file_name: "manifest.bin".to_string(),
                data: vec![1, 2, 3, 0, 255],
            }
        );
        framed.truncate(framed.len() - 1);
        assert!(matches!(
            decode_received_file(&framed),
            Err(ApplePeerWifiError::TransferFailed(_))
        ));
    }

    // Scenario: a length prefix beyond the payload, or a name that is no
    // UTF-8, is a failed transfer, never a panic.
    #[test]
    fn a_broken_frame_is_a_failed_transfer() {
        let mut huge = u32::MAX.to_be_bytes().to_vec();
        huge.extend_from_slice(b"short");
        assert!(matches!(
            decode_received_file(&huge),
            Err(ApplePeerWifiError::TransferFailed(_))
        ));
        assert!(matches!(
            decode_received_file(&[0, 0]),
            Err(ApplePeerWifiError::TransferFailed(_))
        ));
        let mut not_utf8 = Vec::new();
        blob(&mut not_utf8, &[0xff, 0xfe]);
        blob(&mut not_utf8, b"name");
        blob(&mut not_utf8, b"");
        assert!(matches!(
            decode_received_file(&not_utf8),
            Err(ApplePeerWifiError::TransferFailed(_))
        ));
    }

    // Scenario: the capability hands its configured Bonjour service type
    // to every platform call that listens or looks for a peer, unchanged.
    // Off iOS the platform is unavailable, and records what it was asked.
    #[cfg(not(target_os = "ios"))]
    #[test]
    fn the_config_reaches_the_platform_call_unchanged() {
        let config = crate::apple_peer_wifi_config!("_example-app._tcp");
        let capability = ApplePeerWifiCapability::new(config);
        assert!(!capability.is_available().unwrap());
        assert!(matches!(
            capability.send_file(
                "own".to_string(),
                "peer".to_string(),
                "file.bin".to_string(),
                vec![1]
            ),
            Err(ApplePeerWifiError::NotSupported)
        ));
        assert!(matches!(
            capability.receive_file("own".to_string(), 1),
            Err(ApplePeerWifiError::NotSupported)
        ));
        assert_eq!(
            platform::ASKED_UNDER.with_borrow(Clone::clone),
            vec![
                "_example-app._tcp".to_string(),
                "_example-app._tcp".to_string()
            ]
        );
    }
}
