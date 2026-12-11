import Foundation
import Network
import UIKit
import os
@_weakLinked import DeviceDiscoveryUI
@_weakLinked import WiFiAware

// The Wi-Fi Aware standard (NAN) through the iOS 26 `WiFiAware` framework:
// the cross-platform direct wire (iPhone 12 and later; Android phones with
// `android.hardware.wifi.aware`). It reaches PAIRED devices only — the
// user pairs two phones once through the system's DeviceDiscoveryUI sheet
// (`amboss_wifi_aware_present_pairing`); the link is then authenticated and
// encrypted at the Wi-Fi layer.
//
// One sender to one receiver: each phone publishes the one service Rust
// names (the app declares it in Info.plist `WiFiAwareServices`) and accepts
// TCP connections from its paired devices; a send subscribes to it on the
// paired devices, asks each endpoint who it is, and writes to the one that
// is the peer — on one TCP connection, kept while it stays ready. A service
// name cannot carry the transfer id (one publish per service and phone), so
// the id travels in the HELLO below.
//
// Frames, big-endian u32-length-prefixed strings / blob — a SEND frame plus
// a HELLO:
//   [op=1][sender][recipient][fileName][data]  -> [ack]  (1 taken, 0 not
//                                                          addressed here)
//   [op=2][sender]                             -> [own id]
// The same frames on Android (`WifiAwareTransfer.kt`).
//
// Kept off unless the build is entitled (`com.apple.developer.wifi-aware`
// needs the capability on the App ID): Info.plist `AmbossWifiAware` is true
// exactly in the builds that carry the entitlement; without it every call
// reports unavailable and nothing touches the framework.

private func wifiAwareLog(_ message: String) {
    os_log("%{public}@", message)
}

private let wifiAwareQueue = DispatchQueue(label: "amboss.wifi_aware.queue")
private let wifiAwareEntitledKey = "AmbossWifiAware"
private let wifiAwareOpSend: UInt8 = 1
private let wifiAwareOpHello: UInt8 = 2
/// Discovering the paired peer and connecting to it, together.
private let wifiAwareConnectTimeoutMs: UInt64 = 10_000
private let wifiAwareWriteFloorMs: UInt64 = 10_000
private let wifiAwareAckTimeoutMs: UInt64 = 10_000
/// The listener stops this long after the last receive or send.
private let wifiAwareIdleMs: UInt64 = 30_000
private let wifiAwareIdleCheckMs: Int = 5_000
private let wifiAwareMaxFrameBytes: UInt32 = 256 * 1024 * 1024
/// The typed failure of a receive whose wait ran out: Rust maps it to a
/// quiet timeout.
private let wifiAwareReceiveTimedOut: Int32 = 0

/// Whether this build carries the Wi-Fi Aware entitlement (see the top).
private func wifiAwareEntitled() -> Bool {
    (Bundle.main.object(forInfoDictionaryKey: wifiAwareEntitledKey) as? Bool) == true
}

/// Whether the radio is there, `service` declared and some device paired.
@_cdecl("amboss_wifi_aware_is_available")
@available(iOS 13.0, *)
public func ambossWifiAwareIsAvailable(
    service: UnsafePointer<CChar>?, out: AmbossOut, outLength: AmbossOutLength, err: AmbossErr
) -> Int32 {
    guard let service = service else {
        return ambossFail("Service cannot be null", err)
    }
    guard #available(iOS 26.0, *), wifiAwareEntitled() else {
        return ambossAnswer(false, out, outLength, err)
    }
    return ambossAnswer(
        WifiAwareWire.shared.isAvailable(service: String(cString: service)), out, outLength, err)
}

