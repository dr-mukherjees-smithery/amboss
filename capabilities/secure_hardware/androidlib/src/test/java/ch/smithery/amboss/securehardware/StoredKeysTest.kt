package ch.smithery.amboss.securehardware

import android.content.SharedPreferences
import java.io.IOException
import java.io.InputStream
import java.io.OutputStream
import java.security.Key
import java.security.KeyPairGenerator
import java.security.KeyStore
import java.security.KeyStoreException
import java.security.KeyStoreSpi
import java.security.PublicKey
import java.security.UnrecoverableKeyException
import java.security.cert.Certificate
import java.util.Collections
import java.util.Enumeration
import java.util.concurrent.Callable
import java.util.concurrent.Executors
import java.util.concurrent.Future
import java.util.concurrent.TimeUnit
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertThrows
import org.junit.Assert.assertTrue
import org.junit.Test

class StoredKeysTest {
    private val phone = Phone()

    private fun keys() = phone.startAgain()

    private fun StoredKeys.both(tag: String) = Pair(privatePart(tag), publicPart(tag))

    // Scenario: a key is stored, read and deleted. What is stored is what it was before this was
    // built: each half under the tag and its ending.
    @Test
    fun aKeyIsStoredReadAndDeleted() {
        val keys = keys()
        assertFalse(keys.has("leaf_1"))
        assertEquals(Pair(null, null), keys.both("leaf_1"))
        keys.store("leaf_1", "private", "public")
        assertTrue(keys.has("leaf_1"))
        assertEquals(Pair("private", "public"), keys.both("leaf_1"))
        assertEquals(mapOf("leaf_1.priv" to "private", "leaf_1.pub" to "public"), phone.file)
        assertEquals(listOf("leaf_1"), keys.tagsBeginningWith("leaf_"))
        keys.delete(listOf("leaf_1"))
        assertFalse(keys.has("leaf_1"))
        assertEquals(emptyMap<String, String>(), phone.file)
    }

    // Scenario: the app is killed, or the power lost, right after a call answered. The new key is
    // there, the deleted one is not: nothing is written behind the call's back.
    @Test
    fun whatACallAnsweredIsOnTheDisk() {
        keys().store("leaf_1", "private", "public")
        assertEquals(Pair("private", "public"), keys().both("leaf_1"))
        phone.losePower()
        assertEquals(Pair("private", "public"), keys().both("leaf_1"))
        keys().delete(listOf("leaf_1"))
        assertFalse(keys().has("leaf_1"))
        phone.losePower()
        assertFalse(keys().has("leaf_1"))
    }

    // Scenario: the app is killed in the middle of a call: the old state or the new one, a key's
    // two halves of the same – for a first key, a second one under the tag, a deletion.
    @Test
    fun aCallKilledLeavesTheOldStateOrTheNew() {
        for (kill in listOf(Write.KilledBefore, Write.KilledAfter)) {
            for (old in listOf(Pair(null, null), Pair("old private", "old public"))) {
                for (new in listOf(Pair(null, null), Pair("new private", "new public"))) {
                    phone.file = emptyMap()
                    val (oldPrivate, oldPublic) = old
                    if (oldPrivate != null && oldPublic != null) {
                        keys().store("leaf_1", oldPrivate, oldPublic)
                    }
                    val keys = keys()
                    phone.next = kill
                    val killed = killedIn {
                        val (newPrivate, newPublic) = new
                        if (newPrivate != null && newPublic != null) {
                            keys.store("leaf_1", newPrivate, newPublic)
                        } else {
                            keys.delete(listOf("leaf_1"))
                        }
                    }
                    assertEquals(killed, old != new || new.first != null)
                    val stands = if (kill == Write.KilledAfter) new else old
                    assertEquals("$kill: $old -> $new", stands, keys().both("leaf_1"))
                }
            }
        }
    }

