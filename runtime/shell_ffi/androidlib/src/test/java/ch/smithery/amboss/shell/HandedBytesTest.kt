package ch.smithery.amboss.shell

import java.nio.ByteBuffer
import java.nio.ByteOrder
import java.util.concurrent.ConcurrentLinkedQueue
import org.junit.Assert.assertEquals
import org.junit.Assert.assertTrue
import org.junit.Test

/** The runtime's bytes read where it wrote them, given back once unreachable. */
class HandedBytesTest {
    // Scenario: a handed buffer reads the runtime's memory itself – no
    // copy –, read-only and little-endian as FlatBuffers reads it.
    @Test
    fun aHandedBufferIsTheRuntimesMemoryReadOnly() {
        val raw = ByteBuffer.allocateDirect(4)
        raw.putInt(0, 0x01020304)
        val buffer = HandedBytes("test-bytes").hand(raw, 1) {}

        assertTrue(buffer.isDirect)
        assertTrue(buffer.isReadOnly)
        assertEquals(ByteOrder.LITTLE_ENDIAN, buffer.order())
        raw.put(0, 9)
        assertEquals(9.toByte(), buffer.get(0))
    }

    // Scenario: a handed buffer's token is given back once the buffer is
    // unreachable, once; one still held is not given back.
    @Test
    fun aTokenIsGivenBackOnceItsBufferIsUnreachable() {
        val freed = ConcurrentLinkedQueue<Long>()
        val bytes = HandedBytes("test-bytes")
        val kept = bytes.hand(ByteBuffer.allocateDirect(1), 1) { freed += it }
        handAndDrop(bytes, freed)

        val deadline = System.nanoTime() + 10_000_000_000L
        while (freed.isEmpty() && System.nanoTime() < deadline) {
            System.gc()
            Thread.sleep(10)
        }
        Thread.sleep(50)

        assertEquals(listOf(2L), freed.toList())
        assertEquals(1, bytes.holding)
        assertTrue(kept.isReadOnly)
    }

    /** Hands a buffer with token 2 and keeps nothing of it. */
    private fun handAndDrop(bytes: HandedBytes, freed: ConcurrentLinkedQueue<Long>) {
        bytes.hand(ByteBuffer.allocateDirect(1), 2) { freed += it }
    }
}