@_cdecl("amboss_wifi_aware_send_file")
@available(iOS 13.0, *)
public func ambossWifiAwareSendFile(
    service: UnsafePointer<CChar>?,
    ownId: UnsafePointer<CChar>?,
    peerId: UnsafePointer<CChar>?,
    fileName: UnsafePointer<CChar>?,
    data: UnsafePointer<UInt8>?,
    dataLength: Int,
    out: AmbossOut,
    outLength: AmbossOutLength,
    err: AmbossErr
) -> Int32 {
    guard let service = service else {
        return ambossFail("Service cannot be null", err)
    }
    guard let ownId = ownId, let peerId = peerId else {
        return ambossFail("Own and peer ID cannot be null", err)
    }
    guard let fileName = fileName, let data = data else {
        return ambossFail("File name and data cannot be null", err)
    }
    guard #available(iOS 26.0, *), wifiAwareEntitled() else {
        return ambossFail("Wi-Fi Aware is not available in this build", err)
    }
    let failure = WifiAwareWire.shared.send(
        from: String(cString: ownId),
        to: String(cString: peerId),
        fileName: String(cString: fileName),
        data: Data(bytes: data, count: dataLength),
        service: String(cString: service)
    )
    if let failure = failure {
        return ambossFail("Send failed: \(failure)", err)
    }
    return ambossAnswer(true, out, outLength, err)
}

/// The oldest file that arrived, framed `[sender][fileName][data]`.
@_cdecl("amboss_wifi_aware_receive_file")
@available(iOS 13.0, *)
public func ambossWifiAwareReceiveFile(
    service: UnsafePointer<CChar>?,
    ownId: UnsafePointer<CChar>?,
    timeoutMs: UInt64,
    out: AmbossOut,
    outLength: AmbossOutLength,
    err: AmbossErr
) -> Int32 {
    guard let service = service else {
        return ambossFail("Service cannot be null", err)
    }
    guard let ownId = ownId else {
        return ambossFail("Own ID cannot be null", err)
    }
    guard #available(iOS 26.0, *), wifiAwareEntitled() else {
        return ambossFail("Wi-Fi Aware is not available in this build", err)
    }
    guard
        let file = WifiAwareWire.shared.receive(
            as: String(cString: ownId), timeoutMs: timeoutMs, service: String(cString: service))
    else {
        return ambossFailWith(wifiAwareReceiveTimedOut, "Receive timed out", err)
    }
    var encoded = Data()
    wifiAwareAppendString(file.sender, to: &encoded)
    wifiAwareAppendString(file.fileName, to: &encoded)
    wifiAwareAppendBytes(file.data, to: &encoded)
    return ambossAnswer(encoded, out, outLength, err)
}

/// Shows the system's pairing sheet: `find` picks a nearby phone that waits
/// to be found (DevicePicker), else this phone waits (DevicePairingView).
/// Returns once the sheet is asked for; the pairing is the user's.
@_cdecl("amboss_wifi_aware_present_pairing")
@available(iOS 13.0, *)
public func ambossWifiAwarePresentPairing(
    service: UnsafePointer<CChar>?, find: Bool, out: AmbossOut, outLength: AmbossOutLength,
    err: AmbossErr
) -> Int32 {
    guard let service = service else {
        return ambossFail("Service cannot be null", err)
    }
    guard #available(iOS 26.0, *) else {
        return ambossFail("Wi-Fi Aware needs iOS 26", err)
    }
    guard wifiAwareEntitled() else {
        return ambossFail(
            "this build carries no Wi-Fi Aware entitlement (com.apple.developer.wifi-aware)", err)
    }
    guard WACapabilities.supportedFeatures.contains(.wifiAware) else {
        return ambossFail("this iPhone has no Wi-Fi Aware (iPhone 12 or later)", err)
    }
    let serviceName = String(cString: service)
    DispatchQueue.main.async {
        WifiAwarePairing.present(find: find, service: serviceName)
    }
    return ambossAnswer(true, out, outLength, err)
}

// --- pairing --------------------------------------------------------------

