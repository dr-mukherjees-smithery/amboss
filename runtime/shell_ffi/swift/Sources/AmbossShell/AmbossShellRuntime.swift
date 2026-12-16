import AmbossShellFFI
@_exported import AmbossViews
import Foundation

/// The app's Rust runtime through amboss_shell_ffi's C ABI, which the app's
/// Rust library exports (`amboss_shell_ffi::export_shell!`). No call blocks
/// its caller: the work runs on the runtime's threads and answers through a
/// callback that resumes the call. Bytes the runtime hands become `Data`
/// without a copy, given back to the runtime when the `Data` is freed. Two
/// calls answer as they return, without a runtime: a shell function's
/// (`call`) and setting the state aside (`setAside`).
public final class AmbossShellRuntime: ShellTransport, @unchecked Sendable {
    // `@unchecked`: the handle is the only state, set once, and the runtime
    // behind it takes every call from any thread (amboss_shell.h).
    private let shell: OpaquePointer

    // The open's callback makes it, on the open's thread.
    fileprivate init(_ shell: OpaquePointer) {
        self.shell = shell
    }

    deinit {
        amboss_shell_free(shell)
    }

    /// Opens the app with `message` – the bytes of its `OpenMessage`, which
    /// the typed layer's `ShellOpen.message(open:)` writes: the database's
    /// path (created when missing) and what else the app's start needs –,
    /// on a thread of the runtime's, naming in `views` the views to show
    /// first – the bytes of an `OpenViews`, which `ShellOpen.views(views:)`
    /// writes; none for no views. Either end of the open hands its answer,
    /// an `OpenAnswer` the typed layer reads: the app's constants, and the
    /// views named – each one's bytes and their digest, where its
    /// `PulledView` starts (`init(_:_:digest:…)`) – or the error the open
    /// failed with. Listen before the first call that does work (`start`,
    /// `emit`, `resume`, `leave`, `save`): then no stale notice after the
    /// answer's views is missed.
    /// - Throws: `ShellFailure.notMade` with the reason when the open was
    ///   not made at all.
    public static func open(message: Data, views: Data = Data()) async throws(ShellFailure)
        -> ShellOpening
    {
        let opened: Result<ShellOpening, ShellFailure> = await withCheckedContinuation {
            continuation in
            let context = Unmanaged.passRetained(Opening(continuation)).toOpaque()
            message.withUnsafeBytes { message in
                views.withUnsafeBytes { views in
                    amboss_shell_open(
                        message.bytes, message.count, views.bytes, views.count, context, onOpened)
                }
            }
        }
        return try opened.get()
    }

    /// The bytes a shell function's result is taken in without the runtime
    /// handing them: as many as `withUnsafeTemporaryAllocation` keeps on the
    /// stack. A larger result is handed and copied.
    private static let callBuffer = 1024

    /// Calls the shell function of `kind` (`ShellFnKind`'s value; the app's
    /// `#[amboss::shell_fn]`s) with the bytes of its arguments and returns
    /// the bytes of its result – on the calling thread, as the call returns:
    /// a pure function of the core, which needs no open runtime and may be
    /// called once per frame. What the typed layer's `ShellFns` is made
    /// over: `ShellFns(call: AmbossShellRuntime.call)`.
    /// - Throws: `ShellFailure.failed` with the `ErrorMessage` – an argument
    ///   refused, the function's own error –, or `notMade` with the reason.
    public static func call(_ kind: UInt16, _ args: [UInt8]) throws(ShellFailure) -> [UInt8] {
        let called: Result<[UInt8], ShellFailure> = withUnsafeTemporaryAllocation(
            of: UInt8.self, capacity: callBuffer
        ) { buffer in
            var out = AmbossHandedBytes()
            let status = args.withUnsafeBufferPointer { args in
                amboss_shell_call(kind, args.baseAddress, args.count, buffer.baseAddress, buffer.count, &out)
            }
            // In `buffer` (no token) or handed: copied either way, then given back.
            defer { amboss_shell_bytes_free(out.token) }
            let bytes = UnsafeBufferPointer(start: out.ptr, count: out.ptr == nil ? 0 : out.len)
            return status == AMBOSS_SHELL_ANSWERED
                ? .success(Array(bytes)) : .failure(failure(status, Data(buffer: bytes)))
        }
        return try called.get()
    }

