import Foundation
import Testing

@testable import AmbossViews

/// A view of the core as the shell pulls it, over a fake transport: the
/// semantics of Dart's `PulledView`.
@MainActor
struct PulledViewTests {
    // Scenario: notices while a pull runs make exactly one more pull
    // follow, which brings the newest value.
    @Test func noticesDuringAPullMakeOneMorePull() async {
        let source = Source(holdFirstPull: true)
        let view = PulledView("count", 0, pull: { held in await source.pull(held) }, read: Self.number)

        view.markDirty()
        await source.firstPullRuns()
        view.markDirty()
        view.markDirty()
        await source.letTheFirstPullFinish()
        let pulled = await view.current()

        #expect(await source.pulls == 2)
        #expect(pulled == 2)
    }

    // Scenario: each pull sends the digest of the bytes the view holds –
    // none before the first lands –; a pull answered "unchanged" keeps the
    // value and the digest.
    @Test func aPullSendsTheDigestHeldAndUnchangedKeepsTheValue() async {
        let source = Source()
        let view = PulledView("count", 0, pull: { held in await source.pull(held) }, read: Self.number)

        #expect(await view.current() == 1)
        await source.answerUnchanged()
        view.markDirty()
        #expect(await view.current() == 1)
        view.markDirty()
        #expect(await view.current() == 3)

        let digest = { (pull: Int) in ViewDigest(high: UInt64(pull), low: 0) }
        #expect(await source.held == [nil, digest(1), digest(1)])
    }

    // Scenario: a failed pull keeps the value; the view pulls again at the
    // next notice.
    @Test func aFailedPullKeepsTheValueUntilTheNextNotice() async {
        let source = Source()
        let view = PulledView("count", 0, pull: { held in try await source.pullOrFail(held) }, read: Self.number)

        #expect(await view.current() == 1)
        await source.failNext()
        view.markDirty()
        #expect(await view.current() == 1)
        #expect(view.value == 1)
        view.markDirty()
        #expect(await view.current() == 3)
    }

    // Scenario: bytes `read` cannot read are a failed pull: the value stays.
    @Test func bytesThatCannotBeReadKeepTheValue() async {
        let source = Source()
        let view = PulledView("count", 7, pull: { held in await source.pull(held) }) { _ in
            throw ShellFailure.notMade(reason: "unreadable")
        }

        #expect(await view.current() == 7)
    }

    // Scenario: `first(where:)` answers at once when the view holds such a
    // value, else with the first later pull's value that is one.
    @Test func firstWaitsForAValueItTakes() async {
        let source = Source()
        let view = PulledView("count", 0, pull: { held in await source.pull(held) }, read: Self.number)

        #expect(await view.first(where: { $0 >= 1 }) == 1)
        async let third = view.first(where: { $0 >= 3 })
        await Task.yield()
        view.markDirty()
        _ = await view.current()
        view.markDirty()
        #expect(await third == 3)
    }

    // Scenario: a view over a transport pulls its kind with its arguments
    // and the digest held.
    @Test func aViewOverATransportPullsItsKindWithItsArguments() async {
        let transport = FakeTransport()
        let view = PulledView("count of 4", 0, kind: 3, args: Data([4]), transport: transport, read: Self.number)

        #expect(await view.current() == 1)
        view.markDirty()
        #expect(await view.current() == 2)

        let pulls = await transport.pulls
        #expect(pulls.map(\.kind) == [3, 3])
        #expect(pulls.map(\.args) == [Data([4]), Data([4])])
        #expect(pulls.map(\.held) == [nil, ViewDigest(high: 1, low: 0)])
    }

    // Scenario: a view named at the open starts from the value read from
    // the bytes the open's answer held and their digest: it pulls nothing
    // until a stale notice, then pulls sending that digest.
    @Test func aViewNamedAtTheOpenStartsFromItsBytes() async {
        let source = Source()
        let opened = ViewDigest(high: 9, low: 9)
        let view = PulledView(
            "count", 5, digest: opened, pull: { held in await source.pull(held) }, read: Self.number)

        #expect(await view.current() == 5)
        #expect(await source.pulls == 0)
        view.markDirty()
        #expect(await view.current() == 1)
        #expect(await source.held == [opened])
    }

    // Scenario: a digest of the open's answer is its 16 bytes, the first
    // eight its high half and the last eight its low one, each big-endian;
    // any other count is none.
    @Test func aDigestIsItsSixteenBytes() {
        let bytes: [UInt8] = [0, 0, 0, 0, 0, 0, 1, 2] + [0x80, 0, 0, 0, 0, 0, 0, 3]
        #expect(ViewDigest(bytes: bytes) == ViewDigest(high: 0x0102, low: 0x8000_0000_0000_0003))
        #expect(ViewDigest(bytes: bytes.dropLast()) == nil)
        #expect(ViewDigest(bytes: bytes + [0]) == nil)
    }