@available(iOS 26.0, *)
private enum WifiAwarePairing {
    @MainActor
    static func present(find: Bool, service: String) {
        guard let publishable = WAPublishableService.allServices[service],
            let subscribable = WASubscribableService.allServices[service]
        else {
            wifiAwareLog("WifiAware: \(service) is not declared in Info.plist")
            return
        }
        guard let top = topViewController() else {
            wifiAwareLog("WifiAware: no screen to show the pairing on")
            return
        }
        if find {
            let browser = WASubscriberBrowser.wifiAware(
                .connecting(to: .userSpecifiedDevices, from: subscribable))
            guard
                let picker = DDDevicePickerViewController(
                    browseDescriptor: browser.makeDescriptor(),
                    parameters: browser.configureParameters(nil))
            else {
                wifiAwareLog("WifiAware: the device picker is not supported here")
                return
            }
            top.present(picker, animated: true)
            Task { @MainActor in
                do {
                    let endpoint = try await picker.endpoint
                    wifiAwareLog("WifiAware: paired with \(endpoint)")
                } catch {
                    wifiAwareLog("WifiAware: pairing ended: \(error.localizedDescription)")
                }
                picker.dismiss(animated: true)
            }
        } else {
            let listener = WAPublisherListener.wifiAware(
                .connecting(to: publishable, from: .userSpecifiedDevices))
            guard DDDevicePairingViewController.isSupported(listener) else {
                wifiAwareLog("WifiAware: the pairing view is not supported here")
                return
            }
            let pairing = DDDevicePairingViewController(listenerProvider: listener, access: .default)
            top.present(pairing, animated: true)
        }
        WifiAwareWire.shared.watchPairedDevices()
    }

    @MainActor
    private static func topViewController() -> UIViewController? {
        let window = UIApplication.shared.connectedScenes
            .compactMap { $0 as? UIWindowScene }
            .flatMap { $0.windows }
            .first { $0.isKeyWindow }
        var top = window?.rootViewController
        while let presented = top?.presentedViewController {
            top = presented
        }
        return top
    }
}

// --- the wire -------------------------------------------------------------

private struct WifiAwareFile {
    let sender: String
    let fileName: String
    let data: Data
}

/// The phone's one publisher with its inbox, and the connections it keeps
/// to the peers it sends to. Process-wide: the listener outlives a single
/// receive, so a file that comes before the domain asks for it waits in the
/// inbox.
@available(iOS 26.0, *)
private final class WifiAwareWire {
    static let shared = WifiAwareWire()

    /// Guards everything below; a receive waits on it for the inbox.
    private let state = NSCondition()
    private var ownId: String?
    /// The service the listener publishes; another one starts it over.
    private var serviceName: String?
    private var listener: NWListener?
    private var inbound: [ObjectIdentifier: NWConnection] = [:]
    private var inbox: [WifiAwareFile] = []
    private var outbound: [String: WifiAwareStream] = [:]
    /// Who each paired device said it is (its HELLO answer): a send tries
    /// the peer's own device first and skips the others.
    private var deviceIds: [WAPairedDevice.ID: String] = [:]
    private var pairedCount = 0
    private var watchingPaired = false
    private var busy = 0
    private var lastUse = DispatchTime.now()
    private var idleTimer: DispatchSourceTimer?
    /// One send at a time per phone: no two frames interleave on one
    /// connection, no two transfers share the air.
    private let sendLock = NSLock()

    /// The radio is there, the service declared, and some device paired —
    /// without a pair the wire reaches nobody, and the pair would wait out
    /// a connect for nothing.
    func isAvailable(service: String) -> Bool {
        guard WACapabilities.supportedFeatures.contains(.wifiAware),
            WAPublishableService.allServices[service] != nil,
            WASubscribableService.allServices[service] != nil
        else {
            return false
        }
        watchPairedDevices()
        state.lock()
        defer { state.unlock() }
        return pairedCount > 0
    }

