import Foundation
import Network
import os

// Apple's peer-to-peer Wi-Fi (AWDL) through Network.framework: every
// iPhone has it, no Android does, and it needs no pairing — the direct
// wire between two iPhones. One sender to one receiver: each phone
// listens under its own id, a Bonjour service of that NAME and of the
// app's service type (Rust passes it; the app's Info.plist declares it)
// over `includePeerToPeer`; a send resolves the service named by the
// peer's id and writes to it on one TCP connection, kept while it stays
// ready.
//
// The frame:
//   [op=1][sender][recipient][fileName][data]  -> [ack]
// with big-endian u32-length-prefixed strings / blob. The receiver answers
// each frame with one byte — 1 taken, 0 not addressed to it — so a send
// that returns means the peer holds the file.

/// NSLog's arguments show as `<private>` in the device log; these traces
/// carry no personal data, so they go out public.
private func applePeerWifiLog(_ message: String) {
    os_log("%{public}@", message)
}

private let applePeerWifiQueue = DispatchQueue(label: "amboss.apple_peer_wifi.queue")
private let applePeerWifiOpSend: UInt8 = 1
/// Browsing for the peer's service and connecting to it, together.
private let applePeerWifiConnectTimeoutMs: UInt64 = 10_000
/// A write's floor; each megabyte of it adds a second.
private let applePeerWifiWriteFloorMs: UInt64 = 10_000
private let applePeerWifiAckTimeoutMs: UInt64 = 10_000
/// The listener stops this long after the last receive or send.
private let applePeerWifiIdleMs: UInt64 = 30_000
private let applePeerWifiIdleCheckMs: Int = 5_000
private let applePeerWifiMaxFrameBytes: UInt32 = 256 * 1024 * 1024

@_cdecl("amboss_apple_peer_wifi_is_available")
@available(iOS 13.0, *)
public func ambossApplePeerWifiIsAvailable(
    out: AmbossOut, outLength: AmbossOutLength, err: AmbossErr
) -> Int32 {
    return ambossAnswer(true, out, outLength, err)
}

/// Answers once the peer acknowledged the file.
@_cdecl("amboss_apple_peer_wifi_send_file")
@available(iOS 13.0, *)
public func ambossApplePeerWifiSendFile(
    serviceType: UnsafePointer<CChar>?,
    ownId: UnsafePointer<CChar>?,
    peerId: UnsafePointer<CChar>?,
    fileName: UnsafePointer<CChar>?,
    data: UnsafePointer<UInt8>?,
    dataLength: Int,
    out: AmbossOut, outLength: AmbossOutLength, err: AmbossErr
) -> Int32 {
    guard let serviceType = serviceType else {
        return ambossFail("Service type cannot be null", err)
    }
    guard let ownId = ownId, let peerId = peerId else {
        return ambossFail("Own and peer ID cannot be null", err)
    }
    guard let fileName = fileName else {
        return ambossFail("File name cannot be null", err)
    }
    guard let data = data else {
        return ambossFail("Data cannot be null", err)
    }
    let failure = ApplePeerWifiWire.shared.send(
        under: String(cString: serviceType),
        from: String(cString: ownId),
        to: String(cString: peerId),
        fileName: String(cString: fileName),
        data: Data(bytes: data, count: dataLength)
    )
    if let failure = failure {
        return ambossFail("Send failed: \(failure)", err)
    }
    return ambossAnswer(true, out, outLength, err)
}

/// Answers the file framed as `[sender][fileName][data]`; nothing when the
/// wait ran out.
@_cdecl("amboss_apple_peer_wifi_receive_file")
@available(iOS 13.0, *)
public func ambossApplePeerWifiReceiveFile(
    serviceType: UnsafePointer<CChar>?,
    ownId: UnsafePointer<CChar>?,
    timeoutMs: UInt64,
    out: AmbossOut, outLength: AmbossOutLength, err: AmbossErr
) -> Int32 {
    guard let serviceType = serviceType else {
        return ambossFail("Service type cannot be null", err)
    }
    guard let ownId = ownId else {
        return ambossFail("Own ID cannot be null", err)
    }
    guard
        let file = ApplePeerWifiWire.shared.receive(
            under: String(cString: serviceType), as: String(cString: ownId),
            timeoutMs: timeoutMs)
    else {
        return ambossNothing()
    }
    var encoded = Data()
    applePeerWifiAppendString(file.sender, to: &encoded)
    applePeerWifiAppendString(file.fileName, to: &encoded)
    applePeerWifiAppendBytes(file.data, to: &encoded)
    return ambossAnswer(encoded, out, outLength, err)
}

