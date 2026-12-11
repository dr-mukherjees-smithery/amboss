package ch.smithery.amboss.ble

import ch.smithery.amboss.AmbossFailure

/**
 * `BleFailure`'s codes (`codes.rs`): what an entry Rust calls throws, as an
 * [AmbossFailure], when Rust must tell the failure apart. Any other
 * exception reaches Rust as a refusal.
 */
object BleFailures {
    const val NOT_SUPPORTED = 0
    const val POWERED_OFF = 1
    const val PERMISSION_DENIED = 2
    const val TIMEOUT = 3
    const val LINK_DROPPED = 4
    const val NOT_FOUND = 5
    const val REFUSED = 6
    /** A peer's ATT / GATT status `n` crosses as this plus `n`. */
    const val STATUS_BASE = 256

    fun notSupported(message: String) = AmbossFailure(NOT_SUPPORTED, message)

    fun poweredOff() = AmbossFailure(POWERED_OFF, "Bluetooth is powered off")

    fun permissionDenied(message: String) = AmbossFailure(PERMISSION_DENIED, message)

    fun timeout(message: String) = AmbossFailure(TIMEOUT, message)

    fun linkDropped(message: String) = AmbossFailure(LINK_DROPPED, message)

    fun notFound(message: String) = AmbossFailure(NOT_FOUND, message)

    fun refused(message: String) = AmbossFailure(REFUSED, message)

    /** The peer answered with the ATT / GATT [status]. */
    fun status(status: Int, message: String) = AmbossFailure(STATUS_BASE + (status and 0xff), message)

    /**
     * What a [GattSession] operation threw, as the typed failure Rust tells
     * apart: a timeout, a dropped link, a missing service, a peer's status;
     * anything else a refusal.
     */
    fun of(error: Exception, what: String): AmbossFailure = when (error) {
        is AmbossFailure -> error
        is GattTimeout -> timeout("$what: ${error.message}")
        is GattLinkDropped -> linkDropped("$what: ${error.message}")
        is GattServiceNotFound -> notFound("$what: ${error.message}")
        is GattStatus -> status(error.status, "$what: ${error.message}")
        else -> refused("$what: $error")
    }
}
