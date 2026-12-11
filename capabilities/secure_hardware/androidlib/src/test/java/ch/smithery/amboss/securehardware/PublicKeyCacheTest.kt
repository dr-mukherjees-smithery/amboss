package ch.smithery.amboss.securehardware

import java.io.IOException
import org.junit.Assert.assertArrayEquals
import org.junit.Assert.assertEquals
import org.junit.Assert.assertNull
import org.junit.Assert.assertThrows
import org.junit.Test

class PublicKeyCacheTest {
    private val cache = PublicKeyCache()
    private var asked = 0

    private fun read(tag: String, key: Int?): ByteArray? =
            cache.read(tag) {
                asked += 1
                key?.let { byteArrayOf(it.toByte()) }
            }

    // Scenario: a key is asked for again and again: the backends are asked once. Another tag's is
    // another key; one that is not there is asked for each time.
    @Test
    fun aKeyIsReadOnce() {
        repeat(3) { assertArrayEquals(byteArrayOf(1), read("leaf_1", 1)) }
        assertEquals(1, asked)
        assertArrayEquals(byteArrayOf(2), read("leaf_2", 2))
        assertArrayEquals(byteArrayOf(1), read("leaf_1", 1))
        assertEquals(3, asked)
        repeat(2) { assertNull(read("none", null)) }
        assertEquals(5, asked)
    }

    // Scenario: a key is deleted, or made: what was read before is not told any more – nor is it
    // where the deletion is refused half-way, or was under way while the key was read.
    @Test
    fun aKeyThatChangedIsReadAnew() {
        read("leaf_1", 1)
        assertEquals("done", cache.changing { "done" })
        assertNull(read("leaf_1", null))

        read("leaf_1", 1)
        assertThrows(IOException::class.java) { cache.changing { throw IOException("refused") } }
        assertArrayEquals(byteArrayOf(2), read("leaf_1", 2))

        cache.changing { read("leaf_1", 1) }
        assertNull(read("leaf_1", null))

        val meanwhile =
                cache.read("leaf_1") {
                    cache.changing {}
                    byteArrayOf(1)
                }
        assertArrayEquals(byteArrayOf(1), meanwhile)
        assertArrayEquals(byteArrayOf(2), read("leaf_1", 2))
    }
}
