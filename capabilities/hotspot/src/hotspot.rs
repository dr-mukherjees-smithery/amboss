use std::sync::{Arc, Mutex};

use crate::{
    HotspotCredentials, HotspotEffects, HotspotError, HotspotEvent, HotspotJoinPhase,
    HotspotReceivedFile,
};

/// Real-device [`HotspotEffects`]: Android hosts a `LocalOnlyHotspot` + TCP
/// transfer server (and can also join); iOS is join-only via
/// `NEHotspotConfiguration` (which requires the Hotspot Configuration
/// entitlement).
/// The struct remembers which side of the star this device is on: the joined
/// credentials carry the host address every client call needs.
/// Every call takes `&self` — the joined credentials sit behind a lock of
/// their own, the hosting side in an atomic: a join (minutes, with the
/// user's confirmation) and every other call run at the same time, each
/// holding the capability's read lock only. A write lock queued behind a
/// join stalled the Bluetooth drain with it (device 2026-10-03).
///
/// One platform join counts at a time, on a thread of its own, and nobody waits
/// for it: [`HotspotEffects::start_attach`] returns at once and the join
/// reports its phases as platform events ([`crate::platform_events`]) the
/// moment they happen. A join asked for the hotspot already being joined is
/// that join; one for other credentials (the host's next hotspot) aborts the
/// running one (decided 2026-10-08), and so does a leave: the platform stops it
/// as soon as it can, and whatever it still reports is dropped. Queued, joins
/// ran in turn, 36 s apiece, the older ones with a passphrase the host had long
/// dropped (device 2026-10-03); parked on the running join while its prompt
/// waited for the user, they took a thread each until the app could spawn no
/// more (device 2026-10-06); as a blocking effect the join held every other
/// effect of its step behind the user's prompt, or waited behind them (device
/// 2026-10-07); left running, a join of a closed wire went on for five minutes
/// (device 2026-10-08).
pub struct HotspotCapability {
    hosting: std::sync::atomic::AtomicBool,
    joined: Arc<Mutex<Option<HotspotCredentials>>>,
    /// The join that counts, if any, and its generation.
    attach: Arc<Mutex<AttachTurn>>,
    /// Where a join's phases go: the platform events
    /// ([`crate::platform_events`]).
    report: Reporter,
}

/// Where a join reports a phase.
type Reporter = Arc<dyn Fn(HotspotEvent) + Send + Sync>;

impl Default for HotspotCapability {
    fn default() -> Self {
        Self::reporting_to(Arc::new(crate::platform_events::report))
    }
}

/// Which join counts: every new join and every leave starts a new
/// generation, and a join of an older one reports nothing.
#[derive(Default)]
struct AttachTurn {
    generation: u64,
    running: Option<HotspotCredentials>,
}

impl HotspotCapability {
    fn reporting_to(report: Reporter) -> Self {
        Self {
            hosting: std::sync::atomic::AtomicBool::new(false),
            joined: Arc::new(Mutex::new(None)),
            attach: Arc::new(Mutex::new(AttachTurn::default())),
            report,
        }
    }

    fn joined(&self) -> Option<HotspotCredentials> {
        self.joined
            .lock()
            .map(|joined| joined.clone())
            .unwrap_or(None)
    }
}

fn report_phase(report: &Reporter, credentials: &HotspotCredentials, phase: HotspotJoinPhase) {
    report(HotspotEvent::Join {
        key: credentials.wire_key(),
        phase,
    });
}

impl HotspotEffects for HotspotCapability {
    fn can_host(&self) -> Result<bool, HotspotError> {
        platform::can_host()
    }

    fn start_hosting(&self) -> Result<HotspotCredentials, HotspotError> {
        let bytes = platform::start_hosting()?;
        let credentials = decode_credentials(bytes.as_slice())?;
        self.hosting
            .store(true, std::sync::atomic::Ordering::SeqCst);
        Ok(credentials)
    }

