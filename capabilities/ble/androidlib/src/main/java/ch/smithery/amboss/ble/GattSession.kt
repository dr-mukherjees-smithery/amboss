package ch.smithery.amboss.ble

import android.bluetooth.BluetoothDevice
import android.bluetooth.BluetoothGatt
import android.bluetooth.BluetoothGattCallback
import android.bluetooth.BluetoothGattCharacteristic
import android.bluetooth.BluetoothGattDescriptor
import android.bluetooth.BluetoothGattService
import android.bluetooth.BluetoothProfile
import android.util.Log
import ch.smithery.amboss.AmbossJni
import java.util.UUID
import java.util.concurrent.LinkedBlockingQueue
import java.util.concurrent.TimeUnit

/** What a [GattSession]'s callbacks reported, in order. */
sealed class GattEvent {
    object Connected : GattEvent()
    class Disconnected(val status: Int) : GattEvent()
    object MtuSet : GattEvent()
    object ServicesDiscovered : GattEvent()
    class Read(val status: Int, val value: ByteArray?) : GattEvent()
    class Written(val status: Int) : GattEvent()
    class DescriptorWritten(val status: Int) : GattEvent()
}

/** An operation got no answer in time. */
class GattTimeout(message: String) : IllegalStateException(message)

/**
 * The link went away under an operation — worth another attempt, unlike a
 * peer that answered with an error.
 */
class GattLinkDropped(message: String) : IllegalStateException(message)

/** The peer does not serve the service a session was opened for. */
class GattServiceNotFound(message: String) : IllegalStateException(message)

/** The peer answered a read or write with an ATT / GATT error [status]. */
class GattStatus(val status: Int, message: String) : IllegalStateException(message)

/**
 * One connection to a peer, its callbacks turned into blocking calls. Every
 * operation gets [timeoutMs] of its own: a batch of many writes is not cut
 * short by the time the earlier ones took. Opened by [withGattSession].
 */
class GattSession(@Volatile var timeoutMs: Long) : BluetoothGattCallback() {
    /**
     * When the whole session's budget ends (epoch ms): no operation waits
     * past it, whatever its own [timeoutMs].
     */
    @Volatile var deadlineMs = Long.MAX_VALUE
    private val events = LinkedBlockingQueue<GattEvent>()
    lateinit var gatt: BluetoothGatt
        internal set
    /**
     * The MTU the link agreed on — what a write without response may carry
     * is this minus the ATT header.
     */
    @Volatile var mtu = DEFAULT_MTU
    @Volatile var connected = false
    /** Pushes of a characteristic are on ([subscribe] succeeded). */
    @Volatile var subscribed = false
    /**
     * Where a value the peer pushed (notified or indicated) goes, on the
     * binder thread: the characteristic and a copy of the value. Set it
     * before [subscribe]; pushes before are dropped.
     */
    @Volatile var onPushed: ((BluetoothGattCharacteristic, ByteArray) -> Unit)? = null
    /**
     * Runs on the binder thread when the link went, after the event is
     * queued — a kept link's drop is told at once, not at its next use.
     */
    @Volatile var onDisconnected: (() -> Unit)? = null

    override fun onConnectionStateChange(g: BluetoothGatt, status: Int, newState: Int) {
        when (newState) {
            BluetoothProfile.STATE_CONNECTED -> {
                connected = true
                events.add(GattEvent.Connected)
            }
            BluetoothProfile.STATE_DISCONNECTED -> {
                connected = false
                events.add(GattEvent.Disconnected(status))
                onDisconnected?.invoke()
            }
        }
    }

    override fun onMtuChanged(g: BluetoothGatt, mtu: Int, status: Int) {
        if (status == BluetoothGatt.GATT_SUCCESS) this.mtu = mtu
        events.add(GattEvent.MtuSet)
    }

    override fun onServicesDiscovered(g: BluetoothGatt, status: Int) {
        events.add(GattEvent.ServicesDiscovered)
    }

