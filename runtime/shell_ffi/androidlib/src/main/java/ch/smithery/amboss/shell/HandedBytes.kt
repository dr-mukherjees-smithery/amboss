package ch.smithery.amboss.shell

import java.lang.ref.PhantomReference
import java.lang.ref.ReferenceQueue
import java.nio.ByteBuffer
import java.nio.ByteOrder
import java.util.concurrent.ConcurrentHashMap
import java.util.concurrent.atomic.AtomicBoolean
import kotlin.concurrent.thread

/**
 * Bytes the runtime handed, read where it wrote them: each through a
 * read-only buffer over the runtime's memory, whose token is given back
 * once that buffer is unreachable – a phantom reference per buffer, taken
 * by one daemon thread (`java.lang.ref.Cleaner` comes with Android 13 only;
 * the library runs from Android 7).
 *
 * Keep the buffer handed – not a slice or a duplicate of it – for as long
 * as anything reads the bytes: on Android a slice does not keep the
 * buffer it was cut from reachable.
 */
internal class HandedBytes(private val threadName: String) {
    private val queue = ReferenceQueue<ByteBuffer>()

    /** The references not taken yet: a phantom reference is only enqueued while it is reachable. */
    private val held: MutableSet<Held> = ConcurrentHashMap.newKeySet()
    private val started = AtomicBoolean(false)

    /** How many handed buffers are not given back yet. */
    val holding: Int
        get() = held.size

    /** A read-only, little-endian buffer over [raw]; [free] takes [token] once it is unreachable. */
    fun hand(raw: ByteBuffer, token: Long, free: (Long) -> Unit): ByteBuffer {
        val buffer = raw.asReadOnlyBuffer().order(ByteOrder.LITTLE_ENDIAN)
        held.add(Held(buffer, token, free, queue))
        if (started.compareAndSet(false, true)) {
            thread(name = threadName, isDaemon = true) { giveBack() }
        }
        return buffer
    }

    private fun giveBack() {
        while (true) {
            val gone = try {
                queue.remove() as Held
            } catch (interrupted: InterruptedException) {
                continue
            }
            held.remove(gone)
            runCatching { gone.free(gone.token) }
        }
    }

    private class Held(
        buffer: ByteBuffer,
        val token: Long,
        val free: (Long) -> Unit,
        queue: ReferenceQueue<ByteBuffer>,
    ) : PhantomReference<ByteBuffer>(buffer, queue)

    companion object {
        /** The runtime's bytes, for every [AmbossShellRuntime] of the process. */
        val runtime = HandedBytes("amboss-bytes")
    }
}
