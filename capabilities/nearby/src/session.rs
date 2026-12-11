//! One client session over a platform's Bluetooth primitives — a send, a
//! collection of the peer's outbox, or an identity read — on a link kept
//! from an earlier session or a new one. The same on every platform
//! (decided 2026-10-11, R3): a dropped link is reconnected twice, a send
//! resuming after its last answered FLUSH; a collection takes 4 s per
//! operation within 10 s; a link drop while collecting is out of reach,
//! never an empty collection (D12).
//!
//! A session blocks on the radio and holds no state lock meanwhile: it
//! takes the client state for one step at a time ([`ClientStore`]) and
//! reports platform events after letting go of it.

use std::collections::HashMap;
use std::sync::{Mutex, PoisonError};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use crate::NearbyError;
use crate::nearby_gatt::{ReadKind, WriteKind};
use crate::{NearbyEvent, NearbyFrame, NearbyLink};
use amboss_ble::{BleFailure, GattPlatform, LinkId, LinkInfo, Subscription};

use crate::collector::{Collected, Collector, MAX_READS};
use crate::frame::{Batch, FLUSH};
use crate::links::{LinkUse, Links};
use crate::nearby_gatt::NearbyGatt;

/// A fresh connect plus discovery takes 3–9 s against Android 8.1
/// (device 2026-10-06).
pub const CONNECT_TIMEOUT_MS: u64 = 10_000;
/// Each write of a send gets its own time: a batch of many writes is not
/// cut short by the time the earlier ones took.
pub const WRITE_TIMEOUT_MS: u64 = 10_000;
pub const IDENTITY_READ_TIMEOUT_MS: u64 = 10_000;
/// One operation of a collection: subscribe, the caller write, a read.
pub const COLLECT_OPERATION_MS: u64 = 4_000;
/// A whole collection, its operations together.
pub const COLLECT_SESSION_MS: i64 = 10_000;
/// The two phones share ONE LE link: the peer ending its own GATT session
/// drops ours with it, and a moment later the link is free again.
pub const RECONNECTS: usize = 2;
pub const RECONNECT_PAUSE_MS: u64 = 1_200;

/// Time as a session sees it — injected, so a test runs no clock.
pub trait Clock: Send + Sync {
    fn now_ms(&self) -> i64;
    /// Waits `ms` (the pause before a reconnect).
    fn pause(&self, ms: u64);
}

/// The wall clock.
#[derive(Debug, Default, Clone, Copy)]
pub struct SystemClock;

impl Clock for SystemClock {
    fn now_ms(&self) -> i64 {
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_or(0, |since| {
                i64::try_from(since.as_millis()).unwrap_or(i64::MAX)
            })
    }

    fn pause(&self, ms: u64) {
        std::thread::sleep(Duration::from_millis(ms));
    }
}

/// The links this phone made: those kept between sessions, what each
/// connect found, and the outbox chunks read or pushed on them — one
/// reassembler per link, a message may start in a push and end in a read.
#[derive(Debug, Default)]
pub struct ClientLinks {
    kept: Links,
    collector: Collector,
    /// Every open link's connect result: the kept ones and the one a
    /// session runs on.
    infos: HashMap<LinkId, LinkFacts>,
    /// Frames each link's pushes completed: a collection counts those that
    /// landed while it ran.
    pushed: HashMap<LinkId, usize>,
    /// The address each open link was connected to: where a reply to what
    /// arrives on it goes.
    addresses: HashMap<LinkId, String>,
}

/// What a connect found, as the nearby protocol reads it.
#[derive(Debug, Clone, Copy)]
struct LinkFacts {
    link: LinkId,
    /// The largest value one write without response carries (MTU − 3).
    max_write: usize,
    /// The peer serves the caller characteristic (older builds do not).
    has_caller: bool,
}

impl LinkFacts {
    fn of(info: &LinkInfo, gatt: &NearbyGatt) -> Self {
        Self {
            link: info.link,
            max_write: info.max_write,
            has_caller: info.present.contains(&gatt.writes(WriteKind::Caller)),
        }
    }
}

/// A link a session works on.
#[derive(Debug, Clone, Copy)]
struct Open {
    info: LinkFacts,
    /// The peer's outbox pushes to us on it.
    subscribed: bool,
    /// It told the peer who we are (our caller write).
    announced: bool,
}

#[derive(Debug)]
enum Reuse {
    Kept(Open),
    Fresh,
    /// Kept without what its connect found: dropped, reported.
    Stale(LinkId, Option<NearbyLink>),
}

impl ClientLinks {
    /// A chunk the peer pushed on `link`: the platform event a completed
    /// message makes.
    pub fn notified(&mut self, link: LinkId, value: &[u8]) -> Option<NearbyEvent> {
        let Collected::Frame(bytes) = self.collector.take(link, value) else {
            return None;
        };
        *self.pushed.entry(link).or_default() += 1;
        Some(self.frame(link, bytes))
    }

    /// A frame that arrived on `link`, a reply to it addressed to the
    /// peer the link was connected to.
    fn frame(&self, link: LinkId, bytes: Vec<u8>) -> NearbyEvent {
        NearbyEvent::Frame(NearbyFrame {
            bytes,
            reply_to: self.addresses.get(&link).cloned(),
        })
    }

    /// The platform saw `link` go: a kept one is reported at once (D6).
    pub fn link_down(&mut self, link: LinkId) -> Option<NearbyEvent> {
        let event = self.kept.link_down(link);
        self.forget(link);
        event.map(NearbyEvent::Link)
    }

    /// The kept links idle at `now_ms`, forgotten: each to disconnect,
    /// with its report.
    pub fn idle(&mut self, now_ms: i64) -> Vec<(LinkId, Option<NearbyLink>)> {
        let idle = self.kept.idle(now_ms);
        idle.iter().for_each(|(link, _)| self.forget(*link));
        idle
    }

