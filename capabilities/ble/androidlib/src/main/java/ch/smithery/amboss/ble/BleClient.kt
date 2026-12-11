package ch.smithery.amboss.ble

import android.bluetooth.BluetoothAdapter
import android.bluetooth.BluetoothGatt
import android.bluetooth.BluetoothGattCharacteristic
import android.bluetooth.BluetoothGattService
import android.bluetooth.le.ScanCallback
import android.bluetooth.le.ScanFilter
import android.bluetooth.le.ScanResult
import android.bluetooth.le.ScanSettings
import android.os.Handler
import android.os.Looper
import android.os.ParcelUuid
import android.util.Log
import java.util.UUID
import java.util.concurrent.CountDownLatch
import java.util.concurrent.TimeUnit
import java.util.concurrent.atomic.AtomicBoolean

/**
 * The GATT client: the links this phone opened, each a [GattSession] with the
 * service it was opened for and the characteristics of the spec it was
 * opened with, by index. Every operation blocks the calling (Rust) thread
 * until the stack answered; what the peer pushes and a link's drop go up
 * through [BleJni] on the binder thread. The transport runs one session at
 * a time; a link's operations are sequential.
 *
 * A scan window ([scanWindow]) reports every advertiser as it is seen and
 * remembers its device ([BleDevices]), so a [connect] to its address
 * reaches it.
 */
object BleClient {
    private const val TAG = "amboss.ble"

    /** One link this phone opened, by the id Rust knows it by. */
    private class Link(
        val id: Int,
        val address: String,
        val session: GattSession,
        val service: BluetoothGattService,
        /** The spec's characteristics in its order; null where the peer lacks one. */
        val characteristics: List<BluetoothGattCharacteristic?>
    )

    private val lock = Any()
    private val links = HashMap<Int, Link>()
    private var nextId = 1

    /**
     * Connects to [address], asks for [mtu], discovers [serviceId] and which
     * of [uuids] (the spec's characteristics, in order) the peer serves;
     * every step within [timeoutMs]. Answers `[link, mtu, present…,
     * indicating…]` — one flag per characteristic, in order. Throws a
     * [BleFailures] failure.
     */
    @JvmStatic
    fun connect(address: String, serviceId: String, uuids: Array<String>, timeoutMs: Long, mtu: Int): IntArray {
        val adapter = BluetoothAdapter.getDefaultAdapter()
            ?: throw BleFailures.notSupported("Bluetooth not supported")
        if (!adapter.isEnabled) throw BleFailures.poweredOff()
        // The device a scan saw carries the right address type (an iOS peer
        // advertises from a random address); a bare address is the fallback.
        val device = BleDevices[address] ?: try {
            adapter.getRemoteDevice(address)
        } catch (error: IllegalArgumentException) {
            throw BleFailures.refused("connect: $address is no Bluetooth address")
        }
        val serviceUuid = UUID.fromString(serviceId)
        val id = synchronized(lock) { nextId++ }
        // Found by block, kept by keep: the stack's objects of the spec's
        // characteristics, in the spec's order.
        var characteristics: List<BluetoothGattCharacteristic?> = emptyList()
        try {
            return withGattSession(
                device, serviceUuid, timeoutMs, mtu,
                keep = { session, service ->
                    val link = Link(id, address, session, service, characteristics)
                    session.onDisconnected = { dropLink(id, report = true) }
                    synchronized(lock) { links[id] = link }
                    // The link went while this ran: the drop is told now.
                    if (!session.connected) dropLink(id, report = true)
                }
            ) { session, service ->
                characteristics = uuids.map { service.getCharacteristic(UUID.fromString(it)) }
                val found = characteristics
                session.onPushed = { characteristic, value ->
                    val index = found.indexOf(characteristic)
                    if (index >= 0) BleJni.notified(id, index, value)
                }
                val count = found.size
                val facts = IntArray(2 + 2 * count)
                facts[0] = id
                facts[1] = session.mtu
                found.forEachIndexed { index, characteristic ->
                    facts[2 + index] = if (characteristic != null) 1 else 0
                    facts[2 + count + index] =
                        if (characteristic != null && GattSession.indicates(characteristic)) 1 else 0
                }
                Log.i(TAG, "client: link $id to $address open (mtu ${session.mtu})")
                facts
            }
        } catch (error: Exception) {
            throw BleFailures.of(error, "connect to $address")
        }
    }

    /** The value of [characteristic] on [link]; within [timeoutMs]. */
    @JvmStatic
    fun read(link: Int, characteristic: Int, timeoutMs: Long): ByteArray =
        operate(link, characteristic, timeoutMs, "read") { session, target -> session.read(target) }

    /**
     * Writes [value] to [characteristic] on [link]; [withResponse] waits for
     * the peer's answer, without it for the stack to take the value.
     */
    @JvmStatic
    fun write(link: Int, characteristic: Int, value: ByteArray, withResponse: Boolean, timeoutMs: Long) {
        operate(link, characteristic, timeoutMs, "write") { session, target ->
            session.write(target, value, withResponse)
        }
    }

    /**
     * Switches pushes of [characteristic] on [link] on: [BleJni.SUBSCRIBE_INDICATE]
     * when it indicates, else [BleJni.SUBSCRIBE_NOTIFY]. A characteristic
     * without a CCCD is not found.
     */
    @JvmStatic
    fun subscribe(link: Int, characteristic: Int, timeoutMs: Long): Int =
        operate(link, characteristic, timeoutMs, "subscribe") { session, target ->
            if (target.getDescriptor(GattSession.CCCD_UUID) == null) {
                throw BleFailures.notFound("link $link: characteristic $characteristic has no CCCD")
            }
            if (!session.subscribe(target)) {
                throw BleFailures.refused("link $link: the subscription was refused")
            }
            if (GattSession.indicates(target)) BleJni.SUBSCRIBE_INDICATE else BleJni.SUBSCRIBE_NOTIFY
        }

