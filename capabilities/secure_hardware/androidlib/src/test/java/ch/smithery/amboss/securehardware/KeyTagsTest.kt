package ch.smithery.amboss.securehardware

import java.security.KeyPair
import java.security.KeyPairGenerator
import java.security.KeyStore
import java.security.PublicKey
import java.security.cert.Certificate
import java.security.spec.ECGenParameterSpec
import javax.crypto.spec.SecretKeySpec
import org.junit.Assert.assertArrayEquals
import org.junit.Assert.assertEquals
import org.junit.Test

class KeyTagsTest {
    private val pair: KeyPair =
            KeyPairGenerator.getInstance("EC")
                    .apply { initialize(ECGenParameterSpec("secp256r1")) }
                    .generateKeyPair()

    /** A key pair's entry holds a certificate; nothing here reads it. */
    private val certificate =
            object : Certificate("test") {
                override fun getEncoded() = pair.public.encoded
                override fun getPublicKey() = pair.public
                override fun verify(key: PublicKey) = Unit
                override fun verify(key: PublicKey, provider: String) = Unit
                override fun toString() = "a certificate"
            }

    private val protection = KeyStore.PasswordProtection("password".toCharArray())

    private fun store(): KeyStore = KeyStore.getInstance("JCEKS").apply { load(null, null) }

    private fun KeyStore.keyPair(tag: String) =
            setEntry(tag, KeyStore.PrivateKeyEntry(pair.private, arrayOf(certificate)), protection)

    // Scenario: the key store holds key pairs of earlier runs, the device's, a secret key – the
    // one that wraps the software keys is one – and a certificate. Listed are the key pairs that
    // begin with the prefix, a secret key or a certificate of such a name is not.
    @Test
    fun the_key_pairs_that_begin_so_are_listed() {
        val store = store()
        for (tag in listOf("app.ephemeral.1", "app.ephemeral.2", "leaf_1", "other.app.ephemeral.1")) {
            store.keyPair(tag)
        }
        val secret = KeyStore.SecretKeyEntry(SecretKeySpec(ByteArray(32), "AES"))
        store.setEntry("app.ephemeral.wrap", secret, protection)
        store.setCertificateEntry("app.ephemeral.certificate", certificate)
        assertEquals(
                listOf("app.ephemeral.1", "app.ephemeral.2"),
                keyPairTags(store, "app.ephemeral.").sorted())
        assertEquals(emptyList<String>(), keyPairTags(store(), "app.ephemeral."))
    }

    // Scenario: the software keys of a phone below Android 12: a key is listed once, by its
    // private part, whatever its tag ends with.
    @Test
    fun the_software_keys_that_begin_so_are_listed() {
        val names =
                setOf("app.ephemeral.1.priv", "app.ephemeral.1.pub", "app.ephemeral.2.pub",
                        "app.ephemeral.priv.priv", "app.ephemeral.priv.pub", "leaf_1.priv",
                        "leaf_1.pub", "app.ephemeral.", ".priv")
        assertEquals(
                listOf("app.ephemeral.1", "app.ephemeral.priv"),
                softwareKeyTags(names, "app.ephemeral.").sorted())
    }

    // Scenario: the list's bytes, as Rust's `tags_of` reads them; a key in both backends is in it
    // once.
    @Test
    fun a_list_is_its_tags_each_ended_by_a_zero_byte() {
        assertArrayEquals(ByteArray(0), listed(emptyList()))
        assertArrayEquals("a.b\u0000ü\u0000".toByteArray(), listed(listOf("a.b", "ü", "a.b")))
    }
}
