//! The process-wide nearby transport: this phone's GATT server, the links
//! it made, the advertisers it sees — and the platform's up-calls into
//! them ([`GattEvents`]).
//!
//! The state sits behind two mutexes, the server's and the client's,
//! never held together. An up-call takes one for its step and gets back
//! what the step caused as values; only after the guard is gone does it
//! report the platform events or kick the pushes: a report or a down-call may
//! call straight back in, and an up-call waiting on a lock a blocking call
//! holds stalls the platform's callback thread.
//!
//! Client sessions run one at a time behind the session gate, taken
//! before the client state and never inside it; up-calls never take it.

use std::collections::BTreeMap;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use crate::NearbyEvent;
use crate::advert::{self, Advert, OweTag, Rank, Sightings};
use crate::nearby_gatt::{NearbyGatt, ReadKind, WriteKind};
use crate::outbox::{CALLER_PEER_PREFIX, CallerId, QueueError};
use crate::server::Server;
use crate::session::{ClientLinks, ClientStore, Clock, Session, local_error};
use crate::{BYE, FoundPeer, NearbyConfig, NearbyError, Reach};
use amboss_ble::{
    BleFailure, CharacteristicIndex, GattEvents, GattPlatform, LinkId, PushResult, Subscription,
};

/// Where platform events go: the channel's registry
/// ([`crate::platform_events::report`]).
pub type Reporter = Arc<dyn Fn(NearbyEvent) + Send + Sync>;

/// How long a goodbye may wait for its answer before the link is closed
/// anyway.
const BYE_TIMEOUT_MS: u64 = 1_000;

#[derive(Debug, Default)]
struct ServerSide {
    server: Server,
    /// This phone's identity: served on the identity characteristic,
    /// named in every caller write.
    identity: Vec<u8>,
    /// The nearby service the open server serves — and a peer's server
    /// serves alike; `None` before the first open.
    gatt: Option<NearbyGatt>,
}

impl ServerSide {
    /// Whether `characteristic` is the open server's outbox.
    fn is_outbox(&self, characteristic: CharacteristicIndex) -> bool {
        self.gatt
            .as_ref()
            .is_some_and(|gatt| gatt.is_outbox(characteristic))
    }
}

/// An advertiser a scan window saw.
#[derive(Debug, Clone)]
struct Seen {
    rssi: i32,
    rank: Option<Rank>,
}

#[derive(Debug, Default)]
struct ClientSide {
    links: ClientLinks,
    sightings: Sightings,
    /// The sighting scan runs: advertisers are reported as seen.
    sighting: bool,
    /// Scan windows open now, and what they saw.
    windows: usize,
    seen: BTreeMap<String, Seen>,
}

impl ClientSide {
    fn seen(&mut self, address: &str, rssi: i32, advert: Advert) -> Option<NearbyEvent> {
        if self.windows > 0 {
            let rank = advert
                .rank
                .or_else(|| self.seen.get(address).and_then(|seen| seen.rank));
            self.seen.insert(address.to_owned(), Seen { rssi, rank });
        }
        if self.sighting {
            self.sightings.seen(address, advert)
        } else {
            None
        }
    }

    fn open_window(&mut self) {
        self.windows += 1;
    }

    /// What the windows saw; forgotten once the last one closed.
    fn close_window(&mut self) -> BTreeMap<String, Seen> {
        self.windows = self.windows.saturating_sub(1);
        if self.windows == 0 {
            std::mem::take(&mut self.seen)
        } else {
            self.seen.clone()
        }
    }
}

impl ClientStore for Mutex<ClientSide> {
    fn with_links<T>(&self, step: impl FnOnce(&mut ClientLinks) -> T) -> T {
        step(&mut lock(self).links)
    }
}

pub struct Transport<P, C> {
    platform: P,
    clock: C,
    config: NearbyConfig,
    report: Reporter,
    server: Mutex<ServerSide>,
    client: Mutex<ClientSide>,
    /// One client session at a time: sends, collections and identity
    /// reads share the radio.
    gate: Mutex<()>,
}

impl<P: GattPlatform, C: Clock> Transport<P, C> {
    /// Reports through the channel's platform event registry.
    pub fn new(platform: P, clock: C, config: NearbyConfig) -> Self {
        Self::with_reporter(
            platform,
            clock,
            config,
            Arc::new(crate::platform_events::report),
        )
    }

    pub fn with_reporter(platform: P, clock: C, config: NearbyConfig, report: Reporter) -> Self {
        Self {
            platform,
            clock,
            config,
            report,
            server: Mutex::default(),
            client: Mutex::default(),
            gate: Mutex::default(),
        }
    }

    pub fn platform(&self) -> &P {
        &self.platform
    }

    pub fn config(&self) -> &NearbyConfig {
        &self.config
    }

    /// Advertises the service, `rank` and `tags` (each within its band;
    /// at most the configured number of tags).
    pub fn advertise(&self, rank: u16, tags: &[u16]) -> Result<(), NearbyError> {
        let ranges = &self.config.tag_ranges;
        let rank = Rank::try_new(rank, ranges).ok_or_else(|| {
            NearbyError::AdvertiseFailed(format!("rank {rank:#06x} outside its band"))
        })?;
        let tags: Vec<OweTag> = tags
            .iter()
            .filter_map(|tag| OweTag::try_new(*tag, ranges))
            .collect();
        self.platform
            .advertise(&self.config.service, &advert::uuids16(rank, &tags, ranges))
            .map_err(advertise_error)
    }

