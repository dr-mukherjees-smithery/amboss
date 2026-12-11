import Foundation

// Runs `SavedAnswer.swift` outside an app: each case's status and bytes, a
// line each, for `tests/swift_saves.rs`.

func line(_ name: String, _ id: String?, _ readBack: (String) -> Data?) {
    var out: UnsafeMutablePointer<UInt8>?
    var outLength = 0
    var err: UnsafeMutablePointer<CChar>?
    let status = answerSaved(named: id, &out, &outLength, &err, readBack: readBack)
    let bytes = out.map { Data(bytes: $0, count: outLength) } ?? Data()
    print(name, status, bytes.map { String(format: "%02x", $0) }.joined(), err == nil ? "no error" : "an error")
}

line("read", "photo-1") { Data("the asset of \($0)".utf8) }
line("unread", "photo-1") { _ in nil }
line("unnamed", nil) { _ in Data("never asked".utf8) }
