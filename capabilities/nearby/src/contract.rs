use amboss_generator::{capability, effect};
use serde::{Deserialize, Serialize};
use thiserror::Error;

/// How a scan names a connector — a phone that connected to our GATT
/// server: the prefix, then its identity in hex. It has no address we
/// could connect to; what we hand it waits in its outbox for its next
/// link. An app reads the prefix to tell a connector's refusal (it
/// stopped coming) from an address that walked off.
pub const CALLER_PEER_PREFIX: &str = "c:";

/// A caller write of exactly these bytes names no one: the connector's
/// link closes now. Written right before an idle kept link closes, so the
/// server reports the connector gone at once — iOS gives a peripheral
/// manager no sign when a subscribed central's link drops. An identity is
/// a public key, never one byte.
pub const BYE: [u8; 1] = [0];

/// How long a kept link stands after its last use before the channel
/// closes it.
pub const LINK_IDLE_MS: i64 = 20_000;

/// A connector unheard this long counts as gone: its link cannot outlive
/// [`LINK_IDLE_MS`] of silence by its own keeper's rule, plus a margin
/// for a goodbye that never came (the phone crashed or walked off).
pub const LINKED_GONE_MS: i64 = LINK_IDLE_MS + 5_000;

/// The bands of 16-bit service UUIDs an advertisement carries beside the
/// service: a rank (one) and owe tags (up to `max_owe_tags`). Both keep
/// clear of the assigned 16-bit UUIDs; flags 3 B + the 128-bit service
/// 18 B + one 16-bit list (2 B + 2 B each for the rank and three tags) fill
/// legacy BLE's 31 B.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TagRanges {
    pub rank_min: u16,
    pub rank_max: u16,
    pub owe_min: u16,
    pub owe_max: u16,
    pub max_owe_tags: u8,
}

/// What peers must agree on: the app's, handed to the channel once. The
/// four characteristics are served in this order — inbox (written in
/// fragments), identity (a fixed value: the channel version, then the
/// identity payload), caller (written: who connects), outbox (read and
/// indicated).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct NearbyConfig {
    /// The service UUID.
    pub service: String,
    pub inbox: String,
    pub identity: String,
    pub caller: String,
    pub outbox: String,
    pub tag_ranges: TagRanges,
    /// Leads every identity read: a peer whose byte differs runs another
    /// channel — reported ([`NearbyEvent::VersionMismatch`]), its
    /// identity not taken.
    pub channel_version: u8,
}

/// How this phone reaches a peer a scan reported.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum Reach {
    /// We connect to it: frames go out over our own link, and what it has
    /// for us waits in its outbox ([`NearbyEffects::collect_outbox`]).
    #[default]
    Connect,
    /// It connects to us: a frame for it is left in our outbox, which it
    /// collects or is pushed.
    Caller,
}

/// A peer a scan found: its address (a connector's: its connector id),
/// the identity it serves, and how it is reached.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FoundPeer {
    pub address: String,
    pub rssi: i32,
    pub identity: Vec<u8>,
    pub reach: Reach,
}

/// A link that pushes: `subscribed` — it stands and the far side pushes
/// what it has, no collect needed; not — it went (idle, dropped, failed,
/// unsubscribed). One event names both kinds of link: a kept link of ours
/// by the peer's address, a connector's link to our GATT server
/// (subscribed and named) by its connector id ([`CALLER_PEER_PREFIX`] +
/// identity hex) — our frames for it go to its outbox. Only a change is
/// reported.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct NearbyLink {
    pub address: String,
    pub subscribed: bool,
}

/// What of the sighting scan is deaf — the generic layer's finding
/// ([`amboss_ble::ScanDeafness`]), as this contract's own type so the
/// channel's types mirror on their own.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum ScanDeafness {
    /// The hardware scan filter is dead: a filtered sighting scan reported
    /// nothing for its first 15 s, an unfiltered one then saw the service.
    /// The platform matches in software from then on.
    Filter,
    /// The scanner delivers nothing at all: the sighting scan ran silent
    /// while a peer's advertisement must have been on the air, and a
    /// restart in the other scan mode did not bring it back.
    Scanner,
}

impl From<amboss_ble::ScanDeafness> for ScanDeafness {
    fn from(deafness: amboss_ble::ScanDeafness) -> Self {
        match deafness {
            amboss_ble::ScanDeafness::Filter => Self::Filter,
            amboss_ble::ScanDeafness::Scanner => Self::Scanner,
        }
    }
}

