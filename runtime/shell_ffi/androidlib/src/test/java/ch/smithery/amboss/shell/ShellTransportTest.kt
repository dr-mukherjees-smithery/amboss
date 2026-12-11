package ch.smithery.amboss.shell

import java.nio.ByteBuffer
import kotlinx.coroutines.runBlocking
import org.junit.Assert.assertArrayEquals
import org.junit.Assert.assertEquals
import org.junit.Assert.assertTrue
import org.junit.Test

/** The values the transport hands, as the runtime writes them. */
class ShellTransportTest {
    // Scenario: a digest's 16 bytes are its two halves, each big-endian,
    // and back.
    @Test
    fun aDigestIsItsTwoBigEndianHalves() {
        val bytes = ByteArray(16) { it.toByte() }
        val digest = ViewDigest.of(bytes)

        assertEquals(ViewDigest(0x0001020304050607L, 0x08090a0b0c0d0e0fL), digest)
        assertArrayEquals(bytes, digest.toBytes())
    }

    // Scenario: each status names its failure with its bytes; one the
    // library does not know is "not made".
    @Test
    fun eachStatusNamesItsFailure() {
        val refused = ShellFailure.of(ShellStatus.REFUSED, byteArrayOf(1))
        val failed = ShellFailure.of(ShellStatus.FAILED, byteArrayOf(2))
        val notMade = ShellFailure.of(ShellStatus.NOT_MADE, "no runtime".encodeToByteArray())
        val unknown = ShellFailure.of(99, ByteArray(0))

        assertTrue(refused is ShellFailure.Refused && refused.phrase.contentEquals(byteArrayOf(1)))
        assertTrue(failed is ShellFailure.Failed && failed.error.contentEquals(byteArrayOf(2)))
        assertEquals("no runtime", (notMade as ShellFailure.NotMade).reason)
        assertEquals("the runtime answered status 99", (unknown as ShellFailure.NotMade).reason)
    }

    // Scenario: a shell that moved to the two calls drives a transport that
    // did not – an app's fake, written before them: the leave does nothing,
    // the save is its `background`. One that is moved needs none: its
    // `background` is not made, and one that has neither saves nothing, as
    // its save says.
    @Test
    fun aTransportNotMovedSavesByItsBackground() = runBlocking {
        val notMoved = object : Transport() {
            var backgrounds = 0

            override suspend fun background() {
                backgrounds += 1
            }
        }
        notMoved.leave()
        assertEquals(0, notMoved.backgrounds)
        notMoved.save()
        assertEquals(1, notMoved.backgrounds)

        val moved = object : Transport() {
            override suspend fun save() = Unit
        }
        moved.leave()
        moved.save()
        assertTrue(failureOf { moved.background() } is ShellFailure.NotMade)
        assertTrue(failureOf { object : Transport() {}.save() } is ShellFailure.NotMade)
    }

    private suspend fun failureOf(call: suspend () -> Unit): ShellFailure? =
        try {
            call()
            null
        } catch (failure: ShellFailure) {
            failure
        }

    /** A transport of no app: what every shell's has had. */
    private abstract class Transport : ShellTransport {
        override fun start() = Unit

        override fun resume() = Unit

        override suspend fun emit(event: ByteArray) = Unit

        override suspend fun pull(kind: UShort, args: ByteArray, held: ViewDigest?): ViewBytes? = null

        override suspend fun query(query: ByteArray): ByteBuffer = ByteBuffer.allocate(0)
    }

    // Scenario: setting the state aside refused – each of its statuses
    // names its kind; NOT_MADE and one the library does not know are "not
    // made". The header's numbers (`amboss_shell.h`).
    @Test
    fun eachSetAsideStatusNamesItsKind() {
        assertEquals(NotSetAside.Kind.NoState, NotSetAside.Kind.of(32))
        assertEquals(NotSetAside.Kind.NoFreeName, NotSetAside.Kind.of(33))
        assertEquals(NotSetAside.Kind.NotRenamed, NotSetAside.Kind.of(34))
        assertEquals(NotSetAside.Kind.NotMade, NotSetAside.Kind.of(ShellStatus.NOT_MADE))
        assertEquals(NotSetAside.Kind.NotMade, NotSetAside.Kind.of(99))
    }

    // Scenario: the typed layer's `ShellFns` is made over a call of this
    // shape – the kind and the arguments' bytes in, the result's bytes out
    // (its `ShellCall`). `AmbossShellRuntime.call` is one; the call itself
    // is the app's Rust library's, which no unit test loads.
    @Test
    fun theCallIsWhatTheTypedLayerIsMadeOver() {
        val call: (Int, ByteArray) -> ByteArray = AmbossShellRuntime::call

        assertEquals("call", (call as kotlin.reflect.KCallable<*>).name)
    }
}
