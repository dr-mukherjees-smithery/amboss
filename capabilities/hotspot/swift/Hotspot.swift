import Foundation

// NEHotspotConfiguration (and this whole join-only client) exists on iOS
// only — the guard keeps macOS-targeted tooling (SourceKit indexing this
// file outside the iOS build) from tripping on it. The Rust build only
// build compiles this file for iOS only (`build.rs`).
#if os(iOS)
import Network
import NetworkExtension
import os

/// NSLog's arguments show as `<private>` in the device log; these traces
/// carry no personal data, so they go out public.
private func hotspotLog(_ message: String) {
    os_log("%{public}@", message)
}

// The hotspot's file transport, iOS side. iOS can only JOIN an
// Android-hosted LocalOnlyHotspot (NEHotspotConfiguration — requires the
// Hotspot Configuration entitlement, gated on the paid Apple Developer
// Program; without it `apply` fails and the error surfaces cleanly as a
// JoinFailed on the Rust side). Hosting has no iOS API at all — the Rust
// side answers NotSupported without ever calling into Swift.
//
// The TCP framing mirrors the Android host protocol exactly:
//   SEND: [op=1][sender][recipient][fileName][data]  -> [ack]
//   RECV: [op=2][recipient][sender][waitMs u32]      -> [found][sender][fileName][data]?
// with big-endian u32-length-prefixed strings/blobs. A RECV is held by the
// host until a frame is there or `waitMs` passed: one connection per
// receive, no polling.

private let hotspotQueue = DispatchQueue(label: "amboss.hotspot.queue")
private let hotspotOpSend: UInt8 = 1
private let hotspotOpRecv: UInt8 = 2
private let hotspotConnectTimeoutMs: UInt64 = 5_000
/// A send goes to the link in pieces this big, each with its own budget
/// (`HotspotTcpClient.send`): a stall names how far the block got.
private let hotspotSendChunkBytes = 256 * 1024
/// After the join is applied the phone still associates and gets its
/// address; this long is waited (`NWPathMonitor` says when the Wi-Fi path
/// is there, then the host is dialled) for the host to answer.
private let hotspotAssociateTimeoutMs: UInt64 = 30_000
private let hotspotMaxFrameBytes: UInt32 = 256 * 1024 * 1024
/// The typed failures Rust tells apart (`src/apple.rs`): the user said no
/// to the join prompt; nothing arrived within a receive's wait.
private let hotspotFailureDeclined: Int32 = 0
private let hotspotFailureTimedOut: Int32 = 1
/// One join at a time: two commands of one exchange may ask for the same
/// hotspot at once, and a second `apply` while the first runs fails with
/// "internal error" (device 2026-10-02). The second waits, then finds the
/// phone already on that network.
private let hotspotJoinLock = NSLock()
/// The hotspot the last successful join reached; cleared on leave. Behind
/// a lock of its own: a leave must not wait out a join that sits on the
/// user's confirmation (device 2026-10-03).
private var hotspotJoinedSsid: String?
private let hotspotJoinedSsidLock = NSLock()
/// Bumped by an abort: a join that started under an older value stops at
/// its next step — the system's prompt itself cannot be withdrawn, so
/// after the user answered it (decided 2026-10-08: a new join aborts the
/// old one; left running, a join of a closed wire went on for five
/// minutes).
private var hotspotAbortEpoch: UInt64 = 0

private func hotspotEpoch() -> UInt64 {
    hotspotJoinedSsidLock.lock()
    defer { hotspotJoinedSsidLock.unlock() }
    return hotspotAbortEpoch
}

@_cdecl("amboss_hotspot_abort_join")
public func ambossHotspotAbortJoin(out: AmbossOut, outLength: AmbossOutLength, err: AmbossErr)
    -> Int32
{
    hotspotJoinedSsidLock.lock()
    hotspotAbortEpoch &+= 1
    hotspotJoinedSsidLock.unlock()
    hotspotLog("Hotspot: the running join is aborted")
    return ambossAnswer(true, out, outLength, err)
}

private func hotspotCurrentSsid() -> String? {
    hotspotJoinedSsidLock.lock()
    defer { hotspotJoinedSsidLock.unlock() }
    return hotspotJoinedSsid
}

