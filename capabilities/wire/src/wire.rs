use std::sync::Arc;

use amboss_apple_peer_wifi::{ApplePeerWifiCapability, ApplePeerWifiConfig, ApplePeerWifiEffects};
use amboss_hotspot::{HotspotCapability, HotspotEffects};
use amboss_wifi_aware::{WifiAwareCapability, WifiAwareConfig, WifiAwareEffects};

use crate::{
    WireEffects, WireError, WireEvent, WireHandle, WireKind, WirePhase, WirePhaseChange,
    WireReceivedFile, WireTransports,
};

/// Where an attach reports a phase.
type Reporter = Arc<dyn Fn(WireEvent) + Send + Sync>;

/// [`WireEffects`] over the three transports' own capabilities: each call
/// goes to the transport the wire's kind names. Generic over them so a mock
/// of each composes the same way ([`crate::MockWire`]).
pub struct WireCapability<H, W, A> {
    pub hotspot: H,
    pub wifi_aware: W,
    pub apple_peer_wifi: A,
    /// Where a direct wire's attach reports `Attached` — the platform events
    /// ([`crate::platform_events`]); the hotspot's joins report into its own.
    report: Reporter,
}

/// The wire of the device the app runs on.
pub type DeviceWire =
    WireCapability<HotspotCapability, WifiAwareCapability, ApplePeerWifiCapability>;

impl DeviceWire {
    /// The device's three transports, the two direct ones under the
    /// services `wifi_aware` and `apple_peer_wifi` name.
    pub fn for_device(wifi_aware: WifiAwareConfig, apple_peer_wifi: ApplePeerWifiConfig) -> Self {
        Self::new(
            HotspotCapability::default(),
            WifiAwareCapability::new(wifi_aware),
            ApplePeerWifiCapability::new(apple_peer_wifi),
        )
    }
}

impl<H, W, A> WireCapability<H, W, A> {
    /// A wire over the three transports, its direct attaches reporting
    /// into the platform events.
    pub fn new(hotspot: H, wifi_aware: W, apple_peer_wifi: A) -> Self {
        Self::reporting_to(
            hotspot,
            wifi_aware,
            apple_peer_wifi,
            Arc::new(crate::platform_events::report),
        )
    }

    pub(crate) fn reporting_to(
        hotspot: H,
        wifi_aware: W,
        apple_peer_wifi: A,
        report: Reporter,
    ) -> Self {
        Self {
            hotspot,
            wifi_aware,
            apple_peer_wifi,
            report,
        }
    }
}

impl<H: HotspotEffects, W: WifiAwareEffects, A: ApplePeerWifiEffects> WireCapability<H, W, A> {
    fn direct_available(&self, kind: WireKind) -> Result<bool, WireError> {
        Ok(match kind {
            WireKind::WifiAware => self.wifi_aware.is_available()?,
            WireKind::ApplePeerWifi => self.apple_peer_wifi.is_available()?,
            WireKind::Hotspot => false,
        })
    }
}

impl<H: HotspotEffects, W: WifiAwareEffects, A: ApplePeerWifiEffects> WireEffects
    for WireCapability<H, W, A>
{
    fn transports(&self) -> Result<WireTransports, WireError> {
        Ok(WireTransports {
            wifi_aware: self.wifi_aware.is_available().unwrap_or(false),
            apple_peer_wifi: self.apple_peer_wifi.is_available().unwrap_or(false),
            hotspot_host: self.hotspot.can_host().unwrap_or(false),
        })
    }

    fn open(&self, kind: WireKind) -> Result<WireHandle, WireError> {
        match kind {
            WireKind::Hotspot => Ok(WireHandle::Hotspot(self.hotspot.start_hosting()?)),
            WireKind::WifiAware | WireKind::ApplePeerWifi => {
                if !self.direct_available(kind)? {
                    return Err(WireError::NotAvailable {
                        kind,
                        reason: "the radio is off or absent".to_string(),
                    });
                }
                Ok(match kind {
                    WireKind::WifiAware => WireHandle::WifiAware,
                    _ => WireHandle::ApplePeerWifi,
                })
            }
        }
    }

    fn start_attach(&self, handle: WireHandle) -> Result<(), WireError> {
        match handle {
            WireHandle::Hotspot(credentials) => Ok(self.hotspot.start_attach(credentials)?),
            WireHandle::WifiAware | WireHandle::ApplePeerWifi => {
                let kind = handle.kind();
                if !self.direct_available(kind)? {
                    return Err(WireError::NotAvailable {
                        kind,
                        reason: "the radio is off or absent".to_string(),
                    });
                }
                // A direct wire is attached by use: there is no join.
                (self.report)(WireEvent::Phase(WirePhaseChange {
                    kind,
                    key: handle.key(),
                    phase: WirePhase::Attached,
                }));
                Ok(())
            }
        }
    }

    fn close(&self, kind: WireKind) -> Result<(), WireError> {
        match kind {
            WireKind::Hotspot => {
                self.hotspot.stop_hosting()?;
                self.hotspot.leave()?;
                Ok(())
            }
            WireKind::WifiAware | WireKind::ApplePeerWifi => Ok(()),
        }
    }

    fn send_file(
        &self,
        kind: WireKind,
        own_id: String,
        peer_id: String,
        file_name: String,
        data: Vec<u8>,
    ) -> Result<(), WireError> {
        match kind {
            WireKind::Hotspot => Ok(self.hotspot.send_file(own_id, peer_id, file_name, data)?),
            WireKind::WifiAware => Ok(self
                .wifi_aware
                .send_file(own_id, peer_id, file_name, data)?),
            WireKind::ApplePeerWifi => Ok(self
                .apple_peer_wifi
                .send_file(own_id, peer_id, file_name, data)?),
        }
    }

    fn receive_file(
        &self,
        kind: WireKind,
        own_id: String,
        peer_id: String,
        timeout_ms: u64,
    ) -> Result<WireReceivedFile, WireError> {
        Ok(match kind {
            WireKind::Hotspot => {
                let file = self.hotspot.receive_file(own_id, peer_id, timeout_ms)?;
                WireReceivedFile {
                    peer_id: file.sender_id,
                    file_name: file.file_name,
                    data: file.data,
                }
            }
            WireKind::WifiAware => {
                let file = self.wifi_aware.receive_file(own_id, timeout_ms)?;
                WireReceivedFile {
                    peer_id: file.peer_id,
                    file_name: file.file_name,
                    data: file.data,
                }
            }
            WireKind::ApplePeerWifi => {
                let file = self.apple_peer_wifi.receive_file(own_id, timeout_ms)?;
                WireReceivedFile {
                    peer_id: file.peer_id,
                    file_name: file.file_name,
                    data: file.data,
                }
            }
        })
    }
}
