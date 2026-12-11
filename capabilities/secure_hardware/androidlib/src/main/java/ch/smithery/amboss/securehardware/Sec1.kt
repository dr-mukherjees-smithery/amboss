package ch.smithery.amboss.securehardware

import java.security.KeyFactory
import java.security.interfaces.ECPublicKey
import java.security.spec.X509EncodedKeySpec

/**
 * SEC1/SPKI conversion helpers for P-256, shared by the Keystore-backed (StrongBox) and the
 * software (SoftwareKeys) crypto backends. Wire format everywhere is SEC1 uncompressed
 * (0x04 || X || Y, 65 bytes).
 */

/** Convert an ECPublicKey to SEC1 uncompressed (0x04 || X || Y). */
internal fun ecPublicKeyToSec1Uncompressed(pub: ECPublicKey): ByteArray {
    val point = pub.w
    val fieldSizeBytes = 32 // P-256
    val x = trimToSize(point.affineX.toByteArray(), fieldSizeBytes)
    val y = trimToSize(point.affineY.toByteArray(), fieldSizeBytes)
    return byteArrayOf(0x04) + x + y
}

/** Convert SEC1 uncompressed to ECPublicKey by wrapping into SPKI SubjectPublicKeyInfo. */
internal fun sec1UncompressedToPublicKey(sec1: ByteArray): ECPublicKey {
    require(sec1.size == 65 && sec1[0] == 0x04.toByte()) {
        "Expected SEC1 uncompressed (65 bytes starting with 0x04)"
    }
    val spki = spkiFromSec1P256(sec1)
    val kf = KeyFactory.getInstance("EC")
    return kf.generatePublic(X509EncodedKeySpec(spki)) as ECPublicKey
}

/** Build DER SPKI for P-256 wrapping a SEC1 uncompressed point. */
private fun spkiFromSec1P256(sec1: ByteArray): ByteArray {
    val header =
            byteArrayOf(
                    0x30,
                    0x59,
                    0x30,
                    0x13,
                    0x06,
                    0x07,
                    0x2A,
                    0x86.toByte(),
                    0x48,
                    0xCE.toByte(),
                    0x3D,
                    0x02,
                    0x01,
                    0x06,
                    0x08,
                    0x2A,
                    0x86.toByte(),
                    0x48,
                    0xCE.toByte(),
                    0x3D,
                    0x03,
                    0x01,
                    0x07,
                    0x03,
                    0x42,
                    0x00
            )
    require(sec1.size == 65)
    return header + sec1
}

/**
 * Ensure big-endian integer bytes are exactly [size] with sign byte trimmed and left padded.
 */
private fun trimToSize(bytesBE: ByteArray, size: Int): ByteArray {
    var v = bytesBE
    if (v.isNotEmpty() && v[0] == 0x00.toByte() && v.size > size) v = v.copyOfRange(1, v.size)
    return when {
        v.size == size -> v
        v.size < size -> ByteArray(size - v.size) + v
        else -> v.copyOfRange(v.size - size, v.size)
    }
}