private func hotspotSetCurrentSsid(_ ssid: String?) {
    hotspotJoinedSsidLock.lock()
    hotspotJoinedSsid = ssid
    hotspotJoinedSsidLock.unlock()
}

@_cdecl("amboss_hotspot_join")
@available(iOS 13.0, *)
public func ambossHotspotJoin(
    ssid: UnsafePointer<CChar>?,
    passphrase: UnsafePointer<CChar>?,
    hostIp: UnsafePointer<CChar>?,
    port: UInt16,
    out: AmbossOut,
    outLength: AmbossOutLength,
    err: AmbossErr
) -> Int32 {
    guard let ssid = ssid else {
        return ambossFail("SSID cannot be null", err)
    }
    guard let passphrase = passphrase else {
        return ambossFail("Passphrase cannot be null", err)
    }
    guard let hostIp = hostIp else {
        return ambossFail("Host IP cannot be null", err)
    }
    let ssidString = String(cString: ssid)
    let hostIpString = String(cString: hostIp)
    let passphraseString = String(cString: passphrase)

    hotspotJoinLock.lock()
    defer { hotspotJoinLock.unlock() }
    let epoch = hotspotEpoch()
    // Already on it (an earlier join of the same exchange): the host
    // answering is the proof, no second apply.
    if hotspotCurrentSsid() == ssidString,
        (try? HotspotTcpClient(hostIp: hostIpString, port: port, timeoutMs: 2_000))
            .map({ $0.close(); return true }) ?? false
    {
        hotspotLog("Hotspot: join \(ssidString) — already on it")
        return ambossAnswer(true, out, outLength, err)
    }

    // The host's next hotspot has the same name and a new passphrase: a
    // configuration saved for the name (an earlier round's, kept when that
    // join failed or its session ended without a leave) would have iOS try
    // the old passphrase and give up without an error — the join then
    // waited out the host (device 2026-10-03). Removed before every apply.
    NEHotspotConfigurationManager.shared.removeConfiguration(forSSID: ssidString)
    let configuration = NEHotspotConfiguration(
        ssid: ssidString,
        passphrase: passphraseString,
        isWEP: false
    )
    configuration.joinOnce = false

    // Where a join's time goes (device 2026-10-02: 26 s to 2:40): the
    // prompt/apply, the association, the route to the host.
    let started = DispatchTime.now()
    func elapsedMs() -> UInt64 {
        (DispatchTime.now().uptimeNanoseconds - started.uptimeNanoseconds) / 1_000_000
    }
    hotspotLog("Hotspot: join \(ssidString) — applying")
    let semaphore = DispatchSemaphore(value: 0)
    var failure: String?
    var declined = false
    NEHotspotConfigurationManager.shared.apply(configuration) { error in
        if let error = error as NSError? {
            // Already being on the requested network is success, not failure.
            if error.domain == NEHotspotConfigurationErrorDomain,
                error.code == NEHotspotConfigurationError.alreadyAssociated.rawValue {
                failure = nil
            } else if error.domain == NEHotspotConfigurationErrorDomain,
                error.code == NEHotspotConfigurationError.userDenied.rawValue {
                // The user said no: a typed failure, so the host hears the
                // peer is not coming instead of a dead hotspot.
                declined = true
                failure = "the user said no to the join"
            } else {
                failure = "NEHotspotConfiguration apply failed: \(error.localizedDescription)"
            }
        }
        semaphore.signal()
    }
    // The system's Join prompt waits for the user, and iOS calls back once
    // they answered (a decline is an error) — so this waits for the
    // answer. The limit is only a net under a callback that never comes;
    // a short one reports a failure for a join that then succeeds. An
    // abort ends the wait at once: iOS swallowed an apply's callback — no
    // answer ever came, and the join held the one join slot against every
    // newer one (device 2026-10-08, 8 min).
    let applyDeadline = DispatchTime.now() + .seconds(600)
    var answered = false
    while DispatchTime.now() < applyDeadline {
        if semaphore.wait(timeout: .now() + .milliseconds(500)) == .success {
            answered = true
            break
        }
        if hotspotEpoch() != epoch {
            hotspotLog("Hotspot: join \(ssidString) aborted before its answer")
            return ambossFail("join aborted", err)
        }
    }
    if !answered {
        hotspotLog("Hotspot: join \(ssidString) timed out")
        return ambossFail("hotspot join timed out", err)
    }
    if let failure = failure {
        hotspotLog("Hotspot: join \(ssidString) failed after \(elapsedMs()) ms: \(failure)")
        return declined
            ? ambossFailWith(hotspotFailureDeclined, failure, err) : ambossFail(failure, err)
    }
    if hotspotEpoch() != epoch {
        hotspotLog("Hotspot: join \(ssidString) aborted after \(elapsedMs()) ms")
        return ambossFail("join aborted", err)
    }
    hotspotLog("Hotspot: join \(ssidString) applied after \(elapsedMs()) ms")
    // When the Wi-Fi path came up (decided 2026-10-14, device round 54:
    // the host answered 8.5 / 14.5 s after "applied"): says whether the
    // join's time is iOS's association or the Android AP's answer.
    let pathUp = HotspotPathUp()
    let wifiPath = hotspotWatchWifiPath(
        elapsedMs: elapsedMs, onUp: pathUp.mark, onMove: pathUp.moved)
    defer { wifiPath.cancel() }
    // "Applied" is not "associated": iOS saves the network and reports no
    // error even when its join scan found nothing ("Added to known
    // networks, but association failed" — device 2026-10-10, the first
    // join to a fresh hotspot in most rounds, while a second one joined at
    // once). The current network (`fetchCurrent`, the Access Wi-Fi
    // Information entitlement) says when the phone is on the hotspot; not
    // on it within a short grace, the same configuration is applied once
    // more — saved already, without a second prompt. Sooner when nothing
    // moved: iOS's failed join leaves the old network up (device round
    // 60: "Unable to join", the path unchanged, the re-apply at 13.6 s).
    switch hotspotAwaitAssociation(
        ssid: ssidString, hostIp: hostIpString, port: port, epoch: epoch, pathUp: pathUp,
        elapsedMs: elapsedMs)
    {
    case .aborted:
        hotspotLog("Hotspot: join \(ssidString) aborted after \(elapsedMs()) ms")
        return ambossFail("join aborted", err)
    case .hostAnswered:
        hotspotLog("Hotspot: joined \(ssidString) — host answered after \(elapsedMs()) ms")
        hotspotSetCurrentSsid(ssidString)
        return ambossAnswer(true, out, outLength, err)
    case .onHotspot:
        break
    case .notOn:
        hotspotLog(
            "Hotspot: join \(ssidString) applied, not on it after \(elapsedMs()) ms — applying again")
        let again = DispatchSemaphore(value: 0)
        NEHotspotConfigurationManager.shared.apply(configuration) { _ in again.signal() }
        _ = again.wait(timeout: .now() + .seconds(30))
    }
    // On the network is not yet a route: the host answering over it is
    // the proof. An association iOS gives up on ("Unable to join")
    // reports no error to the apply at all; without the host within the
    // wait the join FAILED, and the domain negotiates afresh instead of
    // sending into the void.
    if let failure = hotspotAwaitHost(hostIp: hostIpString, port: port, epoch: epoch) {
        hotspotLog("Hotspot: joined \(ssidString) but after \(elapsedMs()) ms \(failure)")
        NEHotspotConfigurationManager.shared.removeConfiguration(forSSID: ssidString)
        return ambossFail(failure, err)
    }
    hotspotLog("Hotspot: joined \(ssidString) — host answered after \(elapsedMs()) ms")
    hotspotSetCurrentSsid(ssidString)
    return ambossAnswer(true, out, outLength, err)
}

