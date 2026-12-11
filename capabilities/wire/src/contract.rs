use amboss_apple_peer_wifi::ApplePeerWifiError;
use amboss_generator::{capability, effect};
use amboss_hotspot::{HotspotCredentials, HotspotError, HotspotEvent, HotspotJoinPhase};
use amboss_wifi_aware::WifiAwareError;
use serde::{Deserialize, Serialize};
use thiserror::Error;

/// The Wi-Fi wires a pair can move files over. Every one has the same
/// lifecycle ([`WirePhase`]); they differ in who opens it, what the handle
/// is, and whether a system prompt stands in the way.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum WireKind {
    /// An Android-hosted local-only hotspot: the host opens, the others
    /// attach (iOS asks its user first).
    Hotspot,
    /// The Wi-Fi Aware standard: symmetric, no credentials, no prompt.
    WifiAware,
    /// Apple's peer-to-peer Wi-Fi (AWDL): symmetric, no credentials, no
    /// prompt.
    ApplePeerWifi,
}

/// What a peer needs to attach to an open wire — what an offer carries.
/// The two direct wires need no credentials: their offer only starts the
/// peer's own side.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum WireHandle {
    WifiAware,
    /// The offer's sender hosts; the credentials let the receiver join.
    Hotspot(HotspotCredentials),
    ApplePeerWifi,
}

impl WireHandle {
    pub fn kind(&self) -> WireKind {
        match self {
            WireHandle::WifiAware => WireKind::WifiAware,
            WireHandle::Hotspot(_) => WireKind::Hotspot,
            WireHandle::ApplePeerWifi => WireKind::ApplePeerWifi,
        }
    }

    /// One incarnation of the wire, as both sides name it: a hotspot by
    /// `ssid:port` ([`HotspotCredentials::wire_key`]), a direct wire by its
    /// kind (one incarnation per session).
    pub fn key(&self) -> String {
        match self {
            WireHandle::Hotspot(credentials) => credentials.wire_key(),
            WireHandle::WifiAware => "wifi-aware".to_string(),
            WireHandle::ApplePeerWifi => "apple-peer-wifi".to_string(),
        }
    }
}

/// Why a wire closed, told to the peer so it leaves at once instead of
/// waiting out a silence.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum WireCloseReason {
    /// Both sides reported nothing left to send.
    Idle,
    /// The user stopped the exchange.
    Aborted,
    Failed(String),
    /// The attacher left the wire (its own network came back).
    Left,
    /// The user switched to another peer's exchange; this one resumes
    /// later from what crossed.
    UserSwitched,
}

/// One step of a wire's life, reported by the side it happened on: the
/// OPENER (hotspot host; both sides of a symmetric wire) reports `Opening`,
/// `Open`, `Closing`, `Closed`; the ATTACHER (joiner; both sides of a
/// symmetric wire) reports `OfferTaken`, `Attaching`, `PromptShown` /
/// `PromptDenied` (the hotspot on iOS only), `Attached`, `Reachable` /
/// `Unreachable`. The other side acts on what it hears instead of guessing
/// from timers.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum WirePhase {
    Opening,
    Open(WireHandle),
    /// The attacher took the offer — the opener stops re-offering.
    OfferTaken,
    Attaching,
    /// The platform asks the attacher's user; nobody times this out.
    PromptShown,
    PromptDenied,
    /// Hotspot: associated with a route; Aware: the data path is up;
    /// AWDL: the session connected.
    Attached,
    /// The first app-level connect was answered.
    Reachable,
    Unreachable {
        attempts: u8,
    },
    Closing(WireCloseReason),
    Closed,
}

/// A phase the platform reports for a wire it opens or attaches to. `key`
/// names one incarnation of the wire ([`WireHandle::key`]).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct WirePhaseChange {
    pub kind: WireKind,
    pub key: String,
    pub phase: WirePhase,
}

/// What the wire's platforms observed, for the app's platform event sink.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum WireEvent {
    /// A wire this phone attaches to reached a phase (a hotspot join's
    /// prompt, its settle; a direct wire attached).
    Phase(WirePhaseChange),
    /// The system took down a wire this phone opened (Android stopped the
    /// hosted hotspot).
    Stopped(WireKind),
}

/// A hotspot join's phase is the hotspot wire's phase for the same
/// `ssid:port`.
impl From<HotspotEvent> for WireEvent {
    fn from(event: HotspotEvent) -> Self {
        match event {
            HotspotEvent::Join { key, phase } => WireEvent::Phase(WirePhaseChange {
                kind: WireKind::Hotspot,
                key,
                phase: match phase {
                    HotspotJoinPhase::PromptShown => WirePhase::PromptShown,
                    HotspotJoinPhase::Attached => WirePhase::Attached,
                    HotspotJoinPhase::PromptDenied => WirePhase::PromptDenied,
                    HotspotJoinPhase::Unreachable { attempts } => {
                        WirePhase::Unreachable { attempts }
                    }
                },
            }),
            HotspotEvent::Stopped => WireEvent::Stopped(WireKind::Hotspot),
        }
    }
}