    // Scenario: the storage is full. The call is an error and changes nothing: the app that goes
    // on reads what it read before – no key whose private half a restart would not find –, and
    // the next write that lands does not carry the refused one.
    @Test
    fun aCallRefusedChangesNothing() {
        keys().store("leaf_1", "private", "public")
        for (refusal in listOf(Write.Refused, Write.NotSynced)) {
            val keys = keys()
            phone.next = refusal
            assertThrows(IOException::class.java) { keys.store("leaf_2", "private 2", "public 2") }
            assertFalse(keys.has("leaf_2"))
            phone.next = refusal
            assertThrows(IOException::class.java) { keys.store("leaf_1", "private 3", "public 3") }
            assertEquals(Pair("private", "public"), keys.both("leaf_1"))
            phone.next = refusal
            assertThrows(IOException::class.java) { keys.delete(listOf("leaf_1")) }
            assertEquals(Pair("private", "public"), keys.both("leaf_1"))

            keys.store("leaf_4", "private 4", "public 4")
            for (read in listOf(keys, keys())) {
                assertEquals(Pair("private", "public"), read.both("leaf_1"))
                assertFalse(read.has("leaf_2"))
                assertTrue(read.has("leaf_4"))
            }
        }
    }

    // Scenario: another thread reads while a key is written – Android shows the edit already –, and
    // the write is refused. Nothing was told of the key.
    @Test
    fun nothingIsReadThatIsNotOnTheDiskYet() {
        val keys = keys()
        val read = Executors.newCachedThreadPool()
        val told = mutableListOf<Future<Any?>>()
        phone.next = Write.Refused
        phone.during = {
            told += read.submit(Callable { keys.has("leaf_1") })
            told += read.submit(Callable { keys.publicPart("leaf_1") })
            told += read.submit(Callable { keys.privatePart("leaf_1") })
            told += read.submit(Callable { keys.tagsBeginningWith("") })
            told.forEach { runCatching { it.get(50, TimeUnit.MILLISECONDS) } }
        }
        assertThrows(IOException::class.java) { keys.store("leaf_1", "private", "public") }
        read.shutdown()
        assertEquals(listOf(false, null, null, emptyList<String>()), told.map { it.get() })
    }

    // Scenario: the throwaway keys of 32 runs go in one write; one that is not there costs none.
    @Test
    fun manyAreDeletedInOneWrite() {
        val keys = keys()
        val tags = (1..32).map { "app.ephemeral.$it" }
        (tags + "leaf_1").forEach { keys.store(it, "private", "public") }
        phone.writes = 0
        keys.delete(tags + "app.ephemeral.gone")
        assertEquals(1, phone.writes)
        assertEquals(listOf("leaf_1"), keys().tagsBeginningWith(""))
        keys.delete(tags)
        keys.delete(emptyList())
        assertEquals(1, phone.writes)
        tags.forEach { keys.store(it, "private", "public") }
        phone.writes = 0
        assertEquals(emptyMap<String, Exception>(), deleteIn(store(), keys, tags))
        assertEquals(1, phone.writes)
    }

    // Scenario: both backends hold a key under the tag; the software one is the one used. The
    // deletion is killed, or refused: that one stands, whole, or there is none – never the other.
    @Test
    fun theKeyInUseIsTheLastThatGoes() {
        for (write in Write.entries) {
            val store = store("leaf_1")
            keys().store("leaf_1", "private", "public")
            phone.next = write
            val tags = listOf("leaf_0", "leaf_1", "leaf_2")
            var refused = emptySet<String>()
            val killed = killedIn { refused = deleteIn(store, keys(), tags).keys }
            assertFalse("$write", store.containsAlias("leaf_1"))
            when (write) {
                Write.Lands, Write.KilledAfter -> assertFalse("$write", keys().has("leaf_1"))
                else -> assertEquals("$write", Pair("private", "public"), keys().both("leaf_1"))
            }
            assertEquals(write == Write.KilledBefore || write == Write.KilledAfter, killed)
            val refuses = write == Write.Refused || write == Write.NotSynced
            assertEquals("$write", if (refuses) setOf("leaf_1") else emptySet(), refused)
        }
    }

    // Scenario: the Keystore refuses one key of three. The others go from both backends; the
    // software key of the refused one – the one in use – stays, and the refusal is the error.
    @Test
    fun aKeyTheKeystoreRefusesKeepsNoOther() {
        val tags = listOf("a", "b", "c")
        val store = store("a", "b", "c", refuses = "b")
        tags.forEach { keys().store(it, "private", "public") }
        val refusals = deleteIn(store, keys(), tags)
        assertEquals(listOf("b" to "refused: b"), refusals.map { (tag, why) -> tag to why.message })
        assertEquals(listOf("b"), keys().tagsBeginningWith(""))
        assertEquals(listOf("b"), keyPairTags(store, ""))
    }

