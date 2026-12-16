package ch.smithery.amboss.shell

import java.nio.ByteBuffer
import java.util.concurrent.locks.ReentrantReadWriteLock
import kotlin.concurrent.read
import kotlin.concurrent.write
import kotlinx.coroutines.CompletableDeferred
import kotlinx.coroutines.CoroutineDispatcher
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.channels.Channel
import kotlinx.coroutines.channels.SendChannel
import kotlinx.coroutines.flow.Flow
import kotlinx.coroutines.flow.receiveAsFlow
import kotlinx.coroutines.withContext

/**
 * The app's Rust runtime through amboss_shell_ffi's JNI entries, which the
 * app's Rust library exports (`export_shell!`, feature `android`). No call
 * blocks the main thread: the ones that do work run on [io], an emitted
 * event's answer comes from the runtime's thread. Bytes the runtime
 * hands are read where it wrote them, through a read-only direct buffer,
 * given back once the buffer is unreachable ([HandedBytes]). Three calls
 * answer as they return, without a runtime: a shell function's ([call]),
 * setting the state aside ([setAside]) and asking for its deletion at the
 * next open ([deleteAtNextOpen]).
 *
 * [close] gives the runtime back once no call holds it.
 */
class AmbossShellRuntime private constructor(
    shell: Long,
    private val io: CoroutineDispatcher,
) : ShellTransport, AutoCloseable {
    /** Calls hold it to read [shell]; [close] to end it. */
    private val lock = ReentrantReadWriteLock()

    /** The handle; 0 once closed, which every entry refuses as not made. */
    private var shell = shell

    companion object {
        /**
         * Opens the app with [message] – the bytes of its `OpenMessage`, which
         * the typed layer's `ShellOpen.message(open)` writes: the database's
         * path (created when missing) and what else the app's start needs –,
         * on [io], naming in [views] the views to show first – the bytes of an
         * `OpenViews`, which `ShellOpen.views(views)` writes; none for no
         * views. Either end of the open hands its answer, an `OpenAnswer` the
         * typed layer reads: the app's constants, and the views named – each
         * one's bytes and their digest, where its [PulledView] starts
         * (`digest`) – or the error the open failed with. Listen before the
         * first call that does work ([start], [emit], [resume], [leave], [save]):
         * then no stale notice after the answer's views is missed. Throws
         * [ShellFailure.NotMade] with the reason when the open was not made at
         * all. The app's Rust library is loaded already.
         */
        suspend fun open(
            message: ByteArray,
            views: ByteArray = ByteArray(0),
            io: CoroutineDispatcher = Dispatchers.IO,
        ): ShellOpening = withContext(io) {
            val handle = LongArray(1)
            val token = LongArray(1)
            val raw = native { NativeShell.open(message, views, handle, token) }
            val answer = HandedBytes.runtime.hand(raw, token[0], NativeShell::freeBytes)
            if (handle[0] == 0L) {
                ShellOpening.Failed(answer)
            } else {
                ShellOpening.Opened(AmbossShellRuntime(handle[0], io), answer)
            }
        }

        /**
         * Calls the shell function of [kind] (`ShellFnKind`'s value; the app's
         * `#[amboss::shell_fn]`s) with the bytes of its arguments and returns
         * the bytes of its result – on the calling thread, as the call
         * returns: a pure function of the core, which needs no open runtime
         * and may be called once per frame. What the typed layer's `ShellFns`
         * is made over: `ShellFns(AmbossShellRuntime::call)`. Throws
         * [ShellFailure.Failed] with the `ErrorMessage` – an argument refused,
         * the function's own error –, or [ShellFailure.NotMade] with the
         * reason. The app's Rust library is loaded already.
         */
        @JvmStatic
        fun call(kind: Int, args: ByteArray): ByteArray = native { NativeShell.call(kind, args) }

        /**
         * Sets the app's state at [dbPath] – the open message's path – aside at
         * [atMs] (milliseconds since 1970-01-01 UTC; now unless given): the
         * database and the files beside it are renamed to
         * `<name>.set-aside-<UTC time>`, nothing deleted, nothing overwritten,
         * so the next open there starts empty and the old state stays whole.
         * On the calling thread, no runtime: after an open that failed, before
         * the next open. Returns the set-aside database's path. Throws
         * [NotSetAside] with its kind and why – no state at the path, every
         * name taken, a rename refused (the renames before it undone), the
         * call not made. The app's Rust library is loaded already.
         */
        @JvmStatic
        @JvmOverloads
        fun setAside(dbPath: String, atMs: Long = System.currentTimeMillis()): String =
            try {
                NativeShell.setAside(dbPath, atMs)
            } catch (failure: NativeShellFailure) {
                throw NotSetAside(NotSetAside.Kind.of(failure.status), failure.bytes.decodeToString())
            }

        /**
         * Asks for the app's state at [dbPath] – the open message's path – to
         * be deleted at the next open: a marker beside the database, which the
         * app's open hands the store's deletion before its store opens. The
         * runtime that is open goes on as it is – an app's "Delete all data"
         * where it cannot be closed in the process. On the calling thread, no
         * runtime. Throws [ShellFailure.NotMade] with the reason – a blank
         * path, a marker not written. The app's Rust library is loaded
         * already.
         */
        @JvmStatic
        fun deleteAtNextOpen(dbPath: String) = native { NativeShell.deleteAtNextOpen(dbPath) }

        private inline fun <T> native(call: () -> T): T =
            try {
                call()
            } catch (failure: NativeShellFailure) {
                throw failure.shellFailure()
            }
    }

    /**
     * The runtime's notices from now on: a view kind per stale view of each
     * step, and the failures no domain code handled. A second call ends the
     * first one's flows; so does [close].
     */
    fun listen(): ShellNotices {
        val stale = Channel<UShort>(Channel.UNLIMITED)
        val unhandled = Channel<String>(Channel.UNLIMITED)
        holding { NativeShell.listen(it, Listening(stale, unhandled)) }
        return ShellNotices(stale.receiveAsFlow(), unhandled.receiveAsFlow())
    }

    override fun start() = holding { NativeShell.start(it) }

    override fun resume() = holding { NativeShell.resume(it) }

    override fun leave() = holding { NativeShell.leave(it) }

    override suspend fun save() = withContext(io) { holding { NativeShell.save(it) } }

    /** The leave is told before the call suspends, then everything is written on [io]. */
    override suspend fun background() {
        leave()
        withContext(io) { holding { NativeShell.background(it) } }
    }

    override suspend fun emit(event: ByteArray) {
        val answer = CompletableDeferred<ShellFailure?>()
        holding { NativeShell.emit(it, event, Answering(answer)) }
        answer.await()?.let { throw it }
    }

    override suspend fun pull(kind: UShort, args: ByteArray, held: ViewDigest?): ViewBytes? =
        withContext(io) {
            val digest = ByteArray(ViewDigest.DIGEST_BYTES)
            val token = LongArray(1)
            holding { NativeShell.pull(it, kind.toInt(), args, held?.toBytes(), digest, token) }
                ?.let { raw ->
                    ViewBytes(HandedBytes.runtime.hand(raw, token[0], NativeShell::freeBytes), ViewDigest.of(digest))
                }
        }

    override suspend fun query(query: ByteArray): ByteBuffer = withContext(io) {
        val token = LongArray(1)
        val raw = holding { NativeShell.query(it, query, token) }
        HandedBytes.runtime.hand(raw, token[0], NativeShell::freeBytes)
    }

    /** Gives the runtime back, once no call holds it; later calls are not made. */
    override fun close() = lock.write {
        if (shell != 0L) {
            NativeShell.free(shell)
            shell = 0L
        }
    }

    private inline fun <T> holding(call: (Long) -> T): T = lock.read { native { call(shell) } }
}