    fn stop_hosting(&self) -> Result<(), HotspotError> {
        platform::stop_hosting()?;
        self.hosting
            .store(false, std::sync::atomic::Ordering::SeqCst);
        Ok(())
    }

    fn start_attach(&self, credentials: HotspotCredentials) -> Result<(), HotspotError> {
        // Already on the star: callers re-ask defensively, and on iOS a
        // repeated NEHotspotConfiguration apply can re-prompt the user.
        // Fresh credentials (the host restarted) still go through the
        // platform.
        if self.joined().as_ref() == Some(&credentials) {
            report_phase(&self.report, &credentials, HotspotJoinPhase::Attached);
            return Ok(());
        }
        let (generation, superseded) = {
            let mut turn = self
                .attach
                .lock()
                .map_err(|_| HotspotError::JoinInProgress)?;
            // That join runs already: it is this join.
            if turn.running.as_ref() == Some(&credentials) {
                return Ok(());
            }
            let superseded = turn.running.replace(credentials.clone());
            turn.generation += 1;
            (turn.generation, superseded)
        };
        // The older join stops as soon as the platform can.
        if superseded.is_some() {
            let _ = platform::abort_join();
        }
        let joined = Arc::clone(&self.joined);
        let attach = Arc::clone(&self.attach);
        let report = Arc::clone(&self.report);
        std::thread::spawn(move || {
            let counts = || {
                attach
                    .lock()
                    .map(|turn| turn.generation == generation)
                    .unwrap_or(false)
            };
            // The system asks the user before this phone associates: the
            // host hears it waits on a person, not on a radio.
            if platform::join_prompts() && counts() {
                report_phase(&report, &credentials, HotspotJoinPhase::PromptShown);
            }
            let result = platform::join(
                credentials.ssid.as_str(),
                credentials.passphrase.as_str(),
                credentials.host_ip.as_str(),
                credentials.port,
            );
            let still_counts = attach
                .lock()
                .map(|mut turn| {
                    let current = turn.generation == generation;
                    if current {
                        turn.running = None;
                    }
                    current
                })
                .unwrap_or(false);
            if !still_counts {
                // Aborted, yet on that network: nobody wants it any more —
                // unless the newer join or the joined star is that network.
                let wanted =
                    |ssid: Option<String>| ssid.as_deref() == Some(credentials.ssid.as_str());
                let newer = attach
                    .lock()
                    .ok()
                    .and_then(|turn| turn.running.as_ref().map(|c| c.ssid.clone()));
                let on = joined
                    .lock()
                    .ok()
                    .and_then(|joined| joined.as_ref().map(|c| c.ssid.clone()));
                if result.is_ok() && !wanted(newer) && !wanted(on) {
                    let _ = platform::leave(credentials.ssid.as_str());
                }
                return;
            }
            match result {
                Ok(()) => {
                    if let Ok(mut joined) = joined.lock() {
                        *joined = Some(credentials.clone());
                    }
                    report_phase(&report, &credentials, HotspotJoinPhase::Attached);
                }
                Err(HotspotError::JoinDeclined) => {
                    report_phase(&report, &credentials, HotspotJoinPhase::PromptDenied);
                }
                Err(_) => {
                    report_phase(
                        &report,
                        &credentials,
                        HotspotJoinPhase::Unreachable { attempts: 1 },
                    );
                }
            }
        });
        Ok(())
    }

    fn leave(&self) -> Result<(), HotspotError> {
        // A join that runs is aborted: the wire it was for is gone.
        let aborted = self.attach.lock().ok().and_then(|mut turn| {
            turn.generation += 1;
            turn.running.take()
        });
        if aborted.is_some() {
            let _ = platform::abort_join();
        }
        let left = self.joined.lock().ok().and_then(|mut joined| joined.take());
        if let Some(credentials) = left {
            platform::leave(credentials.ssid.as_str())?;
        }
        Ok(())
    }

