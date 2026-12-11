package ch.smithery.amboss.store

import android.content.pm.PackageManager
import android.os.Looper
import android.util.Base64
import android.util.Log
import ch.smithery.amboss.AmbossFailure
import ch.smithery.amboss.AmbossJni
import com.android.billingclient.api.AcknowledgePurchaseParams
import com.android.billingclient.api.BillingClient
import com.android.billingclient.api.BillingClient.BillingResponseCode
import com.android.billingclient.api.BillingClient.ProductType
import com.android.billingclient.api.BillingClientStateListener
import com.android.billingclient.api.BillingFlowParams
import com.android.billingclient.api.BillingResult
import com.android.billingclient.api.PendingPurchasesParams
import com.android.billingclient.api.ProductDetails
import com.android.billingclient.api.Purchase
import com.android.billingclient.api.PurchasesUpdatedListener
import com.android.billingclient.api.QueryProductDetailsParams
import com.android.billingclient.api.QueryPurchasesParams
import java.util.concurrent.CompletableFuture
import java.util.concurrent.ExecutionException
import java.util.concurrent.TimeUnit
import java.util.concurrent.TimeoutException

/**
 * The store on Android: Google Play Billing, behind `src/android.rs`.
 *
 * Synchronous: Rust calls each entry on a worker thread of its own and
 * waits while Play answers; an entry called on the main thread fails at
 * once (the purchase sheet needs it). One `BillingClient` for the process,
 * reconnecting by itself. Every PURCHASED purchase is checked against the
 * app's licence key – the manifest meta-data [licenceKeyName] – before it
 * counts, and acknowledged once it does (Play refunds a purchase not
 * acknowledged within three days); `PlayAnswers.kt` holds those rules. A
 * change Play reports outside a purchase – a pending payment completed, a
 * code redeemed in the Play Store – goes to Rust as
 * [nativeEntitlementsChanged].
 *
 * Every entry returns its answer or throws: `AmbossFailure(UNAVAILABLE, …)`
 * when there is no store to ask, any other exception when the store failed.
 */
object Store {
    /** The typed failure `src/android.rs` reads as `StoreError::Unavailable`. */
    private const val UNAVAILABLE = 0

    /** How long Play may take to connect or answer a query. */
    private const val ANSWER_SECONDS = 30L

    private const val TAG = "AmbossStore"

    private val lock = Any()
    private val connecting = Any()
    private var client: BillingClient? = null

    /** The purchase flow waiting for Play's answer; at most one. */
    private var waiting: CompletableFuture<Pair<BillingResult, List<Purchase>>>? = null

    private val updates = PurchasesUpdatedListener { result, purchases ->
        val purchase = synchronized(lock) { waiting.also { waiting = null } }
        if (purchase != null) {
            purchase.complete(result to purchases.orEmpty())
        } else {
            nativeEntitlementsChanged()
        }
    }

    /** Implemented in Rust (`src/android.rs`): reports `StoreEvent::EntitlementsChanged`. */
    @JvmStatic external fun nativeEntitlementsChanged()

    /** The products the account owns, verified, one per line. */
    @JvmStatic
    fun entitlements(): String {
        notOnMain()
        val key = licenceKey()
        val billing = connected()
        return when (val counted = counted(owned(billing), key)) {
            Counted.Unverified -> throw IllegalStateException("a purchase did not verify against the licence key")
            is Counted.Owning -> {
                counted.toAcknowledge.forEach { acknowledge(billing, it) }
                counted.products.sorted().joinToString("\n")
            }
        }
    }

    /** The product's price for this user, as Play formats it. */
    @JvmStatic
    fun offer(product: String): String {
        notOnMain()
        licenceKey()
        val details = details(connected(), product)
        return offerOf(details)?.formattedPrice ?: throw unavailable("Google Play offers no price for $product")
    }