    /// When the next idle close is due.
    pub fn next_idle_ms(&self) -> Option<i64> {
        self.kept.next_idle_ms()
    }

    fn reuse(&mut self, address: &str, identity: &[u8]) -> Reuse {
        let announced = !identity.is_empty() && self.kept.announced(address, identity);
        let Some(kept) = self.kept.take(address) else {
            return Reuse::Fresh;
        };
        match self.infos.get(&kept.link) {
            Some(info) => Reuse::Kept(Open {
                info: *info,
                subscribed: kept.subscribed,
                announced,
            }),
            None => Reuse::Stale(kept.link, self.close(address, kept.link)),
        }
    }

    fn opened(&mut self, address: &str, info: LinkFacts) {
        self.infos.insert(info.link, info);
        self.addresses.insert(info.link, address.to_owned());
    }

    /// Keeps the link for the pair's next session — unless it went down
    /// meanwhile ([`Self::link_down`] forgot it).
    fn keep(
        &mut self,
        address: &str,
        open: Open,
        last_use: LinkUse,
        identity: &[u8],
        now_ms: i64,
    ) -> Option<NearbyLink> {
        let link = open.info.link;
        if !self.infos.contains_key(&link) {
            return self.close(address, link);
        }
        self.kept.keep(
            address,
            link,
            last_use,
            open.subscribed,
            open.announced.then(|| identity.to_vec()),
            now_ms,
        )
    }

    /// The kept link to `address`, forgotten: to disconnect, with its
    /// report; none kept, nothing.
    pub fn release(&mut self, address: &str) -> Option<(LinkId, Option<NearbyLink>)> {
        let link = self.kept.take(address)?.link;
        Some((link, self.close(address, link)))
    }

    fn close(&mut self, address: &str, link: LinkId) -> Option<NearbyLink> {
        let event = self.kept.release(address);
        self.forget(link);
        event
    }

    /// A chunk a read took on `link`: the platform event a completed
    /// message makes, `None` at the end, or nothing yet.
    fn take_chunk(&mut self, link: LinkId, value: &[u8]) -> Option<Read> {
        match self.collector.take(link, value) {
            Collected::End => None,
            Collected::More => Some(Read::More),
            Collected::Frame(bytes) => Some(Read::Frame(self.frame(link, bytes))),
        }
    }

    fn pushed(&self, link: LinkId) -> usize {
        self.pushed.get(&link).copied().unwrap_or_default()
    }

    fn forget(&mut self, link: LinkId) {
        self.collector.forget(link);
        self.infos.remove(&link);
        self.pushed.remove(&link);
        self.addresses.remove(&link);
    }
}

/// What one read of the outbox took.
enum Read {
    More,
    Frame(NearbyEvent),
}

/// Where a session finds the client state: behind a lock, taken for one
/// step and let go before the session touches the radio or reports.
pub trait ClientStore {
    fn with_links<T>(&self, step: impl FnOnce(&mut ClientLinks) -> T) -> T;
}

impl ClientStore for Mutex<ClientLinks> {
    fn with_links<T>(&self, step: impl FnOnce(&mut ClientLinks) -> T) -> T {
        step(&mut self.lock().unwrap_or_else(PoisonError::into_inner))
    }
}

/// What a collection did on its link.
#[derive(Debug)]
struct Collection {
    open: Open,
    /// A message arrived — read, or pushed while it ran.
    received: bool,
}

/// One client session; the caller runs one at a time (the transport's
/// session gate).
pub struct Session<'a, P, C, S> {
    platform: &'a P,
    clock: &'a C,
    links: &'a S,
    /// The nearby service the peer serves, as ours does.
    gatt: &'a NearbyGatt,
    /// Who we are on the caller characteristic; empty while we serve
    /// nothing.
    identity: &'a [u8],
    report: &'a (dyn Fn(NearbyEvent) + Send + Sync),
}

impl<'a, P: GattPlatform, C: Clock, S: ClientStore> Session<'a, P, C, S> {
    pub fn new(
        platform: &'a P,
        clock: &'a C,
        links: &'a S,
        gatt: &'a NearbyGatt,
        identity: &'a [u8],
        report: &'a (dyn Fn(NearbyEvent) + Send + Sync),
    ) -> Self {
        Self {
            platform,
            clock,
            links,
            gatt,
            identity,
            report,
        }
    }

    /// Says who we are (once per link), writes `payloads` to the peer at
    /// `address` over one link, then takes what its outbox holds for us.
    /// The write stands whatever the collection after it does.
    pub fn send(&self, address: &str, payloads: Vec<Vec<u8>>) -> Result<(), NearbyError> {
        let mut batch = Batch::new(payloads);
        self.retrying(|| self.send_once(address, &mut batch))
            .map_err(peer_error)
    }

    /// Takes what the peer's outbox holds for us; whether a message
    /// arrived (each one is reported as it lands).
    pub fn collect(&self, address: &str) -> Result<bool, NearbyError> {
        self.retrying(|| {
            let open = self.open(address)?;
            self.settle(address, open, self.collect_on(open), LinkUse::Session)
        })
        .map_err(peer_error)
    }

    /// Reads the peer's identity, then collects its outbox like a send
    /// does; the link stays only briefly ([`LinkUse::IdentityRead`]). The
    /// value leads with the peer's channel version: another than ours is
    /// reported and refused, the identity not taken.
    pub fn read_identity(&self, address: &str) -> Result<Vec<u8>, NearbyError> {
        let served = self
            .retrying(|| self.read_identity_once(address))
            .map_err(peer_error)?;
        let ours = self.gatt.channel_version();
        match served.split_first() {
            Some((version, identity)) if *version == ours => Ok(identity.to_vec()),
            other => {
                let theirs = other.map_or(0, |(version, _)| *version);
                log::info!(
                    target: crate::LOG_TARGET,
                    "session: {address} runs channel version {theirs}, ours is {ours}"
                );
                (self.report)(NearbyEvent::VersionMismatch {
                    address: address.to_owned(),
                    theirs,
                });
                Err(NearbyError::VersionMismatch { theirs })
            }
        }
    }

