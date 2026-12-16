package ch.smithery.amboss.shell

import java.nio.ByteBuffer

/**
 * The JNI entries the app's Rust library exports (`amboss_shell_ffi`'s
 * `export_shell!`, feature `android`; `src/android.rs` documents each).
 * Each returns its value or throws a [NativeShellFailure]; `open`, `pull`,
 * `query`, `save` and `background` do their work on the calling thread, so
 * [AmbossShellRuntime] calls them on its IO dispatcher – `call`, a shell
 * function's, is made for the caller's thread. The app loads its Rust
 * library (`System.loadLibrary`) before the first call.
 */
internal object NativeShell {
    /**
     * The open's answer, its token written to `token[0]`; the handle to
     * `handle[0]`, 0 for an open that failed (its answer returned all the
     * same). Throws only why the open was not made.
     */
    @JvmStatic external fun open(message: ByteArray, views: ByteArray, handle: LongArray, token: LongArray): ByteBuffer

    @JvmStatic external fun free(shell: Long)

    @JvmStatic external fun listen(shell: Long, listener: NativeListener)

    @JvmStatic external fun start(shell: Long)

    @JvmStatic external fun resume(shell: Long)

    @JvmStatic external fun leave(shell: Long)

    @JvmStatic external fun save(shell: Long)

    /** The save of a shell not moved to the two calls: waits for no event; its leave is told before ([leave]). */
    @JvmStatic external fun background(shell: Long)

    /** The runtime receives the event – numbers it – before this returns; [answer] hears how it ended, from the runtime's thread. */
    @JvmStatic external fun emit(shell: Long, event: ByteArray, answer: NativeAnswer)

    /** The view's bytes, their digest written to [digest] and their token to `token[0]`; `null` when unchanged. */
    @JvmStatic external fun pull(
        shell: Long,
        kind: Int,
        args: ByteArray,
        held: ByteArray?,
        digest: ByteArray,
        token: LongArray,
    ): ByteBuffer?

    /** The result's bytes, their token written to `token[0]`. */
    @JvmStatic external fun query(shell: Long, query: ByteArray, token: LongArray): ByteBuffer

    /** Gives back the bytes behind a token `open`, `pull` or `query` wrote. */
    @JvmStatic external fun freeBytes(token: Long)

    /**
     * Calls the shell function of [kind] with the bytes of its arguments, on
     * the calling thread – no handle –: the bytes of its result, a
     * `ByteArray` of the JVM's own.
     */
    @JvmStatic external fun call(kind: Int, args: ByteArray): ByteArray

    /**
     * Sets the app's state at [dbPath] aside at [atMs] (milliseconds since
     * 1970-01-01 UTC), on the calling thread – no handle –: the set-aside
     * database's path. Throws why the state was not set aside (a status per
     * kind – `NO_STATE`, `NO_FREE_NAME`, `NOT_RENAMED` –, its bytes UTF-8
     * text) or why the call was not made.
     */
    @JvmStatic external fun setAside(dbPath: String, atMs: Long): String

    /**
     * Asks for the app's state at [dbPath] to be deleted at the next open – a
     * marker beside the database –, on the calling thread – no handle. Throws
     * why the call was not made.
     */
    @JvmStatic external fun deleteAtNextOpen(dbPath: String)
}

/** What the runtime tells on its threads, called from Rust. */
internal interface NativeListener {
    /** The kinds of the views a step made stale. */
    fun stale(kinds: ShortArray)

    /** A failure no domain code handled. */
    fun unhandled(message: String)

    /** The listener is used no more: replaced, the runtime ended, or its `listen` refused. */
    fun released()
}

/** How an emitted event ended, called from Rust once. */
internal interface NativeAnswer {
    /** [ShellStatus]'s status and its bytes (`null` when answered). */
    fun answered(status: Int, bytes: ByteArray?)
}

/** What every entry throws, made in Rust: the status and the bytes the C ABI hands. */
internal class NativeShellFailure(val status: Int, val bytes: ByteArray, message: String) :
    Exception(message) {
    fun shellFailure(): ShellFailure = ShellFailure.of(status, bytes)
}
