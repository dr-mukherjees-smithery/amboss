import Foundation

// How an Amboss call reports to Rust (`amboss_ffi_apple`), without a C
// header: it returns a status and writes through three out-pointers, the
// answer's buffer (`out` / `outLength`) and a failure's message (`err`),
// both allocated with `malloc` for the caller to `free`.
//   0       answered; `out` holds the bytes (maybe none)
//   1       failed; `err` holds the message (UTF-8)
//   2       nothing there (no key, no secret); nothing written
//   16 + n  the capability's typed failure n; `err` holds the message
// This file is compiled into every capability's module; its helpers are
// internal, so each module carries its own copy.
let ambossAnswered: Int32 = 0
let ambossFailed: Int32 = 1
let ambossAbsent: Int32 = 2
let ambossTypedFailure: Int32 = 16

public typealias AmbossOut = UnsafeMutablePointer<UnsafeMutablePointer<UInt8>?>
public typealias AmbossOutLength = UnsafeMutablePointer<Int>
public typealias AmbossErr = UnsafeMutablePointer<UnsafeMutablePointer<CChar>?>

func ambossAnswer(
    _ data: Data, _ out: AmbossOut, _ outLength: AmbossOutLength, _ err: AmbossErr
) -> Int32 {
    guard let buffer = malloc(max(data.count, 1))?.assumingMemoryBound(to: UInt8.self) else {
        return ambossFail("No memory for an answer of \(data.count) bytes", err)
    }
    data.copyBytes(to: buffer, count: data.count)
    out.pointee = buffer
    outLength.pointee = data.count
    return ambossAnswered
}

func ambossAnswer(
    _ value: Bool, _ out: AmbossOut, _ outLength: AmbossOutLength, _ err: AmbossErr
) -> Int32 {
    ambossAnswer(Data([value ? 1 : 0]), out, outLength, err)
}

func ambossAnswer(
    _ text: String, _ out: AmbossOut, _ outLength: AmbossOutLength, _ err: AmbossErr
) -> Int32 {
    ambossAnswer(Data(text.utf8), out, outLength, err)
}

func ambossFail(_ message: String, _ err: AmbossErr) -> Int32 {
    err.pointee = strdup(message)
    return ambossFailed
}

/// The capability's typed failure `code` (0, 1, …), with its message.
func ambossFailWith(_ code: Int32, _ message: String, _ err: AmbossErr) -> Int32 {
    err.pointee = strdup(message)
    return ambossTypedFailure + code
}

func ambossNothing() -> Int32 {
    ambossAbsent
}
