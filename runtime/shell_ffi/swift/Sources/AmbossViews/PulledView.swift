import Foundation
import Observation
import os

/// One pull of a view: the digest held (none before the first pull
/// lands), answered with the view's bytes, or `nil` when they have that
/// digest.
public typealias PullView = @concurrent @Sendable (ViewDigest?) async throws -> ViewBytes?

/// One view of the core, as the shell last pulled it – Dart's `PulledView`
/// in Swift. A stale notice marks it dirty and it pulls, off the main
/// actor; a notice during a pull makes exactly one more pull follow. The
/// pull sends the digest of the bytes the view holds: the core hands
/// nothing when they did not change, and the value stays. A failed pull
/// keeps the value and waits for the next notice. The value is only ever
/// what was pulled, read by `read` from the view's bytes, off the main
/// actor too.
///
/// Read `value` in a body; after a command, `current()` or `first(where:)`.
/// A view named at the open starts from the bytes the open's answer holds
/// (`digest:`), and pulls first at the first stale notice.
@Observable
@MainActor
public final class PulledView<Value: Sendable> {
    /// The last pulled view.
    public private(set) var value: Value
    @ObservationIgnored private let name: String
    @ObservationIgnored private let pull: PullView
    @ObservationIgnored private let read: @Sendable (Data) throws -> Value
    @ObservationIgnored private var digest: ViewDigest?
    @ObservationIgnored private var dirty = true
    @ObservationIgnored private var pulling: Task<Void, Never>?
    @ObservationIgnored private var waiters: [Waiter] = []

    /// `initial` until the first pull lands. With `digest` – the digest of
    /// the bytes `initial` was read from, as the open's answer hands a view
    /// named at the open – the view starts from them: it is not stale, and
    /// pulls at the first stale notice, sending that digest.
    public init(
        _ name: String, _ initial: Value, digest: ViewDigest? = nil, pull: @escaping PullView,
        read: @escaping @Sendable (Data) throws -> Value
    ) {
        self.name = name
        self.value = initial
        self.digest = digest
        self.dirty = digest == nil
        self.pull = pull
        self.read = read
    }

    /// The view of `kind` with the bytes of its arguments, pulled through
    /// `transport`.
    public convenience init(
        _ name: String, _ initial: Value, digest: ViewDigest? = nil, kind: UInt16, args: Data = Data(),
        transport: some ShellTransport, read: @escaping @Sendable (Data) throws -> Value
    ) {
        self.init(
            name, initial, digest: digest,
            pull: { held in try await transport.pull(kind, args: args, held: held) }, read: read)
    }

    /// A step made this view stale.
    public func markDirty() {
        dirty = true
        refresh()
    }

    /// The view, pulled first while it is stale or a pull is running.
    @discardableResult
    public func current() async -> Value {
        if dirty || pulling != nil { await refresh().value }
        return value
    }

    /// The view once it holds a value `wanted` takes: as pulled now, or the
    /// first such value a later pull lands.
    public func first(where wanted: @escaping (Value) -> Bool) async -> Value {
        let now = await current()
        if wanted(now) { return now }
        return await withCheckedContinuation { waiters.append(Waiter(wanted: wanted, resume: $0)) }
    }

    @discardableResult
    private func refresh() -> Task<Void, Never> {
        if let pulling { return pulling }
        let task = Task { await pullWhileDirty() }
        pulling = task
        return task
    }

    private func pullWhileDirty() async {
        defer { pulling = nil }
        do {
            while dirty {
                dirty = false
                if let pulled = try await Self.pulled(pull, read, digest) {
                    assign(pulled.value, pulled.digest)
                }
            }
        } catch {
            // The next stale notice pulls again.
            dirty = true
            Logger(subsystem: "amboss", category: "views")
                .error("pulling the \(self.name, privacy: .public) view failed: \(error)")
        }
    }

    /// One pull, its bytes read: off the main actor.
    @concurrent
    private nonisolated static func pulled(
        _ pull: PullView, _ read: @Sendable (Data) throws -> Value, _ held: ViewDigest?
    ) async throws -> (value: Value, digest: ViewDigest)? {
        guard let pulled = try await pull(held) else { return nil }
        return (try read(pulled.bytes), pulled.digest)
    }

    private func assign(_ new: Value, _ newDigest: ViewDigest) {
        value = new
        digest = newDigest
        let ready = waiters.filter { $0.wanted(new) }
        waiters.removeAll { $0.wanted(new) }
        for waiter in ready { waiter.resume.resume(returning: new) }
    }

    private struct Waiter {
        let wanted: (Value) -> Bool
        let resume: CheckedContinuation<Value, Never>
    }
}