/// How long after "applied" the phone may take to be on the hotspot
/// before the configuration is applied once more.
private let hotspotOnNetworkGraceMs = 6_000
/// How long after the Wi-Fi path came up the hotspot must be the current
/// network — the path up on another network ends the wait early.
private let hotspotPathUpGraceMs = 2_000
/// How long after "applied" a join may show nothing — `fetchCurrent` names
/// no network and the Wi-Fi path did not move — before the configuration
/// is applied once more: a failed association leaves the old network up
/// and the path as it was (device round 60).
private let hotspotUnmovedGraceMs = 3_000
/// The current network is asked this often, and at every path change.
private let hotspotFetchCurrentEveryMs = 500
/// `fetchCurrent` answers on the main thread; a busy main thread is not
/// waited for longer than this.
private let hotspotFetchCurrentWaitMs = 1_000

/// One dial of the fallback check's: short, so the check dials several
/// times.
private let hotspotCheckDialMs: UInt64 = 1_000

/// Whether the phone reached the hotspot after an apply.
private enum HotspotAssociation {
    /// The current network is the hotspot.
    case onHotspot
    /// The host answered while the current network stayed unknown — the
    /// proof on a phone where `fetchCurrent` names nothing.
    case hostAnswered
    /// Neither within the grace.
    case notOn
    case aborted
}

