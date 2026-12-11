package ch.smithery.amboss.ble

/**
 * The Rust side of the generic Bluetooth layer (`amboss_ble`, `android.rs`).
 *
 * The GATT server's callbacks go to the app's transport, which holds the
 * server's state; each returns at once. [link] is the id [BleServer] gave a
 * central's connection, `characteristic` the index of a characteristic in
 * the served spec (its position in [BleServer.openServer]'s arrays). A
 * client link's callbacks name the id [BleClient.connect] gave the link and
 * the index in the spec it was opened with.
 *
 * What the radio observed is reported as a platform event the moment it lands,
 * with its payload; what arrives before the app installed its sink waits in
 * Rust and is replayed.
 */
object BleJni {
    /** A central connected. */
    @JvmStatic external fun nativeConnected(link: Int)

    /** The central's link went: its MTU, subscriptions and half writes go with it. */
    @JvmStatic external fun nativeDisconnected(link: Int)

    /** The link agreed on [mtu]. */
    @JvmStatic external fun nativeMtu(link: Int, mtu: Int)

    /** The central wrote [characteristic]'s CCCD: [SUBSCRIBE_OFF], [SUBSCRIBE_NOTIFY] or [SUBSCRIBE_INDICATE]. */
    @JvmStatic external fun nativeSubscribe(link: Int, characteristic: Int, mode: Int)

    /** A complete write to [characteristic]. */
    @JvmStatic external fun nativeWrite(link: Int, characteristic: Int, value: ByteArray)

    /** One chunk of a long (prepared) write of [characteristic] at [offset]. */
    @JvmStatic external fun nativePrepare(link: Int, characteristic: Int, offset: Int, value: ByteArray)

    /** The central executes ([commit]) or cancels its prepared writes. */
    @JvmStatic external fun nativeExecute(link: Int, commit: Boolean)

    /** The value a read of [characteristic] answers with; null fails the read. */
    @JvmStatic external fun nativeRead(link: Int, characteristic: Int): ByteArray?

    /** The next chunk of the link's push of [characteristic]; null ends the push. */
    @JvmStatic external fun nativePushNext(link: Int, characteristic: Int): ByteArray?

    /** The pushed chunk was [confirmed] or not. */
    @JvmStatic external fun nativePushDone(link: Int, characteristic: Int, confirmed: Boolean)

    /** The system's Bluetooth went down: every central's link went with it. */
    @JvmStatic external fun nativeBluetoothDown()

    /** The peer pushed [value] for [characteristic] on [link], a link this phone opened ([BleClient]). */
    @JvmStatic external fun nativeNotified(link: Int, characteristic: Int, value: ByteArray)

    /** A link this phone opened went. */
    @JvmStatic external fun nativeLinkDown(link: Int)

    /** A scan window saw a phone advertising at [address], at [rssi], with these 16-bit service UUIDs. */
    @JvmStatic external fun nativeAdvertSeen(address: String, rssi: Int, uuids16: IntArray)

    /** The sighting scan saw a phone advertising at [address] with these 16-bit service UUIDs. */
    @JvmStatic external fun nativeReportSeen(address: String, uuids16: IntArray)

    /** The system's Bluetooth came back on; the old stack's handles are dropped. */
    @JvmStatic external fun nativeReportBluetoothBack()

    /**
     * The sighting scan is deaf: [what] is [SCAN_DEAF_FILTER] (an unfiltered scan saw what the
     * filtered one did not) or [SCAN_DEAF_SCANNER] (no result at all, a restart did not help).
     */
    @JvmStatic external fun nativeReportScanDeaf(what: Int)

    /** [nativeSubscribe]'s modes (`codes.rs`). */
    const val SUBSCRIBE_OFF = 0
    const val SUBSCRIBE_NOTIFY = 1
    const val SUBSCRIBE_INDICATE = 2

    /** [nativeReportScanDeaf]'s kinds (`ScanDeafness`, `codes.rs`). */
    const val SCAN_DEAF_FILTER = 0
    const val SCAN_DEAF_SCANNER = 1

    /** [nativeNotified], safe without the native library (tests). */
    @JvmStatic
    fun notified(link: Int, characteristic: Int, value: ByteArray) =
        reported { nativeNotified(link, characteristic, value) }

    /** [nativeLinkDown], safe without the native library (tests). */
    @JvmStatic
    fun linkDown(link: Int) = reported { nativeLinkDown(link) }

    /** [nativeAdvertSeen], safe without the native library (tests). */
    @JvmStatic
    fun advertSeen(address: String, rssi: Int, uuids16: IntArray) =
        reported { nativeAdvertSeen(address, rssi, uuids16) }

    /** [nativeReportSeen], safe without the native library (tests). */
    @JvmStatic
    fun reportSeen(address: String, uuids16: IntArray) =
        reported { nativeReportSeen(address, uuids16) }

    /** [nativeReportBluetoothBack], safe without the native library (tests). */
    @JvmStatic
    fun reportBluetoothBack() = reported { nativeReportBluetoothBack() }

    /** [nativeReportScanDeaf], safe without the native library (tests). */
    @JvmStatic
    fun reportScanDeaf(what: Int) = reported { nativeReportScanDeaf(what) }

    private inline fun reported(report: () -> Unit) {
        try {
            report()
        } catch (_: UnsatisfiedLinkError) {
            // No native library (a host-side test): nobody takes it.
        }
    }
}
