use std::collections::VecDeque;
use std::sync::Mutex;

use crate::{WifiAwareEffects, WifiAwareError, WifiAwareReceivedFile};

/// One file as it crossed the mock air: the id it was addressed to and
/// what the receiver gets (the sender's id in `file.peer_id`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AddressedWifiAwareFile {
    pub recipient_id: String,
    pub file: WifiAwareReceivedFile,
}

/// Mock of one device's WiFi-Aware radio with DIRECTIONAL queues, like
/// the real thing: `send_file` fills this device's `outbox` (the test's
/// air-gap ferry drains it via [`Self::take_sent_file`] and delivers into
/// the peer's mock via [`Self::deliver_file`]); `receive_file` only ever
/// sees what was delivered. A single shared queue looked simpler but lied:
/// a device could consume its own outbound files, and a bidirectional
/// ferry bounced an undelivered file straight back to its sender.
/// Addressed like the real wire: a send names its sender and recipient,
/// and a receive takes only what was addressed to the id it listens as.
pub struct MockWifiAware {
    available: Mutex<bool>,
    outbox: Mutex<VecDeque<AddressedWifiAwareFile>>,
    inbox: Mutex<VecDeque<AddressedWifiAwareFile>>,
    /// Whom a delivery is told ([`Self::on_delivery`]).
    on_delivery: Mutex<Option<Box<dyn Fn() + Send + Sync>>>,
}

impl Default for MockWifiAware {
    fn default() -> Self {
        Self {
            available: Mutex::new(true),
            outbox: Mutex::new(VecDeque::new()),
            inbox: Mutex::new(VecDeque::new()),
            on_delivery: Mutex::new(None),
        }
    }
}

impl MockWifiAware {
    /// Simulates a device without WiFi Aware (missing hardware, Android
    /// below API 29) — integration tests flip this to exercise the
    /// transport gate.
    pub fn set_available(&mut self, available: bool) {
        *self.available.lock().unwrap() = available;
    }

    /// Drains the oldest file this device sent — the ferry side of the
    /// air gap (see the type doc). `None` when nothing is pending.
    pub fn take_sent_file(&self) -> Option<AddressedWifiAwareFile> {
        self.outbox.lock().unwrap().pop_front()
    }

    /// Delivers a file into this device's receive queue — the other ferry
    /// side; the next `receive_file` for its recipient id returns it. By
    /// `&self`, as the take is: a ferry runs while a receive waits on the
    /// same mock (`MockWire`'s held receive).
    pub fn deliver_file(&self, file: AddressedWifiAwareFile) {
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

impl WifiAwareEffects for MockWifiAware {
    fn is_available(&self) -> Result<bool, WifiAwareError> {
        Ok(*self.available.lock().unwrap())
    }

    fn send_file(
        &self,
        own_id: String,
        peer_id: String,
        file_name: String,
        data: Vec<u8>,
    ) -> Result<(), WifiAwareError> {
        if !*self.available.lock().unwrap() {
            return Err(WifiAwareError::NotAvailable(
                "Wi-Fi aware disabled in mock".to_string(),
            ));
        }

        self.outbox
            .lock()
            .unwrap()
            .push_back(AddressedWifiAwareFile {
                recipient_id: peer_id,
                file: WifiAwareReceivedFile {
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
    ) -> Result<WifiAwareReceivedFile, WifiAwareError> {
        let mut inbox = self.inbox.lock().unwrap();
        let position = inbox
            .iter()
            .position(|delivered| delivered.recipient_id == own_id)
            .ok_or(WifiAwareError::Timeout)?;
        inbox
            .remove(position)
            .map(|delivered| delivered.file)
            .ok_or(WifiAwareError::Timeout)
    }
}