    @Deprecated("Deprecated in Java")
    @Suppress("DEPRECATION")
    override fun onCharacteristicRead(
        g: BluetoothGatt,
        characteristic: BluetoothGattCharacteristic,
        status: Int
    ) {
        events.add(GattEvent.Read(status, characteristic.value?.copyOf()))
    }

    override fun onCharacteristicWrite(
        g: BluetoothGatt,
        characteristic: BluetoothGattCharacteristic,
        status: Int
    ) {
        events.add(GattEvent.Written(status))
    }

    override fun onDescriptorWrite(
        g: BluetoothGatt,
        descriptor: BluetoothGattDescriptor,
        status: Int
    ) {
        events.add(GattEvent.DescriptorWritten(status))
    }

    @Deprecated("Deprecated in Java")
    @Suppress("DEPRECATION")
    override fun onCharacteristicChanged(
        g: BluetoothGatt,
        characteristic: BluetoothGattCharacteristic
    ) {
        characteristic.value?.let { value -> onPushed?.invoke(characteristic, value.copyOf()) }
    }

    // API 33+ calls this one instead (its default forwards to the one
    // above, which then may see no value).
    override fun onCharacteristicChanged(
        g: BluetoothGatt,
        characteristic: BluetoothGattCharacteristic,
        value: ByteArray
    ) {
        onPushed?.invoke(characteristic, value.copyOf())
    }

    /**
     * Forgets the events an earlier use left queued; false when the link
     * dropped since — it must not be used again.
     */
    fun clearStale(): Boolean {
        var alive = connected
        while (true) {
            val event = events.poll() ?: break
            if (event is GattEvent.Disconnected) alive = false
        }
        return alive
    }

    /**
     * Switches pushes of [characteristic] on — indications when it
     * indicates, else notifications; false when the peer offers none.
     */
    @Suppress("DEPRECATION")
    fun subscribe(characteristic: BluetoothGattCharacteristic): Boolean {
        val cccd = characteristic.getDescriptor(CCCD_UUID) ?: return false
        if (!gatt.setCharacteristicNotification(characteristic, true)) return false
        cccd.value =
            if (indicates(characteristic)) {
                BluetoothGattDescriptor.ENABLE_INDICATION_VALUE
            } else {
                BluetoothGattDescriptor.ENABLE_NOTIFICATION_VALUE
            }
        if (!gatt.writeDescriptor(cccd)) return false
        val on = await(GattEvent.DescriptorWritten::class.java).status ==
            BluetoothGatt.GATT_SUCCESS
        if (on) subscribed = true
        return on
    }

    /**
     * The next event of [kind]; a disconnect before it is a dropped link
     * ([GattLinkDropped]), the deadline a timeout ([GattTimeout]).
     */
    fun <T : GattEvent> await(kind: Class<T>): T {
        val deadlineMs = minOf(System.currentTimeMillis() + timeoutMs, this.deadlineMs)
        while (true) {
            val left = deadlineMs - System.currentTimeMillis()
            val event = (if (left > 0) events.poll(left, TimeUnit.MILLISECONDS) else null)
                ?: throw GattTimeout("GATT operation timed out")
            if (event is GattEvent.Disconnected) {
                throw GattLinkDropped("GATT disconnected (status ${event.status})")
            }
            if (kind.isInstance(event)) {
                return kind.cast(event)!!
            }
        }
    }

    @Suppress("DEPRECATION")
    fun read(characteristic: BluetoothGattCharacteristic): ByteArray {
        if (!gatt.readCharacteristic(characteristic)) {
            throw IllegalStateException("GATT read rejected")
        }
        val read = await(GattEvent.Read::class.java)
        if (read.status != BluetoothGatt.GATT_SUCCESS) {
            throw GattStatus(read.status, "GATT read failed (status ${read.status})")
        }
        return read.value ?: ByteArray(0)
    }