    pub fn stop_advertising(&self) -> Result<(), NearbyError> {
        self.platform.stop_advertising().map_err(advertise_error)
    }

    /// Opens the GATT server serving the channel version and `identity`,
    /// which every caller write names from now on. The links of a server
    /// open before are gone with it; what waits in the outboxes stays.
    pub fn open_server(&self, identity: Vec<u8>) -> Result<(), NearbyError> {
        let gatt = NearbyGatt::try_new(&self.config, &identity)
            .map_err(|refused| NearbyError::Config(refused.to_string()))?;
        let unlinked = self.with_server(|side, _| side.server.reset());
        self.report_all(unlinked);
        self.platform
            .open_server(gatt.spec())
            .map_err(local_error)?;
        self.with_server(|side, _| {
            side.identity = identity;
            side.gatt = Some(gatt);
        });
        Ok(())
    }

    /// Closes the server: nothing waits for the connectors any more.
    pub fn close_server(&self) -> Result<(), NearbyError> {
        let unlinked = self.with_server(|side, _| {
            side.identity.clear();
            side.server.close()
        });
        self.report_all(unlinked);
        self.platform.close_server().map_err(local_error)
    }

    /// To a peer we connect to: written over one link, its outbox
    /// collected after. To a connector (`c:` + its identity): left in our
    /// outbox — `Ok` means queued, a push kicked where it takes one.
    pub fn send(&self, peer_id: &str, payloads: Vec<Vec<u8>>) -> Result<(), NearbyError> {
        match connector(peer_id)? {
            Some(caller) => self.queue(&caller, payloads),
            None => self.session(|session| session.send(peer_id, payloads)),
        }
    }

    /// Takes what the peer's outbox holds for us; a connector has no
    /// outbox of ours to read.
    pub fn collect(&self, peer_id: &str) -> Result<bool, NearbyError> {
        if peer_id.starts_with(CALLER_PEER_PREFIX) {
            return Ok(false);
        }
        self.session(|session| session.collect(peer_id))
    }

    pub fn read_identity(&self, peer_id: &str) -> Result<Vec<u8>, NearbyError> {
        self.session(|session| session.read_identity(peer_id))
    }

    /// Scans for `window_ms`, then reads the identity of every advertiser
    /// ranked at or below `connect_up_to_rank` or showing no rank, one
    /// after another; the connectors linked to us join them, but one read
    /// directly is reached by our writes, not our outbox (device round 32).
    pub fn scan(
        &self,
        window_ms: u64,
        connect_up_to_rank: u16,
    ) -> Result<Vec<FoundPeer>, NearbyError> {
        self.with_client(ClientSide::open_window);
        let scanned = self.platform.scan_window(&self.config.service, window_ms);
        let seen = self.with_client(ClientSide::close_window);
        scanned.map_err(scan_error)?;
        let read: Vec<FoundPeer> = seen
            .into_iter()
            .filter(|(_, seen)| {
                seen.rank
                    .is_none_or(|rank| rank.value() <= connect_up_to_rank)
            })
            .filter_map(|(address, seen)| self.read_scanned(address, seen))
            .collect();
        Ok(self.join_callers(read))
    }

    /// The peers a scan `read`, then the connectors linked to us — but one
    /// read directly is reached by our writes, not our outbox (device
    /// round 32).
    pub fn join_callers(&self, read: Vec<FoundPeer>) -> Vec<FoundPeer> {
        let linked: Vec<FoundPeer> = self
            .with_server(|side, now| side.server.callers(now))
            .into_iter()
            .filter(|caller| !read.iter().any(|peer| peer.identity == caller.identity))
            .collect();
        read.into_iter().chain(linked).collect()
    }

    /// Starts the continuous sighting scan; every advertiser is reported
    /// afresh. A running one stays.
    pub fn start_sighting(&self) -> Result<(), NearbyError> {
        let start = self.with_client(|client| {
            let start = !client.sighting;
            if start {
                client.sightings.clear();
                client.sighting = true;
            }
            start
        });
        if !start {
            return Ok(());
        }
        self.platform
            .start_sighting(&self.config.service)
            .map_err(|failure| {
                self.with_client(|client| client.sighting = false);
                scan_error(failure)
            })
    }

    /// A no-op when no sighting scan runs.
    pub fn stop_sighting(&self) -> Result<(), NearbyError> {
        if !self.with_client(|client| std::mem::take(&mut client.sighting)) {
            return Ok(());
        }
        self.platform.stop_sighting().map_err(scan_error)
    }

    /// Closes the kept links idle by now, each with its goodbye and
    /// reported; when the next close is due. [`crate::DeviceNearby`]'s
    /// closer calls it then.
    pub fn close_idle(&self) -> Option<i64> {
        let now = self.clock.now_ms();
        let (idle, next) =
            self.with_client(|client| (client.links.idle(now), client.links.next_idle_ms()));
        for (link, event) in idle {
            self.leave(link);
            self.report_all(event.map(NearbyEvent::Link));
        }
        next
    }