    /** Buys the product: Play's sheet over the activity on screen; answers once the user decided. */
    @JvmStatic
    fun purchase(product: String): ByteArray {
        notOnMain()
        val key = licenceKey()
        val billing = connected()
        val details = details(billing, product)
        val offer = offerOf(details) ?: throw unavailable("Google Play offers no price for $product")
        val activity = AmbossJni.activity()
            ?: throw IllegalStateException("no activity on screen to show Google Play's purchase on")
        val answer = CompletableFuture<Pair<BillingResult, List<Purchase>>>()
        synchronized(lock) {
            check(waiting == null) { "a purchase is under way already" }
            waiting = answer
        }
        val params = BillingFlowParams.newBuilder()
            .setProductDetailsParamsList(
                listOf(
                    BillingFlowParams.ProductDetailsParams.newBuilder()
                        .setProductDetails(details)
                        .apply { offer.offerToken?.let(::setOfferToken) }
                        .build(),
                ),
            )
            .build()
        val launched = CompletableFuture<BillingResult>()
        activity.runOnUiThread { launched.complete(billing.launchBillingFlow(activity, params)) }
        val launch = waited(launched)
        if (launch.responseCode != BillingResponseCode.OK) {
            synchronized(lock) { if (waiting === answer) waiting = null }
            return refused(billing, launch, product, key)
        }
        val (result, purchases) = waitedOnTheUser(answer)
        return if (result.responseCode == BillingResponseCode.OK) {
            settled(billing, bought(purchases.map(::owned), product, key), product)
        } else {
            refused(billing, result, product, key)
        }
    }

    /** Play has no restore: what the account owns, asked now. */
    @JvmStatic
    fun restore(): String = entitlements()

    private fun refused(billing: BillingClient, result: BillingResult, product: String, key: LicenceKey): ByteArray =
        when (val refusal = refusal(result.responseCode, result.debugMessage)) {
            Refusal.Cancelled -> byteArrayOf(Outcome.CANCELLED.byte)
            Refusal.AlreadyOwned -> settled(billing, bought(owned(billing), product, key), product)
            is Refusal.Unavailable -> throw unavailable(refusal.reason)
            is Refusal.Failed -> throw IllegalStateException(refusal.reason)
        }

    private fun settled(billing: BillingClient, bought: Bought, product: String): ByteArray = when (bought) {
        is Bought.Purchased -> {
            bought.toAcknowledge.forEach { acknowledge(billing, it) }
            byteArrayOf(Outcome.PURCHASED.byte)
        }
        Bought.Pending -> byteArrayOf(Outcome.PENDING.byte)
        Bought.Unverified -> throw IllegalStateException("the purchase did not verify against the licence key")
        Bought.NotFound -> throw IllegalStateException("Google Play holds no purchase of $product")
    }

    private fun notOnMain() {
        if (Looper.myLooper() == Looper.getMainLooper()) {
            throw IllegalStateException("the store is asked on the main thread; ask from a worker thread")
        }
    }

    private fun unavailable(reason: String) = AmbossFailure(UNAVAILABLE, reason)

    /** The app's licence key from its manifest; none or none readable: no store to ask. */
    private fun licenceKey(): LicenceKey {
        val context = AmbossJni.context()
        val name = licenceKeyName(context.packageName)
        @Suppress("DEPRECATION")
        val text = context.packageManager
            .getApplicationInfo(context.packageName, PackageManager.GET_META_DATA)
            .metaData?.getString(name)
            ?.takeIf(String::isNotBlank)
            ?: throw unavailable("the app sets no Google Play licence key ($name)")
        return decoded(text)?.let(LicenceKey::of)
            ?: throw unavailable("the app's Google Play licence key ($name) is no RSA public key")
    }

    private fun decoded(base64: String): ByteArray? =
        try {
            Base64.decode(base64, Base64.DEFAULT)
        } catch (_: IllegalArgumentException) {
            null
        }

    /** The process's client, connected; connecting waits for Play's setup. */
    private fun connected(): BillingClient = synchronized(connecting) {
        val billing = synchronized(lock) {
            client ?: BillingClient.newBuilder(AmbossJni.context())
                .setListener(updates)
                .enablePendingPurchases(PendingPurchasesParams.newBuilder().enableOneTimeProducts().build())
                .enableAutoServiceReconnection()
                .build()
                .also { client = it }
        }
        if (!billing.isReady) {
            val setup = CompletableFuture<BillingResult>()
            billing.startConnection(
                object : BillingClientStateListener {
                    override fun onBillingSetupFinished(result: BillingResult) {
                        setup.complete(result)
                    }

                    // The client reconnects by itself (enableAutoServiceReconnection).
                    override fun onBillingServiceDisconnected() {}
                },
            )
            answered(waited(setup))
        }
        billing
    }

