use std::collections::VecDeque;
use std::sync::Mutex;

use crate::{ApplePeerWifiEffects, ApplePeerWifiError, ApplePeerWifiReceivedFile};

/// One file as it crossed the mock air: the id it was addressed to and
/// what the receiver gets (the sender's id in `file.peer_id`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AddressedApplePeerWifiFile {
    pub recipient_id: String,
    pub file: ApplePeerWifiReceivedFile,
}

/// Mock of one device's Apple peer-to-peer Wi-Fi radio with DIRECTIONAL queues, like
/// the real thing: `send_file` fills this device's `outbox` (the test's
/// air-gap ferry drains it via [`Self::take_sent_file`] and delivers into
/// the peer's mock via [`Self::deliver_file`]); `receive_file` only ever
/// sees what was delivered. A single shared queue looked simpler but lied:
/// a device could consume its own outbound files, and a bidirectional
/// ferry bounced an undelivered file straight back to its sender.
/// Addressed like the real wire: a send names its sender and recipient,
/// and a receive takes only what was addressed to the id it listens as.
pub struct MockApplePeerWifi {
    available: Mutex<bool>,
    outbox: Mutex<VecDeque<AddressedApplePeerWifiFile>>,
    inbox: Mutex<VecDeque<AddressedApplePeerWifiFile>>,
    /// Whom a delivery is told ([`Self::on_delivery`]).
    on_delivery: Mutex<Option<Box<dyn Fn() + Send + Sync>>>,
}

/// Starts UNAVAILABLE — the Android case, which the scenarios assume
/// unless they make a device an iPhone with [`Self::set_available`].
impl Default for MockApplePeerWifi {
    fn default() -> Self {
        Self {
            available: Mutex::new(false),
            outbox: Mutex::new(VecDeque::new()),
            inbox: Mutex::new(VecDeque::new()),
            on_delivery: Mutex::new(None),
        }
    }
}

impl MockApplePeerWifi {
    /// `true` makes the device an iPhone (Apple peer-to-peer Wi-Fi is on
    /// every one); `false` an Android.
    pub fn set_available(&mut self, available: bool) {
        *self.available.lock().unwrap() = available;
    }

    /// Drains the oldest file this device sent — the ferry side of the
    /// air gap (see the type doc). `None` when nothing is pending.
    pub fn take_sent_file(&self) -> Option<AddressedApplePeerWifiFile> {
        self.outbox.lock().unwrap().pop_front()
    }

    /// Delivers a file into this device's receive queue — the other ferry
    /// side; the next `receive_file` for its recipient id returns it. By
    /// `&self`, as the take is: a ferry runs while a receive waits on the
    /// same mock (`MockWire`'s held receive).
    pub fn deliver_file(&self, file: AddressedApplePeerWifiFile) {
        self.inbox.lock().unwrap().push_back(file);
        if let Some(told) = &*self.on_delivery.lock().unwrap() {
            told();
        }
    }

    /// `told` hears every delivery, after its file lies in the receive
    /// queue – a receive waiting for one looks again (`MockWire`'s held
    /// receive). One listener: a later one replaces it.
    pub fn on_delivery(&self, told: impl Fn() + Send + Sync + 'static) {
        *self.on_delivery.lock().unwrap() = Some(Box::new(told));
    }
}

impl ApplePeerWifiEffects for MockApplePeerWifi {
    fn is_available(&self) -> Result<bool, ApplePeerWifiError> {
        Ok(*self.available.lock().unwrap())
    }

    fn send_file(
        &self,
        own_id: String,
        peer_id: String,
        file_name: String,
        data: Vec<u8>,
    ) -> Result<(), ApplePeerWifiError> {
        if !*self.available.lock().unwrap() {
            return Err(ApplePeerWifiError::NotAvailable(
                "Apple peer-to-peer disabled in mock".to_string(),
            ));
        }

        self.outbox
            .lock()
            .unwrap()
            .push_back(AddressedApplePeerWifiFile {
                recipient_id: peer_id,
                file: ApplePeerWifiReceivedFile {
                    peer_id: own_id,
                    file_name,
                    data,
                },
            });
        Ok(())
    }

    fn receive_file(
        &self,
        own_id: String,
        _timeout_ms: u64,
    ) -> Result<ApplePeerWifiReceivedFile, ApplePeerWifiError> {
        let mut inbox = self.inbox.lock().unwrap();
        let position = inbox
            .iter()
            .position(|delivered| delivered.recipient_id == own_id)
            .ok_or(ApplePeerWifiError::Timeout)?;
        inbox
            .remove(position)
            .map(|delivered| delivered.file)
            .ok_or(ApplePeerWifiError::Timeout)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    // Scenario: a mock starts as an Android — unavailable, and a send is
    // refused — until a test makes it an iPhone.
    #[test]
    fn a_mock_starts_unavailable() {
        let mut radio = MockApplePeerWifi::default();
        assert!(!radio.is_available().unwrap());
        assert!(matches!(
            radio.send_file("a".into(), "b".into(), "f".into(), vec![1]),
            Err(ApplePeerWifiError::NotAvailable(_))
        ));
        radio.set_available(true);
        assert!(radio.is_available().unwrap());
    }

    // Scenario: a sent file waits in the sender's outbox, never in its own
    // inbox; ferried to the peer, it is received there only by the id it
    // was addressed to, with the sender's id as its peer.
    #[test]
    fn a_ferried_file_reaches_only_its_recipient() {
        let mut sender = MockApplePeerWifi::default();
        let receiver = MockApplePeerWifi::default();
        sender.set_available(true);
        sender
            .send_file("alice".into(), "bob".into(), "image.jpg".into(), vec![7, 8])
            .unwrap();
        assert!(matches!(
            sender.receive_file("alice".into(), 0),
            Err(ApplePeerWifiError::Timeout)
        ));
        let crossed = sender.take_sent_file().unwrap();
        assert_eq!(crossed.recipient_id, "bob");
        assert_eq!(sender.take_sent_file(), None);
        receiver.deliver_file(crossed);
        assert!(matches!(
            receiver.receive_file("carol".into(), 0),
            Err(ApplePeerWifiError::Timeout)
        ));
        assert_eq!(
            receiver.receive_file("bob".into(), 0).unwrap(),
            ApplePeerWifiReceivedFile {
                peer_id: "alice".to_string(),
                file_name: "image.jpg".to_string(),
                data: vec![7, 8],
            }
        );
        assert!(matches!(
            receiver.receive_file("bob".into(), 0),
            Err(ApplePeerWifiError::Timeout)
        ));
    }
}