    /// Says who we are before the first write on a fresh link, so the
    /// peer's server names us as the frames' reply address
    /// ([`NearbyFrame::reply_to`]); a failed caller write fails the send
    /// like a failed write.
    fn send_once(&self, address: &str, batch: &mut Batch) -> Result<(), BleFailure> {
        let open = self.open(address)?;
        let named = self.named(open).and_then(|open| {
            self.write_batch(open.info, batch)?;
            Ok(open)
        });
        let open = match named {
            Ok(open) => open,
            Err(failure) => {
                self.close(address, open.info.link);
                return Err(failure);
            }
        };
        if let Err(failure) = self.settle(address, open, self.collect_on(open), LinkUse::Session) {
            log::info!(target: crate::LOG_TARGET,
                "session: the write to {address} stands, its collection failed: {failure}"
            );
        }
        Ok(())
    }

    fn read_identity_once(&self, address: &str) -> Result<Vec<u8>, BleFailure> {
        let open = self.open(address)?;
        let identity = match self.platform.read(
            open.info.link,
            self.gatt.reads(ReadKind::Identity),
            IDENTITY_READ_TIMEOUT_MS,
        ) {
            Ok(identity) => identity,
            Err(failure) => {
                self.close(address, open.info.link);
                return Err(failure);
            }
        };
        if let Err(failure) =
            self.settle(address, open, self.collect_on(open), LinkUse::IdentityRead)
        {
            log::info!(target: crate::LOG_TARGET, "session: identity of {address} read, its collection failed: {failure}");
        }
        Ok(identity)
    }

    /// Runs `attempt` again after a dropped link, at most [`RECONNECTS`]
    /// times; any other outcome is final.
    fn retrying<T>(
        &self,
        mut attempt: impl FnMut() -> Result<T, BleFailure>,
    ) -> Result<T, BleFailure> {
        let mut reconnects = RECONNECTS;
        loop {
            match attempt() {
                Err(BleFailure::LinkDropped) if reconnects > 0 => {
                    reconnects -= 1;
                    self.clock.pause(RECONNECT_PAUSE_MS);
                }
                outcome => return outcome,
            }
        }
    }

    /// The link kept to `address`, or a new one.
    fn open(&self, address: &str) -> Result<Open, BleFailure> {
        match self
            .links
            .with_links(|links| links.reuse(address, self.identity))
        {
            Reuse::Kept(open) => return Ok(open),
            Reuse::Stale(link, event) => {
                self.platform.disconnect(link);
                self.report_link(event);
            }
            Reuse::Fresh => {}
        }
        let info = LinkFacts::of(
            &self
                .platform
                .connect(address, self.gatt.spec(), CONNECT_TIMEOUT_MS)?,
            self.gatt,
        );
        self.links.with_links(|links| links.opened(address, info));
        Ok(Open {
            info,
            subscribed: false,
            announced: false,
        })
    }

    /// The batch's unconfirmed groups: fragments without response, then a
    /// FLUSH with — its answer confirms the group.
    fn write_batch(&self, info: LinkFacts, batch: &mut Batch) -> Result<(), BleFailure> {
        let inbox = self.gatt.writes(WriteKind::Inbox);
        while let Some(group) = batch.next_group(info.max_write) {
            for fragment in &group.fragments {
                self.platform
                    .write(info.link, inbox, fragment, false, WRITE_TIMEOUT_MS)?;
            }
            self.platform
                .write(info.link, inbox, &FLUSH, true, WRITE_TIMEOUT_MS)?;
            batch.flushed(&group);
        }
        Ok(())
    }

    /// Subscribes (pushes reach us between sessions), says who we are —
    /// once per link: a caller write again would hold back the peer's
    /// pushes for a read that never comes (device round 25) — and reads
    /// the outbox until EMPTY.
    fn collect_on(&self, open: Open) -> Result<Collection, BleFailure> {
        let link = open.info.link;
        let deadline = self.clock.now_ms() + COLLECT_SESSION_MS;
        let pushed_before = self.links.with_links(|links| links.pushed(link));
        let subscribed = open.subscribed || self.subscribe(link, deadline)?;
        if subscribed && self.identity.is_empty() {
            // A peer that does not know us has nothing for us.
            return Ok(Collection {
                open: Open { subscribed, ..open },
                received: false,
            });
        }
        let announced = open.announced || self.announce(open.info, deadline)?;
        let read = self.read_outbox(link, deadline)?;
        let pushed = self.links.with_links(|links| links.pushed(link)) > pushed_before;
        Ok(Collection {
            open: Open {
                subscribed,
                announced,
                ..open
            },
            received: read || pushed,
        })
    }

    /// `open`, announced: the caller write unless the link has had it.
    fn named(&self, open: Open) -> Result<Open, BleFailure> {
        if open.announced {
            return Ok(open);
        }
        let announced = self.announce(open.info, self.clock.now_ms() + COLLECT_SESSION_MS)?;
        Ok(Open { announced, ..open })
    }

    /// Whether the peer pushes to us now; a peer without the outbox's
    /// subscription (an older build) does not. A dropped link is a
    /// failure, not an empty collection (D12).
    fn subscribe(&self, link: LinkId, deadline: i64) -> Result<bool, BleFailure> {
        match self.platform.subscribe(
            link,
            self.gatt.reads(ReadKind::Outbox),
            self.operation_ms(deadline)?,
        ) {
            Ok(granted) => Ok(granted != Subscription::Off),
            Err(BleFailure::NotFound) => Ok(false),
            Err(failure) => Err(failure),
        }
    }

