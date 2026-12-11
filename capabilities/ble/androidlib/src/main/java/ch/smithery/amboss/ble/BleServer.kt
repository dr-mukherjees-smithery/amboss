package ch.smithery.amboss.ble

import android.bluetooth.BluetoothDevice
import android.bluetooth.BluetoothGatt
import android.bluetooth.BluetoothGattCharacteristic
import android.bluetooth.BluetoothGattDescriptor
import android.bluetooth.BluetoothGattServer
import android.bluetooth.BluetoothGattServerCallback
import android.bluetooth.BluetoothGattService
import android.bluetooth.BluetoothManager
import android.bluetooth.BluetoothProfile
import android.content.Context
import android.util.Log
import ch.smithery.amboss.AmbossJni
import java.util.UUID
import java.util.concurrent.Executors
import java.util.concurrent.LinkedBlockingQueue
import java.util.concurrent.TimeUnit

/**
 * The GATT server: Bluetooth plumbing only. What it serves and takes — the
 * values of reads, the reassembly of writes, who is linked, the pushes — is
 * the app's transport's, reached through the [BleJni] up-calls; each returns
 * at once. A characteristic with a fixed value is served here, long reads
 * by offset included.
 */
object BleServer {
    private const val TAG = "amboss.ble"

    /** How long a pushed chunk may wait for the stack to take it. */
    private const val NOTIFY_SENT_TIMEOUT_MS = 2_000L

    /** One characteristic of the open server, at its index. */
    private class Served(val uuid: UUID, val properties: Int, val value: ByteArray?) {
        val writable: Boolean
            get() = properties and (
                BluetoothGattCharacteristic.PROPERTY_WRITE or
                    BluetoothGattCharacteristic.PROPERTY_WRITE_NO_RESPONSE
                ) != 0
        val readable: Boolean
            get() = properties and BluetoothGattCharacteristic.PROPERTY_READ != 0
        val pushes: Boolean
            get() = properties and (
                BluetoothGattCharacteristic.PROPERTY_NOTIFY or
                    BluetoothGattCharacteristic.PROPERTY_INDICATE
                ) != 0
    }

    private var gattServer: BluetoothGattServer? = null
    private var serviceUuid: UUID? = null
    /** The open server's characteristics, in the spec's order. */
    @Volatile private var served: List<Served> = emptyList()

    /**
     * One central's connection to our server: the id the app's transport
     * knows it by, and the `onNotificationSent` statuses for its push in
     * flight — per link, so a late confirmation never confirms another
     * link's chunk.
     */
    private class ServerLink(val id: Int, val device: BluetoothDevice) {
        val sent = LinkedBlockingQueue<Int>()
    }

    /** The centrals connected to our server, by address and by id; an id is never given twice. */
    private val serverLinkLock = Any()
    private val serverLinksByAddress = HashMap<String, ServerLink>()
    private val serverLinksById = HashMap<Int, ServerLink>()
    private var nextServerLinkId = 1

    /** Pushes run one at a time, off the binder thread; each chunk waits for its link's `onNotificationSent` before the next. */
    private val pusher = Executors.newSingleThreadExecutor()

    /** The link of `device`; one is made for a central heard from before (or without) its connect callback. */
    private fun serverLink(device: BluetoothDevice): ServerLink = synchronized(serverLinkLock) {
        serverLinksByAddress.getOrPut(device.address) {
            ServerLink(nextServerLinkId++, device).also { serverLinksById[it.id] = it }
        }
    }

    /** A link for a central that just connected; null when it has one. */
    private fun newServerLink(device: BluetoothDevice): ServerLink? = synchronized(serverLinkLock) {
        if (device.address in serverLinksByAddress) null else serverLink(device)
    }

    /** Forgets the link of `address`; a push waiting on it ends. */
    private fun dropServerLink(address: String): ServerLink? = synchronized(serverLinkLock) {
        serverLinksByAddress.remove(address)?.also { serverLinksById.remove(it.id) }
    }?.also { it.sent.offer(BluetoothGatt.GATT_FAILURE) }

