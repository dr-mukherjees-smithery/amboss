package ch.smithery.amboss.securehardware

import android.os.Build
import android.os.UserManager
import ch.smithery.amboss.AmbossJni
import java.security.KeyFactory
import java.security.KeyPair
import java.security.KeyPairGenerator
import java.security.KeyStore
import java.security.Signature
import java.security.interfaces.ECPrivateKey
import java.security.interfaces.ECPublicKey
import java.security.spec.ECGenParameterSpec
import java.security.spec.X509EncodedKeySpec
import javax.crypto.KeyAgreement

// Keep constants at top-level
private const val ANDROID_KEYSTORE = "AndroidKeyStore"

/**
 * Singleton wrapper over Android Keystore / StrongBox for P-256.
 * - Public key wire format: SEC1 uncompressed (0x04 || X || Y), 65 bytes.
 * - sign(): SHA256withECDSA → DER (X9.62) signature, by the Keystore key.
 * - getSharedSecret(): ECDH raw secret, by the agreement key ([getAgreementPublicKey]): below API
 *   31 a software key of the same tag ([SoftwareKeys]), the Keystore having no ECDH there.
 * - No biometrics / auth prompts: no key asks for user authentication or an unlocked device, so
 *   after the first unlock since the phone started every key works while it is locked. Before
 *   that unlock every key call fails as [LOCKED] ([requireUnlocked]).
 *
 * This object is a singleton, caching the KeyStore instance and the last retrieved public key for
 * performance. A key is never made over another: Rust (`key_names`) replaces one under two names.
 */
object StrongBox {

    // Cache for the KeyStore instance
    private val keyStore: KeyStore by lazy {
        KeyStore.getInstance(ANDROID_KEYSTORE).apply { load(null) }
    }

    // Cache for the last used public key
    private val cache = PublicKeyCache()

    /**
     * Generate a key pair for [tag]; refused where one stands under it: the Keystore deletes what
     * it makes a key over when the making fails. Returns the uncompressed public key (65 bytes) of
     * the key that signs.
     *
     * Below API 31 the Keystore cannot do ECDH (no PURPOSE_AGREE_KEY): the key is two there, a
     * Keystore key that signs (TEE or StrongBox) and a software key that agrees, both under [tag].
     * The software key is made first and deleted last ([deleteIn]): cut short in between, the tag
     * holds it alone – a pair wholly in software, as an older build made one, which signs and
     * agrees – or none. Calls follow where a tag's keys live, not the OS version, so keys keep
     * working if the OS upgrades past API 31.
     */
    @JvmStatic
    @Throws(Exception::class)
    fun generateKeyPair(keys: String, wrapAlias: String, tag: String): ByteArray {
        requireUnlocked(unlocked())
        check(!keyStands(keys, tag)) { "A key stands under the alias: $tag" }
        return cache.changing {
            if (Build.VERSION.SDK_INT < Build.VERSION_CODES.S) {
                SoftwareKeys.generateKeyPair(keys, wrapAlias, tag)
            }
            val kp =
                    try {
                        generateP256KeyPair(tag, tryStrongBox = true)
                    } catch (refused: Exception) {
                        deleteIn(keyStore, SoftwareKeys.stored(keys), listOf(tag)).values
                                .forEach(refused::addSuppressed)
                        throw refused
                    }
            ecPublicKeyToSec1Uncompressed(kp.public as ECPublicKey)
        }
    }

    /** Whether a key stands under [tag] in one of the backends; throws when Android cannot tell. */
    @JvmStatic
    @Throws(Exception::class)
    fun keyStands(keys: String, tag: String): Boolean {
        requireUnlocked(unlocked())
        return stands(keyStore, SoftwareKeys.stored(keys), tag)
    }

    /**
     * The uncompressed public key of the key that signs under [tag]: the Keystore's, else – a pair
     * wholly in software – the software key's. Uses a cache for performance.
     */
    @JvmStatic
    @Throws(Exception::class)
    fun getPublicKey(keys: String, wrapAlias: String, tag: String): ByteArray? {
        requireUnlocked(unlocked())
        return cache.read(tag) {
            getPublicKeyFromKeystore(tag)?.let { ecPublicKeyToSec1Uncompressed(it) }
                    ?: SoftwareKeys.getPublicKey(keys, wrapAlias, tag)
                    ?: none(keys, tag)
        }
    }

