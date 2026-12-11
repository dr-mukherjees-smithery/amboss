package ch.smithery.amboss.securehardware

import ch.smithery.amboss.AmbossFailure
import org.junit.Assert.assertEquals
import org.junit.Assert.assertThrows
import org.junit.Test

class UnlockedTest {
    // Scenario: before the user unlocked the phone since it started, a key call fails with the
    // typed LOCKED – Rust's `key_names::LOCKED`, 0 –, never an answer of "no key"; after the
    // unlock it goes on.
    @Test
    fun aKeyCallFailsLockedBeforeTheFirstUnlock() {
        val failure = assertThrows(AmbossFailure::class.java) { requireUnlocked(false) }
        assertEquals(0, LOCKED)
        assertEquals(LOCKED, failure.code)
        requireUnlocked(true)
    }
}