    /// Sets the app's state at `dbPath` – the open message's path – aside at
    /// `at` (the shell's clock; now unless given): the database and the
    /// files beside it are renamed to `<name>.set-aside-<UTC time>`, nothing
    /// deleted, nothing overwritten, so the next open there starts empty
    /// and the old state stays whole. On the calling thread, no runtime:
    /// after an open that failed, before the next open. Returns the
    /// set-aside database's path.
    /// - Throws: `NotSetAside` with its kind and the text – no state at the
    ///   path, every name taken, a rename refused (the renames before it
    ///   undone), the call not made.
    public static func setAside(dbPath: String, at: Date = Date()) throws(NotSetAside) -> String {
        guard let atMs = Int64(exactly: (at.timeIntervalSince1970 * 1000).rounded(.down)) else {
            throw NotSetAside(kind: .notMade, reason: "the time \(at) is out of range")
        }
        var out = AmbossHandedBytes()
        let path = Array(dbPath.utf8)
        let status = path.withUnsafeBufferPointer { path in
            amboss_shell_set_aside(path.baseAddress, path.count, atMs, &out)
        }
        defer { amboss_shell_bytes_free(out.token) }
        let text = String(
            decoding: UnsafeBufferPointer(start: out.ptr, count: out.ptr == nil ? 0 : out.len),
            as: UTF8.self)
        guard status == AMBOSS_SHELL_ANSWERED else {
            throw NotSetAside(kind: NotSetAside.Kind(status: status), reason: text)
        }
        return text
    }

    /// Asks for the app's state at `dbPath` – the open message's path – to
    /// be deleted at the next open: a marker beside the database, which the
    /// app's open hands the store's deletion before its store opens. The
    /// runtime that is open goes on as it is – an app's "Delete all data"
    /// where it cannot be closed in the process. On the calling thread, no
    /// runtime.
    /// - Throws: `ShellFailure.notMade` with the reason – a blank path, a
    ///   marker not written.
    public static func deleteAtNextOpen(dbPath: String) throws(ShellFailure) {
        var out = AmbossHandedBytes()
        let path = Array(dbPath.utf8)
        let status = path.withUnsafeBufferPointer { path in
            amboss_shell_delete_at_next_open(path.baseAddress, path.count, &out)
        }
        defer { amboss_shell_bytes_free(out.token) }
        guard status == AMBOSS_SHELL_ANSWERED else {
            throw .notMade(
                reason: String(
                    decoding: UnsafeBufferPointer(start: out.ptr, count: out.ptr == nil ? 0 : out.len),
                    as: UTF8.self))
        }
    }

    /// The runtime's notices from now on: a view kind per stale view of each
    /// step, and the failures no domain code handled. A second call ends the
    /// first one's streams; so does the runtime's end.
    public func listen() throws(ShellFailure) -> ShellNotices {
        let (stale, staleIn) = AsyncStream<UInt16>.makeStream()
        let (unhandled, unhandledIn) = AsyncStream<String>.makeStream()
        // Released by `onRelease` only: the C ABI calls it once for every
        // listen, a refused one too.
        let context = Unmanaged.passRetained(Listening(stale: staleIn, unhandled: unhandledIn)).toOpaque()
        var error = AmbossHandedBytes()
        let status = amboss_shell_listen(shell, context, onStale, onUnhandled, onRelease, &error)
        try ended(status, error)
        return ShellNotices(stale: stale, unhandled: unhandled)
    }

    public func start() throws(ShellFailure) {
        var error = AmbossHandedBytes()
        try ended(amboss_shell_start(shell, &error), error)
    }

    public func resume() throws(ShellFailure) {
        var error = AmbossHandedBytes()
        try ended(amboss_shell_resume(shell, &error), error)
    }

    public func leave() throws(ShellFailure) {
        var error = AmbossHandedBytes()
        try ended(amboss_shell_leave(shell, &error), error)
    }

    public nonisolated(nonsending) func save() async throws(ShellFailure) {
        let shell = shell
        _ = try await answer { context in amboss_shell_save(shell, context, onDone) }.get()
    }

    public nonisolated(nonsending) func background() async throws(ShellFailure) {
        let shell = shell
        _ = try await answer { context in amboss_shell_background(shell, context, onDone) }.get()
    }

    public nonisolated(nonsending) func emit(_ event: Data) async throws(ShellFailure) {
        let shell = shell
        _ = try await answer { context in
            event.withUnsafeBytes { event in
                amboss_shell_emit(shell, event.bytes, event.count, context, onDone)
            }
        }.get()
    }

