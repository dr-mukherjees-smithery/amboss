package ch.smithery.amboss.securehardware

/**
 * The public key read last. One that was deleted or made anew is not told: what is read while a
 * key changes is not kept, and what was kept is forgotten once it has changed.
 */
internal class PublicKeyCache {
    private var kept: Pair<String, ByteArray>? = null
    private var changes = 0

    /** The key under [tag], asked of [backends] where it is not the one kept. */
    fun read(tag: String, backends: () -> ByteArray?): ByteArray? {
        val before =
                synchronized(this) {
                    kept?.let { (keptTag, key) -> if (keptTag == tag) return key }
                    changes
                }
        val key = backends() ?: return null
        synchronized(this) { if (changes == before) kept = tag to key }
        return key
    }

    /** Keys are made or deleted by [change], whatever becomes of it. */
    fun <T> changing(change: () -> T): T =
            try {
                change()
            } finally {
                synchronized(this) {
                    kept = null
                    changes += 1
                }
            }
}