/// What `NEHotspotNetwork.fetchCurrent` says the phone is on. `none` is
/// no Wi-Fi, a network this app did not configure (without location
/// permission), or the entitlement missing — the API does not say which.
private enum HotspotCurrentNetwork: Equatable {
    case on(String)
    case none
    case noAnswer
}

private func hotspotFetchCurrent() -> HotspotCurrentNetwork {
    let answered = DispatchSemaphore(value: 0)
    var ssid: String?
    NEHotspotNetwork.fetchCurrent { network in
        ssid = network?.ssid
        answered.signal()
    }
    guard answered.wait(timeout: .now() + .milliseconds(hotspotFetchCurrentWaitMs)) == .success
    else {
        return .noAnswer
    }
    return ssid.map(HotspotCurrentNetwork.on) ?? .none
}

/// When the Wi-Fi path last came up, and whether it moved at all since
/// the join was applied — written on the monitor's queue, read by the
/// join; `changed` wakes the join to ask the current network.
private final class HotspotPathUp {
    private let lock = NSLock()
    private var upAt: DispatchTime?
    private var hasMoved = false
    let changed = DispatchSemaphore(value: 0)

    func mark() {
        lock.lock()
        upAt = .now()
        hasMoved = true
        lock.unlock()
        changed.signal()
    }

    /// The path changed its status (down, or up again).
    func moved() {
        lock.lock()
        hasMoved = true
        lock.unlock()
        changed.signal()
    }

    var at: DispatchTime? {
        lock.lock()
        defer { lock.unlock() }
        return upAt
    }

    var movedSinceApplied: Bool {
        lock.lock()
        defer { lock.unlock() }
        return hasMoved
    }
}

/// Waits until the current network is `ssid`, or the grace passed: 6 s
/// after the apply, cut to 2 s after the Wi-Fi path came up, and to 3 s
/// while nothing moved — `fetchCurrent` named no network and the Wi-Fi
/// path kept its status. While `fetchCurrent` never named a network the
/// host is dialled as well — a phone whose API answers nothing still
/// joins as before, and the host answering stays the proof.
private func hotspotAwaitAssociation(
    ssid: String, hostIp: String, port: UInt16, epoch: UInt64, pathUp: HotspotPathUp,
    elapsedMs: () -> UInt64
) -> HotspotAssociation {
    let graceEnd = DispatchTime.now() + .milliseconds(hotspotOnNetworkGraceMs)
    let unmovedEnd = DispatchTime.now() + .milliseconds(hotspotUnmovedGraceMs)
    var named = false
    var last: HotspotCurrentNetwork?
    while true {
        if hotspotEpoch() != epoch {
            return .aborted
        }
        let current = hotspotFetchCurrent()
        if current != last {
            last = current
            switch current {
            case .on(let name): hotspotLog("Hotspot: fetchCurrent: \(name)")
            case .none: hotspotLog("Hotspot: fetchCurrent: none")
            case .noAnswer: hotspotLog("Hotspot: fetchCurrent: no answer")
            }
        }
        if case .on(let name) = current {
            named = true
            if name == ssid {
                hotspotLog("Hotspot: on \(ssid) after \(elapsedMs()) ms (fetchCurrent)")
                return .onHotspot
            }
        }
        if !named,
            hotspotHostAnswers(
                hostIp: hostIp, port: port, withinMs: Int(hotspotCheckDialMs), epoch: epoch)
        {
            return .hostAnswered
        }
        if !named, !pathUp.movedSinceApplied, DispatchTime.now() >= unmovedEnd {
            hotspotLog(
                "Hotspot: join \(ssid) — no network named and the Wi-Fi path unchanged \(hotspotUnmovedGraceMs) ms after applied (\(elapsedMs()) ms): the association failed, the old network stays"
            )
            return .notOn
        }
        let deadline = pathUp.at.map { min(graceEnd, $0 + .milliseconds(hotspotPathUpGraceMs)) }
            ?? graceEnd
        if DispatchTime.now() >= deadline {
            return .notOn
        }
        _ = pathUp.changed.wait(timeout: .now() + .milliseconds(hotspotFetchCurrentEveryMs))
    }
}