// --- the wire -------------------------------------------------------------

private struct ApplePeerWifiFile {
    let sender: String
    let fileName: String
    let data: Data
}

/// The phone's one listener with its inbox, and the connections it keeps
/// to the peers it sends to. Process-wide: the listener outlives a single
/// receive, so a file that comes before the app asks for it waits in
/// the inbox.
@available(iOS 13.0, *)
private final class ApplePeerWifiWire {
    static let shared = ApplePeerWifiWire()

    /// Guards everything below; a receive waits on it for the inbox.
    private let state = NSCondition()
    private var ownId: String?
    /// The Bonjour service type `listener` announces under.
    private var serviceType: String?
    private var listener: NWListener?
    private var inbound: [ObjectIdentifier: NWConnection] = [:]
    private var inbox: [ApplePeerWifiFile] = []
    private var outbound: [String: ApplePeerWifiStream] = [:]
    /// Receives waiting plus sends running: the idle stop waits for 0.
    private var busy = 0
    private var lastUse = DispatchTime.now()
    private var idleTimer: DispatchSourceTimer?
    /// One send at a time per phone: no two frames
    /// interleave on one connection, no two transfers share the air.
    private let sendLock = NSLock()

    func receive(under serviceType: String, as id: String, timeoutMs: UInt64) -> ApplePeerWifiFile? {
        state.lock()
        defer { state.unlock() }
        listenLocked(as: id, under: serviceType)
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

    /// Delivers `data` to the phone listening as `peer`; nil once it
    /// acknowledged the file, else the reason it did not.
    func send(
        under serviceType: String, from id: String, to peer: String, fileName: String, data: Data
    ) -> String? {
        sendLock.lock()
        defer { sendLock.unlock() }
        state.lock()
        listenLocked(as: id, under: serviceType)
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
        frame.append(applePeerWifiOpSend)
        applePeerWifiAppendString(id, to: &frame)
        applePeerWifiAppendString(peer, to: &frame)
        applePeerWifiAppendString(fileName, to: &frame)
        applePeerWifiAppendBytes(data, to: &frame)

        if let cached = cached {
            if cached.isReady {
                do {
                    try deliver(frame, fileName: fileName, size: data.count, to: peer, on: cached)
                    return nil
                } catch let failure as ApplePeerWifiFailure where failure.stage == .write {
                    // The kept link went (the peer's listener restarted, the
                    // link idled out): the frame never fully left, so one
                    // fresh connection carries it.
                    applePeerWifiLog(
                        "ApplePeerWifi: kept link to \(applePeerWifiShort(peer)) failed (\(failure.message)) — reconnecting"
                    )
                    dropOutbound(peer)
                } catch {
                    dropOutbound(peer)
                    applePeerWifiLog(
                        "ApplePeerWifi: send \(fileName) to \(applePeerWifiShort(peer)) failed: \(error.localizedDescription)"
                    )
                    return error.localizedDescription
                }
            } else {
                dropOutbound(peer)
            }
        }

        do {
            let stream = try connect(to: peer, under: serviceType)
            state.lock()
            outbound[peer] = stream
            state.unlock()
            try deliver(frame, fileName: fileName, size: data.count, to: peer, on: stream)
            return nil
        } catch {
            dropOutbound(peer)
            applePeerWifiLog(
                "ApplePeerWifi: send \(fileName) to \(applePeerWifiShort(peer)) failed: \(error.localizedDescription)"
            )
            return error.localizedDescription
        }
    }

    private func deliver(
        _ frame: Data, fileName: String, size: Int, to peer: String, on stream: ApplePeerWifiStream
    ) throws {
        let started = DispatchTime.now()
        try stream.send(frame, timeoutMs: applePeerWifiWriteBudgetMs(frame.count))
        let ack = try stream.readExactly(1, timeoutMs: applePeerWifiAckTimeoutMs, stage: .ack)
        guard ack.first == 1 else {
            throw ApplePeerWifiFailure(
                stage: .ack, message: "\(applePeerWifiShort(peer)) is not listening under its id")
        }
        applePeerWifiLog(
            "ApplePeerWifi: sent \(fileName) \(size) B to \(applePeerWifiShort(peer)) in \(applePeerWifiMs(since: started)) ms"
        )
    }

    /// Browses for the service named `peer` and connects to it, both
    /// within the connect timeout.
    private func connect(to peer: String, under serviceType: String) throws -> ApplePeerWifiStream {
        let started = DispatchTime.now()
        let endpoint = try resolve(
            peer, under: serviceType, timeoutMs: applePeerWifiConnectTimeoutMs)
        let resolvedMs = applePeerWifiMs(since: started)
        applePeerWifiLog("ApplePeerWifi: resolved \(applePeerWifiShort(peer)) in \(resolvedMs) ms")
        let remainingMs = max(applePeerWifiConnectTimeoutMs - min(resolvedMs, applePeerWifiConnectTimeoutMs), 1_000)
        let parameters = NWParameters.tcp
        parameters.includePeerToPeer = true
        let stream = try ApplePeerWifiStream.open(
            NWConnection(to: endpoint, using: parameters), timeoutMs: remainingMs)
        applePeerWifiLog(
            "ApplePeerWifi: connected to \(applePeerWifiShort(peer)) in \(applePeerWifiMs(since: started)) ms"
        )
        return stream
    }

    private func resolve(_ peer: String, under serviceType: String, timeoutMs: UInt64) throws
        -> NWEndpoint
    {
        let parameters = NWParameters()
        parameters.includePeerToPeer = true
        let browser = NWBrowser(
            for: .bonjour(type: serviceType, domain: nil), using: parameters)
        let semaphore = DispatchSemaphore(value: 0)
        let lock = NSLock()
        var found: NWEndpoint?
        var failure: String?
        browser.browseResultsChangedHandler = { results, _ in
            lock.lock()
            defer { lock.unlock() }
            guard found == nil else { return }
            for result in results {
                if case let .service(name, _, _, _) = result.endpoint, name == peer {
                    found = result.endpoint
                    semaphore.signal()
                    return
                }
            }
        }
        browser.stateUpdateHandler = { state in
            lock.lock()
            defer { lock.unlock() }
            switch state {
            case .failed(let error):
                if found == nil && failure == nil {
                    failure = "browse failed: \(error.localizedDescription)"
                    semaphore.signal()
                }
            case .waiting(let error):
                // Local network access denied lands here: kept as the
                // reason should the browse run out.
                failure = failure ?? "browse waiting: \(error.localizedDescription)"
            default:
                break
            }
        }
        browser.start(queue: applePeerWifiQueue)
        defer { browser.cancel() }
        _ = semaphore.wait(timeout: .now() + .milliseconds(Int(timeoutMs)))
        lock.lock()
        defer { lock.unlock() }
        if let found = found {
            return found
        }
        throw ApplePeerWifiFailure(
            stage: .connect,
            message: failure
                ?? "no service \(applePeerWifiShort(peer)) within \(timeoutMs) ms")
    }

    private func dropOutbound(_ peer: String) {
        state.lock()
        let stream = outbound.removeValue(forKey: peer)
        state.unlock()
        stream?.close()
    }

    /// Under `state`: listens as `id` under `serviceType` — a listener that
    /// failed or one for another id or service type is replaced.
    private func listenLocked(as id: String, under serviceType: String) {
        if ownId == id, self.serviceType == serviceType, listener != nil {
            return
        }
        stopLocked()
        ownId = id
        self.serviceType = serviceType
        lastUse = DispatchTime.now()
        let parameters = NWParameters.tcp
        parameters.includePeerToPeer = true
        do {
            let listener = try NWListener(using: parameters)
            listener.service = NWListener.Service(name: id, type: serviceType)
            listener.stateUpdateHandler = { [weak self, weak listener] state in
                guard let self = self, let listener = listener else { return }
                self.listenerChanged(listener, to: state, as: id)
            }
            // Bonjour renames a service whose name is taken; a peer then
            // finds nobody under our id.
            listener.serviceRegistrationUpdateHandler = { change in
                if case let .add(endpoint) = change, case let .service(name, _, _, _) = endpoint,
                    name != id
                {
                    applePeerWifiLog(
                        "ApplePeerWifi: registered as \(applePeerWifiShort(name)), not \(applePeerWifiShort(id)) — the name was taken"
                    )
                }
            }
            listener.newConnectionHandler = { [weak self] connection in
                self?.accept(connection, as: id)
            }
            listener.start(queue: applePeerWifiQueue)
            self.listener = listener
        } catch {
            applePeerWifiLog(
                "ApplePeerWifi: no listener as \(applePeerWifiShort(id)): \(error.localizedDescription)")
        }
        startIdleTimerLocked()
    }

    private func listenerChanged(_ changed: NWListener, to state: NWListener.State, as id: String) {
        switch state {
        case .ready:
            let port = changed.port.map { "\($0.rawValue)" } ?? "?"
            applePeerWifiLog("ApplePeerWifi: listening as \(applePeerWifiShort(id)) on port \(port)")
        case .failed(let error):
            applePeerWifiLog(
                "ApplePeerWifi: listener as \(applePeerWifiShort(id)) failed: \(error.localizedDescription)")
            self.state.lock()
            if listener === changed {
                // The next receive or send starts a new one.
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
            applePeerWifiLog("ApplePeerWifi: stopped listening as \(applePeerWifiShort(ownId))")
        }
        listener?.cancel()
        listener = nil
        inbound.values.forEach { $0.cancel() }
        inbound = [:]
        outbound.values.forEach { $0.close() }
        outbound = [:]
        inbox = []
        ownId = nil
        serviceType = nil
        idleTimer?.cancel()
        idleTimer = nil
    }

    private func startIdleTimerLocked() {
        guard idleTimer == nil else { return }
        let timer = DispatchSource.makeTimerSource(queue: applePeerWifiQueue)
        timer.schedule(
            deadline: .now() + .milliseconds(applePeerWifiIdleCheckMs),
            repeating: .milliseconds(applePeerWifiIdleCheckMs))
        timer.setEventHandler { [weak self] in
            self?.stopIfIdle()
        }
        timer.resume()
        idleTimer = timer
    }

    private func stopIfIdle() {
        state.lock()
        defer { state.unlock() }
        if busy == 0 && applePeerWifiMs(since: lastUse) >= applePeerWifiIdleMs {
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
        // Blocking reads, off the queue the connection's callbacks run on.
        DispatchQueue.global(qos: .userInitiated).async { [weak self] in
            self?.serve(connection, as: id)
        }
    }

    /// Reads frames off one incoming connection until it ends, each into
    /// the inbox, each acknowledged.
    private func serve(_ connection: NWConnection, as id: String) {
        defer {
            state.lock()
            inbound.removeValue(forKey: ObjectIdentifier(connection))
            state.unlock()
            connection.cancel()
        }
        let stream: ApplePeerWifiStream
        do {
            stream = try ApplePeerWifiStream.open(connection, timeoutMs: applePeerWifiConnectTimeoutMs)
        } catch {
            applePeerWifiLog("ApplePeerWifi: incoming link failed: \(error.localizedDescription)")
            return
        }
        var from = "?"
        while true {
            do {
                // A kept link waits for its next frame as long as the
                // listener lives; the idle stop ends it.
                let op = try stream.readExactly(1, timeoutMs: 2 * applePeerWifiIdleMs, stage: .read)
                guard op.first == applePeerWifiOpSend else {
                    throw ApplePeerWifiFailure(stage: .read, message: "unknown op \(op.first ?? 0)")
                }
                let started = DispatchTime.now()
                let sender = try stream.readFramedString()
                from = applePeerWifiShort(sender)
                let recipient = try stream.readFramedString()
                let fileName = try stream.readFramedString()
                let data = try stream.readFramedBytes()
                let taken = take(
                    ApplePeerWifiFile(sender: sender, fileName: fileName, data: data),
                    addressedTo: recipient, as: id)
                if taken {
                    applePeerWifiLog(
                        "ApplePeerWifi: received \(fileName) \(data.count) B from \(from) in \(applePeerWifiMs(since: started)) ms"
                    )
                } else {
                    applePeerWifiLog(
                        "ApplePeerWifi: refused \(fileName) from \(from) — addressed to \(applePeerWifiShort(recipient)), listening as \(applePeerWifiShort(id))"
                    )
                }
                try stream.send(Data([taken ? 1 : 0]), timeoutMs: applePeerWifiAckTimeoutMs)
            } catch {
                applePeerWifiLog(
                    "ApplePeerWifi: link from \(from) ended: \(error.localizedDescription)")
                return
            }
        }
    }

    private func take(_ file: ApplePeerWifiFile, addressedTo recipient: String, as id: String) -> Bool {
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

private enum ApplePeerWifiStage {
    case connect
    case write
    case ack
    case read
}

private struct ApplePeerWifiFailure: Error, LocalizedError {
    let stage: ApplePeerWifiStage
    let message: String
    var errorDescription: String? { message }
}

/// A write's budget: the floor plus a second per megabyte.
private func applePeerWifiWriteBudgetMs(_ bytes: Int) -> UInt64 {
    applePeerWifiWriteFloorMs + UInt64(bytes / 1_000)
}

/// Blocking reads and writes on one `NWConnection`; its callbacks run on
/// `applePeerWifiQueue`, so these never run there.
@available(iOS 13.0, *)
private final class ApplePeerWifiStream {
    private let connection: NWConnection

    private init(_ connection: NWConnection) {
        self.connection = connection
    }

    /// Starts `connection` and waits until it is ready.
    static func open(_ connection: NWConnection, timeoutMs: UInt64) throws -> ApplePeerWifiStream {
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
        connection.start(queue: applePeerWifiQueue)
        let timedOut = semaphore.wait(timeout: .now() + .milliseconds(Int(timeoutMs))) == .timedOut
        lock.lock()
        settled = true
        let reason = failure ?? (timedOut ? "connect timed out\(waiting.map { " (\($0))" } ?? "")" : nil)
        lock.unlock()
        if let reason = reason {
            connection.cancel()
            throw ApplePeerWifiFailure(stage: .connect, message: reason)
        }
        return ApplePeerWifiStream(connection)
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
            throw ApplePeerWifiFailure(
                stage: .write, message: "write of \(data.count) B timed out after \(timeoutMs) ms")
        }
        if let failure = failure {
            throw ApplePeerWifiFailure(stage: .write, message: failure)
        }
    }

    func readExactly(_ count: Int, timeoutMs: UInt64, stage: ApplePeerWifiStage) throws -> Data {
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
                throw ApplePeerWifiFailure(stage: stage, message: "read timed out after \(timeoutMs) ms")
            }
            if let failure = failure {
                throw ApplePeerWifiFailure(stage: stage, message: failure)
            }
            guard let data = chunk, !data.isEmpty else {
                throw ApplePeerWifiFailure(stage: stage, message: "connection closed")
            }
            collected.append(data)
        }
        return collected
    }

    /// One length-prefixed blob; the wait grows with its length like a
    /// write's.
    func readFramedBytes() throws -> Data {
        let lenData = try readExactly(4, timeoutMs: applePeerWifiAckTimeoutMs, stage: .read)
        // Unaligned: the bytes come straight off the wire, and an aligned
        // load of them traps.
        let raw = lenData.withUnsafeBytes { $0.loadUnaligned(as: UInt32.self) }
        let length = UInt32(bigEndian: raw)
        // A length beyond any frame we send is a broken stream, not a
        // buffer to allocate.
        guard length <= applePeerWifiMaxFrameBytes else {
            throw ApplePeerWifiFailure(stage: .read, message: "invalid frame length")
        }
        if length == 0 { return Data() }
        return try readExactly(
            Int(length), timeoutMs: applePeerWifiWriteBudgetMs(Int(length)), stage: .read)
    }

    func readFramedString() throws -> String {
        let bytes = try readFramedBytes()
        guard let value = String(data: bytes, encoding: .utf8) else {
            throw ApplePeerWifiFailure(stage: .read, message: "invalid UTF-8 in frame")
        }
        return value
    }

    func close() {
        connection.cancel()
    }
}

// --- framing helpers ------------------------------------------------------

private func applePeerWifiMs(since start: DispatchTime) -> UInt64 {
    (DispatchTime.now().uptimeNanoseconds - start.uptimeNanoseconds) / 1_000_000
}

private func applePeerWifiShort(_ id: String) -> String {
    String(id.prefix(8))
}

private func applePeerWifiAppendString(_ value: String, to data: inout Data) {
    let bytes = Array(value.utf8)
    applePeerWifiAppendUInt32(UInt32(bytes.count), to: &data)
    data.append(contentsOf: bytes)
}

private func applePeerWifiAppendBytes(_ value: Data, to data: inout Data) {
    applePeerWifiAppendUInt32(UInt32(value.count), to: &data)
    data.append(value)
}

private func applePeerWifiAppendUInt32(_ value: UInt32, to data: inout Data) {
    var v = value.bigEndian
    withUnsafeBytes(of: &v) { bytes in
        data.append(contentsOf: bytes)
    }
}
