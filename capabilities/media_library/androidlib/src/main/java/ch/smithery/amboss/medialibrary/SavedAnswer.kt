package ch.smithery.amboss.medialibrary

import java.io.ByteArrayOutputStream
import java.io.DataOutputStream

// What a save answers once its bytes are written: a failure only where
// nothing was saved – Rust tells the app so, and it saves the photo again.
// No Android, so the JVM tests hold every rule.

/**
 * Publishes a written photo and answers what `readBack` makes of it. A
 * publishing that failed is thrown only where `takeBack` removed the row
 * again; where it did not, nobody knows whether the gallery shows the photo,
 * and it counts as saved, not read back – as does one where anything fails
 * after the publishing.
 */
internal fun answerSaved(
    publish: () -> Unit,
    takeBack: () -> Boolean,
    id: () -> String,
    readBack: (String) -> ByteArray,
): ByteArray {
    val unpublished = runCatching(publish).exceptionOrNull()
    if (unpublished != null && runCatching(takeBack).getOrDefault(false)) {
        throw unpublished
    }
    val named = runCatching(id).getOrElse { return encodeUnread("", it) }
    if (unpublished != null) {
        return encodeUnread(named, unpublished)
    }
    return runCatching { readBack(named) }.getOrElse { encodeUnread(named, it) }
}

/**
 * `[0 u32][id string][reason string]` — `decode_saved` in
 * `src/media_library.rs`; a saved asset's record leads with 1.
 */
private fun encodeUnread(id: String, reason: Throwable): ByteArray {
    val buffer = ByteArrayOutputStream()
    DataOutputStream(buffer).use { out ->
        out.writeInt(0)
        for (text in listOf(id, reason.toString())) {
            val bytes = text.toByteArray(Charsets.UTF_8)
            out.writeInt(bytes.size)
            out.write(bytes)
        }
    }
    return buffer.toByteArray()
}
