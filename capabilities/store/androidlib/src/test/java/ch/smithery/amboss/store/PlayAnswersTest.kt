package ch.smithery.amboss.store

import com.android.billingclient.api.BillingClient.BillingResponseCode
import com.android.billingclient.api.Purchase.PurchaseState
import java.security.KeyPair
import java.security.KeyPairGenerator
import java.security.Signature
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test

class PlayAnswersTest {
    private val unlock = "app.example.unlocked"
    private val pair: KeyPair = keyPair()
    private val key: LicenceKey = LicenceKey.of(pair.public.encoded)!!

    private fun keyPair(): KeyPair = KeyPairGenerator.getInstance("RSA").apply { initialize(2048) }.generateKeyPair()

    private fun signed(json: String, by: KeyPair = pair): ByteArray =
        Signature.getInstance("SHA1withRSA").run {
            initSign(by.private)
            update(json.toByteArray())
            sign()
        }

    private fun purchase(
        state: Int = PurchaseState.PURCHASED,
        acknowledged: Boolean = false,
        token: String = "token",
        signedBy: KeyPair = pair,
    ): Owned {
        val json = """{"productId":"$unlock","purchaseToken":"$token","purchaseState":$state}"""
        return Owned(listOf(unlock), state, acknowledged, json, signed(json, signedBy), token)
    }

    // Scenario: two apps on Amboss's store on one phone, each with its own
    // licence key: each app names the key's meta-data after its own id, so
    // neither reads the other's and no id is written into the store.
    @Test
    fun the_licence_key_is_named_after_the_app() {
        assertEquals("app.example.store.PLAY_LICENCE_KEY", licenceKeyName("app.example"))
        assertEquals("app.example.debug.store.PLAY_LICENCE_KEY", licenceKeyName("app.example.debug"))
    }

    // Scenario: a purchase flow that did not end OK: the user backed out –
    // cancelled; Play holds the product already – the purchases decide; no
    // Play, or the product not sold here – unavailable; the network, Play's
    // own error or a code this build does not know – a failure with Play's
    // message.
    @Test
    fun each_refusal_reads_as_what_it_means() {
        assertEquals(Refusal.Cancelled, refusal(BillingResponseCode.USER_CANCELED, ""))
        assertEquals(Refusal.AlreadyOwned, refusal(BillingResponseCode.ITEM_ALREADY_OWNED, ""))
        for (code in listOf(
            BillingResponseCode.BILLING_UNAVAILABLE,
            BillingResponseCode.ITEM_UNAVAILABLE,
            BillingResponseCode.FEATURE_NOT_SUPPORTED,
            BillingResponseCode.DEVELOPER_ERROR,
        )) {
            assertTrue("$code", refusal(code, "no") is Refusal.Unavailable)
        }
        for (code in listOf(
            BillingResponseCode.NETWORK_ERROR,
            BillingResponseCode.SERVICE_UNAVAILABLE,
            BillingResponseCode.SERVICE_DISCONNECTED,
            BillingResponseCode.ERROR,
            BillingResponseCode.ITEM_NOT_OWNED,
            99,
        )) {
            assertTrue("$code", refusal(code, "no") is Refusal.Failed)
        }
        val failed = refusal(BillingResponseCode.NETWORK_ERROR, "offline") as Refusal.Failed
        assertTrue(failed.reason, failed.reason.contains("offline"))
    }

    // Scenario: a purchase JSON signed with the licence key's private half
    // verifies; one byte of it changed, a signature by another key, a
    // signature Play did not give or could not be decoded – none does. A
    // key that is no RSA public key is no licence key at all.
    @Test
    fun only_a_purchase_signed_for_the_licence_key_verifies() {
        val json = """{"productId":"$unlock"}"""
        assertTrue(key.verifies(json, signed(json)))
        assertFalse(key.verifies(json.replace("unlocked", "unlockeD"), signed(json)))
        assertFalse(key.verifies(json, signed(json, by = keyPair())))
        assertFalse(key.verifies(json, null))
        assertFalse(key.verifies(json, byteArrayOf(1, 2, 3)))
        assertNull(LicenceKey.of(byteArrayOf(1, 2, 3)))
        assertNull(LicenceKey.of(ByteArray(0)))
    }

    // Scenario: what the account owns. A verified purchase not yet
    // acknowledged counts and is to be acknowledged (Play refunds it after
    // three days otherwise); an acknowledged one counts, nothing to do; a
    // pending one neither counts nor is acknowledged; nothing bought owns
    // nothing.
    @Test
    fun verified_purchases_count_pending_ones_do_not() {
        assertEquals(
            Counted.Owning(setOf(unlock), listOf("new")),
            counted(listOf(purchase(token = "new")), key),
        )
        assertEquals(
            Counted.Owning(setOf(unlock), emptyList()),
            counted(listOf(purchase(acknowledged = true)), key),
        )
        assertEquals(
            Counted.Owning(emptySet(), emptyList()),
            counted(listOf(purchase(state = PurchaseState.PENDING)), key),
        )
        assertEquals(Counted.Owning(emptySet(), emptyList()), counted(emptyList(), key))
    }

    // Scenario: one purchase that claims PURCHASED but does not verify (a
    // forged answer, a wrong key): the whole answer is unverified – it
    // neither grants the unlock nor takes it back, the cached licence stays.
    @Test
    fun one_unverified_purchase_makes_the_answer_unverified() {
        assertEquals(
            Counted.Unverified,
            counted(listOf(purchase(acknowledged = true), purchase(token = "forged", signedBy = keyPair())), key),
        )
    }

    // Scenario: the purchase flow ended OK, or Play said the product is
    // owned already: a verified purchase is bought (acknowledged if not
    // yet); a pending one waits; one that does not verify is refused; none
    // of the product is not found.
    @Test
    fun a_purchase_flow_settles_on_what_play_holds() {
        assertEquals(Bought.Purchased(listOf("token")), bought(listOf(purchase()), unlock, key))
        assertEquals(Bought.Purchased(emptyList()), bought(listOf(purchase(acknowledged = true)), unlock, key))
        assertEquals(Bought.Pending, bought(listOf(purchase(state = PurchaseState.PENDING)), unlock, key))
        assertEquals(Bought.Unverified, bought(listOf(purchase(signedBy = keyPair())), unlock, key))
        assertEquals(Bought.NotFound, bought(emptyList(), unlock, key))
        assertEquals(Bought.NotFound, bought(listOf(purchase()), "app.example.other", key))
    }
}
