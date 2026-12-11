package ch.smithery.amboss.shell

import java.nio.ByteBuffer
import kotlinx.coroutines.CompletableDeferred
import kotlinx.coroutines.ExperimentalCoroutinesApi
import kotlinx.coroutines.async
import kotlinx.coroutines.test.StandardTestDispatcher
import kotlinx.coroutines.test.TestScope
import kotlinx.coroutines.test.runCurrent
import kotlinx.coroutines.test.runTest
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Test

/** A view of the core as the shell pulls it, over a fake pull: the semantics of Dart's `PulledView`. */
@OptIn(ExperimentalCoroutinesApi::class) // runCurrent
class PulledViewTest {
    // Scenario: notices while a pull runs make exactly one more pull
    // follow, which brings the newest value.
    @Test
    fun noticesDuringAPullMakeOneMorePull() = runTest {
        val gate = CompletableDeferred<Unit>()
        val source = Source(gateFirst = gate)
        val view = viewOf(source)

        view.markDirty()
        runCurrent()
        assertEquals(1, source.pulls)
        view.markDirty()
        view.markDirty()
        gate.complete(Unit)

        assertEquals(2, view.current())
        assertEquals(2, source.pulls)
    }

    // Scenario: each pull sends the digest of the bytes the view holds –
    // none before the first lands –; a pull answered "unchanged" keeps the
    // value and the digest.
    @Test
    fun aPullSendsTheDigestHeldAndUnchangedKeepsTheValue() = runTest {
        val source = Source()
        val view = viewOf(source)

        assertEquals(1, view.current())
        source.unchanged = true
        view.markDirty()
        assertEquals(1, view.current())
        view.markDirty()
        assertEquals(3, view.current())

        assertEquals(listOf(null, digestOf(1), digestOf(1)), source.held)
    }

    // Scenario: a failed pull keeps the value and is told; the view pulls
    // again at the next `current`.
    @Test
    fun aFailedPullKeepsTheValueAndPullsAgain() = runTest {
        val source = Source()
        val failures = mutableListOf<Throwable>()
        val view = viewOf(source, failed = { failures += it })

        assertEquals(1, view.current())
        source.failNext = true
        view.markDirty()
        runCurrent()
        assertEquals(1, view.value.value)
        assertEquals(1, failures.size)

        assertEquals(3, view.current())
    }

    // Scenario: bytes `read` cannot read are a failed pull: the value stays.
    @Test
    fun bytesThatCannotBeReadKeepTheValue() = runTest {
        val failures = mutableListOf<Throwable>()
        val view = PulledView(
            7,
            backgroundScope,
            StandardTestDispatcher(testScheduler),
            pull = Source()::pull,
            read = { error("unreadable") },
            failed = { failures += it },
        )

        assertEquals(7, view.current())
        assertEquals(1, failures.size)
    }

    // Scenario: `first` answers at once when the view holds such a value,
    // else with the first later pull's value that is one.
    @Test
    fun firstWaitsForAValueItTakes() = runTest {
        val view = viewOf(Source())

        assertEquals(1, view.first { it >= 1 })
        val third = async { view.first { it >= 3 } }
        runCurrent()
        assertFalse(third.isCompleted)
        view.markDirty()
        runCurrent()
        assertFalse(third.isCompleted)
        view.markDirty()

        assertEquals(3, third.await())
    }

    // Scenario: a view over a transport pulls its kind with its arguments
    // and the digest held.
    @Test
    fun aViewOverATransportPullsItsKindWithItsArguments() = runTest {
        val transport = FakeTransport()
        val view = PulledView(
            0,
            backgroundScope,
            StandardTestDispatcher(testScheduler),
            transport,
            kind = 3u,
            args = byteArrayOf(4),
            read = ::number,
        )

        assertEquals(1, view.current())
        view.markDirty()
        assertEquals(2, view.current())

        assertEquals(listOf<UShort>(3u, 3u), transport.pulls.map { it.kind })
        assertEquals(listOf(listOf<Byte>(4), listOf<Byte>(4)), transport.pulls.map { it.args.toList() })
        assertEquals(listOf(null, digestOf(1)), transport.pulls.map { it.held })
    }

    // Scenario: a view named at the open starts from the value read from
    // the bytes the open's answer held and their digest: it pulls nothing
    // until a stale notice, then pulls sending that digest.
    @Test
    fun aViewNamedAtTheOpenStartsFromItsBytes() = runTest {
        val source = Source()
        val view = PulledView(
            5,
            backgroundScope,
            StandardTestDispatcher(testScheduler),
            pull = source::pull,
            read = ::number,
            digest = digestOf(9),
        )

        assertEquals(5, view.current())
        assertEquals(0, source.pulls)
        view.markDirty()
        assertEquals(1, view.current())
        assertEquals(listOf(digestOf(9)), source.held)
    }

    private fun TestScope.viewOf(source: Source, failed: (Throwable) -> Unit = {}) = PulledView(
        0,
        backgroundScope,
        StandardTestDispatcher(testScheduler),
        pull = source::pull,
        read = ::number,
        failed = failed,
    )
}

/** The fake's bytes: one byte, the pull's number. */
private fun number(bytes: ByteBuffer): Int = bytes.get(0).toInt()

private fun digestOf(pull: Int) = ViewDigest(pull.toLong(), 0)

private fun bytesOf(pull: Int) = ViewBytes(ByteBuffer.wrap(byteArrayOf(pull.toByte())), digestOf(pull))

/** What a pull reads: one more each time; the first waits for [gateFirst] when given. */
private class Source(private val gateFirst: CompletableDeferred<Unit>? = null) {
    var pulls = 0
    val held = mutableListOf<ViewDigest?>()
    var unchanged = false
    var failNext = false

    suspend fun pull(digest: ViewDigest?): ViewBytes? {
        pulls += 1
        held += digest
        val pull = pulls
        if (pull == 1) gateFirst?.await()
        if (failNext) {
            failNext = false
            throw ShellFailure.Failed(byteArrayOf(1))
        }
        if (unchanged) {
            unchanged = false
            return null
        }
        return bytesOf(pull)
    }
}

/** A transport whose views are one byte, the pull's number. */
private class FakeTransport : ShellTransport {
    class Pull(val kind: UShort, val args: ByteArray, val held: ViewDigest?)

    val pulls = mutableListOf<Pull>()

    override fun start() {}

    override fun resume() {}

    override suspend fun background() {}

    override suspend fun emit(event: ByteArray) {}

    override suspend fun pull(kind: UShort, args: ByteArray, held: ViewDigest?): ViewBytes? {
        pulls += Pull(kind, args, held)
        return bytesOf(pulls.size)
    }

    override suspend fun query(query: ByteArray): ByteBuffer = ByteBuffer.allocate(0)
}
