//! The channel on a device: the transport over the platform's Bluetooth
//! primitives, installed as the platform's events, with a closer thread
//! for the kept links and the generic layer's platform events mapped to the
//! channel's.

use std::sync::{Arc, OnceLock};
use std::thread;
use std::time::Duration;

use amboss_ble::{BleEvent, GattEvents, GattPlatform};

use crate::session::{Clock, SystemClock};
use crate::transport::Transport;
use crate::{FoundPeer, NearbyConfig, NearbyEffects, NearbyError, NearbyEvent, platform_events};

/// The platform's primitives on this device: Android's, iOS's, or a mock
/// refusing everything where there is no radio (a host build).
#[cfg(target_os = "android")]
pub type DevicePlatform = amboss_ble::AndroidGatt;
#[cfg(target_os = "ios")]
pub type DevicePlatform = amboss_ble::AppleGatt;
#[cfg(not(any(target_os = "android", target_os = "ios")))]
pub type DevicePlatform = amboss_ble::MockGatt;

/// How often the closer looks for kept links idle by now while one is
/// kept; it sleeps until the next is due, at most this long.
const CLOSER_POLL_MS: u64 = 1_000;

/// The process made a channel: the platform's GATT events and platform events are
/// installed once, a second channel runs beside the first without them.
static MADE: OnceLock<()> = OnceLock::new();

/// The nearby channel on this device's radio.
pub struct DeviceNearby<P: GattPlatform + 'static> {
    transport: Arc<Transport<P, SystemClock>>,
}

impl DeviceNearby<DevicePlatform> {
    /// The channel on this device's platform, configured once per process:
    /// a second one with another configuration keeps the first's.
    pub fn for_device(config: NearbyConfig) -> Self {
        #[cfg(not(any(target_os = "android", target_os = "ios")))]
        let platform = {
            let mock = amboss_ble::MockGatt::default();
            mock.fail_with(Some(amboss_ble::BleFailure::NotSupported));
            mock
        };
        #[cfg(any(target_os = "android", target_os = "ios"))]
        let platform = DevicePlatform::new(amboss_ble::GattLimits::default());
        Self::new(platform, config)
    }
}

impl<P: GattPlatform + 'static> DeviceNearby<P> {
    /// The channel over `platform`, its transport installed as the platform's
    /// events (once per process), the generic layer's platform events routed
    /// into it, its closer started.
    pub fn new(platform: P, config: NearbyConfig) -> Self {
        let transport = Arc::new(Transport::new(platform, SystemClock, config));
        if MADE.set(()).is_err() {
            log::warn!(
                target: crate::LOG_TARGET,
                "a nearby channel was made before; this one hears no platform events"
            );
            return Self { transport };
        }
        let events: Arc<dyn GattEvents> = transport.clone();
        if !amboss_ble::events::install(events) {
            log::warn!(target: crate::LOG_TARGET, "the platform's events were installed before");
        }
        let seen = Arc::downgrade(&transport);
        amboss_ble::platform_events::install(Arc::new(move |event| match event {
            BleEvent::Seen { address, uuids16 } => {
                if let Some(transport) = seen.upgrade() {
                    transport.advert_seen(&address, 0, &uuids16);
                }
            }
            BleEvent::BluetoothBack => platform_events::report(NearbyEvent::BluetoothBack),
            BleEvent::ScanDeaf(what) => platform_events::report(NearbyEvent::Deaf(what.into())),
        }));
        Self::start_closer(Arc::downgrade(&transport));
        Self { transport }
    }

    /// The kept links' closer: sleeps until the next idle close is due (or
    /// a second), closes what is idle, until the transport is gone.
    fn start_closer(transport: std::sync::Weak<Transport<P, SystemClock>>) {
        thread::Builder::new()
            .name("amboss.nearby.closer".into())
            .spawn(move || {
                while let Some(transport) = transport.upgrade() {
                    let next = transport.close_idle();
                    let now = SystemClock.now_ms();
                    let wait = next
                        .map(|due| u64::try_from(due - now).unwrap_or(0))
                        .unwrap_or(CLOSER_POLL_MS)
                        .clamp(1, CLOSER_POLL_MS);
                    drop(transport);
                    thread::sleep(Duration::from_millis(wait));
                }
            })
            .map(drop)
            .unwrap_or_else(|error| {
                log::error!(target: crate::LOG_TARGET, "the closer did not start: {error}");
            });
    }

    pub fn transport(&self) -> &Transport<P, SystemClock> {
        &self.transport
    }
}

impl<P: GattPlatform + 'static> NearbyEffects for DeviceNearby<P> {
    fn start_advertising(&self, rank: u16, owe_tags: Vec<u16>) -> Result<(), NearbyError> {
        self.transport.advertise(rank, &owe_tags)
    }

    fn stop_advertising(&self) -> Result<(), NearbyError> {
        self.transport.stop_advertising()
    }

    fn scan(
        &self,
        timeout_ms: u64,
        connect_up_to_rank: u16,
    ) -> Result<Vec<FoundPeer>, NearbyError> {
        self.transport.scan(timeout_ms, connect_up_to_rank)
    }

    fn start_sighting(&self) -> Result<(), NearbyError> {
        self.transport.start_sighting()
    }

    fn stop_sighting(&self) -> Result<(), NearbyError> {
        self.transport.stop_sighting()
    }

    fn read_identity(&self, address: String) -> Result<Vec<u8>, NearbyError> {
        self.transport.read_identity(&address)
    }

    fn collect_outbox(&self, address: String, _timeout_ms: u64) -> Result<bool, NearbyError> {
        self.transport.collect(&address)
    }

    fn hidden_when_backgrounded(&self) -> Result<bool, NearbyError> {
        Ok(cfg!(target_os = "ios"))
    }

    fn start_listener(&self, identity_payload: Vec<u8>) -> Result<(), NearbyError> {
        self.transport.open_server(identity_payload)
    }

    fn stop_listener(&self) -> Result<(), NearbyError> {
        self.transport.close_server()
    }

    fn send(&self, address: String, frames: Vec<Vec<u8>>) -> Result<(), NearbyError> {
        self.transport.send(&address, frames)
    }

    fn release_links(&self, addresses: Vec<String>) -> Result<(), NearbyError> {
        self.transport.release(&addresses);
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::nearby_gatt::fixture::config;

    // Scenario: on a host there is no radio — the channel is made, and
    // every call on the radio says Bluetooth is not supported.
    #[test]
    fn a_host_build_has_no_radio() {
        let nearby = DeviceNearby::for_device(config());
        assert!(matches!(
            nearby.start_advertising(0x3000, vec![]),
            Err(NearbyError::NotSupported)
        ));
        assert!(matches!(
            nearby.start_listener(vec![1]),
            Err(NearbyError::NotSupported)
        ));
        assert!(nearby.config_is(&config()));
    }

    impl<P: GattPlatform + 'static> DeviceNearby<P> {
        fn config_is(&self, config: &NearbyConfig) -> bool {
            self.transport.config() == config
        }
    }
}
