package ch.smithery.amboss.shell

import java.nio.ByteBuffer

/**
 * What a shell needs of the app's Rust runtime: its few calls, all in the
 * bytes the schema's typed layer writes and reads. [AmbossShellRuntime] is
 * the native one; a test fakes it. Every call fails only by throwing a
 * [ShellFailure].
 */
interface ShellTransport {
    /** Reports the app's start, once: when the UI can take the start's work. */
    fun start()

    /** The app came back to the foreground. */
    fun resume()

    /**
     * The app left the foreground: told as it happens, on the thread – the
     * main one – [resume] is called on, never after work, so whichever of
     * the two was called last is how the app is. It ends nothing: an event
     * emitted after it is received as before it. The shell emits what it has
     * queued, then saves ([save]). Does nothing in a transport not moved to
     * the two calls, whose leave is in its [background].
     */
    fun leave() {}

    /**
     * Writes everything pending, after a leave: returns once it is written,
     * with the changes of the events emitted before – the shell need not
     * await their answers. A return told meanwhile stays the last word. In a
     * transport not moved to the two calls: its [background].
     */
    suspend fun save() = background()

    /**
     * The leave and the save in one, of a shell not moved to the two calls:
     * returns once everything pending is written. To be removed once no app
     * calls it; not made in a transport that is moved.
     */
    suspend fun background() {
        throw ShellFailure.NotMade("the transport has no `background`: the shell calls `leave`, then `save`")
    }

    /**
     * Emits [event] (an `EventMessage`), which the runtime receives –
     * numbered before the call suspends if it is ordered; returns once its
     * command's change was made. Throws [ShellFailure.Refused] with the
     * phrase to show where the user acted.
     */
    suspend fun emit(event: ByteArray)

    /**
     * The view of [kind] (`ViewKind`'s value) with the bytes of its
     * arguments: its bytes and their digest, or `null` when they have the
     * digest [held].
     */
    suspend fun pull(kind: UShort, args: ByteArray, held: ViewDigest?): ViewBytes?

    /** The result's bytes of [query] (a `QueryMessage`), every time. */
    suspend fun query(query: ByteArray): ByteBuffer
}

/**
 * A view's bytes' digest (XXH3-128): its first eight bytes and its last
 * eight, each read big-endian.
 */
data class ViewDigest(val high: Long, val low: Long) {
    /** The digest's 16 bytes, as the runtime writes them. */
    fun toBytes(): ByteArray = ByteBuffer.allocate(DIGEST_BYTES).putLong(high).putLong(low).array()

    companion object {
        const val DIGEST_BYTES = 16

        /** The digest of the runtime's 16 bytes. */
        fun of(bytes: ByteArray): ViewDigest {
            require(bytes.size == DIGEST_BYTES) { "a digest is $DIGEST_BYTES bytes, not ${bytes.size}" }
            val read = ByteBuffer.wrap(bytes)
            return ViewDigest(read.long, read.long)
        }
    }
}

/**
 * A view's bytes a pull hands – read-only, little-endian as FlatBuffers
 * reads them –, and their digest, which the view keeps and sends with its
 * next pull.
 */
class ViewBytes(val bytes: ByteBuffer, val digest: ViewDigest)

/** How a call to the runtime ended when it did not answer. */
sealed class ShellFailure(message: String) : Exception(message) {
    /** An emitted event refused for a reason the user can answer: the `PhraseMessage` to show. */
    class Refused(val phrase: ByteArray) : ShellFailure("the command was refused")

    /** The runtime refused the call: its `ErrorMessage`. */
    class Failed(val error: ByteArray) : ShellFailure("the runtime refused the call")

    /** The call was not made – no runtime, an input missing, a panic in the runtime –, and why. */
    class NotMade(val reason: String) : ShellFailure(reason)

    companion object {
        /** The failure a status other than answered (or unchanged) names, with its bytes. */
        internal fun of(status: Int, bytes: ByteArray): ShellFailure = when (status) {
            ShellStatus.REFUSED -> Refused(bytes)
            ShellStatus.FAILED -> Failed(bytes)
            ShellStatus.NOT_MADE -> NotMade(bytes.decodeToString())
            else -> NotMade("the runtime answered status $status")
        }
    }
}

/** How a call ended, the same numbers in every shell (`amboss_shell.h`). */
internal object ShellStatus {
    const val ANSWERED = 0
    const val FAILED = 1
    const val UNCHANGED = 2
    const val REFUSED = 16
    const val NOT_MADE = 17
    const val NO_STATE = 32
    const val NO_FREE_NAME = 33
    const val NOT_RENAMED = 34
}