    /// Follows the paired devices' list (the system's), for `isAvailable`.
    func watchPairedDevices() {
        state.lock()
        let started = watchingPaired
        watchingPaired = true
        state.unlock()
        guard !started else { return }
        Task.detached { [weak self] in
            do {
                for try await devices in WAPairedDevice.allDevices {
                    guard let self = self else { return }
                    if self.notePaired(devices.count) {
                        wifiAwareLog("WifiAware: \(devices.count) paired device(s)")
                    }
                }
            } catch {
                wifiAwareLog("WifiAware: paired devices unavailable: \(error.localizedDescription)")
            }
            self?.stoppedWatching()
        }
    }

    /// Whether the count of paired devices changed.
    private func notePaired(_ count: Int) -> Bool {
        state.lock()
        defer { state.unlock() }
        let changed = pairedCount != count
        pairedCount = count
        return changed
    }

    private func stoppedWatching() {
        state.lock()
        watchingPaired = false
        state.unlock()
    }

    func receive(as id: String, timeoutMs: UInt64, service: String) -> WifiAwareFile? {
        state.lock()
        defer { state.unlock() }
        listenLocked(as: id, service: service)
        busy += 1
        defer {
            busy -= 1
            lastUse = DispatchTime.now()
        }
        let deadline = Date(timeIntervalSinceNow: Double(timeoutMs) / 1_000)
        while inbox.isEmpty {
            if !state.wait(until: deadline) {
                break
            }
        }
        guard !inbox.isEmpty else {
            return nil
        }
        return inbox.removeFirst()
    }

    /// Delivers `data` to the phone that is `peer`; nil once it acknowledged
    /// the file, else the reason it did not.
    func send(from id: String, to peer: String, fileName: String, data: Data, service: String)
        -> String?
    {
        sendLock.lock()
        defer { sendLock.unlock() }
        state.lock()
        listenLocked(as: id, service: service)
        busy += 1
        let cached = outbound[peer]
        state.unlock()
        defer {
            state.lock()
            busy -= 1
            lastUse = DispatchTime.now()
            state.unlock()
        }

        var frame = Data()
        frame.append(wifiAwareOpSend)
        wifiAwareAppendString(id, to: &frame)
        wifiAwareAppendString(peer, to: &frame)
        wifiAwareAppendString(fileName, to: &frame)
        wifiAwareAppendBytes(data, to: &frame)

        if let cached = cached {
            if cached.isReady {
                do {
                    try deliver(frame, fileName: fileName, size: data.count, to: peer, on: cached)
                    return nil
                } catch let failure as WifiAwareFailure where failure.stage == .write {
                    // The frame never fully left: one fresh connection
                    // carries it.
                    wifiAwareLog(
                        "WifiAware: kept link to \(wifiAwareShort(peer)) failed (\(failure.message)) — reconnecting"
                    )
                    dropOutbound(peer)
                } catch {
                    dropOutbound(peer)
                    wifiAwareLog(
                        "WifiAware: send \(fileName) to \(wifiAwareShort(peer)) failed: \(error.localizedDescription)"
                    )
                    return error.localizedDescription
                }
            } else {
                dropOutbound(peer)
            }
        }

        do {
            let stream = try connect(as: id, to: peer, service: service)
            state.lock()
            outbound[peer] = stream
            state.unlock()
            try deliver(frame, fileName: fileName, size: data.count, to: peer, on: stream)
            return nil
        } catch {
            dropOutbound(peer)
            wifiAwareLog(
                "WifiAware: send \(fileName) to \(wifiAwareShort(peer)) failed: \(error.localizedDescription)"
            )
            return error.localizedDescription
        }
    }

    private func deliver(
        _ frame: Data, fileName: String, size: Int, to peer: String, on stream: WifiAwareStream
    ) throws {
        let started = DispatchTime.now()
        try stream.send(frame, timeoutMs: wifiAwareWriteBudgetMs(frame.count))
        let ack = try stream.readExactly(1, timeoutMs: wifiAwareAckTimeoutMs, stage: .ack)
        guard ack.first == 1 else {
            throw WifiAwareFailure(
                stage: .ack, message: "\(wifiAwareShort(peer)) is not listening under its id")
        }
        wifiAwareLog(
            "WifiAware: sent \(fileName) \(size) B to \(wifiAwareShort(peer)) in \(wifiAwareMs(since: started)) ms"
        )
    }

