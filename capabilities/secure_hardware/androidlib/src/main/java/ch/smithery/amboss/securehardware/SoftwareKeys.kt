package ch.smithery.amboss.securehardware

import android.content.Context
import android.security.keystore.KeyGenParameterSpec
import android.security.keystore.KeyProperties
import android.system.ErrnoException
import android.system.Os
import android.system.OsConstants
import android.util.Base64
import ch.smithery.amboss.AmbossJni
import java.io.File
import java.io.IOException
import java.security.KeyFactory
import java.security.KeyPairGenerator
import java.security.KeyStore
import java.security.PrivateKey
import java.security.Signature
import java.security.interfaces.ECPublicKey
import java.security.spec.ECGenParameterSpec
import java.security.spec.PKCS8EncodedKeySpec
import javax.crypto.Cipher
import javax.crypto.KeyAgreement
import javax.crypto.KeyGenerator
import javax.crypto.SecretKey
import javax.crypto.spec.GCMParameterSpec

/**
 * Software P-256 keys for devices below API 31, where Android Keystore cannot do ECDH
 * (PURPOSE_AGREE_KEY does not exist): a tag's agreement key beside its Keystore key that signs
 * ([StrongBox.generateKeyPair]); a pair an older build made wholly here signs too. Key material
 * lives OUTSIDE secure hardware:
 * - the private key is plaintext in process memory while in use (extractable on a rooted
 *   device),
 * - at rest it is PKCS#8, AES-256-GCM-wrapped by an Android Keystore key (hardware-backed
 *   where the device has a TEE), stored in the app-private SharedPreferences [keys]
 *   (`<app id>.secure_hardware.software_keys`), the wrapping key under the alias
 *   [wrapAlias] (`<app id>.secure_hardware.software_key_wrap`); Rust names both.
 *
 * Weaker than the Keystore path in StrongBox.kt — StrongBox routes to this backend only for
 * keys generated below API 31. Wire formats match the Keystore path exactly: public key SEC1
 * uncompressed (65 bytes), signature DER, shared secret raw ECDH output.
 */
object SoftwareKeys {

    private const val ANDROID_KEYSTORE = "AndroidKeyStore"
    private const val GCM_IV_BYTES = 12
    private const val GCM_TAG_BITS = 128

    /** The keys as [keys] names them, written with the folder Android keeps preferences in. */
    internal fun stored(keys: String): StoredKeys {
        val context = AmbossJni.context()
        return StoredKeys(context.getSharedPreferences(keys, Context.MODE_PRIVATE)) {
            sync(File(context.dataDir, "shared_prefs"))
        }
    }

    /** True if [tag] has a key in the software backend. */
    @JvmStatic fun hasKey(keys: String, wrapAlias: String, tag: String): Boolean = stored(keys).has(tag)

    /**
     * Generate or overwrite a software key pair for [tag]. Returns SEC1 uncompressed pub, once the
     * key is on the disk.
     */
    @JvmStatic
    @Throws(Exception::class)
    fun generateKeyPair(keys: String, wrapAlias: String, tag: String): ByteArray {
        val kpg = KeyPairGenerator.getInstance("EC")
        kpg.initialize(ECGenParameterSpec("secp256r1"))
        val kp = kpg.generateKeyPair()
        val pub = ecPublicKeyToSec1Uncompressed(kp.public as ECPublicKey)
        val wrapped = wrap(wrapAlias, kp.private.encoded)
        stored(keys).store(
                tag,
                Base64.encodeToString(wrapped, Base64.NO_WRAP),
                Base64.encodeToString(pub, Base64.NO_WRAP))
        return pub
    }

    /** SEC1 uncompressed public key for [tag], or null if not a software key. */
    @JvmStatic
    fun getPublicKey(keys: String, wrapAlias: String, tag: String): ByteArray? =
            stored(keys).publicPart(tag)?.let { Base64.decode(it, Base64.NO_WRAP) }

