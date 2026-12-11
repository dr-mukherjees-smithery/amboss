package ch.smithery.amboss.secretstore

import java.io.File
import java.io.IOException

/**
 * The files of the secrets kept on this phone alone, each the bytes alone under its name in
 * [home] – under the app's no-backup files, so no backup and no move to another phone takes them.
 * A new one is written whole [aside] and renamed over the one it replaces: cut short at any step,
 * the old one is read or the new one. What lies aside is read by nobody.
 */
internal class DeviceFiles(
        private val home: File,
        private val aside: File,
        private val disk: Disk
) {

    /** The bytes stored under [name], null where nothing is. */
    fun get(name: String): ByteArray? = File(home, name).takeIf { it.exists() }?.readBytes()

    /**
     * An error before the renaming leaves the old one to be read; one after it – the directory not
     * synced – the new one, which a power loss may take back.
     */
    @Throws(IOException::class)
    fun put(name: String, bytes: ByteArray) {
        clearAside()
        home.mkdirs()
        aside.mkdirs()
        val written = File(aside, name)
        try {
            disk.write(written, bytes)
            disk.rename(written, File(home, name))
        } catch (error: IOException) {
            written.delete()
            throw error
        }
        disk.sync(home)
    }

    /** Nothing stored under [name] counts as deleted. */
    @Throws(IOException::class)
    fun delete(name: String) {
        clearAside()
        val file = File(home, name)
        if (file.exists()) {
            disk.delete(file)
            disk.sync(home)
        }
    }

    /** What a kill left there, of whichever secret. */
    private fun clearAside() = aside.listFiles().orEmpty().forEach { disk.delete(it) }
}