    /// Subscribes to the service on the paired devices and connects to the
    /// one that says it is `peer`, within the connect timeout. Devices
    /// known to be someone else are skipped; the peer's own goes first.
    private func connect(as id: String, to peer: String, service: String) throws
        -> WifiAwareStream
    {
        guard let subscribable = WASubscribableService.allServices[service] else {
            throw WifiAwareFailure(stage: .connect, message: "\(service) not declared")
        }
        let started = DispatchTime.now()
        let provider = WASubscriberBrowser.wifiAware(
            .connecting(to: .allPairedDevices, from: subscribable))
        let parameters = provider.configureParameters(NWParameters.tcp)
        let browser = NWBrowser(for: provider.makeDescriptor(), using: parameters)
        let found = NSCondition()
        var candidates: [(endpoint: NWEndpoint, device: WAPairedDevice.ID?)] = []
        var tried = Set<String>()
        var failure: String?
        browser.browseResultsChangedHandler = { results, _ in
            found.lock()
            for result in results {
                let key = "\(result.endpoint)"
                guard !tried.contains(key) else { continue }
                tried.insert(key)
                let device = (try? provider.makeEndpoint(from: result))?.map { $0.device.id }
                candidates.append((result.endpoint, device))
            }
            found.broadcast()
            found.unlock()
        }
        browser.stateUpdateHandler = { state in
            found.lock()
            switch state {
            case .failed(let error):
                failure = "subscribe failed: \(error.wifiAware.map { "\($0)" } ?? error.localizedDescription)"
                found.broadcast()
            case .waiting(let error):
                failure = failure ?? "subscribe waiting: \(error.localizedDescription)"
            default:
                break
            }
            found.unlock()
        }
        browser.start(queue: wifiAwareQueue)
        defer { browser.cancel() }

        let deadline = Date(timeIntervalSinceNow: Double(wifiAwareConnectTimeoutMs) / 1_000)
        while Date() < deadline {
            found.lock()
            while candidates.isEmpty && Date() < deadline {
                if !found.wait(until: deadline) { break }
            }
            state.lock()
            let known = deviceIds
            state.unlock()
            // The peer's own device first; devices that are someone else
            // are not asked again.
            let own = candidates.firstIndex { $0.device.flatMap { known[$0] } == peer }
            let next = own.map { candidates.remove(at: $0) }
                ?? (candidates.isEmpty ? nil : candidates.removeFirst())
            found.unlock()
            guard let next = next else { break }
            if let device = next.device, let other = known[device], other != peer {
                continue
            }
            let remainingMs = UInt64(max(deadline.timeIntervalSinceNow * 1_000, 1_000))
            do {
                let stream = try WifiAwareStream.open(
                    NWConnection(to: next.endpoint, using: parameters), timeoutMs: remainingMs)
                let answer = try hello(as: id, on: stream)
                if let device = next.device {
                    state.lock()
                    deviceIds[device] = answer
                    state.unlock()
                }
                if answer == peer {
                    wifiAwareLog(
                        "WifiAware: connected to \(wifiAwareShort(peer)) in \(wifiAwareMs(since: started)) ms")
                    return stream
                }
                stream.close()
            } catch {
                found.lock()
                failure = "\(next.endpoint): \(error.localizedDescription)"
                found.unlock()
            }
        }
        found.lock()
        defer { found.unlock() }
        throw WifiAwareFailure(
            stage: .connect,
            message: failure ?? "\(wifiAwareShort(peer)) not found among the paired devices within \(wifiAwareConnectTimeoutMs) ms")
    }

    /// Asks the phone on `stream` who it is.
    private func hello(as id: String, on stream: WifiAwareStream) throws -> String {
        var frame = Data([wifiAwareOpHello])
        wifiAwareAppendString(id, to: &frame)
        try stream.send(frame, timeoutMs: wifiAwareAckTimeoutMs)
        return try stream.readFramedString()
    }