    // Scenario: a key stands under a tag, whichever backend holds it, and whatever kind it is: no
    // new one is made over it. A Keystore that cannot tell – it says so of a key alone – is an
    // error, not a tag that is free.
    @Test
    fun aKeyStandsUnderATagInEitherBackend() {
        val store = store("in the Keystore")
        keys().store("software", "private", "public")
        assertTrue(stands(store, keys(), "in the Keystore"))
        assertTrue(stands(store, keys(), "software"))
        assertFalse(stands(store, keys(), "none"))
        deleteIn(store, keys(), listOf("in the Keystore", "none"))
        assertFalse(stands(store, keys(), "in the Keystore"))
        assertTrue(stands(store, keys(), "software"))

        val fails = store("a", tellsNot = true)
        assertThrows(UnrecoverableKeyException::class.java) { stands(fails, keys(), "a") }
        assertTrue(stands(fails, keys(), "software"))
    }

    // Scenario: what Rust reads of refused keys: each tag and why, both ended by a zero byte, a
    // reason told twice, too – and none in a reason.
    @Test
    fun refusalsAreToldWithTheirTags() {
        assertEquals("", told(emptyMap()).decodeToString())
        val why = "java.io.IOException: why"
        val refusals = mapOf("ü" to IOException("why"), "b" to IOException("why"))
        assertEquals(
                "ü\u0000$why\u0000b\u0000$why\u0000", told(refusals).decodeToString())
        assertEquals(
                "b\u0000java.io.IOException: a b\u0000",
                told(mapOf("b" to IOException("a\u0000b"))).decodeToString())
    }

    // Scenario: a list of tags that Rust hands back: read as it is written.
    @Test
    fun aListOfTagsIsReadAsItIsWritten() {
        for (tags in listOf(emptyList(), listOf("a.b"), listOf("a.b", "ü"))) {
            assertEquals(tags, tagsOf(listed(tags)))
        }
    }

    private fun store(
            vararg tags: String,
            refuses: String? = null,
            tellsNot: Boolean = false
    ): KeyStore =
            RefusingStore(refuses, tellsNot).apply {
                load(null, null)
                tags.forEach { setKeyEntry(it, pair.private, null, arrayOf(certificate)) }
            }
}

private val pair = KeyPairGenerator.getInstance("EC").generateKeyPair()

/** A key pair's entry holds a certificate; nothing here reads it. */
private val certificate =
        object : Certificate("test") {
            override fun getEncoded() = pair.public.encoded
            override fun getPublicKey() = pair.public
            override fun verify(key: PublicKey) = Unit
            override fun verify(key: PublicKey, provider: String) = Unit
            override fun toString() = "a certificate"
        }

/**
 * A key store that refuses to delete the key under one tag, or that – as Android's – tells of none
 * when it fails, and throws only where a key is asked for.
 */
private class RefusingStore(refuses: String?, tellsNot: Boolean) :
        KeyStore(Spi(refuses, tellsNot), null, "test") {
    private class Spi(private val refuses: String?, private val tellsNot: Boolean) :
            KeyStoreSpi() {
        private val tags = mutableSetOf<String>()

        override fun engineLoad(stream: InputStream?, password: CharArray?) = Unit
        override fun engineSetKeyEntry(
                alias: String,
                key: Key,
                password: CharArray?,
                chain: Array<out Certificate>
        ) {
            tags += alias
        }
        override fun engineDeleteEntry(alias: String) {
            if (alias == refuses) throw KeyStoreException("refused: $alias")
            tags -= alias
        }
        override fun engineAliases(): Enumeration<String> = Collections.enumeration(tags.toList())
        override fun engineContainsAlias(alias: String) = !tellsNot && alias in tags
        override fun engineIsKeyEntry(alias: String) = alias in tags
        override fun engineEntryInstanceOf(
                alias: String,
                kind: Class<out KeyStore.Entry>
        ) = alias in tags && kind == KeyStore.PrivateKeyEntry::class.java
        override fun engineIsCertificateEntry(alias: String) = false
        override fun engineSize() = tags.size
        override fun engineGetKey(alias: String, password: CharArray?): Key? {
            if (tellsNot) throw UnrecoverableKeyException("no answer")
            return pair.private.takeIf { alias in tags }
        }
        override fun engineGetCertificateChain(alias: String) = throw Error("not used")
        override fun engineGetCertificate(alias: String) = throw Error("not used")
        override fun engineGetCreationDate(alias: String) = throw Error("not used")
        override fun engineSetKeyEntry(
                alias: String,
                key: ByteArray,
                chain: Array<out Certificate>?
        ) = throw Error("not used")
        override fun engineSetCertificateEntry(alias: String, cert: Certificate) =
                throw Error("not used")
        override fun engineGetCertificateAlias(cert: Certificate) = throw Error("not used")
        override fun engineStore(stream: OutputStream?, password: CharArray?) =
                throw Error("not used")
    }
}