    /** Forgets every link (the server closed, or Bluetooth went down). */
    private fun dropServerLinks() {
        val dropped = synchronized(serverLinkLock) {
            serverLinksById.values.toList().also {
                serverLinksByAddress.clear()
                serverLinksById.clear()
            }
        }
        dropped.forEach { it.sent.offer(BluetoothGatt.GATT_FAILURE) }
    }

    /** The index of the characteristic [uuid] in the open server; null when it serves none. */
    private fun indexOf(uuid: UUID): Int? = served.indexOfFirst { it.uuid == uuid }.takeIf { it >= 0 }

    /** The fixed value the open server serves on [characteristic]; null when it serves none (or the app answers its reads). */
    @JvmStatic
    fun servedValue(characteristic: UUID): ByteArray? =
        indexOf(characteristic)?.let { served.getOrNull(it)?.value }

    /**
     * Opens the GATT server of [serviceId] — per characteristic, at its
     * index, its UUID ([uuids]), its Bluetooth property bits ([properties])
     * and its fixed value or null ([values]) — in place of one open before.
     * Throws a [BleFailures] failure when it cannot.
     */
    @JvmStatic
    fun openServer(
        serviceId: String,
        uuids: Array<String>,
        properties: IntArray,
        values: Array<ByteArray?>
    ) {
        val context = AmbossJni.context()
        val manager = context.getSystemService(Context.BLUETOOTH_SERVICE) as? BluetoothManager
            ?: throw BleFailures.notSupported("Bluetooth not supported")
        val adapter = manager.adapter ?: throw BleFailures.notSupported("Bluetooth not supported")
        if (!adapter.isEnabled) throw BleFailures.poweredOff()
        if (uuids.size != properties.size || uuids.size != values.size) {
            throw BleFailures.refused("openServer: ${uuids.size} UUIDs, ${properties.size} properties, ${values.size} values")
        }

        closeServer()

        BleState.watch(context)

        this.serviceUuid = UUID.fromString(serviceId)
        this.served = uuids.indices.map { Served(UUID.fromString(uuids[it]), properties[it], values[it]) }

        val callback = object : BluetoothGattServerCallback() {
            override fun onMtuChanged(device: BluetoothDevice, mtu: Int) {
                val link = serverLink(device).id
                Log.i(TAG, "server: link $link MTU $mtu")
                BleJni.nativeMtu(link, mtu)
            }

            override fun onConnectionStateChange(
                device: BluetoothDevice,
                status: Int,
                newState: Int
            ) {
                when (newState) {
                    BluetoothProfile.STATE_CONNECTED -> newServerLink(device)?.let {
                        Log.i(TAG, "server: ${device.address} connected as link ${it.id}")
                        BleJni.nativeConnected(it.id)
                    }
                    // Its MTU, subscriptions and half writes go with it.
                    BluetoothProfile.STATE_DISCONNECTED -> dropServerLink(device.address)?.let {
                        Log.i(TAG, "server: link ${it.id} (${device.address}) disconnected")
                        BleJni.nativeDisconnected(it.id)
                    }
                }
            }

            override fun onCharacteristicReadRequest(
                device: BluetoothDevice,
                requestId: Int,
                offset: Int,
                characteristic: BluetoothGattCharacteristic
            ) {
                val index = indexOf(characteristic.uuid)
                val entry = index?.let { served.getOrNull(it) }
                if (index == null || entry == null || !entry.readable) {
                    gattServer?.sendResponse(
                        device, requestId, BluetoothGatt.GATT_FAILURE, offset, null
                    )
                    return
                }
                val fixed = entry.value
                when {
                    fixed != null -> {
                        val slice = if (offset >= fixed.size) {
                            ByteArray(0)
                        } else {
                            fixed.copyOfRange(offset, fixed.size)
                        }
                        gattServer?.sendResponse(
                            device, requestId, BluetoothGatt.GATT_SUCCESS, offset, slice
                        )
                    }
                    // Every read takes the app's next value, so a value is
                    // never long enough to make the client continue it by
                    // offset.
                    offset == 0 -> {
                        val link = serverLink(device).id
                        val value = BleJni.nativeRead(link, index)
                        Log.i(TAG, "server: link $link reads ${value?.size ?: "no"} bytes of characteristic $index")
                        val status = if (value != null) {
                            BluetoothGatt.GATT_SUCCESS
                        } else {
                            BluetoothGatt.GATT_FAILURE
                        }
                        gattServer?.sendResponse(device, requestId, status, 0, value)
                    }
                    else -> gattServer?.sendResponse(
                        device, requestId, BluetoothGatt.GATT_INVALID_OFFSET, offset, null
                    )
                }
            }

            override fun onCharacteristicWriteRequest(
                device: BluetoothDevice,
                requestId: Int,
                characteristic: BluetoothGattCharacteristic,
                preparedWrite: Boolean,
                responseNeeded: Boolean,
                offset: Int,
                value: ByteArray?
            ) {
                val payload = value ?: ByteArray(0)
                indexOf(characteristic.uuid)?.takeIf { served.getOrNull(it)?.writable == true }?.let { index ->
                    val link = serverLink(device).id
                    if (preparedWrite) {
                        // Long-write chunk (e.g. iOS auto-fragments large
                        // withResponse writes); committed in onExecuteWrite.
                        Log.i(TAG, "server: link $link prepared write (offset $offset, ${payload.size} bytes)")
                        BleJni.nativePrepare(link, index, offset, payload)
                    } else {
                        BleJni.nativeWrite(link, index, payload)
                    }
                }
                if (responseNeeded) {
                    // A Prepare Write Response must echo the chunk (ATT
                    // spec); iOS verifies the echo and never completes a
                    // long write answered without it.
                    gattServer?.sendResponse(
                        device,
                        requestId,
                        BluetoothGatt.GATT_SUCCESS,
                        offset,
                        if (preparedWrite) payload else null
                    )
                }
            }

            override fun onDescriptorWriteRequest(
                device: BluetoothDevice,
                requestId: Int,
                descriptor: BluetoothGattDescriptor,
                preparedWrite: Boolean,
                responseNeeded: Boolean,
                offset: Int,
                value: ByteArray?
            ) {
                if (descriptor.uuid == GattSession.CCCD_UUID) {
                    val (mode, asked) = when {
                        value?.contentEquals(BluetoothGattDescriptor.ENABLE_INDICATION_VALUE) == true ->
                            BleJni.SUBSCRIBE_INDICATE to "for indications"
                        value?.contentEquals(BluetoothGattDescriptor.ENABLE_NOTIFICATION_VALUE) == true ->
                            BleJni.SUBSCRIBE_NOTIFY to "for notifications"
                        else -> BleJni.SUBSCRIBE_OFF to "off"
                    }
                    indexOf(descriptor.characteristic.uuid)?.let { index ->
                        val link = serverLink(device).id
                        Log.i(TAG, "server: link $link (${device.address}) subscribes to characteristic $index $asked")
                        BleJni.nativeSubscribe(link, index, mode)
                    }
                }
                if (responseNeeded) {
                    gattServer?.sendResponse(device, requestId, BluetoothGatt.GATT_SUCCESS, 0, null)
                }
            }

            override fun onNotificationSent(device: BluetoothDevice, status: Int) {
                synchronized(serverLinkLock) { serverLinksByAddress[device.address] }
                    ?.sent?.offer(status)
            }

            override fun onExecuteWrite(device: BluetoothDevice, requestId: Int, execute: Boolean) {
                BleJni.nativeExecute(serverLink(device).id, execute)
                gattServer?.sendResponse(device, requestId, BluetoothGatt.GATT_SUCCESS, 0, null)
            }
        }

        try {
            val server = manager.openGattServer(context, callback) ?: run {
                Log.e(TAG, "openServer: no GATT server")
                throw BleFailures.refused("openServer: no GATT server")
            }
            val service = BluetoothGattService(
                UUID.fromString(serviceId),
                BluetoothGattService.SERVICE_TYPE_PRIMARY
            )
            served.forEach { entry ->
                service.addCharacteristic(
                    BluetoothGattCharacteristic(entry.uuid, entry.properties, permissions(entry)).apply {
                        if (entry.pushes) {
                            addDescriptor(
                                BluetoothGattDescriptor(
                                    GattSession.CCCD_UUID,
                                    BluetoothGattDescriptor.PERMISSION_READ or
                                        BluetoothGattDescriptor.PERMISSION_WRITE
                                )
                            )
                        }
                    }
                )
            }
            if (!server.addService(service)) {
                server.close()
                Log.e(TAG, "openServer: the service was not added")
                throw BleFailures.refused("openServer: the service was not added")
            }
            gattServer = server
        } catch (denied: SecurityException) {
            Log.e(TAG, "openServer: $denied")
            throw BleFailures.permissionDenied("openServer: $denied")
        }
    }