/// The wires one phone offers right now: what it tells a peer, what a
/// picker weighs ([`pick_wire`]).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct WireTransports {
    pub wifi_aware: bool,
    pub apple_peer_wifi: bool,
    /// Whether this phone can HOST a hotspot (every phone can join one).
    pub hotspot_host: bool,
}

/// What [`pick_wire`] chose for a pair: the wire, and whether this side
/// opens it — the hotspot's host; both sides of a symmetric wire.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct WirePick {
    pub kind: WireKind,
    pub this_side_opens: bool,
}

/// The ladder both sides climb to the same rung from what both hold: Apple's
/// peer-to-peer Wi-Fi when both have it (two iPhones: mature, no pairing),
/// Wi-Fi Aware when both have it (its cross-platform value), the hotspot
/// last — hosted by the side that can; when both can, by the smaller id
/// (`own_id` against `peer_id`, bytewise). A kind in `skip` (one whose setup
/// failed with this peer lately) is passed over. `None`: the pair shares no
/// Wi-Fi wire right now.
pub fn pick_wire(
    own: WireTransports,
    peer: WireTransports,
    own_id: &[u8],
    peer_id: &[u8],
    skip: &[WireKind],
) -> Option<WirePick> {
    let open = |kind| !skip.contains(&kind);
    if own.apple_peer_wifi && peer.apple_peer_wifi && open(WireKind::ApplePeerWifi) {
        return Some(WirePick {
            kind: WireKind::ApplePeerWifi,
            this_side_opens: true,
        });
    }
    if own.wifi_aware && peer.wifi_aware && open(WireKind::WifiAware) {
        return Some(WirePick {
            kind: WireKind::WifiAware,
            this_side_opens: true,
        });
    }
    if !open(WireKind::Hotspot) {
        return None;
    }
    let this_side_opens = match (own.hotspot_host, peer.hotspot_host) {
        (false, false) => return None,
        (true, false) => true,
        (false, true) => false,
        (true, true) => own_id <= peer_id,
    };
    Some(WirePick {
        kind: WireKind::Hotspot,
        this_side_opens,
    })
}

/// One file that arrived over a wire; `peer_id` is the sender's id as its
/// frame named it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct WireReceivedFile {
    pub peer_id: String,
    pub file_name: String,
    pub data: Vec<u8>,
}

#[derive(Debug, Clone, Error)]
pub enum WireError {
    #[error("{0:?} is not supported on this device")]
    NotSupported(WireKind),
    #[error("{kind:?} is not available: {reason}")]
    NotAvailable { kind: WireKind, reason: String },
    #[error("Permission denied")]
    PermissionDenied,
    #[error("Opening the wire failed: {0}")]
    OpenFailed(String),
    #[error("Attaching failed: {0}")]
    AttachFailed(String),
    /// Another attach runs (its user may take minutes over the system's
    /// join prompt): this call added nothing, and the running one settles.
    #[error("An attach is already running")]
    AttachInProgress,
    /// The user said no to the system's prompt: the wire is not dead, the
    /// peer is not coming.
    #[error("The user declined the attach")]
    AttachDeclined,
    #[error("Transfer failed: {0}")]
    TransferFailed(String),
    #[error("Operation timed out")]
    Timeout,
    #[error("Underlying API call failed: {0}")]
    ApiCall(String),
}

impl From<HotspotError> for WireError {
    fn from(error: HotspotError) -> Self {
        match error {
            HotspotError::NotSupported => WireError::NotSupported(WireKind::Hotspot),
            HotspotError::NotAvailable(reason) => WireError::NotAvailable {
                kind: WireKind::Hotspot,
                reason,
            },
            HotspotError::PermissionDenied => WireError::PermissionDenied,
            HotspotError::HostingFailed(reason) => WireError::OpenFailed(reason),
            HotspotError::JoinFailed(reason) => WireError::AttachFailed(reason),
            HotspotError::JoinInProgress => WireError::AttachInProgress,
            HotspotError::JoinDeclined => WireError::AttachDeclined,
            HotspotError::TransferFailed(reason) => WireError::TransferFailed(reason),
            HotspotError::Timeout => WireError::Timeout,
            HotspotError::ApiCall(reason) => WireError::ApiCall(reason),
        }
    }
}