    /// Closes the kept links to `addresses` now, each with its goodbye, as
    /// an idle close does. A connector's address names a link the peer
    /// made: skipped. Nothing kept: nothing to do.
    pub fn release(&self, addresses: &[String]) {
        for address in addresses
            .iter()
            .filter(|address| !address.starts_with(CALLER_PEER_PREFIX))
        {
            let Some((link, event)) = self.with_client(|client| client.links.release(address))
            else {
                continue;
            };
            log::info!(target: crate::LOG_TARGET, "link to {address} released, bye, closing");
            self.leave(link);
            self.report_all(event.map(NearbyEvent::Link));
        }
    }

    /// Says goodbye on `link`'s caller characteristic ([`BYE`], with
    /// response: one packet), then closes it — a peripheral manager learns
    /// nothing of a dropped link (iOS), so without it the peer's server
    /// would hold us linked. A refused goodbye closes the link anyway.
    fn leave(&self, link: LinkId) {
        let caller = self.with_server(|side, _| {
            side.gatt
                .as_ref()
                .map(|gatt| gatt.writes(WriteKind::Caller))
        });
        if let Some(caller) = caller
            && let Err(failure) = self
                .platform
                .write(link, caller, &BYE, true, BYE_TIMEOUT_MS)
        {
            log::info!(target: crate::LOG_TARGET, "link {}: goodbye not taken: {failure}", link.0);
        }
        self.platform.disconnect(link);
    }

    pub fn next_idle_ms(&self) -> Option<i64> {
        self.with_client(|client| client.links.next_idle_ms())
    }

    /// Runs a client session on the nearby service our server serves:
    /// none before it opened.
    fn session<T>(
        &self,
        run: impl FnOnce(&Session<'_, P, C, Mutex<ClientSide>>) -> Result<T, NearbyError>,
    ) -> Result<T, NearbyError> {
        let (identity, gatt) =
            self.with_server(|side, _| (side.identity.clone(), side.gatt.clone()));
        let gatt = gatt.ok_or_else(|| {
            NearbyError::ApiCall("no nearby server open: its service is unknown".to_string())
        })?;
        let _gate = lock(&self.gate);
        run(&Session::new(
            &self.platform,
            &self.clock,
            &self.client,
            &gatt,
            &identity,
            &*self.report,
        ))
    }

    fn read_scanned(&self, address: String, seen: Seen) -> Option<FoundPeer> {
        match self.read_identity(&address) {
            Ok(identity) => Some(FoundPeer {
                address,
                rssi: seen.rssi,
                identity,
                reach: Reach::Connect,
            }),
            Err(error) => {
                log::info!(target: crate::LOG_TARGET, "scan: no identity read from {address} (omitted): {error}");
                None
            }
        }
    }

    /// Queues every payload for `caller` — up to the first refused — then
    /// kicks the pushes the queue made due.
    fn queue(&self, caller: &CallerId, payloads: Vec<Vec<u8>>) -> Result<(), NearbyError> {
        let (kicks, queued) = self.with_server(|side, now| {
            let mut kicks = Vec::new();
            for payload in payloads {
                match side.server.queue(caller, payload, now) {
                    Ok(links) => kicks.extend(links),
                    Err(refused) => return (kicks, Err(refused)),
                }
            }
            (kicks, Ok(()))
        });
        self.kick(kicks);
        queued.map_err(queue_error)
    }

    /// Starts the pushes a server step made due — outside its lock: the
    /// platform may pull the first chunk right in the kick.
    fn kick(&self, links: Vec<LinkId>) {
        if links.is_empty() {
            return;
        }
        let Some(outbox) =
            self.with_server(|side, _| side.gatt.as_ref().map(|gatt| gatt.reads(ReadKind::Outbox)))
        else {
            return;
        };
        links
            .into_iter()
            .for_each(|link| self.platform.kick_push(link, outbox));
    }

    /// One step on the server state; the guard is gone when it returns.
    fn with_server<T>(&self, step: impl FnOnce(&mut ServerSide, i64) -> T) -> T {
        let now = self.clock.now_ms();
        step(&mut lock(&self.server), now)
    }

    /// One step on the client state; the guard is gone when it returns.
    fn with_client<T>(&self, step: impl FnOnce(&mut ClientSide) -> T) -> T {
        step(&mut lock(&self.client))
    }

    fn report_all(&self, events: impl IntoIterator<Item = NearbyEvent>) {
        events.into_iter().for_each(|event| (self.report)(event));
    }

    /// What a central's up-call on `link` caused, logged, then reported.
    fn report_server(&self, link: LinkId, events: Vec<NearbyEvent>) {
        events.iter().for_each(|event| log_taken(link, event));
        self.report_all(events);
    }
}

impl<P: GattPlatform, C: Clock> GattEvents for Transport<P, C> {
    fn connected(&self, link: LinkId) {
        let unlinked = self.with_server(|side, _| side.server.connected(link));
        self.report_server(link, unlinked);
    }

