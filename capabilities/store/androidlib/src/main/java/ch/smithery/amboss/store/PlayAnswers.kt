package ch.smithery.amboss.store

import com.android.billingclient.api.BillingClient.BillingResponseCode
import com.android.billingclient.api.Purchase.PurchaseState
import java.security.GeneralSecurityException
import java.security.KeyFactory
import java.security.PublicKey
import java.security.Signature
import java.security.spec.X509EncodedKeySpec

// What Google Play's answers mean to the store, as plain values: no
// BillingClient, no Android, so the JVM tests hold every rule. `Store`
// asks Play and hands its answers here.

/**
 * The manifest meta-data holding the app's licence key, Play Console's
 * Base64 text: named after the app's own id
 * (`app.example.store.PLAY_LICENCE_KEY`), as each app has its own key.
 */
fun licenceKeyName(packageName: String): String = "$packageName.store.PLAY_LICENCE_KEY"

/** A purchase as Play answers it (`Purchase`'s values). */
class Owned(
    val products: List<String>,
    /** `Purchase.PurchaseState`: PURCHASED, PENDING or UNSPECIFIED_STATE. */
    val state: Int,
    val acknowledged: Boolean,
    /** `Purchase.getOriginalJson()`: what Play signed. */
    val json: String,
    /** `Purchase.getSignature()` decoded; null when Play gave none or it was no Base64. */
    val signature: ByteArray?,
    val token: String,
)

/** A purchase's outcome, one byte as `src/wire.rs` reads it. */
enum class Outcome(val byte: Byte) {
    PURCHASED(0),
    PENDING(1),
    CANCELLED(2),
}

/** An answer of Play's other than OK. */
sealed interface Refusal {
    /** The user backed out of the purchase. */
    data object Cancelled : Refusal

    /** Play holds the product for the account already: its purchases decide. */
    data object AlreadyOwned : Refusal

    /** No Play here, or the product is not sold to this user. */
    data class Unavailable(val reason: String) : Refusal

    /** The network, Play's own error, a code this build does not know. */
    data class Failed(val reason: String) : Refusal
}

fun refusal(code: Int, message: String): Refusal {
    val reason = "Google Play answered $code${message.takeIf { it.isNotBlank() }?.let { ": $it" } ?: ""}"
    return when (code) {
        BillingResponseCode.USER_CANCELED -> Refusal.Cancelled
        BillingResponseCode.ITEM_ALREADY_OWNED -> Refusal.AlreadyOwned
        BillingResponseCode.BILLING_UNAVAILABLE,
        BillingResponseCode.ITEM_UNAVAILABLE,
        BillingResponseCode.FEATURE_NOT_SUPPORTED,
        BillingResponseCode.DEVELOPER_ERROR,
        -> Refusal.Unavailable(reason)
        else -> Refusal.Failed(reason)
    }
}

/**
 * The app's licence key – the RSA public key of Play Console's Monetization
 * setup – that every purchase Play answers is signed for. Only [of] makes
 * one: bytes that are no RSA public key give none.
 */
class LicenceKey private constructor(private val key: PublicKey) {
    /** Whether `signature` signs `json` for this key (RSASSA-PKCS1-v1_5 over SHA-1, as Play signs). */
    fun verifies(json: String, signature: ByteArray?): Boolean =
        signature != null &&
            try {
                Signature.getInstance(SIGNATURE_ALGORITHM).run {
                    initVerify(key)
                    update(json.toByteArray(Charsets.UTF_8))
                    verify(signature)
                }
            } catch (_: GeneralSecurityException) {
                false
            }

    companion object {
        private const val SIGNATURE_ALGORITHM = "SHA1withRSA"

        /** The key from its X.509 encoding (the Base64 text of Play Console, decoded). */
        fun of(encoded: ByteArray): LicenceKey? =
            try {
                LicenceKey(KeyFactory.getInstance("RSA").generatePublic(X509EncodedKeySpec(encoded)))
            } catch (_: GeneralSecurityException) {
                null
            }
    }
}

private fun Owned.verified(key: LicenceKey): Boolean = key.verifies(json, signature)

/** What the account owns, as Play's purchases say. */
sealed interface Counted {
    /** The products owned, and the purchase tokens still to acknowledge. */
    data class Owning(val products: Set<String>, val toAcknowledge: List<String>) : Counted

    /** A purchase claims PURCHASED and does not verify: the answer says nothing. */
    data object Unverified : Counted
}

/**
 * The products owned: every PURCHASED purchase, verified; a pending one
 * never counts. A PURCHASED one that does not verify makes the whole answer
 * [Counted.Unverified] – it neither grants nor takes back.
 */
fun counted(owned: List<Owned>, key: LicenceKey): Counted {
    val purchased = owned.filter { it.state == PurchaseState.PURCHASED }
    if (purchased.any { !it.verified(key) }) return Counted.Unverified
    return Counted.Owning(
        products = purchased.flatMap(Owned::products).toSet(),
        toAcknowledge = purchased.filterNot(Owned::acknowledged).map(Owned::token),
    )
}

/** How a purchase flow ended, on what Play holds of the product. */
sealed interface Bought {
    /** Bought and verified; the tokens still to acknowledge. */
    data class Purchased(val toAcknowledge: List<String>) : Bought

    /** Waits on a payment confirmed later. */
    data object Pending : Bought

    /** Play claims it bought, and the purchase does not verify. */
    data object Unverified : Bought

    /** Play holds no purchase of the product. */
    data object NotFound : Bought
}

fun bought(owned: List<Owned>, product: String, key: LicenceKey): Bought {
    val ofProduct = owned.filter { product in it.products }
    val purchased = ofProduct.filter { it.state == PurchaseState.PURCHASED }
    return when {
        purchased.isNotEmpty() && purchased.all { it.verified(key) } ->
            Bought.Purchased(purchased.filterNot(Owned::acknowledged).map(Owned::token))
        purchased.isNotEmpty() -> Bought.Unverified
        ofProduct.any { it.state == PurchaseState.PENDING } -> Bought.Pending
        else -> Bought.NotFound
    }
}