    private func dropOutbound(_ peer: String) {
        state.lock()
        let stream = outbound.removeValue(forKey: peer)
        state.unlock()
        stream?.close()
    }

    /// Under `state`: publishes `service` as `id` — a listener that failed or
    /// one for another id or service is replaced.
    private func listenLocked(as id: String, service: String) {
        if ownId == id, serviceName == service, listener != nil {
            return
        }
        stopLocked()
        ownId = id
        serviceName = service
        lastUse = DispatchTime.now()
        guard let publishable = WAPublishableService.allServices[service] else {
            wifiAwareLog("WifiAware: \(service) is not declared in Info.plist")
            return
        }
        let provider = WAPublisherListener.wifiAware(
            .connecting(to: publishable, from: .allPairedDevices))
        let parameters = NWParameters.tcp
        provider.configureParameters(parameters)
        do {
            let listener = try NWListener(service: provider.service, using: parameters)
            listener.stateUpdateHandler = { [weak self, weak listener] state in
                guard let self = self, let listener = listener else { return }
                self.listenerChanged(listener, to: state, as: id)
            }
            listener.newConnectionHandler = { [weak self] connection in
                self?.accept(connection, as: id)
            }
            listener.start(queue: wifiAwareQueue)
            self.listener = listener
        } catch {
            wifiAwareLog("WifiAware: no publisher as \(wifiAwareShort(id)): \(error.localizedDescription)")
        }
        startIdleTimerLocked()
    }

    private func listenerChanged(_ changed: NWListener, to state: NWListener.State, as id: String) {
        switch state {
        case .ready:
            wifiAwareLog("WifiAware: publishing as \(wifiAwareShort(id))")
        case .failed(let error):
            wifiAwareLog(
                "WifiAware: publisher as \(wifiAwareShort(id)) failed: \(error.wifiAware.map { "\($0)" } ?? error.localizedDescription)"
            )
            self.state.lock()
            if listener === changed {
                listener = nil
            }
            self.state.unlock()
            changed.cancel()
        default:
            break
        }
    }

    /// Under `state`: the listener, its connections and its inbox go.
    private func stopLocked() {
        if let ownId = ownId, listener != nil {
            wifiAwareLog("WifiAware: stopped publishing as \(wifiAwareShort(ownId))")
        }
        listener?.cancel()
        listener = nil
        inbound.values.forEach { $0.cancel() }
        inbound = [:]
        outbound.values.forEach { $0.close() }
        outbound = [:]
        inbox = []
        ownId = nil
        serviceName = nil
        idleTimer?.cancel()
        idleTimer = nil
    }

    private func startIdleTimerLocked() {
        guard idleTimer == nil else { return }
        let timer = DispatchSource.makeTimerSource(queue: wifiAwareQueue)
        timer.schedule(
            deadline: .now() + .milliseconds(wifiAwareIdleCheckMs),
            repeating: .milliseconds(wifiAwareIdleCheckMs))
        timer.setEventHandler { [weak self] in
            self?.stopIfIdle()
        }
        timer.resume()
        idleTimer = timer
    }

    private func stopIfIdle() {
        state.lock()
        defer { state.unlock() }
        if busy == 0 && wifiAwareMs(since: lastUse) >= wifiAwareIdleMs {
            stopLocked()
        }
    }

    private func accept(_ connection: NWConnection, as id: String) {
        state.lock()
        let current = ownId == id
        if current {
            inbound[ObjectIdentifier(connection)] = connection
        }
        state.unlock()
        guard current else {
            connection.cancel()
            return
        }
        DispatchQueue.global(qos: .userInitiated).async { [weak self] in
            self?.serve(connection, as: id)
        }
    }