    /// The caller write: the peer addresses its outbox by it, and it
    /// rewinds a message a broken collection left half read. A peer
    /// without the caller characteristic is an older build.
    fn announce(&self, info: LinkFacts, deadline: i64) -> Result<bool, BleFailure> {
        if self.identity.is_empty() || !info.has_caller {
            return Ok(false);
        }
        self.platform.write(
            info.link,
            self.gatt.writes(WriteKind::Caller),
            self.identity,
            true,
            self.operation_ms(deadline)?,
        )?;
        Ok(true)
    }

    /// Reads chunks until EMPTY; every message is reported as it
    /// completes. Whether one did.
    fn read_outbox(&self, link: LinkId, deadline: i64) -> Result<bool, BleFailure> {
        let mut received = false;
        for _ in 0..MAX_READS {
            let value = match self.platform.read(
                link,
                self.gatt.reads(ReadKind::Outbox),
                self.operation_ms(deadline)?,
            ) {
                Ok(value) => value,
                // No outbox on the peer: nothing waits for us there.
                Err(BleFailure::NotFound) => break,
                Err(failure) => return Err(failure),
            };
            match self
                .links
                .with_links(|links| links.take_chunk(link, &value))
            {
                None => break,
                Some(Read::More) => {}
                Some(Read::Frame(frame)) => {
                    (self.report)(frame);
                    received = true;
                }
            }
        }
        Ok(received)
    }

    /// What one collection operation may take: [`COLLECT_OPERATION_MS`],
    /// less once the collection's time runs out.
    fn operation_ms(&self, deadline: i64) -> Result<u64, BleFailure> {
        u64::try_from(deadline - self.clock.now_ms())
            .ok()
            .filter(|left| *left > 0)
            .map(|left| left.min(COLLECT_OPERATION_MS))
            .ok_or(BleFailure::Timeout)
    }

    /// Keeps the link after the session, or closes it when the session's
    /// last step failed; `collected` passed on.
    fn settle(
        &self,
        address: &str,
        open: Open,
        collected: Result<Collection, BleFailure>,
        last_use: LinkUse,
    ) -> Result<bool, BleFailure> {
        match collected {
            Ok(collection) => {
                let now = self.clock.now_ms();
                let event = self.links.with_links(|links| {
                    links.keep(address, collection.open, last_use, self.identity, now)
                });
                self.report_link(event);
                Ok(collection.received)
            }
            Err(failure) => {
                self.close(address, open.info.link);
                Err(failure)
            }
        }
    }

    fn close(&self, address: &str, link: LinkId) {
        let event = self.links.with_links(|links| links.close(address, link));
        self.platform.disconnect(link);
        self.report_link(event);
    }

    fn report_link(&self, event: Option<NearbyLink>) {
        if let Some(event) = event {
            (self.report)(NearbyEvent::Link(event));
        }
    }
}

/// A client operation's failure as the domain hears it: a peer that did
/// not answer — gone, out of range, its address rotated — is
/// [`NearbyError::PeerUnreachable`], an expected outcome.
pub fn peer_error(failure: BleFailure) -> NearbyError {
    match failure {
        BleFailure::NotSupported => NearbyError::NotSupported,
        BleFailure::PoweredOff => NearbyError::PoweredOff,
        BleFailure::PermissionDenied => NearbyError::PermissionDenied,
        BleFailure::Timeout | BleFailure::LinkDropped | BleFailure::NotFound => {
            NearbyError::PeerUnreachable(failure.to_string())
        }
        BleFailure::Refused | BleFailure::Status(_) => NearbyError::ApiCall(failure.to_string()),
    }
}

/// A local operation's failure (the server, the advertisement).
pub fn local_error(failure: BleFailure) -> NearbyError {
    match failure {
        BleFailure::NotSupported => NearbyError::NotSupported,
        BleFailure::PoweredOff => NearbyError::PoweredOff,
        BleFailure::PermissionDenied => NearbyError::PermissionDenied,
        BleFailure::Timeout => NearbyError::Timeout,
        other => NearbyError::ApiCall(other.to_string()),
    }
}

/// A scripted platform for host tests: every call is logged; a rule
/// decides which fail; a link that dropped fails every later call on it.
#[cfg(test)]
pub(super) mod fake {
    use std::collections::{HashSet, VecDeque};
    use std::sync::atomic::{AtomicI64, Ordering};
    use std::sync::{Arc, Mutex};

    use super::Clock;
    use crate::frame::OutboxChunk;
    use crate::nearby_gatt::fixture::{VERSION, config};
    use crate::nearby_gatt::{NearbyGatt, ReadKind, WriteKind};
    use amboss_ble::{
        BleFailure, CharacteristicIndex, GattPlatform, GattServerSpec, LinkId, LinkInfo,
        Subscription,
    };

    /// The nearby service the fake's peers serve, `identity` on it.
    pub fn nearby(identity: &[u8]) -> NearbyGatt {
        NearbyGatt::try_new(&config(), identity).unwrap()
    }

    /// What `index` of the nearby service's spec is, as the calls log it.
    fn read_kind(index: CharacteristicIndex) -> ReadKind {
        if nearby(&[]).reads(ReadKind::Identity) == index {
            ReadKind::Identity
        } else {
            ReadKind::Outbox
        }
    }

    fn write_kind(index: CharacteristicIndex) -> WriteKind {
        nearby(&[]).write_kind(index).unwrap()
    }

    #[derive(Debug, Clone, PartialEq, Eq)]
    pub enum Call {
        OpenServer,
        CloseServer,
        KickPush(LinkId),
        Connect(String),
        Read(LinkId, ReadKind),
        Write {
            link: LinkId,
            kind: WriteKind,
            value: Vec<u8>,
            with_response: bool,
        },
        Subscribe(LinkId),
        Disconnect(LinkId),
        ScanWindow,
        Advertise,
        StopAdvertising,
        StartSighting,
        StopSighting,
    }

    impl Call {
        fn link(&self) -> Option<LinkId> {
            match self {
                Self::Read(link, _) | Self::Subscribe(link) => Some(*link),
                Self::Write { link, .. } => Some(*link),
                _ => None,
            }
        }
    }