    fn disconnected(&self, link: LinkId) {
        let unlinked = self.with_server(|side, _| side.server.disconnected(link));
        self.report_server(link, unlinked);
    }

    fn mtu(&self, link: LinkId, mtu: u16) {
        self.with_server(|side, _| side.server.mtu(link, mtu));
    }

    fn subscribe(
        &self,
        link: LinkId,
        characteristic: CharacteristicIndex,
        subscription: Subscription,
    ) {
        let (links, due) = self.with_server(|side, _| {
            if !side.is_outbox(characteristic) {
                return (Vec::new(), Vec::new());
            }
            let links = side.server.subscribe(link, subscription);
            (links, side.server.take_due_pushes())
        });
        self.report_server(link, links);
        self.kick(due);
    }

    fn write(&self, link: LinkId, characteristic: CharacteristicIndex, value: &[u8]) {
        let (events, due) = self.with_server(|side, now| {
            let Some(kind) = side
                .gatt
                .as_ref()
                .and_then(|gatt| gatt.write_kind(characteristic))
            else {
                return (Vec::new(), Vec::new());
            };
            let events = side.server.write(link, kind, value, now);
            (events, side.server.take_due_pushes())
        });
        self.report_server(link, events);
        self.kick(due);
    }

    fn prepare(
        &self,
        link: LinkId,
        characteristic: CharacteristicIndex,
        offset: u16,
        value: &[u8],
    ) {
        self.with_server(|side, _| {
            if let Some(kind) = side
                .gatt
                .as_ref()
                .and_then(|gatt| gatt.write_kind(characteristic))
            {
                side.server.prepare(link, kind, offset, value);
            }
        });
    }

    fn execute(&self, link: LinkId, commit: bool) {
        let (events, due) = self.with_server(|side, now| {
            let events = side.server.execute(link, commit, now);
            (events, side.server.take_due_pushes())
        });
        self.report_server(link, events);
        self.kick(due);
    }

    fn read(&self, link: LinkId, characteristic: CharacteristicIndex, out: &mut [u8]) -> usize {
        let (chunk, due) = self.with_server(|side, now| {
            if !side.is_outbox(characteristic) {
                return (Vec::new(), Vec::new());
            }
            let chunk = side.server.read_outbox(link, now);
            (chunk, side.server.take_due_pushes())
        });
        self.kick(due);
        fill(out, &chunk)
    }

    fn push_next(
        &self,
        link: LinkId,
        characteristic: CharacteristicIndex,
        out: &mut [u8],
    ) -> Option<usize> {
        let chunk = self.with_server(|side, now| {
            side.is_outbox(characteristic)
                .then(|| side.server.push_next(link, now))
                .flatten()
        })?;
        Some(fill(out, &chunk))
    }

    fn push_done(&self, link: LinkId, characteristic: CharacteristicIndex, result: PushResult) {
        self.with_server(|side, _| {
            if side.is_outbox(characteristic) {
                side.server.push_done(link, result);
            }
        });
    }

    fn bluetooth_down(&self) {
        let unlinked = self.with_server(|side, _| side.server.reset());
        self.report_all(unlinked);
    }

    fn notified(&self, link: LinkId, characteristic: CharacteristicIndex, value: &[u8]) {
        if !self.with_server(|side, _| side.is_outbox(characteristic)) {
            return;
        }
        let event = self.with_client(|client| client.links.notified(link, value));
        self.report_all(event);
    }

    fn link_down(&self, link: LinkId) {
        let event = self.with_client(|client| client.links.link_down(link));
        self.report_all(event);
    }