    /** Closes [link]; nothing when it is gone already. */
    @JvmStatic
    fun disconnect(link: Int) {
        dropLink(link, report = false)
    }

    /** Drops the handles of a Bluetooth stack that went down ([BleState]): every link went with it. */
    internal fun forget() {
        val gone = synchronized(lock) {
            links.values.toList().also { links.clear() }
        }
        gone.forEach { BleJni.linkDown(it.id) }
    }

    private fun <R> operate(
        id: Int,
        index: Int,
        timeoutMs: Long,
        what: String,
        block: (GattSession, BluetoothGattCharacteristic) -> R
    ): R {
        val link = synchronized(lock) { links[id] }
            ?: throw BleFailures.linkDropped("$what: link $id is gone")
        val target = link.characteristics.getOrNull(index)
            ?: throw BleFailures.notFound("$what: link $id: characteristic $index is not on the peer")
        if (!link.session.clearStale()) {
            dropLink(id, report = true)
            throw BleFailures.linkDropped("$what: link $id dropped")
        }
        link.session.timeoutMs = timeoutMs
        link.session.deadlineMs = Long.MAX_VALUE
        try {
            return block(link.session, target)
        } catch (error: Exception) {
            if (error is GattLinkDropped) dropLink(id, report = true)
            throw BleFailures.of(error, "$what on link $id")
        }
    }

    /** Forgets [id], closes its connection; [report] tells Rust the link went. */
    private fun dropLink(id: Int, report: Boolean) {
        val link = synchronized(lock) { links.remove(id) } ?: return
        link.session.onDisconnected = null
        // Android 8.1's Bluetooth service throws across the binder for a
        // connection that is gone already.
        try {
            link.session.close()
        } catch (error: RuntimeException) {
            Log.w(TAG, "client: closing link $id: $error")
        }
        Log.i(TAG, "client: link $id to ${link.address} closed" + if (report) " (dropped)" else "")
        if (report) BleJni.linkDown(id)
    }

    /**
     * Scans for [serviceId] for [windowMs] — or until [graceMs] after the
     * first advertiser (0: the full window); every advertiser goes up as
     * [BleJni.nativeAdvertSeen] as it is seen. Within the platform's scan
     * budget ([ScanBudget]: [startsPerWindow] per [startWindowMs]): waits
     * for the next free start inside the window, or scans not at all when
     * none frees in time. Blocks for the window.
     */
    @JvmStatic
    fun scanWindow(serviceId: String, windowMs: Long, startsPerWindow: Int, startWindowMs: Long, graceMs: Long) {
        val adapter = BluetoothAdapter.getDefaultAdapter()
            ?: throw BleFailures.notSupported("Bluetooth not supported")
        if (!adapter.isEnabled) throw BleFailures.poweredOff()
        val scanner = adapter.bluetoothLeScanner
            ?: throw BleFailures.notSupported("BLE scanner not available")
        val service = ParcelUuid(UUID.fromString(serviceId))
        val slotWaitMs = ScanBudget.slotWaitMs(startsPerWindow, startWindowMs)
        if (slotWaitMs >= windowMs) {
            Log.i(TAG, "scan: budget spent this window — no scan")
            return
        }
        if (slotWaitMs > 0) Thread.sleep(slotWaitMs)
        val window = windowMs - slotWaitMs
        val filter = ScanFilter.Builder().setServiceUuid(service).build()
        val settings = ScanSettings.Builder()
            .setScanMode(ScanSettings.SCAN_MODE_LOW_LATENCY)
            .build()
        val latch = CountDownLatch(1)
        val stopped = AtomicBoolean(false)
        val graceArmed = AtomicBoolean(false)
        var failed: Int? = null
        val handler = Handler(Looper.getMainLooper())
        var stop: Runnable? = null
        val callback = object : ScanCallback() {
            override fun onScanResult(callbackType: Int, result: ScanResult) {
                val address = result.device.address ?: return
                BleDevices[address] = result.device
                BleJni.advertSeen(address, result.rssi, Uuids16.of(result))
                val stopNow = stop
                if (graceMs > 0 && stopNow != null && graceArmed.compareAndSet(false, true)) {
                    handler.postDelayed(stopNow, graceMs)
                }
            }

            override fun onScanFailed(errorCode: Int) {
                Log.e(TAG, "scan: onScanFailed code=$errorCode")
                failed = errorCode
                stop?.run()
            }
        }
        // Bluetooth switched off mid-scan: stopScan throws, and an exception
        // on the main looper would take the app down.
        val stopScan = Runnable {
            if (stopped.compareAndSet(false, true)) {
                runCatching { scanner.stopScan(callback) }
                latch.countDown()
            }
        }
        stop = stopScan
        ScanBudget.noteStart()
        Log.i(TAG, "scan: window of $window ms for $serviceId")
        try {
            scanner.startScan(listOf(filter), settings, callback)
        } catch (error: RuntimeException) {
            throw BleFailures.refused("scan: start refused: $error")
        }
        handler.postDelayed(stopScan, window.coerceAtLeast(0))
        latch.await(window + 1_000L, TimeUnit.MILLISECONDS)
        stopScan.run()
        failed?.let { throw BleFailures.refused("scan failed ($it)") }
    }
}