    type Rule = Box<dyn FnMut(&Call) -> Option<BleFailure> + Send>;
    type Hook = Arc<dyn Fn(&Call) + Send + Sync>;

    #[derive(Default)]
    struct Script {
        calls: Vec<Call>,
        /// The timeout each timed call was given.
        timeouts: Vec<(Call, u64)>,
        links: u32,
        dead: HashSet<LinkId>,
        rule: Option<Rule>,
        outbox: VecDeque<Vec<u8>>,
        identity: Vec<u8>,
    }

    #[derive(Default)]
    pub struct FakePlatform {
        script: Mutex<Script>,
        /// Runs before each call, with no lock of the fake held — it may
        /// call back into the transport, as a platform's callbacks do.
        hook: Mutex<Option<Hook>>,
    }

    pub const MAX_WRITE: usize = 20;

    impl FakePlatform {
        pub fn rule(&self, rule: impl FnMut(&Call) -> Option<BleFailure> + Send + 'static) {
            self.script.lock().unwrap().rule = Some(Box::new(rule));
        }

        pub fn hook(&self, hook: impl Fn(&Call) + Send + Sync + 'static) {
            *self.hook.lock().unwrap() = Some(Arc::new(hook));
        }

        /// What the next outbox reads return; EMPTY after them.
        pub fn serve(&self, chunks: impl IntoIterator<Item = OutboxChunk>) {
            self.script
                .lock()
                .unwrap()
                .outbox
                .extend(chunks.into_iter().map(|chunk| chunk.encode()));
        }

        /// What an identity read answers: our channel version, then
        /// `identity`.
        pub fn identity(&self, identity: &[u8]) {
            self.serve_identity(VERSION, identity);
        }

        /// What an identity read answers, led by `version`.
        pub fn serve_identity(&self, version: u8, identity: &[u8]) {
            self.serve_identity_raw(
                &std::iter::once(version)
                    .chain(identity.iter().copied())
                    .collect::<Vec<u8>>(),
            );
        }

        /// What an identity read answers, as it is.
        pub fn serve_identity_raw(&self, value: &[u8]) {
            self.script.lock().unwrap().identity = value.to_vec();
        }

        pub fn calls(&self) -> Vec<Call> {
            self.script.lock().unwrap().calls.clone()
        }

        pub fn count(&self, matching: impl Fn(&Call) -> bool) -> usize {
            self.calls().iter().filter(|call| matching(call)).count()
        }

        pub fn timeouts(&self) -> Vec<(Call, u64)> {
            self.script.lock().unwrap().timeouts.clone()
        }

        fn call(&self, call: Call) -> Result<(), BleFailure> {
            let hook = self.hook.lock().unwrap().clone();
            if let Some(hook) = hook {
                hook(&call);
            }
            let mut script = self.script.lock().unwrap();
            script.calls.push(call.clone());
            if call.link().is_some_and(|link| script.dead.contains(&link)) {
                return Err(BleFailure::LinkDropped);
            }
            let failure = script.rule.as_mut().and_then(|rule| rule(&call));
            if let (Some(BleFailure::LinkDropped), Some(link)) = (failure, call.link()) {
                script.dead.insert(link);
            }
            failure.map_or(Ok(()), Err)
        }

        fn timed(&self, call: Call, timeout_ms: u64) -> Result<(), BleFailure> {
            self.script
                .lock()
                .unwrap()
                .timeouts
                .push((call.clone(), timeout_ms));
            self.call(call)
        }
    }

    impl GattPlatform for FakePlatform {
        fn open_server(&self, _: &GattServerSpec) -> Result<(), BleFailure> {
            self.call(Call::OpenServer)
        }

        fn close_server(&self) -> Result<(), BleFailure> {
            self.call(Call::CloseServer)
        }

        fn kick_push(&self, link: LinkId, _: CharacteristicIndex) {
            let _ = self.call(Call::KickPush(link));
        }

        fn connect(
            &self,
            address: &str,
            spec: &GattServerSpec,
            _: u64,
        ) -> Result<LinkInfo, BleFailure> {
            self.call(Call::Connect(address.to_owned()))?;
            let mut script = self.script.lock().unwrap();
            script.links += 1;
            Ok(LinkInfo {
                link: LinkId(script.links),
                max_write: MAX_WRITE,
                present: spec.characteristics().map(|(index, _)| index).collect(),
                indicating: spec.characteristics().map(|(index, _)| index).collect(),
            })
        }

        fn read(
            &self,
            link: LinkId,
            characteristic: CharacteristicIndex,
            timeout_ms: u64,
        ) -> Result<Vec<u8>, BleFailure> {
            let kind = read_kind(characteristic);
            self.timed(Call::Read(link, kind), timeout_ms)?;
            let mut script = self.script.lock().unwrap();
            Ok(match kind {
                ReadKind::Identity => script.identity.clone(),
                ReadKind::Outbox => script
                    .outbox
                    .pop_front()
                    .unwrap_or_else(|| OutboxChunk::Empty.encode()),
            })
        }

        fn write(
            &self,
            link: LinkId,
            characteristic: CharacteristicIndex,
            value: &[u8],
            with_response: bool,
            timeout_ms: u64,
        ) -> Result<(), BleFailure> {
            let call = Call::Write {
                link,
                kind: write_kind(characteristic),
                value: value.to_vec(),
                with_response,
            };
            self.timed(call, timeout_ms)
        }

        fn subscribe(
            &self,
            link: LinkId,
            _: CharacteristicIndex,
            timeout_ms: u64,
        ) -> Result<Subscription, BleFailure> {
            self.timed(Call::Subscribe(link), timeout_ms)?;
            Ok(Subscription::Indicate)
        }

        fn disconnect(&self, link: LinkId) {
            let _ = self.call(Call::Disconnect(link));
        }

        fn scan_window(&self, _: &str, _: u64) -> Result<(), BleFailure> {
            self.call(Call::ScanWindow)
        }