    fn advert_seen(&self, address: &str, rssi: i32, uuids16: &[u16]) {
        let advert = Advert::decode(uuids16, &self.config.tag_ranges);
        let event = self.with_client(|client| client.seen(address, rssi, advert));
        self.report_all(event);
    }
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

/// What a central's up-call caused, as the server took it.
fn log_taken(link: LinkId, event: &NearbyEvent) {
    match event {
        NearbyEvent::Frame(frame) => {
            log::info!(target: crate::LOG_TARGET,
                "server: link {} wrote a {}-byte frame{}",
                link.0,
                frame.bytes.len(),
                if frame.reply_to.is_some() { "" } else { ", naming nobody" }
            );
        }
        NearbyEvent::Caller(peer) => {
            let id = peer.address.get(..10).unwrap_or(&peer.address);
            log::info!(target: crate::LOG_TARGET, "server: link {} connects to us as {id}…", link.0);
        }
        NearbyEvent::Link(event) => {
            let id = event.address.get(..10).unwrap_or(&event.address);
            log::info!(target: crate::LOG_TARGET,
                "server: link {}: {id}… {}",
                link.0,
                if event.subscribed {
                    "linked to us (its outbox pushes)"
                } else {
                    "no longer linked to us"
                }
            );
        }
        _ => {}
    }
}

/// Copies `chunk` into the platform's buffer; its length.
fn fill(out: &mut [u8], chunk: &[u8]) -> usize {
    out.iter_mut()
        .zip(chunk)
        .map(|(slot, byte)| *slot = *byte)
        .count()
}

/// The connector a peer id names; `None` for an address we connect to.
fn connector(peer_id: &str) -> Result<Option<CallerId>, NearbyError> {
    if !peer_id.starts_with(CALLER_PEER_PREFIX) {
        return Ok(None);
    }
    CallerId::from_peer_id(peer_id)
        .map(Some)
        .ok_or_else(|| NearbyError::ApiCall(format!("not a connector id: {peer_id}")))
}

fn queue_error(refused: QueueError) -> NearbyError {
    match refused {
        QueueError::Unreachable => {
            NearbyError::PeerUnreachable("the peer no longer connects to us".to_string())
        }
        QueueError::TooLarge => {
            NearbyError::ApiCall("payload too large for the outbox".to_string())
        }
    }
}

fn scan_error(failure: BleFailure) -> NearbyError {
    match failure {
        BleFailure::NotSupported => NearbyError::NotSupported,
        BleFailure::PoweredOff => NearbyError::PoweredOff,
        BleFailure::PermissionDenied => NearbyError::PermissionDenied,
        other => NearbyError::ScanFailed(other.to_string()),
    }
}

/// What a refused advertisement is, as the app hears it.
fn advertise_error(failure: BleFailure) -> NearbyError {
    match failure {
        BleFailure::NotSupported => NearbyError::NotSupported,
        BleFailure::PoweredOff => NearbyError::PoweredOff,
        BleFailure::PermissionDenied => NearbyError::PermissionDenied,
        other => NearbyError::AdvertiseFailed(other.to_string()),
    }
}

#[cfg(test)]
impl<P, C> Transport<P, C> {
    /// Neither state lock is held.
    fn state_free(&self) -> bool {
        self.server.try_lock().is_ok() && self.client.try_lock().is_ok()
    }

    /// A client session holds the gate.
    fn in_session(&self) -> bool {
        self.gate.try_lock().is_err()
    }
}

#[cfg(test)]
mod tests {
    use std::sync::{OnceLock, Weak};

    use crate::NearbyLink;
    use crate::nearby_gatt::WriteKind;
    use amboss_ble::MAX_ATT_VALUE;

    use super::*;
    use crate::frame::{FRAGMENT_FIRST, FRAGMENT_LAST, OutboxChunk};
    use crate::nearby_gatt::fixture::config;
    use crate::outbox::caller_peer;
    use crate::session::fake::{Call, FakeClock, FakePlatform, nearby};

    /// The nearby server's characteristics, as the platform names them.
    fn outbox() -> CharacteristicIndex {
        nearby(&[]).reads(ReadKind::Outbox)
    }

    fn caller() -> CharacteristicIndex {
        nearby(&[]).writes(WriteKind::Caller)
    }

    fn inbox() -> CharacteristicIndex {
        nearby(&[]).writes(WriteKind::Inbox)
    }

    type FakeTransport = Transport<FakePlatform, FakeClock>;

    const PEER: &str = "AA:BB";
    const CONNECTOR: &[u8] = &[0xab, 0x01];
    const ME: &[u8] = &[0x0e];

    /// The reporter's view: what was reported, and whether the transport
    /// held a state lock at each report.
    #[derive(Default)]
    struct Probe {
        transport: OnceLock<Weak<FakeTransport>>,
        reported: Mutex<Vec<NearbyEvent>>,
        locks_free: Mutex<Vec<bool>>,
    }

    impl Probe {
        /// A sink that calls straight back into the transport — on a held
        /// lock it would deadlock, so it only does when the locks are free
        /// (and the test fails on the record instead of hanging).
        fn take(&self, event: NearbyEvent) {
            if let Some(transport) = self.transport.get().and_then(Weak::upgrade) {
                let free = transport.state_free();
                self.locks_free.lock().unwrap().push(free);
                if free {
                    let mut out = [0u8; MAX_ATT_VALUE];
                    transport.read(LinkId(999), outbox(), &mut out);
                    transport.link_down(LinkId(999));
                }
            }
            self.reported.lock().unwrap().push(event);
        }

        fn reported(&self) -> Vec<NearbyEvent> {
            self.reported.lock().unwrap().clone()
        }
    }

    fn transport() -> (Arc<FakeTransport>, Arc<Probe>) {
        let probe = Arc::new(Probe::default());
        let sink = Arc::clone(&probe);
        let transport = Arc::new(Transport::with_reporter(
            FakePlatform::default(),
            FakeClock::default(),
            config(),
            Arc::new(move |event| sink.take(event)),
        ));
        assert!(probe.transport.set(Arc::downgrade(&transport)).is_ok());
        transport.open_server(ME.to_vec()).unwrap();
        (transport, probe)
    }

    fn part(last: bool, offset: u16, bytes: &[u8]) -> OutboxChunk {
        OutboxChunk::Part {
            last,
            offset,
            bytes: bytes.to_vec(),
        }
    }

    fn frame(bytes: &[u8], reply_to: Option<&str>) -> NearbyEvent {
        NearbyEvent::Frame(crate::NearbyFrame {
            bytes: bytes.to_vec(),
            reply_to: reply_to.map(str::to_owned),
        })
    }

    fn link_event(subscribed: bool) -> NearbyEvent {
        NearbyEvent::Link(NearbyLink {
            address: PEER.into(),
            subscribed,
        })
    }

