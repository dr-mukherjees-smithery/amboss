import Foundation

// What a save answers once Photos has saved: never a failure – Rust would
// tell the app that nothing was saved, and it would save the photo again.
// Foundation only, so `tests/swift_saves.rs` runs it on a Mac.

/// Answers a save that happened: the record `readBack` makes of the new
/// asset, or – Photos gave it no `id`, or does not show it (the app may only
/// add) – that it was saved and not read back.
func answerSaved(
    named id: String?,
    _ out: AmbossOut,
    _ outLength: AmbossOutLength,
    _ err: AmbossErr,
    readBack: (String) -> Data?
) -> Int32 {
    let answer: Data
    if let id = id {
        answer = readBack(id)
            ?? encodeUnread(id: id, reason: "Photos does not show the saved asset")
    } else {
        answer = encodeUnread(id: "", reason: "Photos gave the saved asset no id")
    }
    let status = ambossAnswer(answer, out, outLength, err)
    // No memory for the answer: none is given, and Rust knows it as saved.
    return status == ambossAnswered ? status : ambossNothing()
}

/// `[0 u32][id string][reason string]` — `decode_saved` in
/// `src/media_library.rs`; a saved asset's record leads with 1.
private func encodeUnread(id: String, reason: String) -> Data {
    var data = Data(count: 4)
    for text in [id, reason] {
        let bytes = Data(text.utf8)
        withUnsafeBytes(of: UInt32(bytes.count).bigEndian) { data.append(contentsOf: $0) }
        data.append(bytes)
    }
    return data
}
