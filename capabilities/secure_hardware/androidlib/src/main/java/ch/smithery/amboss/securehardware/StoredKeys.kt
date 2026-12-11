package ch.smithery.amboss.securehardware

import android.content.SharedPreferences
import java.io.IOException
import java.security.KeyStore

/**
 * The software keys' two halves as [prefs] hold them. What a call changed is on the disk before it
 * answers, all of it or – it was refused, the app was killed – nothing: one edit, whose file
 * Android keeps until the new one is written and synced (`commit`), and the folder synced
 * ([syncFolder]) – without that the old file can come back after the power was lost.
 */
internal class StoredKeys(
        private val prefs: SharedPreferences,
        private val syncFolder: () -> Unit
) {
    fun has(tag: String): Boolean = synchronized(ONE) { prefs.contains(tag + PRIVATE_PART) }

    fun privatePart(tag: String): String? =
            synchronized(ONE) { prefs.getString(tag + PRIVATE_PART, null) }

    fun publicPart(tag: String): String? =
            synchronized(ONE) { prefs.getString(tag + PUBLIC_PART, null) }

    /** The tags that begin with [prefix]. */
    fun tagsBeginningWith(prefix: String): List<String> =
            synchronized(ONE) { softwareKeyTags(prefs.all.keys, prefix) }

    /** Stores the key under [tag], in place of one that is there. */
    @Throws(IOException::class)
    fun store(tag: String, privatePart: String, publicPart: String) {
        write(mapOf(tag + PRIVATE_PART to privatePart, tag + PUBLIC_PART to publicPart))
    }

    /** Deletes the keys under [tags], all in one write; those that are not there need none. */
    @Throws(IOException::class)
    fun delete(tags: List<String>) {
        val names = tags.flatMap { listOf(it + PRIVATE_PART, it + PUBLIC_PART) }
        write(names.associateWith { null })
    }

    private fun write(changes: Map<String, String?>): Unit =
            synchronized(ONE) {
                val before = changes.keys.associateWith { prefs.getString(it, null) }
                if (before == changes) return
                try {
                    if (!committed(changes)) throw IOException("The software keys are not written")
                    syncFolder()
                } catch (refusal: IOException) {
                    // Android shows an edit it could not write: what is read is what the disk
                    // holds.
                    committed(before)
                    throw refusal
                }
            }

    private fun committed(changes: Map<String, String?>): Boolean =
            changes.entries
                    .fold(prefs.edit()) { edit, (name, text) ->
                        if (text == null) edit.remove(name) else edit.putString(name, text)
                    }
                    .commit()
}

/**
 * Whether a key stands under [tag] in one of the backends. A Keystore that fails tells of no entry;
 * asked for the key, it says so.
 */
@Throws(Exception::class)
internal fun stands(store: KeyStore, software: StoredKeys, tag: String): Boolean =
        software.has(tag) || store.containsAlias(tag) || store.getKey(tag, null) != null

/**
 * Deletes the keys under [tags] in both backends; those that stay, and why. Where both hold one –
 * below API 31 the Keystore's signs, the software key agrees – the software key goes last: a kill
 * in between leaves it, a pair wholly in software, or none, never the Keystore's alone. A key the
 * Keystore refuses keeps no other, and keeps its software key.
 */
internal fun deleteIn(
        store: KeyStore,
        software: StoredKeys,
        tags: List<String>
): Map<String, Exception> {
    val refusals = mutableMapOf<String, Exception>()
    for (tag in tags) {
        try {
            store.deleteEntry(tag)
        } catch (refusal: Exception) {
            refusals[tag] = refusal
        }
    }
    val rest = tags - refusals.keys
    try {
        software.delete(rest)
    } catch (refusal: IOException) {
        rest.filter(software::has).forEach { refusals[it] = refusal }
    }
    return refusals
}

/** One call at a time, whoever asks: Android shows an edit before it is on the disk. */
private val ONE = Any()