    /// A connector on `link` that named itself `identity`, subscribed for
    /// indications and read its outbox empty.
    fn linked_connector(transport: &FakeTransport, link: LinkId, identity: &[u8]) {
        transport.connected(link);
        transport.subscribe(link, outbox(), Subscription::Indicate);
        transport.write(link, caller(), identity);
        let mut out = [0u8; MAX_ATT_VALUE];
        transport.read(link, outbox(), &mut out);
    }

    // Scenario: every kind of platform event — a frame written to our
    // server, a connector naming itself, a frame pushed on a kept link, a
    // frame a collection read, a kept link coming and going, a sighting —
    // is reported with neither state lock held: the sink calls straight
    // back into the transport (an up-call on each side) and returns.
    #[test]
    fn platform_events_are_reported_after_the_lock_is_released() {
        let (transport, probe) = transport();
        transport.connected(LinkId(10));
        transport.write(LinkId(10), inbox(), &[FRAGMENT_FIRST | FRAGMENT_LAST, 7]);
        transport.write(LinkId(10), caller(), CONNECTOR);
        transport.notified(LinkId(20), outbox(), &part(true, 0, b"pushed").encode());
        transport.platform().serve([part(true, 0, b"read")]);
        assert_eq!(transport.collect(PEER).ok(), Some(true));
        transport.link_down(LinkId(1));
        transport.start_sighting().unwrap();
        transport.advert_seen(PEER, -40, &[0x3001]);
        let reported = probe.reported();
        assert_eq!(reported.len(), 7);
        assert_eq!(reported.first(), Some(&frame(b"\x07", None)));
        assert!(matches!(reported.get(1), Some(NearbyEvent::Caller(_))));
        assert_eq!(
            reported.get(2..5),
            Some(
                &[
                    frame(b"pushed", None),
                    frame(b"read", Some(PEER)),
                    link_event(true),
                ][..]
            )
        );
        assert_eq!(reported.get(5), Some(&link_event(false)));
        assert!(matches!(reported.get(6), Some(NearbyEvent::Sighted { .. })));
        assert_eq!(*probe.locks_free.lock().unwrap(), vec![true; 7]);
    }

    // Scenario: a send and a collection run one after the other. While
    // either waits on the radio it holds the session gate — the other
    // cannot start — and no state lock: a push landing meanwhile (an
    // up-call) goes through at once.
    #[test]
    fn the_session_gate_serializes_sessions() {
        let (transport, probe) = transport();
        let weak = Arc::downgrade(&transport);
        let seen = Arc::new(Mutex::new(Vec::new()));
        let record = Arc::clone(&seen);
        transport.platform().hook(move |call| {
            let Some(transport) = weak.upgrade() else {
                return;
            };
            if matches!(call, Call::Disconnect(_)) {
                return;
            }
            record
                .lock()
                .unwrap()
                .push((transport.in_session(), transport.state_free()));
            if let Call::Read(link, ReadKind::Outbox) = call {
                transport.notified(*link, outbox(), &part(true, 0, b"meanwhile").encode());
            }
        });
        transport.send(PEER, vec![vec![1]]).unwrap();
        transport.collect(PEER).unwrap();
        let seen = seen.lock().unwrap().clone();
        assert!(seen.len() >= 6);
        assert!(seen.iter().all(|&(gated, free)| gated && free));
        assert!(!transport.in_session());
        assert_eq!(
            probe
                .reported()
                .iter()
                .filter(|a| **a == frame(b"meanwhile", Some(PEER)))
                .count(),
            2
        );
    }

    // Scenario (round 45): an identity read keeps its link 2 s, not the
    // session's 20 s. The idle closer, polled, closes nothing before then
    // and says when it is due; at 2 s it disconnects the link and reports
    // it gone.
    #[test]
    fn an_identity_read_keeps_the_link_two_seconds_then_the_idle_closer_closes_it() {
        let (transport, probe) = transport();
        transport.platform().identity(b"peer-key");
        assert_eq!(
            transport.read_identity(PEER).ok(),
            Some(b"peer-key".to_vec())
        );
        let disconnects = || {
            transport
                .platform()
                .count(|call| *call == Call::Disconnect(LinkId(1)))
        };
        assert_eq!(transport.close_idle(), Some(2_000));
        transport.clock.advance(1_999);
        assert_eq!(transport.close_idle(), Some(2_000));
        assert_eq!(disconnects(), 0);
        transport.clock.advance(1);
        assert_eq!(transport.close_idle(), None);
        assert_eq!(disconnects(), 1);
        assert_eq!(probe.reported(), vec![link_event(true), link_event(false)]);
    }

    // Scenario (D6): a kept link that drops is reported at once, and the
    // next session connects anew.
    #[test]
    fn a_dropped_kept_link_is_reported_at_once() {
        let (transport, probe) = transport();
        transport.collect(PEER).unwrap();
        transport.link_down(LinkId(1));
        assert_eq!(probe.reported(), vec![link_event(true), link_event(false)]);
        assert_eq!(transport.next_idle_ms(), None);
        transport.collect(PEER).unwrap();
        assert_eq!(
            transport
                .platform()
                .count(|call| matches!(call, Call::Connect(_))),
            2
        );
    }