    fn send_file(
        &self,
        sender_id: String,
        recipient_id: String,
        file_name: String,
        data: Vec<u8>,
    ) -> Result<(), HotspotError> {
        if let Some(joined) = &self.joined() {
            return platform::client_send_file(
                joined.host_ip.as_str(),
                joined.port,
                sender_id.as_str(),
                recipient_id.as_str(),
                file_name.as_str(),
                data.as_slice(),
            );
        }
        if self.hosting.load(std::sync::atomic::Ordering::SeqCst) {
            return platform::host_send_file(
                sender_id.as_str(),
                recipient_id.as_str(),
                file_name.as_str(),
                data.as_slice(),
            );
        }
        Err(HotspotError::NotAvailable(
            "not hosting and not joined".to_string(),
        ))
    }

    fn receive_file(
        &self,
        recipient_id: String,
        sender_id: String,
        timeout_ms: u64,
    ) -> Result<HotspotReceivedFile, HotspotError> {
        let bytes = if let Some(joined) = &self.joined() {
            platform::client_receive_file(
                joined.host_ip.as_str(),
                joined.port,
                recipient_id.as_str(),
                sender_id.as_str(),
                timeout_ms,
            )?
        } else if self.hosting.load(std::sync::atomic::Ordering::SeqCst) {
            platform::host_receive_file(recipient_id.as_str(), sender_id.as_str(), timeout_ms)?
        } else {
            return Err(HotspotError::NotAvailable(
                "not hosting and not joined".to_string(),
            ));
        };
        decode_received_file(bytes.as_slice())
    }
}

/// Wire format shared with the platform sides: big-endian
/// u32-length-prefixed strings and byte blobs.
fn decode_credentials(bytes: &[u8]) -> Result<HotspotCredentials, HotspotError> {
    let mut cursor = 0usize;
    let ssid = read_string(bytes, &mut cursor)?;
    let passphrase = read_string(bytes, &mut cursor)?;
    let host_ip = read_string(bytes, &mut cursor)?;
    let port = read_u32(bytes, &mut cursor)?;
    let port = u16::try_from(port)
        .map_err(|_| HotspotError::HostingFailed(format!("port {port} out of range")))?;
    Ok(HotspotCredentials {
        ssid,
        passphrase,
        host_ip,
        port,
    })
}

fn decode_received_file(bytes: &[u8]) -> Result<HotspotReceivedFile, HotspotError> {
    let mut cursor = 0usize;
    let sender_id = read_string(bytes, &mut cursor)?;
    let file_name = read_string(bytes, &mut cursor)?;
    let data = read_bytes(bytes, &mut cursor)?;
    Ok(HotspotReceivedFile {
        sender_id,
        file_name,
        data,
    })
}

fn truncated() -> HotspotError {
    HotspotError::TransferFailed("hotspot payload truncated".to_string())
}

/// The `len` bytes at `cursor`, which then moves past them.
fn take<'a>(bytes: &'a [u8], cursor: &mut usize, len: usize) -> Result<&'a [u8], HotspotError> {
    let end = cursor.checked_add(len).ok_or_else(truncated)?;
    let taken = bytes.get(*cursor..end).ok_or_else(truncated)?;
    *cursor = end;
    Ok(taken)
}

fn read_u32(bytes: &[u8], cursor: &mut usize) -> Result<u32, HotspotError> {
    let taken = take(bytes, cursor, 4)?;
    <[u8; 4]>::try_from(taken)
        .map(u32::from_be_bytes)
        .map_err(|_| truncated())
}

fn read_bytes(bytes: &[u8], cursor: &mut usize) -> Result<Vec<u8>, HotspotError> {
    let len = usize::try_from(read_u32(bytes, cursor)?).map_err(|_| truncated())?;
    take(bytes, cursor, len).map(<[u8]>::to_vec)
}

