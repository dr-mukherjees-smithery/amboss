import AmbossShell
import AmbossShellStub
import Foundation
import Testing

/// A shell function's call through the C ABI – `AmbossShellStub`'s, in
/// place of an app's Rust library: where the answer's bytes lie, and how a
/// call that gave no value throws; and the open's answer. Serialized, since
/// the stub counts what it handed for all of them.
@Suite(.serialized)
struct ShellCallTests {
    // Scenario: a shell calls a function whose result fits the call's own
    // buffer, one whose result does not, one the core refuses, one that is
    // not made and one ending in a status the library does not know. The
    // first is answered without the runtime handing bytes; the second is
    // handed, copied whole and given back; the others throw their failure
    // with its bytes or its reason.
    @Test func aCallAnswersInItsBufferOrIsHandedAndAFailureThrows() throws {
        let handedBefore = amboss_shell_stub_handed()
        let freedBefore = amboss_shell_stub_freed()

        #expect(try AmbossShellRuntime.call(0, [1, 2, 3]) == [1, 2, 3])
        #expect(try AmbossShellRuntime.call(0, []) == [])
        #expect(amboss_shell_stub_handed() == handedBefore)

        let large = try AmbossShellRuntime.call(3, [])
        #expect(large == (0..<Int(AMBOSS_SHELL_STUB_LARGE)).map { UInt8(truncatingIfNeeded: $0) })
        #expect(amboss_shell_stub_handed() == handedBefore + 1)
        #expect(amboss_shell_stub_freed() == freedBefore + 1)

        #expect(throws: ShellFailure.failed(error: Data([7, 8]))) {
            try AmbossShellRuntime.call(1, [7, 8])
        }
        #expect(throws: ShellFailure.notMade(reason: "no function")) {
            try AmbossShellRuntime.call(2, [])
        }
        #expect(throws: ShellFailure.notMade(reason: "the runtime answered status 99")) {
            try AmbossShellRuntime.call(42, [])
        }
        #expect(amboss_shell_stub_freed() == amboss_shell_stub_handed() - handedBefore + freedBefore)
    }

    // Scenario: the typed layer's `ShellFns` is made over a call of this
    // shape – the kind and the arguments' bytes in, the result's bytes out,
    // sendable. `AmbossShellRuntime.call` is one.
    @Test func theCallIsWhatTheTypedLayerIsMadeOver() throws {
        let call: @Sendable (UInt16, [UInt8]) throws -> [UInt8] = AmbossShellRuntime.call
        #expect(try call(0, [9]) == [9])
    }

    // Scenario: a shell sets a state aside at a time it gives – answered
    // with the set-aside path, the stub's naming the time's milliseconds –,
    // where the stub has no state, every name taken, a rename refused, and
    // with no path: the path is returned, the others throw their kind and
    // why; every answer is given back.
    @Test func aStateSetAsideAnswersItsPathOrThrowsWhy() throws {
        let handedBefore = amboss_shell_stub_handed()
        let freedBefore = amboss_shell_stub_freed()

        let at = Date(timeIntervalSince1970: 1_795_862_129.25)
        #expect(
            try AmbossShellRuntime.setAside(dbPath: "state.db", at: at)
                == "state.db.set-aside-1795862129250")
        let refused: [(String, NotSetAside)] = [
            ("missing", NotSetAside(kind: .noState, reason: "no state lies at missing: nothing to set aside")),
            ("taken", NotSetAside(kind: .noFreeName, reason: "every name for it is taken")),
            ("locked", NotSetAside(kind: .notRenamed, reason: "locked was not renamed")),
            ("", NotSetAside(kind: .notMade, reason: "no database's path")),
        ]
        for (dbPath, why) in refused {
            #expect(throws: why) { try AmbossShellRuntime.setAside(dbPath: dbPath) }
        }
        #expect(amboss_shell_stub_handed() == handedBefore + 5)
        #expect(amboss_shell_stub_freed() == freedBefore + 5)
    }

    // Scenario: a shell asks for the state's deletion at the next open –
    // answered –, where the stub's marker is not written, and with no
    // path: the others throw why; every answer is given back.
    @Test func aDeletionAskedForAnswersOrThrowsWhy() throws {
        let handedBefore = amboss_shell_stub_handed()
        let freedBefore = amboss_shell_stub_freed()

        try AmbossShellRuntime.deleteAtNextOpen(dbPath: "state.db")
        #expect(throws: ShellFailure.notMade(reason: "locked: the marker was not written")) {
            try AmbossShellRuntime.deleteAtNextOpen(dbPath: "locked")
        }
        #expect(throws: ShellFailure.notMade(reason: "no database's path")) {
            try AmbossShellRuntime.deleteAtNextOpen(dbPath: "")
        }
        #expect(amboss_shell_stub_handed() == handedBefore + 3)
        #expect(amboss_shell_stub_freed() == freedBefore + 3)
    }

    // Scenario: an open hands its answer either way – the runtime and the
    // answer's bytes (the stub's: the views named), or the answer of an
    // open that failed –, each answer given back once it is freed; an open
    // that was not made throws its reason.
    @Test func anOpenHandsItsAnswerOrThrowsWhyItWasNotMade() async throws {
        let freedBefore = amboss_shell_stub_freed()
        switch try await AmbossShellRuntime.open(message: Data([0]), views: Data([4, 5])) {
        case .opened(_, let answer): #expect(answer == Data([4, 5]))
        case .failed: Issue.record("the stub opens a message 0")
        }
        let failed = try await AmbossShellRuntime.open(message: Data([1, 7]))
        guard case .failed(let answer) = failed else {
            Issue.record("the stub fails a message 1")
            return
        }
        #expect(answer == Data([1, 7]))
        #expect(failed.answer == answer)
        await #expect(throws: ShellFailure.notMade(reason: "no app")) {
            try await AmbossShellRuntime.open(message: Data())
        }
        #expect(amboss_shell_stub_freed() >= freedBefore + 2)
    }

    // Scenario: the user leaves, comes back, leaves again; the shell emits
    // an edit and saves, from the main actor, through the protocol as a
    // client holds it. Each of the runtime's calls is the C call of its
    // name, made on the caller's thread before the call returns or suspends
    // – so the runtime hears them in the order they are called, and the save
    // counts the edit –; the one call of a shell not moved is its own.
    @Test @MainActor func eachCallReachesTheRuntimeBeforeItSuspends() async throws {
        let opening = try await AmbossShellRuntime.open(message: Data([0]))
        guard case .opened(let opened, _) = opening else {
            Issue.record("the stub opens a message 0")
            return
        }
        let runtime: any ShellTransport = opened
        try runtime.leave()
        try runtime.resume()
        try runtime.leave()
        #expect(String(cString: amboss_shell_stub_lifecycle()) == "LRL")
        await #expect(throws: ShellFailure.notMade(reason: "")) { try await runtime.emit(Data([1])) }
        try await runtime.save()
        try await runtime.background()
        #expect(String(cString: amboss_shell_stub_lifecycle()) == "LRLESB")
    }
}