impl From<WifiAwareError> for WireError {
    fn from(error: WifiAwareError) -> Self {
        match error {
            WifiAwareError::NotSupported => WireError::NotSupported(WireKind::WifiAware),
            WifiAwareError::NotAvailable(reason) => WireError::NotAvailable {
                kind: WireKind::WifiAware,
                reason,
            },
            WifiAwareError::PermissionDenied => WireError::PermissionDenied,
            WifiAwareError::ConnectionFailed(reason) => WireError::AttachFailed(reason),
            WifiAwareError::TransferFailed(reason) => WireError::TransferFailed(reason),
            WifiAwareError::Timeout => WireError::Timeout,
            WifiAwareError::ApiCall(reason) => WireError::ApiCall(reason),
        }
    }
}

impl From<ApplePeerWifiError> for WireError {
    fn from(error: ApplePeerWifiError) -> Self {
        match error {
            ApplePeerWifiError::NotSupported => WireError::NotSupported(WireKind::ApplePeerWifi),
            ApplePeerWifiError::NotAvailable(reason) => WireError::NotAvailable {
                kind: WireKind::ApplePeerWifi,
                reason,
            },
            ApplePeerWifiError::PermissionDenied => WireError::PermissionDenied,
            ApplePeerWifiError::ConnectionFailed(reason) => WireError::AttachFailed(reason),
            ApplePeerWifiError::TransferFailed(reason) => WireError::TransferFailed(reason),
            ApplePeerWifiError::Timeout => WireError::Timeout,
            ApplePeerWifiError::ApiCall(reason) => WireError::ApiCall(reason),
        }
    }
}

/// The Wi-Fi wires of the phone the app runs on, behind one contract. The
/// app says what it wants of a wire — open it, attach to one a peer opened,
/// send on it, take from it, close it; the capability runs the transport
/// and reports every phase as it happens ([`WireEvent`]), never making
/// a caller wait for a join. Every method takes `&self`: a receive is held
/// open for its whole wait, and a write lock for that long would stall
/// every caller that merely asks [`Self::transports`].
#[capability]
pub trait WireEffects {
    /// The wires this phone offers right now. MUST never panic — callers
    /// branch on the answer to pick their wire.
    #[effect(inline)]
    fn transports(&self) -> Result<WireTransports, WireError>;

    /// Opens this side of a wire of `kind` and returns what a peer needs to
    /// attach: the hotspot starts (idempotent: hosting already, the current
    /// credentials), a direct wire needs nothing beyond being available.
    #[effect(write)]
    fn open(&self, kind: WireKind) -> Result<WireHandle, WireError>;

    /// Starts attaching to the wire `handle` names and returns at once: a
    /// hotspot join runs on the capability's own thread — the system may
    /// ask the user first, for minutes — and reports each phase as an
    /// platform event ([`WireEvent::Phase`]: `PromptShown`, then `Attached`,
    /// `PromptDenied` or `Unreachable`); a direct wire reports `Attached`
    /// at once. [`WireError::AttachInProgress`] while another attach runs.
    #[effect(write)]
    fn start_attach(&self, handle: WireHandle) -> Result<(), WireError>;

    /// Closes this side of the wire of `kind`: the hosted hotspot stops,
    /// a joined one is left, a direct wire needs nothing. A no-op when
    /// none is open.
    ///
    /// Inline: it waits for nothing – the hotspot's configuration removed,
    /// the sockets closed, no join waited out.
    #[effect(inline)]
    fn close(&self, kind: WireKind) -> Result<(), WireError>;

    /// Delivers one file to the phone listening as `peer_id` on the wire
    /// of `kind`; returns once it is handed over (the hotspot's star queues
    /// it for the recipient, a direct wire once the peer acknowledged it).
    /// One in flight per wire, pair and file: several peers are served at the
    /// same time.
    #[effect(action, by_id = (kind, own_id, peer_id, file_name))]
    fn send_file(
        &self,
        kind: WireKind,
        own_id: String,
        peer_id: String,
        file_name: String,
        data: Vec<u8>,
    ) -> Result<(), WireError>;

    /// The oldest file that arrived for `own_id` on the wire of `kind`,
    /// waiting up to `timeout_ms` for one ([`WireError::Timeout`] if none
    /// came). The hotspot's star takes only what `peer_id` sent; a direct
    /// wire listens to its one peer.
    /// One in flight per wire and pair: two waits for one pair would take
    /// each other's file; the pairs wait at the same time.
    #[effect(action, by_id = (kind, own_id, peer_id))]
    fn receive_file(
        &self,
        kind: WireKind,
        own_id: String,
        peer_id: String,
        timeout_ms: u64,
    ) -> Result<WireReceivedFile, WireError>;
}

#[cfg(test)]
mod tests {
    use super::*;