    /** What a central may do with a characteristic of [entry]'s properties. */
    private fun permissions(entry: Served): Int =
        (if (entry.readable) BluetoothGattCharacteristic.PERMISSION_READ else 0) or
            (if (entry.writable) BluetoothGattCharacteristic.PERMISSION_WRITE else 0)

    /** Closes the GATT server: nothing is served or pushed any more. */
    @JvmStatic
    fun closeServer() {
        gattServer?.close()
        gattServer = null
        serviceUuid = null
        served = emptyList()
        dropServerLinks()
    }

    /** Drops the handles of a Bluetooth stack that went down ([BleState]). */
    internal fun forget() {
        gattServer = null
        dropServerLinks()
    }

    /** Starts pushing [characteristic] to [link] (the transport's call); returns at once. */
    @JvmStatic
    fun kickPush(link: Int, characteristic: Int) {
        pusher.execute { push(link, characteristic) }
    }

    /**
     * Pushes the chunks the transport hands out for [link], each after the
     * central confirmed the last; the transport ends the run (a null
     * chunk).
     */
    private fun push(link: Int, characteristic: Int) {
        while (true) {
            val chunk = BleJni.nativePushNext(link, characteristic) ?: return
            val confirmed = indicate(link, characteristic, chunk)
            if (!confirmed) {
                Log.w(TAG, "server: push of characteristic $characteristic to link $link unconfirmed")
            }
            BleJni.nativePushDone(link, characteristic, confirmed)
        }
    }