fn read_string(bytes: &[u8], cursor: &mut usize) -> Result<String, HotspotError> {
    let raw = read_bytes(bytes, cursor)?;
    String::from_utf8(raw).map_err(|err| HotspotError::TransferFailed(err.to_string()))
}

#[cfg(target_os = "android")]
mod platform {
    pub use crate::android::{
        abort_join, can_host, client_receive_file, client_send_file, host_receive_file,
        host_send_file, join, leave, start_hosting, stop_hosting,
    };

    /// Android 10+ asks the user over the network-request panel.
    pub fn join_prompts() -> bool {
        crate::android::join_prompts().unwrap_or(false)
    }
}

#[cfg(target_os = "ios")]
mod platform {
    use crate::HotspotError;

    pub use crate::apple::{abort_join, client_receive_file, client_send_file, join, leave};

    pub fn can_host() -> Result<bool, HotspotError> {
        // iOS has no API to host an app-controlled hotspot.
        Ok(false)
    }

    pub fn start_hosting() -> Result<Vec<u8>, HotspotError> {
        Err(HotspotError::NotSupported)
    }

    pub fn stop_hosting() -> Result<(), HotspotError> {
        Ok(())
    }

    /// iOS asks on every join: the configuration is removed before each
    /// apply (the host's passphrase changes with every hotspot).
    pub fn join_prompts() -> bool {
        true
    }

    pub fn host_send_file(
        _sender_id: &str,
        _recipient_id: &str,
        _file_name: &str,
        _data: &[u8],
    ) -> Result<(), HotspotError> {
        Err(HotspotError::NotSupported)
    }

    pub fn host_receive_file(
        _recipient_id: &str,
        _sender_id: &str,
        _timeout_ms: u64,
    ) -> Result<Vec<u8>, HotspotError> {
        Err(HotspotError::NotSupported)
    }
}

#[cfg(not(any(target_os = "ios", target_os = "android")))]
mod platform {
    use crate::HotspotError;

    /// Platform joins the tests counted; each takes [`TEST_JOIN_MS`]
    /// unless aborted ([`TEST_ABORTS`]).
    #[cfg(test)]
    pub static TEST_JOINS: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
    #[cfg(test)]
    pub static TEST_ABORTS: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
    #[cfg(test)]
    pub const TEST_JOIN_MS: u64 = 300;
    /// Under test, a join with this passphrase reaches the hotspot…
    #[cfg(test)]
    pub const TEST_JOINS_PASSPHRASE: &str = "joins";
    /// …and one with this passphrase is declined by the user; any other
    /// fails.
    #[cfg(test)]
    pub const TEST_DECLINED_PASSPHRASE: &str = "declined";

    pub fn can_host() -> Result<bool, HotspotError> {
        Ok(false)
    }

    pub fn start_hosting() -> Result<Vec<u8>, HotspotError> {
        Err(HotspotError::NotSupported)
    }

    pub fn stop_hosting() -> Result<(), HotspotError> {
        Ok(())
    }

    /// The stub prompts under test, so the prompt's report is tested.
    pub fn join_prompts() -> bool {
        cfg!(test)
    }

    pub fn join(
        _ssid: &str,
        _passphrase: &str,
        _host_ip: &str,
        _port: u16,
    ) -> Result<(), HotspotError> {
        #[cfg(test)]
        {
            use std::sync::atomic::Ordering;
            TEST_JOINS.fetch_add(1, Ordering::SeqCst);
            let aborts = TEST_ABORTS.load(Ordering::SeqCst);
            let started = std::time::Instant::now();
            while started.elapsed() < std::time::Duration::from_millis(TEST_JOIN_MS) {
                if TEST_ABORTS.load(Ordering::SeqCst) != aborts {
                    return Err(HotspotError::JoinFailed("aborted".to_string()));
                }
                std::thread::sleep(std::time::Duration::from_millis(5));
            }
            match _passphrase {
                TEST_JOINS_PASSPHRASE => return Ok(()),
                TEST_DECLINED_PASSPHRASE => return Err(HotspotError::JoinDeclined),
                _ => {}
            }
        }
        Err(HotspotError::NotSupported)
    }