    public func pull(_ kind: UInt16, args: Data, held: ViewDigest?) async throws(ShellFailure) -> ViewBytes? {
        let shell = shell
        let pulled: Result<ViewBytes?, ShellFailure> = await withCheckedContinuation { continuation in
            let context = Unmanaged.passRetained(Pulling(continuation)).toOpaque()
            args.withUnsafeBytes { args in
                amboss_shell_pull(
                    shell, kind, args.bytes, args.count, held != nil, held?.high ?? 0, held?.low ?? 0,
                    context, onPulled)
            }
        }
        return try pulled.get()
    }

    public func query(_ query: Data) async throws(ShellFailure) -> Data {
        let shell = shell
        let answered = try await answer { context in
            query.withUnsafeBytes { query in
                amboss_shell_query(shell, query.bytes, query.count, context, onDone)
            }
        }.get()
        return answered ?? Data()
    }

    /// A call answered through `onDone`, made on the caller's thread before
    /// this suspends.
    private nonisolated(nonsending) func answer(
        _ call: (UnsafeMutableRawPointer) -> Void
    ) async -> Result<Data?, ShellFailure> {
        await withCheckedContinuation { continuation in
            call(Unmanaged.passRetained(Answering(continuation)).toOpaque())
        }
    }
}

/// How an open ended (`AmbossShellRuntime.open(message:views:)`): either
/// way with the bytes of its answer, an `OpenAnswer` – the app's constants
/// beside the outcome.
public enum ShellOpening: Sendable {
    /// The app is open: its runtime, and the answer with the views named,
    /// each one's bytes and their digest.
    case opened(AmbossShellRuntime, answer: Data)
    /// The app is not open: the answer with the error and its text.
    case failed(answer: Data)

    /// The open's answer, either way.
    public var answer: Data {
        switch self {
        case .opened(_, let answer), .failed(let answer): answer
        }
    }
}

/// The runtime's notices, as `AmbossShellRuntime.listen()` hands them.
public struct ShellNotices: Sendable {
    /// The kinds (`ViewKind`'s values) of the views each step made stale,
    /// one element per kind.
    public let stale: AsyncStream<UInt16>
    /// Failures no domain code handled: a bug to fix with a failure path.
    public let unhandled: AsyncStream<String>
}

// MARK: The callbacks' contexts, each retained for its call and taken back
// by its callback, once.

private final class Opening: Sendable {
    let continuation: CheckedContinuation<Result<ShellOpening, ShellFailure>, Never>
    init(_ continuation: CheckedContinuation<Result<ShellOpening, ShellFailure>, Never>) {
        self.continuation = continuation
    }
}

private final class Answering: Sendable {
    let continuation: CheckedContinuation<Result<Data?, ShellFailure>, Never>
    init(_ continuation: CheckedContinuation<Result<Data?, ShellFailure>, Never>) {
        self.continuation = continuation
    }
}

private final class Pulling: Sendable {
    let continuation: CheckedContinuation<Result<ViewBytes?, ShellFailure>, Never>
    init(_ continuation: CheckedContinuation<Result<ViewBytes?, ShellFailure>, Never>) {
        self.continuation = continuation
    }
}

private final class Listening: Sendable {
    let stale: AsyncStream<UInt16>.Continuation
    let unhandled: AsyncStream<String>.Continuation
    init(stale: AsyncStream<UInt16>.Continuation, unhandled: AsyncStream<String>.Continuation) {
        self.stale = stale
        self.unhandled = unhandled
    }
}

private func taken<T: AnyObject>(_ context: UnsafeMutableRawPointer?, as _: T.Type) -> T? {
    context.map { Unmanaged<T>.fromOpaque($0).takeRetainedValue() }
}

private func borrowed<T: AnyObject>(_ context: UnsafeMutableRawPointer?, as _: T.Type) -> T? {
    context.map { Unmanaged<T>.fromOpaque($0).takeUnretainedValue() }
}

private let onOpened: AmbossShellOpened = { context, status, shell, bytes, length, token in
    let data = handedData(bytes, length, token)
    let opened: Result<ShellOpening, ShellFailure> =
        switch (status, shell) {
        case (AMBOSS_SHELL_ANSWERED, let shell?): .success(.opened(AmbossShellRuntime(shell), answer: data))
        case (AMBOSS_SHELL_FAILED, nil): .success(.failed(answer: data))
        default: .failure(failure(status, data))
        }
    taken(context, as: Opening.self)?.continuation.resume(returning: opened)
}

private let onDone: AmbossShellDone = { context, status, bytes, length, token in
    let data = handedData(bytes, length, token)
    let answered: Result<Data?, ShellFailure> =
        status == AMBOSS_SHELL_ANSWERED ? .success(token == nil ? nil : data) : .failure(failure(status, data))
    taken(context, as: Answering.self)?.continuation.resume(returning: answered)
}

