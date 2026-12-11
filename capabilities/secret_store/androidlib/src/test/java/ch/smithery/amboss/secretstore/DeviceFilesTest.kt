package ch.smithery.amboss.secretstore

import java.io.File
import java.io.IOException
import org.junit.Assert.assertArrayEquals
import org.junit.Assert.assertEquals
import org.junit.Assert.assertNull
import org.junit.Assert.assertThrows
import org.junit.Assert.assertTrue
import org.junit.Rule
import org.junit.Test
import org.junit.rules.TemporaryFolder

private val FIRST = ByteArray(16) { 1 }
private val SECOND = ByteArray(16) { 2 }

class DeviceFilesTest {

    @get:Rule val folder = TemporaryFolder()

    private val noBackup by lazy { File(folder.root, "no_backup") }
    private val home by lazy { File(noBackup, "app.secret_store/device") }
    private val aside by lazy { File(noBackup, "app.secret_store/aside") }

    /** Not killed: the app started again. */
    private fun files(disk: Disk = JvmDisk()) = DeviceFiles(home, aside, disk)

    private fun aside() = aside.list().orEmpty().toList()

    /** Every file the secrets left, wherever: all in the no-backup directory. */
    private fun everywhere() =
            folder.root.walk().filter { it.isFile }.map { it.relativeTo(folder.root).path }.toList()

    // Scenario: a secret kept on this phone alone is stored, read, replaced and deleted; nothing
    // stored is read as nothing and counts as deleted. Its file lies under the no-backup
    // directory, nowhere else.
    @Test
    fun aDeviceSecretIsStoredReplacedAndDeleted() {
        assertNull(files().get("marker"))
        files().delete("marker")
        files().put("marker", FIRST)
        assertArrayEquals(FIRST, files().get("marker"))
        files().put("marker", SECOND)
        assertArrayEquals(SECOND, files().get("marker"))
        assertEquals(listOf("no_backup/app.secret_store/device/marker"), everywhere())
        files().delete("marker")
        assertNull(files().get("marker"))
        assertEquals(emptyList<String>(), everywhere())
    }

    // Scenario: the app is killed at every step a put makes – in the middle of the writing, too.
    // Started again it reads the old secret or the new one, whole: the old one until a step, the
    // new one from then on. The put made anew goes through and leaves nothing aside.
    @Test
    fun aPutKilledAtAnyStepLeavesTheOldSecretOrTheNew() {
        for (before in listOf(null, FIRST)) {
            var read = emptyList<String>()
            var steps = 0
            do {
                folder.root.listFiles()?.forEach { it.deleteRecursively() }
                if (before != null) files().put("marker", before)
                val killed = killedIn { files(KilledAt(steps)).put("marker", SECOND) }
                val stands = files().get("marker")
                val case = "${before != null}, step $steps"
                when {
                    stands == null -> assertNull(case, before)
                    stands.contentEquals(FIRST) -> assertTrue(case, before != null)
                    else -> assertArrayEquals(case, SECOND, stands)
                }
                read = read + (if (stands.contentEquals(SECOND)) "new" else "old")
                files().put("marker", SECOND)
                assertArrayEquals(case, SECOND, files().get("marker"))
                assertEquals(case, emptyList<String>(), aside())
                steps += 1
            } while (killed)
            assertEquals(read.sortedDescending(), read)
            assertTrue(read.first() == "old" && read.last() == "new")
            assertTrue("$steps steps", steps >= 3)
        }
    }

    // Scenario: the app is killed at every step of a deletion: the secret is read whole, or there
    // is none.
    @Test
    fun aDeletionKilledAtAnyStepLeavesTheSecretOrNone() {
        var steps = 0
        do {
            folder.root.listFiles()?.forEach { it.deleteRecursively() }
            files().put("marker", FIRST)
            val killed = killedIn { files(KilledAt(steps)).delete("marker") }
            files().get("marker")?.let { assertArrayEquals("step $steps", FIRST, it) }
            if (!killed) assertNull(files().get("marker"))
            steps += 1
        } while (killed)
        assertTrue("$steps steps", steps >= 2)
    }

    // Scenario: the storage is full while the new one is written, or the renaming is refused: the
    // put is an error, the old one stands, nothing is left aside. The folder not synced after the
    // renaming: an error too, and the new one is what is read.
    @Test
    fun aPutRefusedLeavesTheOldSecretOrTellsTheNew() {
        files().put("marker", FIRST)
        for (disk in listOf(Refusing("write"), Refusing("rename"))) {
            assertThrows(IOException::class.java) { files(disk).put("marker", SECOND) }
            assertArrayEquals(FIRST, files().get("marker"))
            assertEquals(emptyList<String>(), aside())
        }
        assertThrows(IOException::class.java) { files(Refusing("sync")).put("marker", SECOND) }
        assertArrayEquals(SECOND, files().get("marker"))
    }

    // Scenario: a file was left aside, whole or a part. It is never read, and the next put
    // deletes it.
    @Test
    fun aFileLeftAsideIsNeverRead() {
        killedIn { files(KilledAt(1)).put("marker", FIRST) }
        assertEquals(listOf("marker"), aside())
        assertNull(files().get("marker"))
        files().put("other", SECOND)
        assertEquals(emptyList<String>(), aside())
        assertNull(files().get("marker"))
    }

    // Scenario: a file that cannot be deleted is an error, not "deleted"; a folder in the file's
    // place is refused by the system, which throws nothing.
    @Test
    fun whatTheSystemRefusesIsAnError() {
        files().put("marker", FIRST)
        assertThrows(IOException::class.java) { files(Refusing("delete")).delete("marker") }
        assertArrayEquals(FIRST, files().get("marker"))
        File(home, "held/inside").mkdirs()
        assertThrows(IOException::class.java) { files().put("held", SECOND) }
        assertThrows(IOException::class.java) { files().delete("held") }
    }
}