        fn advertise(&self, _: &str, _: &[u16]) -> Result<(), BleFailure> {
            self.call(Call::Advertise)
        }

        fn stop_advertising(&self) -> Result<(), BleFailure> {
            self.call(Call::StopAdvertising)
        }

        fn start_sighting(&self, _: &str) -> Result<(), BleFailure> {
            self.call(Call::StartSighting)
        }

        fn stop_sighting(&self) -> Result<(), BleFailure> {
            self.call(Call::StopSighting)
        }
    }

    #[derive(Debug, Default)]
    pub struct FakeClock {
        now: AtomicI64,
    }

    impl FakeClock {
        pub fn advance(&self, ms: i64) {
            self.now.fetch_add(ms, Ordering::SeqCst);
        }
    }

    impl Clock for FakeClock {
        fn now_ms(&self) -> i64 {
            self.now.load(Ordering::SeqCst)
        }

        fn pause(&self, ms: u64) {
            self.advance(i64::try_from(ms).unwrap());
        }
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use super::fake::{Call, FakeClock, FakePlatform, nearby};
    use super::*;
    use crate::frame::{FRAGMENT_FIRST, FRAGMENT_LAST, OutboxChunk};
    use crate::nearby_gatt::fixture::VERSION;

    const PEER: &str = "AA:BB";
    const ME: &[u8] = &[0xab, 0x01];

    struct Harness {
        platform: FakePlatform,
        clock: FakeClock,
        links: Mutex<ClientLinks>,
        gatt: NearbyGatt,
        reported: Mutex<Vec<NearbyEvent>>,
    }

    impl Default for Harness {
        fn default() -> Self {
            Self {
                platform: FakePlatform::default(),
                clock: FakeClock::default(),
                links: Mutex::default(),
                gatt: nearby(ME),
                reported: Mutex::default(),
            }
        }
    }

    impl Harness {
        fn run<T>(
            &self,
            run: impl FnOnce(&Session<'_, FakePlatform, FakeClock, Mutex<ClientLinks>>) -> T,
        ) -> T {
            let report = |event| self.reported.lock().unwrap().push(event);
            run(&Session::new(
                &self.platform,
                &self.clock,
                &self.links,
                &self.gatt,
                ME,
                &report,
            ))
        }

        fn reported(&self) -> Vec<NearbyEvent> {
            self.reported.lock().unwrap().clone()
        }
    }

    fn part(last: bool, offset: u16, bytes: &[u8]) -> OutboxChunk {
        OutboxChunk::Part {
            last,
            offset,
            bytes: bytes.to_vec(),
        }
    }

    fn is_connect(call: &Call) -> bool {
        matches!(call, Call::Connect(_))
    }

    fn is_caller_write(call: &Call) -> bool {
        matches!(
            call,
            Call::Write {
                kind: WriteKind::Caller,
                ..
            }
        )
    }

    fn is_flush(call: &Call) -> bool {
        matches!(call, Call::Write { value, .. } if value.as_slice() == FLUSH)
    }

    /// The inbox fragments written on `link`, FLUSHes left out.
    fn fragments_on(platform: &FakePlatform, on: LinkId) -> Vec<Vec<u8>> {
        platform
            .calls()
            .into_iter()
            .filter_map(|call| match call {
                Call::Write {
                    link,
                    kind: WriteKind::Inbox,
                    value,
                    ..
                } if link == on && value.as_slice() != FLUSH => Some(value),
                _ => None,
            })
            .collect()
    }

    /// A frame the peer at [`PEER`] sent us: a reply goes to its address.
    fn from_peer(bytes: &[u8]) -> NearbyEvent {
        NearbyEvent::Frame(NearbyFrame {
            bytes: bytes.to_vec(),
            reply_to: Some(PEER.into()),
        })
    }

    fn link_event(subscribed: bool) -> NearbyEvent {
        NearbyEvent::Link(NearbyLink {
            address: PEER.into(),
            subscribed,
        })
    }

    // Scenario (R3): a batch of 40 one-byte payloads goes out in groups of
    // 16, 16 and 8. The link drops on the first write after the second
    // FLUSH was answered; the session reconnects once (of its two) after
    // the pause and resumes at payload 32 — the groups the FLUSHes
    // confirmed are not written again.
    #[test]
    fn a_drop_after_group_two_resumes_at_group_three() {
        let harness = Harness::default();
        let mut flushes = 0;
        let mut dropped = false;
        harness.platform.rule(move |call| match call {
            Call::Write { value, .. } if value.as_slice() == FLUSH => {
                flushes += 1;
                None
            }
            Call::Write { .. } if flushes == 2 && !dropped => {
                dropped = true;
                Some(BleFailure::LinkDropped)
            }
            _ => None,
        });
        let payloads: Vec<Vec<u8>> = (0..40u8).map(|i| vec![i]).collect();
        assert_eq!(harness.run(|s| s.send(PEER, payloads)).ok(), Some(()));
        assert_eq!(harness.platform.count(is_connect), 2);
        assert_eq!(fragments_on(&harness.platform, LinkId(1)).len(), 33);
        let resumed = fragments_on(&harness.platform, LinkId(2));
        assert_eq!(resumed.len(), 8);
        assert_eq!(
            resumed.first(),
            Some(&vec![FRAGMENT_FIRST | FRAGMENT_LAST, 32])
        );
        assert_eq!(harness.platform.count(is_flush), 3);
        assert_eq!(harness.clock.now_ms(), 1_200);
    }

    // Scenario (R3): a link that drops under every write is given up
    // after two reconnects — three connects, the peer out of reach.
    #[test]
    fn a_send_reconnects_at_most_twice() {
        let harness = Harness::default();
        harness
            .platform
            .rule(|call| matches!(call, Call::Write { .. }).then_some(BleFailure::LinkDropped));
        let sent = harness.run(|s| s.send(PEER, vec![vec![1]]));
        assert!(matches!(sent, Err(NearbyError::PeerUnreachable(_))));
        assert_eq!(harness.platform.count(is_connect), 1 + RECONNECTS);
    }