    pub fn leave(_ssid: &str) -> Result<(), HotspotError> {
        Ok(())
    }

    pub fn abort_join() -> Result<(), HotspotError> {
        #[cfg(test)]
        TEST_ABORTS.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        Ok(())
    }

    pub fn host_send_file(
        _sender_id: &str,
        _recipient_id: &str,
        _file_name: &str,
        _data: &[u8],
    ) -> Result<(), HotspotError> {
        Err(HotspotError::NotSupported)
    }

    pub fn host_receive_file(
        _recipient_id: &str,
        _sender_id: &str,
        _timeout_ms: u64,
    ) -> Result<Vec<u8>, HotspotError> {
        Err(HotspotError::NotSupported)
    }

    pub fn client_send_file(
        _host_ip: &str,
        _port: u16,
        _sender_id: &str,
        _recipient_id: &str,
        _file_name: &str,
        _data: &[u8],
    ) -> Result<(), HotspotError> {
        Err(HotspotError::NotSupported)
    }

    pub fn client_receive_file(
        _host_ip: &str,
        _port: u16,
        _recipient_id: &str,
        _sender_id: &str,
        _timeout_ms: u64,
    ) -> Result<Vec<u8>, HotspotError> {
        Err(HotspotError::NotSupported)
    }
}

// The tests drive the host stub's joins (`platform::TEST_*`).
#[cfg(all(test, not(any(target_os = "ios", target_os = "android"))))]
mod tests {
    use super::*;
    use std::sync::atomic::Ordering;
    use std::time::{Duration, Instant};

    /// The stub counts platform joins in one static, and the platform events
    /// are one registry: the tests that use either run one at a time.
    static JOINS_TURN: std::sync::Mutex<()> = std::sync::Mutex::new(());

    fn credentials(passphrase: &str) -> HotspotCredentials {
        HotspotCredentials {
            ssid: "Note".to_string(),
            passphrase: passphrase.to_string(),
            host_ip: "192.0.2.1".to_string(),
            port: 7777,
        }
    }

    fn join_of_note(phase: HotspotJoinPhase) -> HotspotEvent {
        HotspotEvent::Join {
            key: "Note:7777".to_string(),
            phase,
        }
    }

    /// A list the returned sink collects into, as the app's sink would.
    fn collecting() -> (Arc<Mutex<Vec<HotspotEvent>>>, Reporter) {
        let reported = Arc::new(Mutex::new(Vec::new()));
        let sink = Arc::clone(&reported);
        (
            reported,
            Arc::new(move |event| sink.lock().unwrap().push(event)),
        )
    }

    /// A capability whose join reports into the returned list, as the
    /// platform events would.
    fn reporting() -> (HotspotCapability, Arc<Mutex<Vec<HotspotEvent>>>) {
        let (reported, sink) = collecting();
        (HotspotCapability::reporting_to(sink), reported)
    }

    fn take(reported: &Mutex<Vec<HotspotEvent>>) -> Vec<HotspotEvent> {
        std::mem::take(&mut *reported.lock().unwrap())
    }

    /// What the join reported so far, waiting up to `budget` for `count`
    /// platform events — the join runs on its own thread.
    fn events_within(
        reported: &Mutex<Vec<HotspotEvent>>,
        count: usize,
        budget: Duration,
    ) -> Vec<HotspotEvent> {
        let started = Instant::now();
        let mut taken = Vec::new();
        while taken.len() < count && started.elapsed() < budget {
            taken.extend(take(reported));
            std::thread::sleep(Duration::from_millis(10));
        }
        taken
    }