    /**
     * One write; without response the callback comes once the stack took
     * it — the pacing a burst of writes needs.
     */
    @Suppress("DEPRECATION")
    fun write(
        characteristic: BluetoothGattCharacteristic,
        payload: ByteArray,
        withResponse: Boolean = true
    ) {
        characteristic.writeType = if (withResponse) {
            BluetoothGattCharacteristic.WRITE_TYPE_DEFAULT
        } else {
            BluetoothGattCharacteristic.WRITE_TYPE_NO_RESPONSE
        }
        characteristic.value = payload
        if (!gatt.writeCharacteristic(characteristic)) {
            throw IllegalStateException("GATT write rejected")
        }
        val written = await(GattEvent.Written::class.java)
        if (written.status != BluetoothGatt.GATT_SUCCESS) {
            throw GattStatus(written.status, "GATT write failed (status ${written.status})")
        }
    }

    /** Ends the connection. */
    fun close() {
        gatt.disconnect()
        gatt.close()
    }

    companion object {
        /** The MTU of a link before it agreed on another. */
        const val DEFAULT_MTU = 23

        /** Whether [characteristic] pushes as indications (confirmed), else as notifications. */
        fun indicates(characteristic: BluetoothGattCharacteristic): Boolean =
            characteristic.properties and BluetoothGattCharacteristic.PROPERTY_INDICATE != 0

        /** The Client Characteristic Configuration descriptor: where a client switches pushes on. */
        val CCCD_UUID: UUID = UUID.fromString("00002902-0000-1000-8000-00805f9b34fb")
    }
}

private const val TAG = "amboss.ble"

/**
 * Connects to [device], asks for [mtu] (a `GattLimits` MTU), discovers
 * [serviceUuid] and runs [block] on the open session. Every operation waits
 * [timeoutMs]; all of them together at most [budgetMs]. On success the open
 * session goes to [keep], which owns it from then on (keeps the link or
 * [GattSession.close]s it); on any failure it is closed. Throws what the
 * operations throw ([GattTimeout], [GattLinkDropped], [GattServiceNotFound],
 * [IllegalStateException]).
 */
fun <R> withGattSession(
    device: BluetoothDevice,
    serviceUuid: UUID,
    timeoutMs: Long,
    mtu: Int,
    budgetMs: Long = Long.MAX_VALUE,
    keep: (GattSession, BluetoothGattService) -> Unit,
    block: (GattSession, BluetoothGattService) -> R
): R {
    val deadlineMs = if (budgetMs == Long.MAX_VALUE) {
        Long.MAX_VALUE
    } else {
        System.currentTimeMillis() + budgetMs
    }
    val session = GattSession(timeoutMs)
    session.deadlineMs = deadlineMs
    val gatt = device.connectGatt(
        AmbossJni.context(), false, session, BluetoothDevice.TRANSPORT_LE
    ) ?: throw IllegalStateException("GATT connect failed")
    session.gatt = gatt
    var kept = false
    try {
        session.await(GattEvent.Connected::class.java)
        // A control frame's latency is the connection interval: 7.5–15 ms
        // at HIGH, 30–50 ms at the default. The central decides it, the
        // peripheral must follow; a kept idle link may drop back to
        // BALANCED until a session takes it over again.
        val fast = gatt.requestConnectionPriority(BluetoothGatt.CONNECTION_PRIORITY_HIGH)
        Log.i(TAG, "client: connection priority high → $fast")
        // Even a refused MTU request leaves a usable (if small) MTU.
        if (gatt.requestMtu(mtu)) {
            session.await(GattEvent.MtuSet::class.java)
        }
        if (!gatt.discoverServices()) {
            throw IllegalStateException("GATT service discovery rejected")
        }
        session.await(GattEvent.ServicesDiscovered::class.java)
        val service = gatt.getService(serviceUuid)
            ?: throw GattServiceNotFound("GATT service $serviceUuid not found on peer")
        val result = block(session, service)
        keep(session, service)
        kept = true
        return result
    } finally {
        if (!kept) {
            gatt.disconnect()
            gatt.close()
        }
    }
}