    // Scenario: a shell that moved to the two calls drives a transport that
    // did not – an app's fake, written before them: the leave answers, the
    // save is its `background`. One that is moved needs none: its
    // `background` is not made, and one that has neither saves nothing, as
    // its save says.
    @Test func aTransportNotMovedSavesByItsBackground() async throws {
        let notMoved = NotMovedTransport()
        try notMoved.leave()
        #expect(await notMoved.backgrounds == 0)
        try await notMoved.save()
        #expect(await notMoved.backgrounds == 1)

        let moved = FakeTransport()
        try moved.leave()
        try await moved.save()
        await #expect(throws: ShellFailure.self) { try await moved.background() }
        await #expect(throws: ShellFailure.self) { try await NeitherTransport().save() }
    }

    /// The fake's bytes: one byte, the pull's number.
    private static let number: @Sendable (Data) throws -> Int = { bytes in Int(bytes.first ?? 0) }
}

/// What a pull reads: one more each time, with a digest of its number; the
/// first waits until the test lets it finish when asked to.
private actor Source {
    private(set) var pulls = 0
    private(set) var held: [ViewDigest?] = []
    private let holdFirstPull: Bool
    private var unchanged = false
    private var failing = false
    private var running: CheckedContinuation<Void, Never>?
    private var gate: CheckedContinuation<Void, Never>?

    init(holdFirstPull: Bool = false) {
        self.holdFirstPull = holdFirstPull
    }

    func pull(_ held: ViewDigest?) async -> ViewBytes? {
        pulls += 1
        self.held.append(held)
        let pull = pulls
        if pull == 1 && holdFirstPull {
            running?.resume()
            running = nil
            await withCheckedContinuation { gate = $0 }
        }
        if unchanged {
            unchanged = false
            return nil
        }
        return ViewBytes(bytes: Data([UInt8(pull)]), digest: ViewDigest(high: UInt64(pull), low: 0))
    }

    func pullOrFail(_ held: ViewDigest?) async throws -> ViewBytes? {
        if failing {
            failing = false
            pulls += 1
            throw ShellFailure.failed(error: Data([1]))
        }
        return await pull(held)
    }

    func answerUnchanged() { unchanged = true }

    func failNext() { failing = true }

    func firstPullRuns() async {
        guard pulls == 0 else { return }
        await withCheckedContinuation { running = $0 }
    }

    func letTheFirstPullFinish() {
        gate?.resume()
        gate = nil
    }
}

/// A transport whose views are one byte, the pull's number.
private actor FakeTransport: ShellTransport {
    struct Pull: Sendable {
        let kind: UInt16
        let args: Data
        let held: ViewDigest?
    }

    private(set) var pulls: [Pull] = []

    nonisolated func start() throws(ShellFailure) {}
    nonisolated func resume() throws(ShellFailure) {}
    nonisolated func leave() throws(ShellFailure) {}
    func save() async throws(ShellFailure) {}
    func emit(_ event: Data) async throws(ShellFailure) {}

    func pull(_ kind: UInt16, args: Data, held: ViewDigest?) async throws(ShellFailure) -> ViewBytes? {
        pulls.append(Pull(kind: kind, args: args, held: held))
        let pull = UInt8(pulls.count)
        return ViewBytes(bytes: Data([pull]), digest: ViewDigest(high: UInt64(pull), low: 0))
    }

    func query(_ query: Data) async throws(ShellFailure) -> Data { Data() }
}

/// A transport written before the leave and the save were two calls.
private actor NotMovedTransport: ShellTransport {
    private(set) var backgrounds = 0

    nonisolated func start() throws(ShellFailure) {}
    nonisolated func resume() throws(ShellFailure) {}
    func background() async throws(ShellFailure) { backgrounds += 1 }
    func emit(_ event: Data) async throws(ShellFailure) {}
    func pull(_ kind: UInt16, args: Data, held: ViewDigest?) async throws(ShellFailure) -> ViewBytes? { nil }
    func query(_ query: Data) async throws(ShellFailure) -> Data { Data() }
}

/// A transport that neither saves nor has the one call.
private struct NeitherTransport: ShellTransport {
    func start() throws(ShellFailure) {}
    func resume() throws(ShellFailure) {}
    func emit(_ event: Data) async throws(ShellFailure) {}
    func pull(_ kind: UInt16, args: Data, held: ViewDigest?) async throws(ShellFailure) -> ViewBytes? { nil }
    func query(_ query: Data) async throws(ShellFailure) -> Data { Data() }
}