private class Killed : Error()

private fun killedIn(call: () -> Unit): Boolean =
        try {
            call()
            false
        } catch (_: Killed) {
            true
        }

/** What becomes of the next write of the file; the ones after it land. */
private enum class Write {
    Lands,
    Refused,
    NotSynced,
    KilledBefore,
    KilledAfter
}

/** The file of a phone's preferences, and the app that reads it. */
private class Phone {
    var file = emptyMap<String, String>()
    var next = Write.Lands
    var writes = 0
    var during: () -> Unit = {}
    private var lasting = file
    private var notSynced = false

    /** The app started again: it reads the file; what was not written yet is gone. */
    fun startAgain() = StoredKeys(Preferences(this)) {
        if (notSynced) {
            notSynced = false
            throw IOException("not synced")
        }
        lasting = file
    }

    /** The file is the one that was there when its directory was last synced. */
    fun losePower() {
        file = lasting
    }

    fun write(memory: Map<String, String>): Boolean {
        val now = next
        next = Write.Lands
        val meanwhile = during
        during = {}
        meanwhile()
        if (now == Write.KilledBefore) throw Killed()
        if (now == Write.Refused) return false
        file = memory
        writes += 1
        if (now == Write.KilledAfter) throw Killed()
        notSynced = now == Write.NotSynced
        return true
    }
}

/** As Android's: an edit is seen at once, `apply` writes later – here never –, `commit` now. */
private class Preferences(private val phone: Phone) : SharedPreferences {
    private val memory = phone.file.toMutableMap()

    override fun getAll(): Map<String, *> = memory.toMap()
    override fun getString(key: String, default: String?) = memory[key] ?: default
    override fun contains(key: String) = memory.containsKey(key)
    override fun edit(): SharedPreferences.Editor = Edit()
    override fun getStringSet(key: String, default: Set<String>?) = throw Error("not used")
    override fun getInt(key: String, default: Int) = throw Error("not used")
    override fun getLong(key: String, default: Long) = throw Error("not used")
    override fun getFloat(key: String, default: Float) = throw Error("not used")
    override fun getBoolean(key: String, default: Boolean) = throw Error("not used")
    override fun registerOnSharedPreferenceChangeListener(
            listener: SharedPreferences.OnSharedPreferenceChangeListener
    ) = throw Error("not used")
    override fun unregisterOnSharedPreferenceChangeListener(
            listener: SharedPreferences.OnSharedPreferenceChangeListener
    ) = throw Error("not used")

    private inner class Edit : SharedPreferences.Editor {
        private val changes = mutableMapOf<String, String?>()

        override fun putString(key: String, value: String?) = apply { changes[key] = value }
        override fun remove(key: String) = apply { changes[key] = null }
        override fun apply() {
            changes.forEach { (key, value) ->
                if (value == null) memory.remove(key) else memory[key] = value
            }
        }
        override fun commit(): Boolean {
            apply()
            return phone.write(memory.toMap())
        }
        override fun putStringSet(key: String, value: Set<String>?) = throw Error("not used")
        override fun putInt(key: String, value: Int) = throw Error("not used")
        override fun putLong(key: String, value: Long) = throw Error("not used")
        override fun putFloat(key: String, value: Float) = throw Error("not used")
        override fun putBoolean(key: String, value: Boolean) = throw Error("not used")
        override fun clear() = throw Error("not used")
    }
}