/// A complete frame (≤ 512 B) that landed, and where a reply to it goes.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct NearbyFrame {
    pub bytes: Vec<u8>,
    /// The address [`NearbyEffects::send`] reaches the phone that sent the
    /// frame at: for a frame written to this phone's inbox, the writer's
    /// connector id ([`CALLER_PEER_PREFIX`] + the hex of the identity its
    /// caller write named on that link — a send names us before its first
    /// write); for a frame read from or pushed by the outbox of a peer we
    /// connected to, that peer's address. `None` when the writer named
    /// nobody (it serves no identity, or an older build).
    ///
    /// No handle of the link: a connector id is the identity the writer
    /// serves itself — what any scanner reads off it, and the app's to
    /// rotate –, so the channel holds no identifier of its own. A reply
    /// to it is left in this phone's outbox: when the writer's link
    /// dropped before the reply, it waits there for the writer's next link
    /// (pushed, or collected by its next send), as long as the writer
    /// counts as connecting to us.
    pub reply_to: Option<String>,
}

/// What the channel observed, reported the moment it lands.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum NearbyEvent {
    /// A complete frame: written to this phone's inbox, pushed by a peer
    /// over a kept link, or read from a peer's outbox.
    Frame(NearbyFrame),
    /// A link went through a change.
    Link(NearbyLink),
    /// A peer connected to this phone's GATT server and said who it is
    /// (its caller write): reachable through this phone's outbox at once,
    /// as the next scan would report it (a [`Reach::Caller`] peer).
    Caller(FoundPeer),
    /// The system's Bluetooth came back on — restarted after its process
    /// crashed, or switched on again: the GATT server, the advertiser, the
    /// scans and the kept links of the old stack are gone.
    BluetoothBack,
    /// A phone advertising the service, seen by the sighting scan
    /// ([`NearbyEffects::start_sighting`]): its address — a write to it
    /// reaches that phone — the rank and the owe tags it advertises.
    /// Reported again when its rank or tags change.
    Sighted {
        address: String,
        rank: u16,
        tags: Vec<u16>,
    },
    /// The sighting scan is deaf. Reported once per process and kind.
    Deaf(ScanDeafness),
    /// The peer at `address` serves another channel version (`theirs`; 0
    /// when it served no version byte): its identity was not taken.
    VersionMismatch { address: String, theirs: u8 },
}

#[derive(Debug, Clone, Error)]
pub enum NearbyError {
    #[error("Bluetooth not supported on this device")]
    NotSupported,
    #[error("Bluetooth is powered off")]
    PoweredOff,
    #[error("Bluetooth permission denied")]
    PermissionDenied,
    #[error("Advertising failed: {0}")]
    AdvertiseFailed(String),
    #[error("Scan failed: {0}")]
    ScanFailed(String),
    #[error("Operation timed out")]
    Timeout,
    /// The peer did not answer — out of range, its address rotated, its
    /// app closed. An expected outcome of talking to a phone that may have
    /// walked away, not a fault of this device.
    #[error("Peer did not answer: {0}")]
    PeerUnreachable(String),
    /// The peer serves another channel version: not talked to.
    #[error("The peer runs channel version {theirs}")]
    VersionMismatch { theirs: u8 },
    /// The channel's configuration is refused (a UUID that is none, a
    /// characteristic twice).
    #[error("The nearby configuration is refused: {0}")]
    Config(String),
    #[error("Underlying API call failed: {0}")]
    ApiCall(String),
}

/// Every method takes `&self`: the channel serialises the radio itself,
/// and the runtime holds a capability's lock for a call's whole run — one
/// `&mut self` call (a write lock) would wait out a running scan, up to
/// its timeout, while its command holds the model locks, and every send
/// would queue behind it.
#[capability]
pub trait NearbyEffects {
    /// Advertises the service, this phone's `rank` and its `owe_tags` (at
    /// most [`TagRanges::max_owe_tags`], in the caller's order; each tells
    /// a peer this phone owes it something that only that peer recognizes),
    /// in place of an advertisement before. Service UUIDs are the only
    /// shape that fits legacy BLE's 31-byte packet AND that iOS can emit.
    /// The rank is what a scanner compares before it connects
    /// ([`Self::scan`]); which rank this phone takes is the caller's
    /// decision. A rank or tag outside its band is refused.
    #[effect(write)]
    fn start_advertising(&self, rank: u16, owe_tags: Vec<u16>) -> Result<(), NearbyError>;

    #[effect(write)]
    fn stop_advertising(&self) -> Result<(), NearbyError>;

