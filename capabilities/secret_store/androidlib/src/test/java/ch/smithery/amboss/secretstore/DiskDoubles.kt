package ch.smithery.amboss.secretstore

import java.io.File
import java.io.IOException

/** A JVM syncs no directory: the file system's own order is the test's. */
internal open class JvmDisk : Disk() {
    override fun sync(folder: File) = Unit
}

internal class Killed : Error()

internal fun killedIn(call: () -> Unit): Boolean =
        try {
            call()
            false
        } catch (_: Killed) {
            true
        }

/** Kills the app before its step [last], counted from 0; a writing in the middle of it. */
internal class KilledAt(private val last: Int) : JvmDisk() {
    private var step = 0

    private fun step(half: () -> Unit, whole: () -> Unit) {
        if (step == last) {
            half()
            throw Killed()
        }
        step += 1
        whole()
    }

    override fun write(file: File, bytes: ByteArray) =
            step({ file.writeBytes(bytes.copyOf(bytes.size / 2)) }) { super.write(file, bytes) }

    override fun rename(from: File, to: File) = step({}) { super.rename(from, to) }

    override fun delete(file: File) = step({}) { super.delete(file) }

    override fun sync(folder: File) = step({}) { super.sync(folder) }
}

internal class Refusing(private val call: String) : JvmDisk() {
    private fun refused(name: String) {
        if (name == call) throw IOException("$name refused")
    }

    override fun write(file: File, bytes: ByteArray) {
        if (call == "write") file.writeBytes(bytes.copyOf(bytes.size / 2))
        refused("write")
        super.write(file, bytes)
    }

    override fun rename(from: File, to: File) {
        refused("rename")
        super.rename(from, to)
    }

    override fun delete(file: File) {
        refused("delete")
        super.delete(file)
    }

    override fun sync(folder: File) {
        refused("sync")
        super.sync(folder)
    }
}