    // Scenario (an app's session, message 1): a send on a fresh link says
    // who we are before its first inbox write, so the peer's server names
    // us as the frame's reply address; the collection after it does not
    // say it again. Again after the link dropped under the first write:
    // the new link is named before the batch resumes.
    #[test]
    fn a_send_names_us_before_its_first_write() {
        let harness = Harness::default();
        let mut dropped = false;
        harness.platform.rule(move |call| match call {
            Call::Write {
                kind: WriteKind::Inbox,
                ..
            } if !dropped => {
                dropped = true;
                Some(BleFailure::LinkDropped)
            }
            _ => None,
        });
        assert_eq!(harness.run(|s| s.send(PEER, vec![vec![1]])).ok(), Some(()));
        let writes: Vec<(LinkId, WriteKind)> = harness
            .platform
            .calls()
            .into_iter()
            .filter_map(|call| match call {
                Call::Write { link, kind, .. } => Some((link, kind)),
                _ => None,
            })
            .collect();
        assert_eq!(
            writes,
            vec![
                (LinkId(1), WriteKind::Caller),
                (LinkId(1), WriteKind::Inbox),
                (LinkId(2), WriteKind::Caller),
                (LinkId(2), WriteKind::Inbox),
                (LinkId(2), WriteKind::Inbox),
            ]
        );
    }

    // Scenario: a caller write the peer does not answer fails the send
    // like a write would: nothing goes into its inbox unnamed.
    #[test]
    fn a_send_whose_caller_write_fails_writes_nothing() {
        let harness = Harness::default();
        harness
            .platform
            .rule(|call| is_caller_write(call).then_some(BleFailure::Timeout));
        let sent = harness.run(|s| s.send(PEER, vec![vec![1]]));
        assert!(matches!(sent, Err(NearbyError::PeerUnreachable(_))));
        assert!(fragments_on(&harness.platform, LinkId(1)).is_empty());
        assert_eq!(harness.platform.count(is_flush), 0);
    }

    // Scenario: the batch is written and FLUSHed, then the collection
    // after it fails (a read times out, or the link drops while
    // subscribing). The send stands — no reconnect, no second write — and
    // the link is closed, not kept.
    #[test]
    fn the_write_stands_when_the_collection_fails() {
        for failing in [
            Call::Read(LinkId(1), ReadKind::Outbox),
            Call::Subscribe(LinkId(1)),
        ] {
            let harness = Harness::default();
            let failure = if matches!(failing, Call::Subscribe(_)) {
                BleFailure::LinkDropped
            } else {
                BleFailure::Timeout
            };
            harness
                .platform
                .rule(move |call| (*call == failing).then_some(failure));
            let sent = harness.run(|s| s.send(PEER, vec![vec![1, 2]]));
            assert_eq!(sent.ok(), Some(()));
            assert_eq!(harness.platform.count(is_connect), 1);
            assert_eq!(harness.platform.count(is_flush), 1);
            assert_eq!(
                harness
                    .platform
                    .count(|call| *call == Call::Disconnect(LinkId(1))),
                1
            );
            assert_eq!(harness.links.lock().unwrap().next_idle_ms(), None);
        }
    }

    // Scenario (D12): a collection whose link drops while it subscribes is
    // out of reach — reconnected twice, then PeerUnreachable — never an
    // empty collection (iOS took it for one).
    #[test]
    fn a_drop_during_the_subscribe_is_unreachable() {
        let harness = Harness::default();
        harness
            .platform
            .rule(|call| matches!(call, Call::Subscribe(_)).then_some(BleFailure::LinkDropped));
        let collected = harness.run(|s| s.collect(PEER));
        assert!(matches!(collected, Err(NearbyError::PeerUnreachable(_))));
        assert_eq!(harness.platform.count(is_connect), 1 + RECONNECTS);
        assert!(harness.reported().is_empty());
    }

    // Scenario: a collection subscribes, says who we are, reads until
    // EMPTY and reports each message as it completes; the link is kept,
    // reported once as subscribed. A peer with nothing for us is an empty
    // collection.
    #[test]
    fn a_collection_reads_until_empty_and_keeps_the_link() {
        let harness = Harness::default();
        harness.platform.serve([
            part(false, 0, b"ab"),
            part(true, 2, b"c"),
            part(true, 0, b"d"),
        ]);
        assert_eq!(harness.run(|s| s.collect(PEER)).ok(), Some(true));
        assert_eq!(
            harness.reported(),
            vec![from_peer(b"abc"), from_peer(b"d"), link_event(true),]
        );
        assert_eq!(harness.run(|s| s.collect(PEER)).ok(), Some(false));
        assert_eq!(harness.reported().len(), 3);
    }

    // Scenario (round 25): the caller write goes out once per link. The
    // second collection on the kept link neither connects, subscribes nor
    // announces again; after the link dropped, a new link announces anew.
    #[test]
    fn announce_once_per_link() {
        let harness = Harness::default();
        harness.run(|s| s.collect(PEER)).unwrap();
        harness.run(|s| s.collect(PEER)).unwrap();
        assert_eq!(harness.platform.count(is_connect), 1);
        assert_eq!(
            harness.platform.count(|c| matches!(c, Call::Subscribe(_))),
            1
        );
        assert_eq!(harness.platform.count(is_caller_write), 1);
        assert_eq!(
            harness
                .platform
                .count(|c| matches!(c, Call::Read(_, ReadKind::Outbox))),
            2
        );
        assert_eq!(
            harness.links.lock().unwrap().link_down(LinkId(1)),
            Some(link_event(false))
        );
        harness.run(|s| s.collect(PEER)).unwrap();
        assert_eq!(harness.platform.count(is_connect), 2);
        assert_eq!(harness.platform.count(is_caller_write), 2);
    }