    /**
     * Sends [chunk] of [characteristic] to the central of link [id] — an
     * indication when the characteristic indicates, else a notification;
     * true once the stack reported it sent (an indication: confirmed).
     */
    @Suppress("DEPRECATION")
    private fun indicate(id: Int, characteristic: Int, chunk: ByteArray): Boolean {
        val link = synchronized(serverLinkLock) { serverLinksById[id] } ?: return false
        val server = gattServer ?: return false
        val entry = served.getOrNull(characteristic) ?: return false
        val target = serviceUuid?.let { server.getService(it) }
            ?.getCharacteristic(entry.uuid) ?: return false
        val confirm = entry.properties and BluetoothGattCharacteristic.PROPERTY_INDICATE != 0
        link.sent.clear()
        target.value = chunk
        // Android 8.1's Bluetooth service throws (a NullPointerException
        // across the binder) for a central that just disconnected — on
        // this pusher thread it killed the app.
        val handedOver = try {
            server.notifyCharacteristicChanged(link.device, target, confirm)
        } catch (error: RuntimeException) {
            Log.w(TAG, "server: push to link $id refused: $error")
            false
        }
        if (!handedOver) return false
        Log.i(TAG, "server: pushed ${chunk.size} bytes of characteristic $characteristic to link $id")
        return link.sent.poll(NOTIFY_SENT_TIMEOUT_MS, TimeUnit.MILLISECONDS) ==
            BluetoothGatt.GATT_SUCCESS
    }
}