    /// Scans for `timeout_ms`, then connects to each advertiser ranked at
    /// or below `connect_up_to_rank` — and to each whose rank is not
    /// visible — and **reads** its identity. A higher-ranked advertiser is
    /// left alone: two phones share one LE link, and either side ending
    /// its GATT session drops the other's operation in flight — so the
    /// caller has one side of a pair connect. The connectors that
    /// connected to US and said who they are come back too
    /// ([`Reach::Caller`]).
    #[effect(read)]
    fn scan(&self, timeout_ms: u64, connect_up_to_rank: u16)
    -> Result<Vec<FoundPeer>, NearbyError>;

    /// Starts ONE continuous scan for the service — no connection, no
    /// identity read: every advertiser is reported as it is seen
    /// ([`NearbyEvent::Sighted`], once per address and change), and a
    /// later [`Self::send`] to that address reaches it. Returns at once; a
    /// running sighting stays.
    #[effect(write)]
    fn start_sighting(&self) -> Result<(), NearbyError>;

    /// Ends the scan [`Self::start_sighting`] started. A no-op when none
    /// runs.
    #[effect(write)]
    fn stop_sighting(&self) -> Result<(), NearbyError>;

    /// Connects to `address` (one the sighting scan reported), reads its
    /// identity — the identity a [`Self::scan`] would have read — tells it
    /// who connects and takes what its outbox holds for us (each frame an
    /// platform event). Blocks for the connection: a follow-up effect, never
    /// inside a command.
    #[effect(read)]
    fn read_identity(&self, address: String) -> Result<Vec<u8>, NearbyError>;

    /// Connects to a [`Reach::Connect`] peer and takes everything its
    /// outbox holds for this phone; each frame is reported as it lands
    /// ([`NearbyEvent::Frame`]). Reports whether any arrived. Blocks like
    /// a send does — for the connect, the service discovery and the reads
    /// together at most `timeout_ms`.
    #[effect(action, by_id = address)]
    fn collect_outbox(&self, address: String, timeout_ms: u64) -> Result<bool, NearbyError>;

    /// Whether other platforms stop seeing this phone's advertisement
    /// once its app leaves the foreground (iOS moves the service UUIDs to
    /// an area only iOS scanners read). Such a phone cannot wait to be
    /// connected to.
    #[effect(inline)]
    fn hidden_when_backgrounded(&self) -> Result<bool, NearbyError>;

    /// Opens the GATT server: the inbox takes the frames peers write (each
    /// reported as it lands), the identity characteristic serves the
    /// channel version and `identity_payload` to scanners, the caller and
    /// outbox serve the connectors. Every caller write of ours names
    /// `identity_payload` from now on.
    #[effect(write)]
    fn start_listener(&self, identity_payload: Vec<u8>) -> Result<(), NearbyError>;

    /// Closes the server [`Self::start_listener`] opened. A no-op when none
    /// is open.
    #[effect(write)]
    fn stop_listener(&self) -> Result<(), NearbyError>;

    /// Delivers `frames` (each ≤ 512 bytes), in order, to the peer at
    /// `address` ([`FoundPeer::address`]). To a [`Reach::Connect`] peer:
    /// written over ONE link, after which the peer's outbox is collected
    /// over it — stops at the first failed write and returns its error, so
    /// a peer that walked away costs one timeout, not one per frame. To a
    /// [`Reach::Caller`]: left in this phone's outbox for the peer to
    /// collect — `Ok` means queued, a push kicked where it takes one. A
    /// frame's [`NearbyFrame::reply_to`] is such an address: a reply sent
    /// to it goes back to the phone that sent the frame. To a
    /// [`Reach::Connect`] peer this phone names itself (its caller write)
    /// before its first write on a link, so the peer's frames name it.
    /// One in flight per address and batch: the channel sends what goes to
    /// one address one after the other itself (the session gate), so a second
    /// batch for it is no second run of this one – only the very same batch
    /// sent again meanwhile is refused (`AlreadyRunning`).
    #[effect(action, by_id = (address, frames))]
    fn send(&self, address: String, frames: Vec<Vec<u8>>) -> Result<(), NearbyError>;

    /// Closes the kept links to `addresses` now, each with its goodbye
    /// first, as an idle close does. An address naming a connector (a link
    /// the peer made to our server) is the peer's to close: skipped. Fast:
    /// the link events follow.
    #[effect(write)]
    fn release_links(&self, addresses: Vec<String>) -> Result<(), NearbyError>;
}