    /// Reads frames off one incoming connection until it ends: a HELLO is
    /// answered with our id, a SEND goes into the inbox, acknowledged.
    private func serve(_ connection: NWConnection, as id: String) {
        defer {
            state.lock()
            inbound.removeValue(forKey: ObjectIdentifier(connection))
            state.unlock()
            connection.cancel()
        }
        let stream: WifiAwareStream
        do {
            stream = try WifiAwareStream.open(connection, timeoutMs: wifiAwareConnectTimeoutMs)
        } catch {
            wifiAwareLog("WifiAware: incoming link failed: \(error.localizedDescription)")
            return
        }
        var from = "?"
        while true {
            do {
                let op = try stream.readExactly(1, timeoutMs: 2 * wifiAwareIdleMs, stage: .read)
                switch op.first {
                case wifiAwareOpHello:
                    from = wifiAwareShort(try stream.readFramedString())
                    var answer = Data()
                    wifiAwareAppendString(id, to: &answer)
                    try stream.send(answer, timeoutMs: wifiAwareAckTimeoutMs)
                    wifiAwareLog("WifiAware: \(from) asked who we are")
                case wifiAwareOpSend:
                    let started = DispatchTime.now()
                    let sender = try stream.readFramedString()
                    from = wifiAwareShort(sender)
                    let recipient = try stream.readFramedString()
                    let fileName = try stream.readFramedString()
                    let data = try stream.readFramedBytes()
                    let taken = take(
                        WifiAwareFile(sender: sender, fileName: fileName, data: data),
                        addressedTo: recipient, as: id)
                    wifiAwareLog(
                        taken
                            ? "WifiAware: received \(fileName) \(data.count) B from \(from) in \(wifiAwareMs(since: started)) ms"
                            : "WifiAware: refused \(fileName) from \(from) — addressed to \(wifiAwareShort(recipient)), listening as \(wifiAwareShort(id))"
                    )
                    try stream.send(Data([taken ? 1 : 0]), timeoutMs: wifiAwareAckTimeoutMs)
                default:
                    throw WifiAwareFailure(stage: .read, message: "unknown op \(op.first ?? 0)")
                }
            } catch {
                wifiAwareLog("WifiAware: link from \(from) ended: \(error.localizedDescription)")
                return
            }
        }
    }

    private func take(_ file: WifiAwareFile, addressedTo recipient: String, as id: String) -> Bool {
        state.lock()
        defer { state.unlock() }
        guard recipient == id, ownId == id else {
            return false
        }
        inbox.append(file)
        lastUse = DispatchTime.now()
        state.broadcast()
        return true
    }
}

// --- TCP plumbing ---------------------------------------------------------

private enum WifiAwareStage {
    case connect
    case write
    case ack
    case read
}

private struct WifiAwareFailure: Error, LocalizedError {
    let stage: WifiAwareStage
    let message: String
    var errorDescription: String? { message }
}

private func wifiAwareWriteBudgetMs(_ bytes: Int) -> UInt64 {
    wifiAwareWriteFloorMs + UInt64(bytes / 1_000)
}

/// Blocking reads and writes on one `NWConnection`; its callbacks run on
/// `wifiAwareQueue`, so these never run there.
@available(iOS 13.0, *)
private final class WifiAwareStream {
    private let connection: NWConnection

    private init(_ connection: NWConnection) {
        self.connection = connection
    }

    static func open(_ connection: NWConnection, timeoutMs: UInt64) throws -> WifiAwareStream {
        let semaphore = DispatchSemaphore(value: 0)
        let lock = NSLock()
        var failure: String?
        var waiting: String?
        var settled = false
        connection.stateUpdateHandler = { state in
            lock.lock()
            defer { lock.unlock() }
            guard !settled else { return }
            switch state {
            case .ready:
                settled = true
                semaphore.signal()
            case .failed(let error):
                failure = error.localizedDescription
                settled = true
                semaphore.signal()
            case .cancelled:
                failure = "connection cancelled"
                settled = true
                semaphore.signal()
            case .waiting(let error):
                waiting = error.localizedDescription
            default:
                break
            }
        }
        connection.start(queue: wifiAwareQueue)
        let timedOut = semaphore.wait(timeout: .now() + .milliseconds(Int(timeoutMs))) == .timedOut
        lock.lock()
        settled = true
        let reason = failure ?? (timedOut ? "connect timed out\(waiting.map { " (\($0))" } ?? "")" : nil)
        lock.unlock()
        if let reason = reason {
            connection.cancel()
            throw WifiAwareFailure(stage: .connect, message: reason)
        }
        return WifiAwareStream(connection)
    }