    /// A harness whose platform has `push` land on a link (as the
    /// platform's callback would) right before the collection's first read.
    fn pushing(push: OutboxChunk) -> Arc<Harness> {
        let harness = Arc::new(Harness::default());
        let weak = Arc::downgrade(&harness);
        let pending = Mutex::new(Some(push.encode()));
        harness.platform.hook(move |call| {
            let (Call::Read(link, ReadKind::Outbox), Some(harness)) = (call, weak.upgrade()) else {
                return;
            };
            let Some(push) = pending.lock().unwrap().take() else {
                return;
            };
            let event = harness.links.lock().unwrap().notified(*link, &push);
            harness.reported.lock().unwrap().extend(event);
        });
        harness
    }

    // Scenario: a message the peer pushed while the collection ran counts
    // as collected, though the reads found the outbox empty.
    #[test]
    fn a_push_during_the_collection_counts() {
        let harness = pushing(part(true, 0, b"zz"));
        assert_eq!(harness.run(|s| s.collect(PEER)).ok(), Some(true));
        assert_eq!(harness.reported().first(), Some(&from_peer(b"zz")));
    }

    // Scenario: a push that started a message and a read that finished it
    // make one frame — one reassembler per link.
    #[test]
    fn a_push_and_a_read_join_into_one_frame() {
        let harness = pushing(part(false, 0, b"ab"));
        harness.platform.serve([part(true, 2, b"cd")]);
        assert_eq!(harness.run(|s| s.collect(PEER)).ok(), Some(true));
        assert_eq!(harness.reported().first(), Some(&from_peer(b"abcd")));
    }

    // Scenario (R3): a collection's operations get 4 s each, less once its
    // 10 s are nearly spent; past them it times out — the peer out of
    // reach.
    #[test]
    fn a_collection_takes_four_seconds_per_operation_within_ten() {
        let harness = Arc::new(Harness::default());
        harness
            .platform
            .serve((0..10u16).map(|i| part(false, i, b"x")));
        let ticking = Arc::downgrade(&harness);
        harness.platform.hook(move |call| {
            if let (Call::Read(..), Some(harness)) = (call, ticking.upgrade()) {
                harness.clock.advance(3_000);
            }
        });
        let collected = harness.run(|s| s.collect(PEER));
        assert!(matches!(collected, Err(NearbyError::PeerUnreachable(_))));
        let reads: Vec<u64> = harness
            .platform
            .timeouts()
            .into_iter()
            .filter(|(call, _)| matches!(call, Call::Read(..)))
            .map(|(_, timeout)| timeout)
            .collect();
        assert_eq!(reads, vec![4_000, 4_000, 4_000, 1_000]);
    }

    // Scenario: an identity read returns the peer's identity, collects its
    // outbox like a send, and keeps the link only 2 s (round 45).
    #[test]
    fn an_identity_read_collects_and_keeps_the_link_briefly() {
        let harness = Harness::default();
        harness.platform.identity(b"peer-key");
        let read = harness.run(|s| s.read_identity(PEER));
        assert_eq!(read.ok(), Some(b"peer-key".to_vec()));
        assert_eq!(harness.platform.count(is_caller_write), 1);
        let mut links = harness.links.lock().unwrap();
        assert_eq!(links.next_idle_ms(), Some(2_000));
        assert_eq!(
            links.idle(2_000),
            vec![(
                LinkId(1),
                Some(NearbyLink {
                    address: PEER.into(),
                    subscribed: false,
                })
            )]
        );
    }

    // Typed failures map onto the domain's errors without matching text: a
    // peer that does not answer is unreachable, a local refusal an API
    // failure.
    #[test]
    fn failures_map_to_discovery_errors() {
        assert!(matches!(
            peer_error(BleFailure::NotFound),
            NearbyError::PeerUnreachable(_)
        ));
        assert!(matches!(
            peer_error(BleFailure::Status(3)),
            NearbyError::ApiCall(_)
        ));
        assert!(matches!(
            peer_error(BleFailure::PoweredOff),
            NearbyError::PoweredOff
        ));
        assert!(matches!(
            local_error(BleFailure::Refused),
            NearbyError::ApiCall(_)
        ));
    }

    // Scenario (D21): the identity read leads with the peer's channel
    // version. Ours answers the identity without it; another version is
    // reported (`VersionMismatch`, the address and theirs) and refused,
    // nothing taken; a peer serving no byte at all counts as version 0.
    #[test]
    fn the_identity_read_leads_with_the_channel_version() {
        let platform = FakePlatform::default();
        let clock = FakeClock::default();
        let links = Mutex::new(ClientLinks::default());
        let reported = Arc::new(Mutex::new(Vec::new()));
        let sink = Arc::clone(&reported);
        let report = move |event| sink.lock().unwrap().push(event);
        let gatt = nearby(ME);
        let session = Session::new(&platform, &clock, &links, &gatt, ME, &report);
        platform.identity(b"peer-key");
        assert_eq!(session.read_identity(PEER).ok(), Some(b"peer-key".to_vec()));
        platform.serve_identity(VERSION + 1, b"peer-key");
        assert!(matches!(
            session.read_identity(PEER),
            Err(NearbyError::VersionMismatch { theirs }) if theirs == VERSION + 1
        ));
        platform.serve_identity_raw(&[]);
        assert!(matches!(
            session.read_identity(PEER),
            Err(NearbyError::VersionMismatch { theirs: 0 })
        ));
        let mismatches: Vec<_> = reported
            .lock()
            .unwrap()
            .iter()
            .filter(|a| matches!(a, NearbyEvent::VersionMismatch { .. }))
            .cloned()
            .collect();
        assert_eq!(
            mismatches,
            vec![
                NearbyEvent::VersionMismatch {
                    address: PEER.into(),
                    theirs: VERSION + 1
                },
                NearbyEvent::VersionMismatch {
                    address: PEER.into(),
                    theirs: 0
                },
            ]
        );
    }
}