private let onPulled: AmbossShellPulled = { context, status, bytes, length, token, high, low in
    let data = handedData(bytes, length, token)
    let pulled: Result<ViewBytes?, ShellFailure> =
        switch status {
        case AMBOSS_SHELL_ANSWERED: .success(ViewBytes(bytes: data, digest: ViewDigest(high: high, low: low)))
        case AMBOSS_SHELL_UNCHANGED: .success(nil)
        default: .failure(failure(status, data))
        }
    taken(context, as: Pulling.self)?.continuation.resume(returning: pulled)
}

private let onStale: AmbossShellStale = { context, kind in
    borrowed(context, as: Listening.self)?.stale.yield(kind)
}

private let onUnhandled: AmbossShellUnhandled = { context, message, length, token in
    let message = String(decoding: handedData(message, length, token), as: UTF8.self)
    borrowed(context, as: Listening.self)?.unhandled.yield(message)
}

private let onRelease: AmbossShellRelease = { context in
    guard let listening = taken(context, as: Listening.self) else { return }
    listening.stale.finish()
    listening.unhandled.finish()
}

/// Why the app's state was not set aside (`AmbossShellRuntime.setAside`):
/// its kind, which a start-failed screen tells and offers by, and the text
/// to show and to copy for a report.
public struct NotSetAside: Error, Sendable, Equatable {
    /// The kinds, each a status of `amboss_shell_set_aside`.
    public enum Kind: Sendable, Equatable {
        /// No state lies at the path, nor beside it: nothing to set aside –
        /// the next open there starts empty all the same.
        case noState
        /// Every name to set the state aside under is taken.
        case noFreeName
        /// The file system refused a rename: the renames before it were
        /// undone, the state lies where it lay – but the files the text
        /// names.
        case notRenamed
        /// The call was not made: a path that is no UTF-8 or blank, a time
        /// out of range, a panic.
        case notMade

        /// The kind `amboss_shell_set_aside`'s status names; any other
        /// status than its three is a call not made.
        init(status: Int32) {
            switch status {
            case AMBOSS_SHELL_NO_STATE: self = .noState
            case AMBOSS_SHELL_NO_FREE_NAME: self = .noFreeName
            case AMBOSS_SHELL_NOT_RENAMED: self = .notRenamed
            default: self = .notMade
            }
        }
    }

    public let kind: Kind
    public let reason: String

    public init(kind: Kind, reason: String) {
        self.kind = kind
        self.reason = reason
    }
}

/// Bytes the runtime handed, as `Data` over them – no copy – that gives
/// their token back when it is freed.
private func handedData(
    _ bytes: UnsafePointer<UInt8>?, _ length: Int, _ token: UnsafeMutableRawPointer?
) -> Data {
    guard let token else { return Data() }
    guard let bytes, length > 0 else {
        amboss_shell_bytes_free(token)
        return Data()
    }
    let handed = Token(token)
    return Data(
        bytesNoCopy: UnsafeMutableRawPointer(mutating: bytes), count: length,
        deallocator: .custom { _, _ in handed.free() })
}

/// A token, given back once its `Data` is freed – on whichever thread that is.
private struct Token: @unchecked Sendable {
    // `@unchecked`: amboss_shell_bytes_free takes a token on any thread.
    let token: UnsafeMutableRawPointer
    init(_ token: UnsafeMutableRawPointer) { self.token = token }
    func free() { amboss_shell_bytes_free(token) }
}

/// The failure a status other than ANSWERED (or UNCHANGED) names.
private func failure(_ status: Int32, _ bytes: Data) -> ShellFailure {
    switch status {
    case AMBOSS_SHELL_REFUSED: .refused(phrase: bytes)
    case AMBOSS_SHELL_FAILED: .failed(error: bytes)
    case AMBOSS_SHELL_NOT_MADE: .notMade(reason: String(decoding: bytes, as: UTF8.self))
    default: .notMade(reason: "the runtime answered status \(status)")
    }
}

/// A synchronous call's end: nothing, or its failure from `error`.
private func ended(_ status: Int32, _ error: AmbossHandedBytes) throws(ShellFailure) {
    guard status == AMBOSS_SHELL_ANSWERED else {
        throw failure(status, handedData(error.ptr, error.len, error.token))
    }
}

extension UnsafeRawBufferPointer {
    /// The buffer's bytes as the C ABI takes them.
    fileprivate var bytes: UnsafePointer<UInt8>? {
        baseAddress?.assumingMemoryBound(to: UInt8.self)
    }
}