    /**
     * The uncompressed public key peers agree with [tag]'s key by ([getSharedSecret]): the
     * software key's where the tag has one (below API 31), else the Keystore key's – then it is
     * [getPublicKey]'s. Null where there is no key.
     */
    @JvmStatic
    @Throws(Exception::class)
    fun getAgreementPublicKey(keys: String, wrapAlias: String, tag: String): ByteArray? {
        requireUnlocked(unlocked())
        return SoftwareKeys.getPublicKey(keys, wrapAlias, tag)
                ?: getPublicKeyFromKeystore(tag)?.let { ecPublicKeyToSec1Uncompressed(it) }
                ?: none(keys, tag)
    }

    /**
     * Sign payload with the key that signs under [tag] – the Keystore's, else a pair wholly in
     * software. Returns DER-encoded ECDSA signature, null where there is no key.
     */
    @JvmStatic
    @Throws(Exception::class)
    fun sign(keys: String, wrapAlias: String, tag: String, payload: ByteArray): ByteArray? {
        requireUnlocked(unlocked())
        val priv = getPrivateKeyFromKeystore(tag)
        if (priv == null) {
            return if (SoftwareKeys.hasKey(keys, wrapAlias, tag)) {
                SoftwareKeys.sign(keys, wrapAlias, tag, payload)
            } else {
                none(keys, tag)
            }
        }
        val sig = Signature.getInstance("SHA256withECDSA")
        sig.initSign(priv)
        sig.update(payload)
        return sig.sign()
    }

    /**
     * ECDH shared secret with peer public key in SEC1 uncompressed form (65 bytes), by the
     * agreement key: the tag's software key where it has one, else the Keystore key (API 31+).
     * Null where there is no key.
     */
    @JvmStatic
    @Throws(Exception::class)
    fun getSharedSecret(keys: String, wrapAlias: String, tag: String, peerPublicKeySec1: ByteArray): ByteArray? {
        requireUnlocked(unlocked())
        if (SoftwareKeys.hasKey(keys, wrapAlias, tag)) {
            return SoftwareKeys.getSharedSecret(keys, wrapAlias, tag, peerPublicKeySec1)
        }
        val priv = getPrivateKeyFromKeystore(tag) ?: return none(keys, tag)
        val peerPub = sec1UncompressedToPublicKey(peerPublicKeySec1)
        val ka = KeyAgreement.getInstance("ECDH")
        ka.init(priv)
        ka.doPhase(peerPub, true)
        return ka.generateSecret()
    }

    /** Delete key material for [tag] in both backends; throws when Android refuses. */
    @JvmStatic
    @Throws(Exception::class)
    fun deleteKey(keys: String, wrapAlias: String, tag: String) {
        requireUnlocked(unlocked())
        deleteAll(keys, listOf(tag)).values.firstOrNull()?.let { throw it }
    }

    /**
     * Deletes the keys under [tags] – a list as [tagsBeginningWith] makes one – in one write of
     * the software keys ([deleteIn]). Those refused, and why ([told]).
     */
    @JvmStatic
    @Throws(Exception::class)
    fun deleteKeys(keys: String, tags: ByteArray): ByteArray {
        requireUnlocked(unlocked())
        return told(deleteAll(keys, tagsOf(tags)))
    }

    /**
     * The tags of this app's key pairs that begin with [prefix], in both backends, each ended by
     * a zero byte.
     */
    @JvmStatic
    @Throws(Exception::class)
    fun tagsBeginningWith(keys: String, prefix: String): ByteArray {
        requireUnlocked(unlocked())
        return listed(keyPairTags(keyStore, prefix) + SoftwareKeys.tagsBeginningWith(keys, prefix))
    }