    var isReady: Bool {
        if case .ready = connection.state {
            return true
        }
        return false
    }

    func send(_ data: Data, timeoutMs: UInt64) throws {
        let semaphore = DispatchSemaphore(value: 0)
        var failure: String?
        connection.send(
            content: data,
            completion: .contentProcessed { error in
                failure = error?.localizedDescription
                semaphore.signal()
            }
        )
        if semaphore.wait(timeout: .now() + .milliseconds(Int(timeoutMs))) == .timedOut {
            connection.cancel()
            throw WifiAwareFailure(
                stage: .write, message: "write of \(data.count) B timed out after \(timeoutMs) ms")
        }
        if let failure = failure {
            throw WifiAwareFailure(stage: .write, message: failure)
        }
    }

    func readExactly(_ count: Int, timeoutMs: UInt64, stage: WifiAwareStage) throws -> Data {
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
                    failure = "connection closed"
                }
                chunk = data
                semaphore.signal()
            }
            if semaphore.wait(timeout: .now() + .milliseconds(Int(timeoutMs))) == .timedOut {
                connection.cancel()
                throw WifiAwareFailure(stage: stage, message: "read timed out after \(timeoutMs) ms")
            }
            if let failure = failure {
                throw WifiAwareFailure(stage: stage, message: failure)
            }
            guard let data = chunk, !data.isEmpty else {
                throw WifiAwareFailure(stage: stage, message: "connection closed")
            }
            collected.append(data)
        }
        return collected
    }

    func readFramedBytes() throws -> Data {
        let lenData = try readExactly(4, timeoutMs: wifiAwareAckTimeoutMs, stage: .read)
        let raw = lenData.withUnsafeBytes { $0.loadUnaligned(as: UInt32.self) }
        let length = UInt32(bigEndian: raw)
        guard length <= wifiAwareMaxFrameBytes else {
            throw WifiAwareFailure(stage: .read, message: "invalid frame length")
        }
        if length == 0 { return Data() }
        return try readExactly(Int(length), timeoutMs: wifiAwareWriteBudgetMs(Int(length)), stage: .read)
    }

    func readFramedString() throws -> String {
        let bytes = try readFramedBytes()
        guard let value = String(data: bytes, encoding: .utf8) else {
            throw WifiAwareFailure(stage: .read, message: "invalid UTF-8 in frame")
        }
        return value
    }

    func close() {
        connection.cancel()
    }
}

// --- framing --------------------------------------------------------------

private func wifiAwareMs(since start: DispatchTime) -> UInt64 {
    (DispatchTime.now().uptimeNanoseconds - start.uptimeNanoseconds) / 1_000_000
}

private func wifiAwareShort(_ id: String) -> String {
    String(id.prefix(8))
}

private func wifiAwareAppendString(_ value: String, to data: inout Data) {
    let bytes = Array(value.utf8)
    wifiAwareAppendUInt32(UInt32(bytes.count), to: &data)
    data.append(contentsOf: bytes)
}

private func wifiAwareAppendBytes(_ value: Data, to data: inout Data) {
    wifiAwareAppendUInt32(UInt32(value.count), to: &data)
    data.append(value)
}

private func wifiAwareAppendUInt32(_ value: UInt32, to data: inout Data) {
    var v = value.bigEndian
    withUnsafeBytes(of: &v) { bytes in
        data.append(contentsOf: bytes)
    }
}
