import Foundation

/// What a shell needs of the app's Rust runtime: its few calls, all in the
/// bytes the schema's typed layer writes and reads. `AmbossShellRuntime`
/// (module `AmbossShell`) is the native one; a test fakes it.
///
/// The calls whose order the runtime hears – `emit`, `save`, `background` –
/// are `nonisolated(nonsending)`: they run on the caller's actor, so they
/// reach the runtime before they first suspend, in the order the shell's
/// main actor calls them. A fake's plain `async` method satisfies them.
public protocol ShellTransport: Sendable {
    /// Reports the app's start, once: when the UI can take the start's work.
    func start() throws(ShellFailure)

    /// The app came back to the foreground.
    func resume() throws(ShellFailure)

    /// The app left the foreground: told as it happens, on the thread –
    /// the main actor – `resume` is called on, never after work, so
    /// whichever of the two was called last is how the app is. It ends
    /// nothing: an event emitted after it is received as before it. The
    /// shell emits what it has queued, then saves.
    func leave() throws(ShellFailure)

    /// Writes everything pending, after a leave: returns once it is
    /// written, with the changes of the events emitted before the call –
    /// the shell need not await their answers. A return told meanwhile
    /// stays the last word.
    nonisolated(nonsending) func save() async throws(ShellFailure)

    /// The leave and the save in one, of a shell not moved to the two
    /// calls: returns once everything pending is written. To be removed
    /// once no app calls it.
    nonisolated(nonsending) func background() async throws(ShellFailure)

    /// Emits `event` (an `EventMessage`), which the runtime receives –
    /// numbered before the call suspends if it is ordered; returns once its
    /// command's change was made.
    /// - Throws: `ShellFailure.refused` with the phrase to show where the
    ///   user acted, or another failure.
    nonisolated(nonsending) func emit(_ event: Data) async throws(ShellFailure)

    /// The view of `kind` (`ViewKind`'s value) with the bytes of its
    /// arguments: its bytes and their digest, or `nil` when they have the
    /// digest `held`.
    func pull(_ kind: UInt16, args: Data, held: ViewDigest?) async throws(ShellFailure) -> ViewBytes?

    /// The result's bytes of `query` (a `QueryMessage`), every time.
    func query(_ query: Data) async throws(ShellFailure) -> Data
}

/// What keeps a transport that is not moved to the two calls – a test's
/// fake with `background` – as it was, and lets one that is moved leave
/// `background` out. To be removed with it.
extension ShellTransport {
    public func leave() throws(ShellFailure) {}

    public nonisolated(nonsending) func save() async throws(ShellFailure) {
        try await background()
    }

    public nonisolated(nonsending) func background() async throws(ShellFailure) {
        throw .notMade(reason: "the transport has no `background`: the shell calls `leave`, then `save`")
    }
}

/// A view's bytes' digest (XXH3-128), as the runtime hands it: its first
/// eight bytes and its last eight, each read big-endian.
public struct ViewDigest: Hashable, Sendable {
    public let high: UInt64
    public let low: UInt64

    public init(high: UInt64, low: UInt64) {
        self.high = high
        self.low = low
    }

    /// The digest of its 16 bytes as the runtime writes them – an open's
    /// answer holds each view's so (`OpenedView.digest`); `nil` for any
    /// other count.
    public init?(bytes: some Collection<UInt8>) {
        guard bytes.count == 16 else { return nil }
        let (high, low) = bytes.enumerated().reduce(into: (UInt64(0), UInt64(0))) { halves, byte in
            if byte.offset < 8 {
                halves.0 = halves.0 << 8 | UInt64(byte.element)
            } else {
                halves.1 = halves.1 << 8 | UInt64(byte.element)
            }
        }
        self.init(high: high, low: low)
    }
}

/// A view's bytes a pull hands, and their digest, which the view keeps and
/// sends with its next pull.
public struct ViewBytes: Sendable {
    public let bytes: Data
    public let digest: ViewDigest

    public init(bytes: Data, digest: ViewDigest) {
        self.bytes = bytes
        self.digest = digest
    }
}

/// How a call to the runtime ended when it did not answer.
public enum ShellFailure: Error, Sendable, Equatable {
    /// An emitted event refused for a reason the user can answer: the
    /// `PhraseMessage` to show where the user acted.
    case refused(phrase: Data)
    /// The runtime refused the call: its `ErrorMessage`.
    case failed(error: Data)
    /// The call was not made – no runtime, an input missing, a panic in the
    /// runtime –, and why.
    case notMade(reason: String)
}