    /**
     * True when keys made now sign in the hardware-backed Keystore (TEE or StrongBox) —
     * non-exportable, the "hardware tier"; a TEE-only phone counts as hardware. Below API 31 they
     * agree in software all the same (see [generateKeyPair]).
     */
    @JvmStatic
    fun isStrongBoxAvailable(keys: String, wrapAlias: String): Boolean {
        val alias = "__tier_probe_${System.nanoTime()}"
        return try {
            generateP256KeyPair(alias, tryStrongBox = true, fallbackWithoutStrongBox = true)
            val entry = keyStore.getEntry(alias, null) as? KeyStore.PrivateKeyEntry ?: return false
            val factory = KeyFactory.getInstance(entry.privateKey.algorithm, ANDROID_KEYSTORE)
            val info =
                    factory.getKeySpec(
                            entry.privateKey,
                            android.security.keystore.KeyInfo::class.java
                    )
            if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.S) {
                info.securityLevel >=
                        android.security.keystore.KeyProperties.SECURITY_LEVEL_TRUSTED_ENVIRONMENT
            } else {
                @Suppress("DEPRECATION") info.isInsideSecureHardware
            }
        } catch (_: Throwable) {
            false
        } finally {
            runCatching { deleteKey(keys, wrapAlias, alias) }
        }
    }

    // ===== Internals =====

    /** Whether the user has unlocked the phone since it started. */
    private fun unlocked(): Boolean =
            AmbossJni.context().getSystemService(UserManager::class.java).isUserUnlocked

    private fun deleteAll(keys: String, tags: List<String>): Map<String, Exception> =
            cache.changing { deleteIn(keyStore, SoftwareKeys.stored(keys), tags) }

    /** No key, for one that was not read: null where none stands, else it was not readable. */
    private fun none(keys: String, tag: String): ByteArray? {
        check(!keyStands(keys, tag)) { "The key could not be read for alias: $tag" }
        return null
    }

    private fun generateP256KeyPair(
            alias: String,
            tryStrongBox: Boolean,
            fallbackWithoutStrongBox: Boolean = true
    ): KeyPair {
        return try {
            val kpg = KeyPairGenerator.getInstance("EC", ANDROID_KEYSTORE)
            // PURPOSE_AGREE_KEY (64) only exists since API 31; older Builders reject the bit
            // with "Unknown purpose: 64". Below 31 this key only signs: a software key of the
            // same tag agrees ([generateKeyPair]).
            var purposes = android.security.keystore.KeyProperties.PURPOSE_SIGN
            if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.S) {
                purposes = purposes or android.security.keystore.KeyProperties.PURPOSE_AGREE_KEY
            }
            val builder =
                    android.security.keystore.KeyGenParameterSpec.Builder(alias, purposes)
                            .setAlgorithmParameterSpec(ECGenParameterSpec("secp256r1"))
                            .setDigests(android.security.keystore.KeyProperties.DIGEST_SHA256)
                            .setKeySize(256)

            if (tryStrongBox && Build.VERSION.SDK_INT >= Build.VERSION_CODES.P) {
                builder.setIsStrongBoxBacked(true)
            }

            kpg.initialize(builder.build())
            kpg.generateKeyPair()
        } catch (e: android.security.keystore.StrongBoxUnavailableException) {
            // If we were trying for StrongBox and it failed, retry without it — unless the
            // caller (the availability probe) needs the failure to surface.
            if (tryStrongBox && fallbackWithoutStrongBox) {
                generateP256KeyPair(alias, tryStrongBox = false)
            } else {
                // If we weren't trying for StrongBox and it still failed, something is wrong.
                throw e
            }
        }
    }
    private fun getPublicKeyFromKeystore(alias: String): ECPublicKey? {
        val cert = keyStore.getCertificate(alias) ?: return null
        val pub = cert.publicKey
        if (pub is ECPublicKey) return pub
        val spki = pub.encoded ?: return null
        val kf = KeyFactory.getInstance("EC")
        return kf.generatePublic(X509EncodedKeySpec(spki)) as ECPublicKey
    }

    private fun getPrivateKeyFromKeystore(alias: String): ECPrivateKey? {
        val entry = keyStore.getEntry(alias, null) as? KeyStore.PrivateKeyEntry ?: return null
        return entry.privateKey as ECPrivateKey
    }
}