/**
 * Why the app's state was not set aside ([AmbossShellRuntime.setAside]): its
 * [kind], which a start-failed screen tells and offers by, and the text to
 * show and to copy for a report.
 */
class NotSetAside(val kind: Kind, val reason: String) : Exception(reason) {
    /** The kinds, each a status of `amboss_shell_set_aside`. */
    enum class Kind {
        /** No state lies at the path, nor beside it: nothing to set aside – the next open there starts empty all the same. */
        NoState,

        /** Every name to set the state aside under is taken. */
        NoFreeName,

        /** The file system refused a rename: the renames before it were undone – but the files the text names. */
        NotRenamed,

        /** The call was not made: a path that is no UTF-8 or blank, a panic. */
        NotMade,
        ;

        companion object {
            /** The kind a status names; any other than the three is a call not made. */
            internal fun of(status: Int): Kind = when (status) {
                ShellStatus.NO_STATE -> NoState
                ShellStatus.NO_FREE_NAME -> NoFreeName
                ShellStatus.NOT_RENAMED -> NotRenamed
                else -> NotMade
            }
        }
    }
}

/**
 * How an open ended ([AmbossShellRuntime.open]): either way with the bytes
 * of its answer, an `OpenAnswer` – the app's constants beside the outcome –,
 * read-only and handed as a query's result is.
 */
sealed class ShellOpening(val answer: ByteBuffer) {
    /** The app is open: its runtime, and the answer with the views named, each one's bytes and their digest. */
    class Opened(val runtime: AmbossShellRuntime, answer: ByteBuffer) : ShellOpening(answer)

    /** The app is not open: the answer with the error and its text. */
    class Failed(answer: ByteBuffer) : ShellOpening(answer)
}

/** The runtime's notices, as [AmbossShellRuntime.listen] hands them. */
class ShellNotices(
    /** The kinds (`ViewKind`'s values) of the views each step made stale, one element per kind. */
    val stale: Flow<UShort>,
    /** Failures no domain code handled: a bug to fix with a failure path. */
    val unhandled: Flow<String>,
)

private class Listening(
    private val stale: SendChannel<UShort>,
    private val unhandled: SendChannel<String>,
) : NativeListener {
    override fun stale(kinds: ShortArray) {
        for (kind in kinds) stale.trySend(kind.toUShort())
    }

    override fun unhandled(message: String) {
        unhandled.trySend(message)
    }

    override fun released() {
        stale.close()
        unhandled.close()
    }
}

private class Answering(private val answer: CompletableDeferred<ShellFailure?>) : NativeAnswer {
    override fun answered(status: Int, bytes: ByteArray?) {
        answer.complete(
            if (status == ShellStatus.ANSWERED) null else ShellFailure.of(status, bytes ?: ByteArray(0)),
        )
    }
}