    /** OK goes on; any other answer is thrown as what it means. */
    private fun answered(result: BillingResult) {
        if (result.responseCode == BillingResponseCode.OK) return
        throw when (val refusal = refusal(result.responseCode, result.debugMessage)) {
            is Refusal.Unavailable -> unavailable(refusal.reason)
            is Refusal.Failed -> IllegalStateException(refusal.reason)
            Refusal.Cancelled, Refusal.AlreadyOwned ->
                IllegalStateException("Google Play answered ${result.responseCode} to a query")
        }
    }

    private fun owned(billing: BillingClient): List<Owned> {
        val answer = CompletableFuture<Pair<BillingResult, List<Purchase>>>()
        billing.queryPurchasesAsync(QueryPurchasesParams.newBuilder().setProductType(ProductType.INAPP).build()) { result, purchases ->
            answer.complete(result to purchases)
        }
        val (result, purchases) = waited(answer)
        answered(result)
        return purchases.map(::owned)
    }

    private fun owned(purchase: Purchase) = Owned(
        products = purchase.products,
        state = purchase.purchaseState,
        acknowledged = purchase.isAcknowledged,
        json = purchase.originalJson,
        signature = decoded(purchase.signature),
        token = purchase.purchaseToken,
    )

    /** The product as Play sells it now; Play's own advice: never kept from an earlier ask. */
    private fun details(billing: BillingClient, product: String): ProductDetails {
        val params = QueryProductDetailsParams.newBuilder()
            .setProductList(
                listOf(
                    QueryProductDetailsParams.Product.newBuilder()
                        .setProductId(product)
                        .setProductType(ProductType.INAPP)
                        .build(),
                ),
            )
            .build()
        val answer = CompletableFuture<Pair<BillingResult, List<ProductDetails>>>()
        billing.queryProductDetailsAsync(params) { result, details ->
            answer.complete(result to details.productDetailsList)
        }
        val (result, details) = waited(answer)
        answered(result)
        return details.firstOrNull { it.productId == product }
            ?: throw unavailable("Google Play does not sell $product to this user")
    }

    /** The one-time offer: the first of several, else the only one. */
    private fun offerOf(details: ProductDetails): ProductDetails.OneTimePurchaseOfferDetails? =
        details.oneTimePurchaseOfferDetailsList?.firstOrNull() ?: details.oneTimePurchaseOfferDetails

    /** Acknowledges a verified purchase; a failure is retried at the next ask of the entitlements. */
    private fun acknowledge(billing: BillingClient, token: String) {
        val done = CompletableFuture<BillingResult>()
        billing.acknowledgePurchase(AcknowledgePurchaseParams.newBuilder().setPurchaseToken(token).build()) {
            done.complete(it)
        }
        val result = runCatching { waited(done) }
        val code = result.getOrNull()?.responseCode
        if (code != BillingResponseCode.OK) {
            Log.w(TAG, "a purchase was not acknowledged ($code); asked again next time", result.exceptionOrNull())
        }
    }

    private fun <T> waited(answer: CompletableFuture<T>): T =
        try {
            answer.get(ANSWER_SECONDS, TimeUnit.SECONDS)
        } catch (_: TimeoutException) {
            throw IllegalStateException("Google Play did not answer within $ANSWER_SECONDS s")
        } catch (error: ExecutionException) {
            throw IllegalStateException("Google Play's answer failed", error.cause)
        }

    /** The purchase sheet waits on the user: no time limit. */
    private fun <T> waitedOnTheUser(answer: CompletableFuture<T>): T =
        try {
            answer.get()
        } catch (error: ExecutionException) {
            throw IllegalStateException("Google Play's purchase failed", error.cause)
        }
}
