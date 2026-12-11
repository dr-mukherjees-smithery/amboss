package ch.smithery.amboss.shell

import java.nio.ByteBuffer
import java.util.concurrent.atomic.AtomicLong
import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.CoroutineDispatcher
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.channels.Channel
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.asStateFlow
import kotlinx.coroutines.flow.first
import kotlinx.coroutines.launch

/**
 * One view of the core, as the shell last pulled it – Dart's `PulledView`
 * in Kotlin. A stale notice marks it dirty and it pulls, on [background];
 * notices during a pull make exactly one more pull follow. The pull sends
 * the digest of the bytes the view holds: the core hands nothing when they
 * did not change, and the value stays. A failed pull – or bytes [read]
 * cannot read – keeps the value, tells [failed], and the view pulls again
 * at the next notice or [current]. The value is only ever what was pulled.
 *
 * Collect [value] in a composable; after a command, [current] or [first].
 * With [digest] – the digest of the bytes [initial] was read from, as the
 * open's answer hands a view named at the open – the view starts from them:
 * it is not stale, and pulls first at the first stale notice, sending that
 * digest.
 */
class PulledView<T>(
    initial: T,
    scope: CoroutineScope,
    background: CoroutineDispatcher,
    private val pull: suspend (held: ViewDigest?) -> ViewBytes?,
    private val read: (ByteBuffer) -> T,
    digest: ViewDigest? = null,
    private val failed: (Throwable) -> Unit = {},
) {
    /** The view of [kind] with the bytes of its arguments, pulled through [transport]. */
    constructor(
        initial: T,
        scope: CoroutineScope,
        background: CoroutineDispatcher,
        transport: ShellTransport,
        kind: UShort,
        args: ByteArray = ByteArray(0),
        read: (ByteBuffer) -> T,
        digest: ViewDigest? = null,
        failed: (Throwable) -> Unit = {},
    ) : this(initial, scope, background, { held -> transport.pull(kind, args, held) }, read, digest, failed)

    private val held = MutableStateFlow(initial)

    /** The last pulled view. */
    val value: StateFlow<T> = held.asStateFlow()

    /** The digest of the bytes [value] was read from; only the pulling coroutine touches it. */
    private var digest: ViewDigest? = digest

    /** How often the view was made stale; stale from the start unless it starts from the open's bytes. */
    private val asked = AtomicLong(if (digest == null) 1 else 0)

    /** Up to which [asked] the last finished pull answered. */
    private val answered = MutableStateFlow(0L)

    /** At most one notice waits while a pull runs: the one more pull. */
    private val notices = Channel<Unit>(Channel.CONFLATED)

    init {
        scope.launch(background) {
            for (notice in notices) {
                val answers = asked.get()
                if (answered.value >= answers) continue
                try {
                    // `this@PulledView`: the property, not the constructor's `digest`.
                    pull(this@PulledView.digest)?.let { pulled ->
                        held.value = read(pulled.bytes)
                        this@PulledView.digest = pulled.digest
                    }
                } catch (cancelled: CancellationException) {
                    throw cancelled
                } catch (failure: Exception) {
                    // Stale again: the next notice, or `current`, pulls.
                    asked.incrementAndGet()
                    failed(failure)
                }
                answered.value = answers
            }
        }
    }

    /** A step made this view stale. Any thread. */
    fun markDirty() {
        asked.incrementAndGet()
        notices.trySend(Unit)
    }

    /** The view, pulled first while it is stale or a pull is running. */
    suspend fun current(): T {
        val wanted = asked.get()
        if (answered.value < wanted) {
            notices.trySend(Unit)
            answered.first { it >= wanted }
        }
        return held.value
    }

    /**
     * The view once it holds a value [wanted] takes: as pulled now, or the
     * first such value a later pull lands.
     */
    suspend fun first(wanted: (T) -> Boolean): T {
        current()
        return held.first(wanted)
    }
}