/// Logs every change of the Wi-Fi path from now on, with the join's time
/// (`Hotspot: wifi path up after N ms`) — the caller cancels the monitor.
/// A path already up is logged at once: an earlier network's, or the
/// hotspot's; `onUp` hears only a path that came up later, `onMove` every
/// later change of its status.
@available(iOS 13.0, *)
private func hotspotWatchWifiPath(
    elapsedMs: @escaping () -> UInt64, onUp: @escaping () -> Void,
    onMove: @escaping () -> Void
) -> NWPathMonitor {
    let monitor = NWPathMonitor(requiredInterfaceType: .wifi)
    var last: Network.NWPath.Status?
    monitor.pathUpdateHandler = { path in
        guard path.status != last else { return }
        if last != nil {
            if path.status == .satisfied {
                onUp()
            } else {
                onMove()
            }
        }
        last = path.status
        hotspotLog(
            "Hotspot: wifi path \(path.status == .satisfied ? "up" : "\(path.status)") after \(elapsedMs()) ms"
        )
    }
    monitor.start(queue: hotspotQueue)
    return monitor
}

/// Whether the host answers a TCP connect within `withinMs` — the phone
/// is on its network and has the route.
private func hotspotHostAnswers(hostIp: String, port: UInt16, withinMs: Int, epoch: UInt64)
    -> Bool
{
    let deadline = DispatchTime.now() + .milliseconds(withinMs)
    while DispatchTime.now() < deadline {
        if hotspotEpoch() != epoch {
            return false
        }
        if let client = try? HotspotTcpClient(
            hostIp: hostIp, port: port, timeoutMs: hotspotCheckDialMs)
        {
            client.close()
            return true
        }
        Thread.sleep(forTimeInterval: 0.25)
    }
    return false
}

/// Blocks until a TCP connect to the host succeeds — the phone is
/// associated and has its route — or `hotspotAssociateTimeoutMs` passed;
/// returns the failure in the latter case. The Wi-Fi path is an event
/// (`NWPathMonitor`), not a poll; only the route to the host, which comes
/// up a moment after the path, is dialled until it answers.
private func hotspotAwaitHost(hostIp: String, port: UInt16, epoch: UInt64) -> String? {
    let deadline = DispatchTime.now() + .milliseconds(Int(hotspotAssociateTimeoutMs))
    let monitor = NWPathMonitor(requiredInterfaceType: .wifi)
    let pathReady = DispatchSemaphore(value: 0)
    monitor.pathUpdateHandler = { path in
        if path.status == .satisfied {
            pathReady.signal()
        }
    }
    monitor.start(queue: hotspotQueue)
    defer { monitor.cancel() }
    // Slices only to notice an abort; the path itself arrives as an event.
    while pathReady.wait(timeout: .now() + .milliseconds(500)) == .timedOut {
        if hotspotEpoch() != epoch {
            return "join aborted"
        }
        if DispatchTime.now() >= deadline {
            return "the hotspot never became the current Wi-Fi network"
        }
    }
    var lastFailure = "no attempt"
    while DispatchTime.now() < deadline {
        if hotspotEpoch() != epoch {
            return "join aborted"
        }
        do {
            let client = try HotspotTcpClient(
                hostIp: hostIp, port: port, timeoutMs: hotspotConnectTimeoutMs)
            client.close()
            return nil
        } catch {
            lastFailure = error.localizedDescription
            hotspotLog("Hotspot: host \(hostIp) not reachable yet: \(lastFailure)")
            Thread.sleep(forTimeInterval: 1.0)
        }
    }
    return "the host did not answer over the hotspot: \(lastFailure)"
}