    // Scenario: a send to a connector is queued in our outbox and kicks a
    // push on its subscribed link — after the server lock is released: the
    // platform pulls the first chunk right in the kick. A connector not
    // heard from is out of reach.
    #[test]
    fn a_send_to_a_connector_kicks_its_push_after_the_lock_is_released() {
        let (transport, _) = transport();
        linked_connector(&transport, LinkId(10), CONNECTOR);
        let weak = Arc::downgrade(&transport);
        let pulled = Arc::new(Mutex::new(Vec::new()));
        let record = Arc::clone(&pulled);
        transport.platform().hook(move |call| {
            let (Call::KickPush(link), Some(transport)) = (call, weak.upgrade()) else {
                return;
            };
            let mut out = [0u8; MAX_ATT_VALUE];
            let chunk = transport
                .push_next(*link, outbox(), &mut out)
                .and_then(|len| OutboxChunk::decode(out.get(..len)?));
            record.lock().unwrap().push(chunk);
        });
        let to = CallerId::of(CONNECTOR).peer_id();
        transport.send(&to, vec![b"hi".to_vec()]).unwrap();
        assert_eq!(*pulled.lock().unwrap(), vec![Some(part(true, 0, b"hi"))]);
        assert!(matches!(
            transport.send("c:cdef", vec![vec![1]]),
            Err(NearbyError::PeerUnreachable(_))
        ));
        assert!(matches!(
            transport.send("c:xyz", vec![vec![1]]),
            Err(NearbyError::ApiCall(_))
        ));
        assert_eq!(transport.collect(&to).ok(), Some(false));
    }

    // Scenario (an app's session): a connector names itself and writes
    // message 1; its link drops before the app answers. The reply sent to
    // the frame's reply address waits in our outbox and is read at the
    // connector's next link.
    #[test]
    fn a_reply_to_a_frames_address_reaches_its_writer_after_its_link_dropped() {
        let (transport, probe) = transport();
        transport.connected(LinkId(10));
        transport.write(LinkId(10), caller(), CONNECTOR);
        transport.write(LinkId(10), inbox(), &[FRAGMENT_FIRST | FRAGMENT_LAST, 1]);
        let reply_to = probe.reported().into_iter().find_map(|event| match event {
            NearbyEvent::Frame(frame) => frame.reply_to,
            _ => None,
        });
        assert_eq!(reply_to.as_deref(), Some("c:ab01"));
        transport.disconnected(LinkId(10));
        let to = reply_to.unwrap_or_default();
        transport.send(&to, vec![b"reply".to_vec()]).unwrap();
        transport.connected(LinkId(11));
        transport.write(LinkId(11), caller(), CONNECTOR);
        let mut out = [0u8; MAX_ATT_VALUE];
        let len = transport.read(LinkId(11), outbox(), &mut out);
        assert_eq!(
            out.get(..len).and_then(OutboxChunk::decode),
            Some(part(true, 0, b"reply"))
        );
    }

    // Scenario (device round 59, I3): a frame waits for a connector whose
    // link dropped. It links again — subscribes, says who it is: the
    // caller write kicks the push of what waits, after the server lock is
    // released, and its read is EMPTY.
    #[test]
    fn a_connectors_caller_write_kicks_the_push_of_what_waits() {
        let (transport, _) = transport();
        linked_connector(&transport, LinkId(10), CONNECTOR);
        transport.disconnected(LinkId(10));
        let to = CallerId::of(CONNECTOR).peer_id();
        transport.send(&to, vec![b"offer".to_vec()]).unwrap();
        let weak = Arc::downgrade(&transport);
        let pulled = Arc::new(Mutex::new(Vec::new()));
        let record = Arc::clone(&pulled);
        transport.platform().hook(move |call| {
            let (Call::KickPush(link), Some(transport)) = (call, weak.upgrade()) else {
                return;
            };
            let mut out = [0u8; MAX_ATT_VALUE];
            let chunk = transport
                .push_next(*link, outbox(), &mut out)
                .and_then(|len| OutboxChunk::decode(out.get(..len)?));
            record.lock().unwrap().push((*link, chunk));
        });
        transport.connected(LinkId(11));
        transport.subscribe(LinkId(11), outbox(), Subscription::Indicate);
        assert!(pulled.lock().unwrap().is_empty(), "not named yet");
        transport.write(LinkId(11), caller(), CONNECTOR);
        assert_eq!(
            *pulled.lock().unwrap(),
            vec![(LinkId(11), Some(part(true, 0, b"offer")))]
        );
        let mut out = [0u8; MAX_ATT_VALUE];
        let len = transport.read(LinkId(11), outbox(), &mut out);
        assert_eq!(
            out.get(..len).and_then(OutboxChunk::decode),
            Some(OutboxChunk::Empty)
        );
    }