    // Scenario (device 2026-10-06 / 2026-10-07): the iPhone's join prompt
    // waits for its user; the join runs on its own thread and the ask
    // returns at once — a second ask for the same hotspot meanwhile is
    // that join, no second platform join. The prompt is reported while the
    // join runs, the failed join as one unreachable attempt; each taken
    // once.
    #[test]
    fn an_attach_returns_at_once_and_reports_its_phases() {
        let _turn = JOINS_TURN
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        let (hotspot, reported) = reporting();
        let before = platform::TEST_JOINS.load(Ordering::SeqCst);
        assert!(take(&reported).is_empty());

        let asked = Instant::now();
        let first = hotspot.start_attach(credentials("old"));
        let again = hotspot.start_attach(credentials("old"));
        assert!(
            asked.elapsed() < Duration::from_millis(platform::TEST_JOIN_MS / 3),
            "returned at once"
        );
        assert!(first.is_ok(), "{first:?}");
        assert!(again.is_ok(), "{again:?}");

        let events = events_within(
            &reported,
            2,
            Duration::from_millis(platform::TEST_JOIN_MS * 10),
        );
        assert_eq!(
            events,
            [
                join_of_note(HotspotJoinPhase::PromptShown),
                join_of_note(HotspotJoinPhase::Unreachable { attempts: 1 }),
            ]
        );
        assert!(take(&reported).is_empty(), "taken once");
        assert_eq!(platform::TEST_JOINS.load(Ordering::SeqCst) - before, 1);
    }

    // Scenario: a join reports PromptShown, then Attached / PromptDenied /
    // Unreachable{1} for `ssid:port` — whichever way the platform's join
    // ended. Once attached, asking for the same hotspot again reports
    // Attached at once, without a platform join.
    #[test]
    fn a_join_reports_its_end_for_ssid_and_port() {
        let _turn = JOINS_TURN
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        [
            (platform::TEST_JOINS_PASSPHRASE, HotspotJoinPhase::Attached),
            (
                platform::TEST_DECLINED_PASSPHRASE,
                HotspotJoinPhase::PromptDenied,
            ),
            ("fails", HotspotJoinPhase::Unreachable { attempts: 1 }),
        ]
        .into_iter()
        .for_each(|(passphrase, end)| {
            let (hotspot, reported) = reporting();
            hotspot.start_attach(credentials(passphrase)).unwrap();
            let events = events_within(
                &reported,
                2,
                Duration::from_millis(platform::TEST_JOIN_MS * 10),
            );
            assert_eq!(
                events,
                [
                    join_of_note(HotspotJoinPhase::PromptShown),
                    join_of_note(end)
                ],
                "{passphrase}"
            );
        });

        let (hotspot, reported) = reporting();
        hotspot
            .start_attach(credentials(platform::TEST_JOINS_PASSPHRASE))
            .unwrap();
        let _ = events_within(
            &reported,
            2,
            Duration::from_millis(platform::TEST_JOIN_MS * 10),
        );
        let joins = platform::TEST_JOINS.load(Ordering::SeqCst);
        hotspot
            .start_attach(credentials(platform::TEST_JOINS_PASSPHRASE))
            .unwrap();
        assert_eq!(
            take(&reported),
            [join_of_note(HotspotJoinPhase::Attached)],
            "reported at once"
        );
        assert_eq!(platform::TEST_JOINS.load(Ordering::SeqCst), joins);
    }