/// Opens the TCP link to the host — one attempt: the join returned only
/// once the host answered (`hotspotAwaitHost`), so a refused connect
/// afterwards means the host is gone, and the domain hears so at once
/// instead of after a retry window (decided 2026-10-09).
@available(iOS 13.0, *)
private func hotspotConnect(hostIp: String, port: UInt16) throws -> HotspotTcpClient {
    try HotspotTcpClient(hostIp: hostIp, port: port, timeoutMs: hotspotConnectTimeoutMs)
}

@_cdecl("amboss_hotspot_leave")
@available(iOS 13.0, *)
public func ambossHotspotLeave(
    ssid: UnsafePointer<CChar>?, out: AmbossOut, outLength: AmbossOutLength, err: AmbossErr
) -> Int32 {
    guard let ssid = ssid else {
        return ambossFail("SSID cannot be null", err)
    }
    hotspotSetCurrentSsid(nil)
    NEHotspotConfigurationManager.shared.removeConfiguration(forSSID: String(cString: ssid))
    return ambossAnswer(true, out, outLength, err)
}

@_cdecl("amboss_hotspot_client_send_file")
@available(iOS 13.0, *)
public func ambossHotspotClientSendFile(
    hostIp: UnsafePointer<CChar>?,
    port: UInt16,
    senderId: UnsafePointer<CChar>?,
    recipientId: UnsafePointer<CChar>?,
    fileName: UnsafePointer<CChar>?,
    data: UnsafePointer<UInt8>?,
    dataLength: Int,
    out: AmbossOut,
    outLength: AmbossOutLength,
    err: AmbossErr
) -> Int32 {
    guard let hostIp = hostIp, let senderId = senderId, let recipientId = recipientId,
        let fileName = fileName, let data = data
    else {
        return ambossFail("hotspot send arguments cannot be null", err)
    }
    let payload = Data(bytes: data, count: dataLength)

    var request = Data()
    request.append(hotspotOpSend)
    hotspotAppendString(String(cString: senderId), to: &request)
    hotspotAppendString(String(cString: recipientId), to: &request)
    hotspotAppendString(String(cString: fileName), to: &request)
    hotspotAppendBytes(payload, to: &request)

    do {
        let client = try hotspotConnect(hostIp: String(cString: hostIp), port: port)
        defer { client.close() }
        try client.send(request)
        let ack = try client.readExactly(1, timeoutMs: hotspotConnectTimeoutMs)
        guard ack.first == 1 else {
            return ambossFail("host did not acknowledge the transfer", err)
        }
        return ambossAnswer(true, out, outLength, err)
    } catch {
        hotspotLog("Hotspot: send failed: \(error.localizedDescription)")
        return ambossFail("hotspot send failed: \(error.localizedDescription)", err)
    }
}