    /** Sign [payload] with the software private key for [tag]. DER-encoded ECDSA. */
    @JvmStatic
    @Throws(Exception::class)
    fun sign(keys: String, wrapAlias: String, tag: String, payload: ByteArray): ByteArray {
        val priv =
                privateKey(keys, wrapAlias, tag)
                        ?: throw IllegalStateException("Private key not found for alias: $tag")
        val sig = Signature.getInstance("SHA256withECDSA")
        sig.initSign(priv)
        sig.update(payload)
        return sig.sign()
    }

    /** ECDH shared secret with peer public key in SEC1 uncompressed form (65 bytes). */
    @JvmStatic
    @Throws(Exception::class)
    fun getSharedSecret(keys: String, wrapAlias: String, tag: String, peerPublicKeySec1: ByteArray): ByteArray {
        val priv =
                privateKey(keys, wrapAlias, tag)
                        ?: throw IllegalStateException("Private key not found for alias: $tag")
        val ka = KeyAgreement.getInstance("ECDH")
        ka.init(priv)
        ka.doPhase(sec1UncompressedToPublicKey(peerPublicKeySec1), true)
        return ka.generateSecret()
    }

    /** The tags of the software keys that begin with [prefix]. */
    @JvmStatic
    fun tagsBeginningWith(keys: String, prefix: String): List<String> =
            stored(keys).tagsBeginningWith(prefix)

    // ===== Internals =====

    private fun sync(folder: File) {
        try {
            val descriptor = Os.open(folder.path, OsConstants.O_RDONLY, 0)
            try {
                Os.fsync(descriptor)
            } finally {
                Os.close(descriptor)
            }
        } catch (error: ErrnoException) {
            throw IOException("The software keys' directory could not be synced", error)
        }
    }

    private fun privateKey(keys: String, wrapAlias: String, tag: String): PrivateKey? {
        val b64 = stored(keys).privatePart(tag) ?: return null
        val pkcs8 = unwrap(wrapAlias, Base64.decode(b64, Base64.NO_WRAP))
        return KeyFactory.getInstance("EC").generatePrivate(PKCS8EncodedKeySpec(pkcs8))
    }

    private fun wrapKey(wrapAlias: String): SecretKey {
        val ks = KeyStore.getInstance(ANDROID_KEYSTORE).apply { load(null) }
        (ks.getKey(wrapAlias, null) as? SecretKey)?.let {
            return it
        }
        val kg = KeyGenerator.getInstance(KeyProperties.KEY_ALGORITHM_AES, ANDROID_KEYSTORE)
        kg.init(
                KeyGenParameterSpec.Builder(
                                wrapAlias,
                                KeyProperties.PURPOSE_ENCRYPT or KeyProperties.PURPOSE_DECRYPT
                        )
                        .setBlockModes(KeyProperties.BLOCK_MODE_GCM)
                        .setEncryptionPaddings(KeyProperties.ENCRYPTION_PADDING_NONE)
                        .setKeySize(256)
                        .build()
        )
        return kg.generateKey()
    }

    /** Returns iv(12) || ciphertext. The Keystore cipher generates the IV itself. */
    private fun wrap(wrapAlias: String, plain: ByteArray): ByteArray {
        val cipher = Cipher.getInstance("AES/GCM/NoPadding")
        cipher.init(Cipher.ENCRYPT_MODE, wrapKey(wrapAlias))
        return cipher.iv + cipher.doFinal(plain)
    }

    private fun unwrap(wrapAlias: String, blob: ByteArray): ByteArray {
        val cipher = Cipher.getInstance("AES/GCM/NoPadding")
        cipher.init(
                Cipher.DECRYPT_MODE,
                wrapKey(wrapAlias),
                GCMParameterSpec(GCM_TAG_BITS, blob.copyOfRange(0, GCM_IV_BYTES))
        )
        return cipher.doFinal(blob.copyOfRange(GCM_IV_BYTES, blob.size))
    }
}