    // Scenario (decided 2026-10-08): the host's next hotspot is offered
    // while the join of its last one waits — the new join aborts the old
    // one: the old one stops early and reports nothing, the new one runs
    // and reports. A leave aborts a running join the same way, and nothing
    // of it is reported: a stale generation reports nothing.
    #[test]
    fn a_new_join_or_a_leave_aborts_the_running_join() {
        let _turn = JOINS_TURN
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        let (hotspot, reported) = reporting();
        let joins = platform::TEST_JOINS.load(Ordering::SeqCst);
        let aborts = platform::TEST_ABORTS.load(Ordering::SeqCst);

        hotspot.start_attach(credentials("old")).unwrap();
        let prompt = events_within(&reported, 1, Duration::from_millis(platform::TEST_JOIN_MS));
        assert_eq!(prompt.len(), 1, "the old join's prompt");
        hotspot.start_attach(credentials("new")).unwrap();
        assert_eq!(
            platform::TEST_ABORTS.load(Ordering::SeqCst) - aborts,
            1,
            "the old join is aborted"
        );
        let events = events_within(
            &reported,
            2,
            Duration::from_millis(platform::TEST_JOIN_MS * 10),
        );
        assert_eq!(
            events,
            vec![
                join_of_note(HotspotJoinPhase::PromptShown),
                join_of_note(HotspotJoinPhase::Unreachable { attempts: 1 }),
            ],
            "the new join's phases only"
        );
        std::thread::sleep(Duration::from_millis(platform::TEST_JOIN_MS));
        assert!(take(&reported).is_empty(), "nothing of the old join");
        assert_eq!(platform::TEST_JOINS.load(Ordering::SeqCst) - joins, 2);

        hotspot.start_attach(credentials("next")).unwrap();
        let _ = events_within(&reported, 1, Duration::from_millis(platform::TEST_JOIN_MS));
        hotspot.leave().unwrap();
        assert_eq!(platform::TEST_ABORTS.load(Ordering::SeqCst) - aborts, 2);
        std::thread::sleep(Duration::from_millis(platform::TEST_JOIN_MS * 2));
        assert!(take(&reported).is_empty(), "a left join reports nothing");
    }

    // Scenario: the capability the app builds reports its join into the
    // platform events; the app's sink, installed there, takes the phases.
    #[test]
    fn the_default_capability_reports_into_the_platform_events() {
        let _turn = JOINS_TURN
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        let (reported, sink) = collecting();
        crate::platform_events::install(sink);
        HotspotCapability::default()
            .start_attach(credentials(platform::TEST_JOINS_PASSPHRASE))
            .unwrap();
        let events = events_within(
            &reported,
            2,
            Duration::from_millis(platform::TEST_JOIN_MS * 10),
        );
        assert_eq!(
            events,
            [
                join_of_note(HotspotJoinPhase::PromptShown),
                join_of_note(HotspotJoinPhase::Attached),
            ]
        );
    }

    // Scenario: the platform's credentials and a received file decode from
    // the shared framing; a payload cut short is a transfer failure, never
    // a panic.
    #[test]
    fn the_framing_decodes_and_refuses_a_truncated_payload() {
        fn framed(parts: &[&[u8]]) -> Vec<u8> {
            parts
                .iter()
                .flat_map(|part| {
                    let len = u32::try_from(part.len()).unwrap().to_be_bytes();
                    len.into_iter().chain(part.iter().copied())
                })
                .collect()
        }
        let mut bytes = framed(&[b"Note", b"secret", b"192.0.2.1"]);
        bytes.extend(7777u32.to_be_bytes());
        assert_eq!(decode_credentials(&bytes).unwrap(), credentials("secret"));
        let file = framed(&[b"alice", b"a.jpg", &[1, 2, 3]]);
        assert_eq!(
            decode_received_file(&file).unwrap(),
            HotspotReceivedFile {
                sender_id: "alice".to_string(),
                file_name: "a.jpg".to_string(),
                data: vec![1, 2, 3],
            }
        );
        assert!(matches!(
            decode_received_file(file.split_last().unwrap().1),
            Err(HotspotError::TransferFailed(_))
        ));
        bytes.truncate(bytes.len() - 1);
        assert!(matches!(
            decode_credentials(&bytes),
            Err(HotspotError::TransferFailed(_))
        ));
    }
}
