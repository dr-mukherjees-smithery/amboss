package ch.smithery.amboss.securehardware

import java.security.KeyStore

/**
 * The tags of [store]'s key pairs that begin with [prefix]. A secret key and a certificate are no
 * key pair: neither the key that wraps the software keys nor another library's is one.
 */
internal fun keyPairTags(store: KeyStore, prefix: String): List<String> =
        store.aliases().toList().filter { tag ->
            tag.startsWith(prefix) &&
                    store.entryInstanceOf(tag, KeyStore.PrivateKeyEntry::class.java)
        }

/** The tags that begin with [prefix] of the software keys stored under [names] (`<tag>.priv`). */
internal fun softwareKeyTags(names: Set<String>, prefix: String): List<String> =
        names.filter { it.endsWith(PRIVATE_PART) }
                .map { it.removeSuffix(PRIVATE_PART) }
                .filter { it.startsWith(prefix) }

/** What Rust reads of a list of tags (`tags_of`): each once, ended by a zero byte. */
internal fun listed(tags: List<String>): ByteArray =
        tags.distinct().joinToString("") { tag -> tag + '\u0000' }.toByteArray()

/** The tags of such a list. */
internal fun tagsOf(listed: ByteArray): List<String> =
        listed.decodeToString().split('\u0000').dropLast(1)

/** What Rust reads of refused tags (`refusals_of`): each and why, both ended by a zero byte. */
internal fun told(refusals: Map<String, Exception>): ByteArray =
        refusals.entries
                .joinToString("") { (tag, refusal) -> "$tag\u0000${why(refusal)}\u0000" }
                .toByteArray()

private fun why(refusal: Exception): String = refusal.toString().replace('\u0000', ' ')

/** What a software key's private part is stored under, after its tag. */
internal const val PRIVATE_PART = ".priv"

/** What its public part is. */
internal const val PUBLIC_PART = ".pub"