    const ALL: WireTransports = WireTransports {
        wifi_aware: true,
        apple_peer_wifi: true,
        hotspot_host: true,
    };
    const IPHONE: WireTransports = WireTransports {
        wifi_aware: true,
        apple_peer_wifi: true,
        hotspot_host: false,
    };
    const ANDROID: WireTransports = WireTransports {
        wifi_aware: true,
        apple_peer_wifi: false,
        hotspot_host: true,
    };
    const OLD_ANDROID: WireTransports = WireTransports {
        wifi_aware: false,
        apple_peer_wifi: false,
        hotspot_host: true,
    };
    const BLE_ONLY: WireTransports = WireTransports {
        wifi_aware: false,
        apple_peer_wifi: false,
        hotspot_host: false,
    };

    // Scenario: both sides compute the same rung from what both hold —
    // two iPhones Apple's wire, an iPhone and an Android Wi-Fi Aware, an
    // old Android and an iPhone the hotspot the Android hosts; two hosts
    // the smaller id hosts; nothing shared is no wire.
    #[test]
    fn both_sides_climb_to_the_same_rung() {
        let pick =
            |own, peer, own_id: &[u8], peer_id: &[u8]| pick_wire(own, peer, own_id, peer_id, &[]);
        assert_eq!(
            pick(IPHONE, IPHONE, b"a", b"b").map(|pick| pick.kind),
            Some(WireKind::ApplePeerWifi)
        );
        assert_eq!(
            pick(IPHONE, ANDROID, b"a", b"b").map(|pick| pick.kind),
            Some(WireKind::WifiAware)
        );
        assert_eq!(
            pick(OLD_ANDROID, IPHONE, b"a", b"b"),
            Some(WirePick {
                kind: WireKind::Hotspot,
                this_side_opens: true,
            })
        );
        assert_eq!(
            pick(IPHONE, OLD_ANDROID, b"a", b"b"),
            Some(WirePick {
                kind: WireKind::Hotspot,
                this_side_opens: false,
            })
        );
        assert_eq!(
            pick(OLD_ANDROID, OLD_ANDROID, b"a", b"b").map(|pick| pick.this_side_opens),
            Some(true)
        );
        assert_eq!(
            pick(OLD_ANDROID, OLD_ANDROID, b"b", b"a").map(|pick| pick.this_side_opens),
            Some(false)
        );
        assert_eq!(pick(IPHONE, BLE_ONLY, b"a", b"b"), None);
        assert_eq!(pick(BLE_ONLY, BLE_ONLY, b"a", b"b"), None);
    }

    // Scenario: a wire whose setup failed with this peer lately is passed
    // over — the ladder takes the next rung, down to no wire.
    #[test]
    fn a_skipped_wire_yields_to_the_next_rung() {
        assert_eq!(
            pick_wire(ALL, ALL, b"a", b"b", &[WireKind::ApplePeerWifi]).map(|pick| pick.kind),
            Some(WireKind::WifiAware)
        );
        assert_eq!(
            pick_wire(
                ALL,
                ALL,
                b"a",
                b"b",
                &[WireKind::ApplePeerWifi, WireKind::WifiAware]
            )
            .map(|pick| pick.kind),
            Some(WireKind::Hotspot)
        );
        assert_eq!(
            pick_wire(
                ALL,
                ALL,
                b"a",
                b"b",
                &[
                    WireKind::ApplePeerWifi,
                    WireKind::WifiAware,
                    WireKind::Hotspot
                ]
            ),
            None
        );
    }

    // Scenario: each hotspot platform event is the hotspot wire's — a join's
    // phase for the same `ssid:port`, the system stopping the hotspot its
    // stop; a handle names its incarnation.
    #[test]
    fn a_hotspot_platform_event_is_the_hotspot_wires() {
        let credentials = HotspotCredentials {
            ssid: "Note".to_string(),
            passphrase: "secret".to_string(),
            host_ip: "192.0.2.1".to_string(),
            port: 7777,
        };
        assert_eq!(WireHandle::Hotspot(credentials.clone()).key(), "Note:7777");
        assert_eq!(WireHandle::WifiAware.key(), "wifi-aware");
        assert_eq!(
            WireEvent::from(HotspotEvent::Join {
                key: credentials.wire_key(),
                phase: HotspotJoinPhase::Unreachable { attempts: 1 },
            }),
            WireEvent::Phase(WirePhaseChange {
                kind: WireKind::Hotspot,
                key: "Note:7777".to_string(),
                phase: WirePhase::Unreachable { attempts: 1 },
            })
        );
        assert_eq!(
            WireEvent::from(HotspotEvent::Stopped),
            WireEvent::Stopped(WireKind::Hotspot)
        );
    }
}