@_cdecl("amboss_hotspot_client_receive_file")
@available(iOS 13.0, *)
public func ambossHotspotClientReceiveFile(
    hostIp: UnsafePointer<CChar>?,
    port: UInt16,
    recipientId: UnsafePointer<CChar>?,
    senderId: UnsafePointer<CChar>?,
    timeoutMs: UInt64,
    out: AmbossOut,
    outLength: AmbossOutLength,
    err: AmbossErr
) -> Int32 {
    guard let hostIp = hostIp, let recipientId = recipientId, let senderId = senderId else {
        return ambossFail("hotspot receive arguments cannot be null", err)
    }
    let host = String(cString: hostIp)
    let recipient = String(cString: recipientId)
    let sender = String(cString: senderId)

    // One connection, held by the host until a frame is there or the wait
    // passed (the request carries it): no polling, no reconnecting.
    let waitMs = UInt32(min(timeoutMs, UInt64(UInt32.max)))
    var request = Data()
    request.append(hotspotOpRecv)
    hotspotAppendString(recipient, to: &request)
    hotspotAppendString(sender, to: &request)
    hotspotAppendUInt32(waitMs, to: &request)

    do {
        let client = try hotspotConnect(hostIp: host, port: port)
        defer { client.close() }
        try client.send(request)
        let found = try client.readExactly(1, timeoutMs: timeoutMs + hotspotConnectTimeoutMs)
        guard found.first == 1 else {
            // The host's "nothing within the wait": a typed failure, which
            // the Rust side maps to a quiet timeout.
            return ambossFailWith(hotspotFailureTimedOut, "hotspot receive timed out", err)
        }
        let frameSender = try client.readFramedString(timeoutMs: hotspotConnectTimeoutMs)
        let fileName = try client.readFramedString(timeoutMs: hotspotConnectTimeoutMs)
        let payload = try client.readFramedBytes(timeoutMs: hotspotConnectTimeoutMs)
        var encoded = Data()
        hotspotAppendString(frameSender, to: &encoded)
        hotspotAppendString(fileName, to: &encoded)
        hotspotAppendBytes(payload, to: &encoded)
        return ambossAnswer(encoded, out, outLength, err)
    } catch {
        // A connect that timed out is the host gone (its hotspot stopped
        // under a held receive — once per receive, device rounds 49/50):
        // the domain hears the failure and ends the chain; no line here.
        let hostGone = (error as? HotspotTcpError)?.message == "connect timed out"
        if !hostGone {
            hotspotLog("Hotspot: receive failed: \(error.localizedDescription)")
        }
        return ambossFail("hotspot receive failed: \(error.localizedDescription)", err)
    }
}

// --- TCP plumbing -------------------------------------------------------

private struct HotspotTcpError: Error, LocalizedError {
    let message: String
    var errorDescription: String? { message }
}

@available(iOS 13.0, *)
private final class HotspotTcpClient {
    private let connection: NWConnection

    init(hostIp: String, port: UInt16, timeoutMs: UInt64) throws {
        guard let nwPort = NWEndpoint.Port(rawValue: port) else {
            throw HotspotTcpError(message: "invalid port \(port)")
        }
        // The hotspot is a Wi-Fi network without internet: pin the link
        // to Wi-Fi so iOS never routes the host's private address
        // elsewhere (cellular) once it judges the Wi-Fi "no internet".
        let parameters = NWParameters.tcp
        parameters.requiredInterfaceType = .wifi
        connection = NWConnection(
            host: NWEndpoint.Host(hostIp),
            port: nwPort,
            using: parameters
        )
        let semaphore = DispatchSemaphore(value: 0)
        var failure: String?
        connection.stateUpdateHandler = { state in
            switch state {
            case .ready:
                semaphore.signal()
            case .failed(let error):
                failure = error.localizedDescription
                semaphore.signal()
            case .cancelled:
                failure = "connection cancelled"
                semaphore.signal()
            default:
                break
            }
        }
        connection.start(queue: hotspotQueue)
        if semaphore.wait(timeout: .now() + .milliseconds(Int(timeoutMs))) == .timedOut {
            connection.cancel()
            throw HotspotTcpError(message: "connect timed out")
        }
        if let failure = failure {
            connection.cancel()
            throw HotspotTcpError(message: failure)
        }
        connection.stateUpdateHandler = nil
    }

