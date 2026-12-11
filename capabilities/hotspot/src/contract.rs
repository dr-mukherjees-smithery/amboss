use amboss_generator::effect;
use serde::{Deserialize, Serialize};
use thiserror::Error;

/// Everything a peer needs to join the hotspot and reach the host's TCP
/// transfer endpoint: the Wi-Fi credentials plus where the host's transfer
/// server listens. Produced by [`HotspotEffects::start_hosting`] on the host
/// (Android reads all four values from the live `LocalOnlyHotspot`
/// reservation — nothing is hardcoded); the app hands them to its peers.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct HotspotCredentials {
    pub ssid: String,
    pub passphrase: String,
    pub host_ip: String,
    pub port: u16,
}

impl HotspotCredentials {
    /// One incarnation of the hotspot, `ssid:port`, as a join's platform events
    /// name it ([`HotspotEvent::Join`]): the host's next hotspot keeps the
    /// name but gets a new port, so the two never share a key.
    pub fn wire_key(&self) -> String {
        format!("{}:{}", self.ssid, self.port)
    }
}

/// One file that arrived over the hotspot's TCP link. `sender_id` / the
/// recipient filter are opaque peer ids chosen by the caller — the star's
/// host routes frames by them.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct HotspotReceivedFile {
    pub sender_id: String,
    pub file_name: String,
    pub data: Vec<u8>,
}

#[derive(Debug, Clone, Error)]
pub enum HotspotError {
    #[error("Hotspot transport not supported on this device")]
    NotSupported,
    #[error("Hotspot not available: {0}")]
    NotAvailable(String),
    #[error("Permission denied")]
    PermissionDenied,
    #[error("Hosting failed: {0}")]
    HostingFailed(String),
    #[error("Join failed: {0}")]
    JoinFailed(String),
    /// Another join runs (its user may take minutes over the system's join
    /// prompt): this call added nothing, and the running join settles.
    #[error("A hotspot join is already running")]
    JoinInProgress,
    /// The user said no to the system's join prompt: the hotspot is not
    /// dead, the peer is not coming.
    #[error("The user declined the hotspot join")]
    JoinDeclined,
    #[error("Transfer failed: {0}")]
    TransferFailed(String),
    #[error("Operation timed out")]
    Timeout,
    #[error("Underlying API call failed: {0}")]
    ApiCall(String),
}

/// How far a join got, reported the moment it happens
/// ([`HotspotEvent::Join`]).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum HotspotJoinPhase {
    /// The platform asks the user before this phone joins; nobody times
    /// this out.
    PromptShown,
    /// On the hotspot, and the host answered over it.
    Attached,
    /// The user said no to the system's join prompt.
    PromptDenied,
    /// The join or the host failed.
    Unreachable { attempts: u8 },
}

/// What the hotspot's platform observed, for the app's platform event sink.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum HotspotEvent {
    /// A join of the hotspot `key` ([`HotspotCredentials::wire_key`],
    /// `ssid:port`) reached `phase`.
    Join {
        key: String,
        phase: HotspotJoinPhase,
    },
    /// The system stopped the hotspot this phone hosted (Android).
    Stopped,
}

/// A file-transfer fallback: an Android-hosted `LocalOnlyHotspot` with a
/// plain TCP file protocol on top — a star of one host and N joined
/// clients. iOS can JOIN (via `NEHotspotConfiguration`, which needs the
/// Hotspot Configuration entitlement) but can never HOST —
/// [`Self::can_host`] answers `false` there and [`Self::start_hosting`]
/// returns [`HotspotError::NotSupported`].
pub trait HotspotEffects: Default {
    /// Whether this device can HOST a local-only hotspot (Android API 26+
    /// with a Wi-Fi service). MUST never panic — callers branch on the
    /// answer to pick their transport.
    #[effect(read)]
    fn can_host(&self) -> Result<bool, HotspotError>;

    /// Starts the local-only hotspot plus the TCP transfer server and
    /// returns everything a peer needs to join. Idempotent: when already
    /// hosting, returns the current credentials instead of failing.
    #[effect(write)]
    fn start_hosting(&self) -> Result<HotspotCredentials, HotspotError>;

    /// Tears down the hotspot and its TCP server. A no-op when not hosting.
    #[effect(write)]
    fn stop_hosting(&self) -> Result<(), HotspotError>;

    /// Starts joining the hotspot described by `credentials` (dropping the
    /// device's own Wi-Fi connection for the duration) and returns at once:
    /// the join runs on the capability's own thread — the system may ask
    /// the user first, for minutes — and reports each phase as a platform event
    /// ([`HotspotEvent::Join`]): `PromptShown` when the platform asks,
    /// then `Attached` (on the network, the host answered), `PromptDenied`
    /// (the user said no) or `Unreachable { attempts: 1 }` (the join or
    /// the host failed). Already on that hotspot: `Attached` is reported
    /// again. [`HotspotError::JoinInProgress`] while another join runs.
    #[effect(write)]
    fn start_attach(&self, credentials: HotspotCredentials) -> Result<(), HotspotError>;

    /// Leaves a previously joined hotspot, restoring normal Wi-Fi. A no-op
    /// when not joined.
    #[effect(write)]
    fn leave(&self) -> Result<(), HotspotError>;

    /// Sends `data` to `recipient_id` over the star: clients push to the
    /// host's TCP server; the host queues frames per recipient, served when
    /// that client polls. Requires an active hosting or joined session.
    #[effect(action, by_id = (sender_id, recipient_id, file_name))]
    fn send_file(
        &self,
        sender_id: String,
        recipient_id: String,
        file_name: String,
        data: Vec<u8>,
    ) -> Result<(), HotspotError>;

    /// Blocks up to `timeout_ms` for a file addressed to `recipient_id`
    /// from `sender_id` — the host reads its local inbox, clients poll the
    /// host's server. [`HotspotError::Timeout`] when nothing arrives.
    #[effect(action, by_id = (recipient_id, sender_id))]
    fn receive_file(
        &self,
        recipient_id: String,
        sender_id: String,
        timeout_ms: u64,
    ) -> Result<HotspotReceivedFile, HotspotError>;
}
