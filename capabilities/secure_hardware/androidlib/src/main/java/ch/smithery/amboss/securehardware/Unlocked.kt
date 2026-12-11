package ch.smithery.amboss.securehardware

import ch.smithery.amboss.AmbossFailure

/** The capability's typed failure 0 (Rust `key_names::LOCKED`): the keys cannot be read now. */
internal const val LOCKED = 0

/**
 * Throws the typed failure [LOCKED] where the user has not unlocked the phone since it started:
 * a key call's first step. The software keys below Android 12 lie in the credential-encrypted
 * storage, which Android opens at that unlock: read before it, a key that stands would be told
 * missing, and a new one made over it. The Keystore's keys ask for no user authentication and no
 * unlocked device, so after the first unlock they work while the phone is locked.
 */
internal fun requireUnlocked(unlocked: Boolean) {
    if (!unlocked) throw AmbossFailure(LOCKED, "the phone is not unlocked since it started")
}