    // Scenario (R3): a scan reads, one after another, the identity of each
    // advertiser ranked within the limit or showing no rank, and leaves a
    // higher-ranked one alone (it connects to us); the connectors linked
    // to us join, except one read directly (round 32). The scan reports no
    // sightings; the sighting scan reports each advertiser once, again on
    // a change.
    #[test]
    fn a_scan_reads_within_rank_and_the_sighting_reports_on_change() {
        let (transport, probe) = transport();
        transport.platform().identity(b"peer-key");
        linked_connector(&transport, LinkId(10), CONNECTOR);
        linked_connector(&transport, LinkId(11), b"peer-key");
        let weak = Arc::downgrade(&transport);
        transport.platform().hook(move |call| {
            let (Call::ScanWindow, Some(transport)) = (call, weak.upgrade()) else {
                return;
            };
            transport.advert_seen("P", -40, &[0x3001]);
            transport.advert_seen("Q", -50, &[0x4000]);
            transport.advert_seen("R", -60, &[]);
        });
        let peers = transport.scan(1_000, 0x3500).unwrap();
        let connect = |address: &str, rssi| FoundPeer {
            address: address.into(),
            rssi,
            identity: b"peer-key".to_vec(),
            reach: Reach::Connect,
        };
        assert_eq!(
            peers,
            vec![
                connect("P", -40),
                connect("R", -60),
                caller_peer(&CallerId::of(CONNECTOR), CONNECTOR),
            ]
        );
        let sightings = || {
            probe
                .reported()
                .into_iter()
                .filter(|a| matches!(a, NearbyEvent::Sighted { .. }))
                .count()
        };
        assert_eq!(sightings(), 0);
        transport.start_sighting().unwrap();
        transport.advert_seen("P", -40, &[0x3001]);
        transport.advert_seen("P", -41, &[0x3001]);
        transport.advert_seen("P", -41, &[0x3001, 0xF001]);
        assert_eq!(sightings(), 2);
        transport.stop_sighting().unwrap();
        transport.stop_sighting().unwrap();
        transport.advert_seen("Q", -40, &[0x3002]);
        assert_eq!(sightings(), 2);
        assert_eq!(
            transport
                .platform()
                .count(|call| matches!(call, Call::StopSighting)),
            1
        );
    }

    // Scenario (D7): Bluetooth goes down with a chunk in flight to a
    // connector, and later a server opens anew. Each time the links are
    // gone — nothing is pushed on the old link — and the message waits:
    // the connector's next collection on a new link reads it.
    #[test]
    fn bluetooth_down_and_a_new_server_drop_the_links_and_keep_the_outboxes() {
        let (transport, _) = transport();
        let to = CallerId::of(CONNECTOR).peer_id();
        let mut out = [0u8; MAX_ATT_VALUE];
        let drops: [fn(&FakeTransport); 2] = [
            |transport| transport.bluetooth_down(),
            |transport| transport.open_server(ME.to_vec()).unwrap(),
        ];
        for drop_links in drops {
            linked_connector(&transport, LinkId(10), CONNECTOR);
            transport.send(&to, vec![b"one".to_vec()]).unwrap();
            assert!(
                transport
                    .push_next(LinkId(10), outbox(), &mut out)
                    .is_some()
            );
            drop_links(&transport);
            transport.push_done(LinkId(10), outbox(), PushResult::Confirmed);
            assert_eq!(transport.push_next(LinkId(10), outbox(), &mut out), None);
            transport.connected(LinkId(11));
            transport.write(LinkId(11), caller(), CONNECTOR);
            let len = transport.read(LinkId(11), outbox(), &mut out);
            assert_eq!(
                out.get(..len).and_then(OutboxChunk::decode),
                Some(part(true, 0, b"one"))
            );
            transport.disconnected(LinkId(11));
        }
    }

    // Scenario (round 54): a connector that subscribed and named itself is
    // reported linked to us by its connector id, after its Caller platform
    // event; its link dropping reports it gone — each with neither lock held.
    #[test]
    fn a_connectors_link_is_reported_by_its_connector_id() {
        let (transport, probe) = transport();
        linked_connector(&transport, LinkId(10), CONNECTOR);
        transport.disconnected(LinkId(10));
        let connector_link = |subscribed| {
            NearbyEvent::Link(NearbyLink {
                address: CallerId::of(CONNECTOR).peer_id(),
                subscribed,
            })
        };
        let reported = probe.reported();
        assert!(matches!(reported.first(), Some(NearbyEvent::Caller(_))));
        assert_eq!(
            reported.get(1..),
            Some(&[connector_link(true), connector_link(false)][..])
        );
        assert_eq!(*probe.locks_free.lock().unwrap(), vec![true; 3]);
    }

    // Scenario (round 32): the peers a platform's own scan read come first,
    // then the connectors linked to us — but not one the scan read
    // directly.
    #[test]
    fn join_callers_adds_the_linked_connectors_not_read_directly() {
        let (transport, _) = transport();
        linked_connector(&transport, LinkId(10), CONNECTOR);
        linked_connector(&transport, LinkId(11), b"peer-key");
        let read = FoundPeer {
            address: PEER.into(),
            rssi: -40,
            identity: b"peer-key".to_vec(),
            reach: Reach::Connect,
        };
        assert_eq!(
            transport.join_callers(vec![read.clone()]),
            vec![read, caller_peer(&CallerId::of(CONNECTOR), CONNECTOR)]
        );
    }
}
