package ch.smithery.amboss.secretstore

import java.io.File
import java.io.FileOutputStream
import java.io.IOException

/** What [DeviceFiles] does to the disk. */
internal abstract class Disk {

    /** [bytes] in [file], on the disk when it returns. */
    @Throws(IOException::class)
    open fun write(file: File, bytes: ByteArray) =
            FileOutputStream(file).use { out ->
                out.write(bytes)
                out.fd.sync()
            }

    /** In one step, over what is there. */
    @Throws(IOException::class)
    open fun rename(from: File, to: File) {
        if (!from.renameTo(to)) throw IOException("The secret's file could not be replaced")
    }

    /** A file that is not there counts as deleted. */
    @Throws(IOException::class)
    open fun delete(file: File) {
        if (!file.delete() && file.exists()) throw IOException("The secret's file could not be deleted")
    }

    /** What was renamed and deleted in [folder] outlives a power loss when it returns. */
    @Throws(IOException::class) abstract fun sync(folder: File)
}