    /// Hands `data` to the link, bounded: a megabyte a second is slow
    /// for a hotspot, and a send that stalls past that holds the whole
    /// exchange (the capability lock, the pump) — on the device both
    /// phones froze on one such send. In chunks, each with its own
    /// budget, so a stall says how far the block got (device round 51:
    /// both 4 MiB blocks stalled, where in them nobody could tell) and a
    /// large send logs its throughput. The receiver sees one TCP stream
    /// either way.
    func send(_ data: Data) throws {
        let started = DispatchTime.now()
        var sent = 0
        while sent < data.count {
            let end = min(sent + hotspotSendChunkBytes, data.count)
            let chunk = data.subdata(in: sent..<end)
            let semaphore = DispatchSemaphore(value: 0)
            var failure: String?
            connection.send(
                content: chunk,
                completion: .contentProcessed { error in
                    failure = error?.localizedDescription
                    semaphore.signal()
                }
            )
            let budgetMs = hotspotConnectTimeoutMs + UInt64(chunk.count / 1_000)
            if semaphore.wait(timeout: .now() + .milliseconds(Int(budgetMs))) == .timedOut {
                connection.cancel()
                let elapsedMs =
                    (DispatchTime.now().uptimeNanoseconds - started.uptimeNanoseconds) / 1_000_000
                hotspotLog(
                    "Hotspot: send stalled after \(sent) of \(data.count) bytes in \(elapsedMs) ms")
                throw HotspotTcpError(message: "send stalled (\(sent) of \(data.count) bytes)")
            }
            if let failure = failure {
                throw HotspotTcpError(message: failure)
            }
            sent = end
        }
        if data.count >= 1_000_000 {
            let elapsedMs =
                (DispatchTime.now().uptimeNanoseconds - started.uptimeNanoseconds) / 1_000_000
            hotspotLog("Hotspot: sent \(data.count) bytes in \(elapsedMs) ms")
        }
    }

    func readExactly(_ count: Int, timeoutMs: UInt64) throws -> Data {
        var collected = Data()
        while collected.count < count {
            let remaining = count - collected.count
            let semaphore = DispatchSemaphore(value: 0)
            var failure: String?
            var chunk: Data?
            connection.receive(
                minimumIncompleteLength: remaining,
                maximumLength: remaining
            ) { data, _, isComplete, error in
                if let error = error {
                    failure = error.localizedDescription
                } else if data == nil || (data?.isEmpty ?? true), isComplete {
                    failure = "connection closed mid-frame"
                }
                chunk = data
                semaphore.signal()
            }
            if semaphore.wait(timeout: .now() + .milliseconds(Int(timeoutMs))) == .timedOut {
                throw HotspotTcpError(message: "read timed out")
            }
            if let failure = failure {
                throw HotspotTcpError(message: failure)
            }
            guard let data = chunk, !data.isEmpty else {
                throw HotspotTcpError(message: "connection closed mid-frame")
            }
            collected.append(data)
        }
        return collected
    }

    func readFramedBytes(timeoutMs: UInt64) throws -> Data {
        let lenData = try readExactly(4, timeoutMs: timeoutMs)
        // Unaligned: the bytes come straight off the wire, and an aligned
        // load of them traps.
        let raw = lenData.withUnsafeBytes { $0.loadUnaligned(as: UInt32.self) }
        let length = UInt32(bigEndian: raw)
        // A length beyond any frame we send is a broken stream, not a
        // buffer to allocate. (`UInt32(Int.max)` — the old bound — traps.)
        guard length <= hotspotMaxFrameBytes else {
            throw HotspotTcpError(message: "invalid frame length")
        }
        if length == 0 { return Data() }
        return try readExactly(Int(length), timeoutMs: timeoutMs)
    }

    func readFramedString(timeoutMs: UInt64) throws -> String {
        let bytes = try readFramedBytes(timeoutMs: timeoutMs)
        guard let value = String(data: bytes, encoding: .utf8) else {
            throw HotspotTcpError(message: "invalid UTF-8 in frame")
        }
        return value
    }

    func close() {
        connection.cancel()
    }
}

// --- framing ------------------------------------------------------------

private func hotspotAppendString(_ value: String, to data: inout Data) {
    let bytes = Array(value.utf8)
    hotspotAppendUInt32(UInt32(bytes.count), to: &data)
    data.append(contentsOf: bytes)
}

private func hotspotAppendBytes(_ value: Data, to data: inout Data) {
    hotspotAppendUInt32(UInt32(value.count), to: &data)
    data.append(value)
}

private func hotspotAppendUInt32(_ value: UInt32, to data: inout Data) {
    var v = value.bigEndian
    withUnsafeBytes(of: &v) { bytes in
        data.append(contentsOf: bytes)
    }
}

#endif // os(iOS)
