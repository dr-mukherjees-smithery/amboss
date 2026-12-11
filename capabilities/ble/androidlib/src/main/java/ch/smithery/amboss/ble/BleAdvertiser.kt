package ch.smithery.amboss.ble

import android.bluetooth.BluetoothAdapter
import android.bluetooth.le.AdvertiseCallback
import android.bluetooth.le.AdvertiseData
import android.bluetooth.le.AdvertiseSettings
import android.bluetooth.le.BluetoothLeAdvertiser
import android.os.ParcelUuid
import android.util.Log
import java.util.UUID
import java.util.concurrent.CountDownLatch
import java.util.concurrent.TimeUnit

/**
 * Advertises a service and 16-bit service UUIDs — no manufacturer data, no
 * device name: what fits legacy BLE's 31-byte packet (flags 3 B + a 128-bit
 * UUID 18 B + one 16-bit list of 2 B + 2 B each) is the app's to choose.
 */
object BleAdvertiser {
    private const val TAG = "amboss.ble"

    private var advertiser: BluetoothLeAdvertiser? = null
    private var advertiseCallback: AdvertiseCallback? = null

    /**
     * Advertises [serviceId] and [uuids16], in order, in place of an
     * advertisement before; waits up to [startTimeoutMs] for the start.
     * Throws a [BleFailures] failure when it cannot.
     */
    @JvmStatic
    fun startAdvertising(serviceId: String, uuids16: IntArray, startTimeoutMs: Long) {
        val adapter = BluetoothAdapter.getDefaultAdapter()
            ?: throw BleFailures.notSupported("Bluetooth not supported")
        if (!adapter.isEnabled) {
            throw BleFailures.poweredOff()
        }
        val advertiser = adapter.bluetoothLeAdvertiser ?: run {
            Log.e(TAG, "startAdvertising: bluetoothLeAdvertiser is null — this " +
                "device has no BLE peripheral/advertising support")
            throw BleFailures.notSupported("BLE advertiser not available")
        }

        stopAdvertising("restart")

        val uuid = UUID.fromString(serviceId)
        val settings = AdvertiseSettings.Builder()
            .setAdvertiseMode(AdvertiseSettings.ADVERTISE_MODE_LOW_LATENCY)
            .setTxPowerLevel(AdvertiseSettings.ADVERTISE_TX_POWER_MEDIUM)
            // A scanner may GATT-connect to what it saw, so the
            // advertisement is always connectable.
            .setConnectable(true)
            .build()
        val data = AdvertiseData.Builder()
            .addServiceUuid(ParcelUuid(uuid))
            .apply { uuids16.forEach { addServiceUuid(ParcelUuid(Uuids16.uuid(it))) } }
            .setIncludeDeviceName(false)
            .build()

        val latch = CountDownLatch(1)
        var error: String? = null
        val callback = object : AdvertiseCallback() {
            override fun onStartSuccess(settingsInEffect: AdvertiseSettings) {
                Log.i(TAG, "startAdvertising: success ($serviceId)")
                latch.countDown()
            }

            override fun onStartFailure(errorCode: Int) {
                // 1=DATA_TOO_LARGE 2=TOO_MANY_ADVERTISERS 3=ALREADY_STARTED
                // 4=INTERNAL_ERROR 5=FEATURE_UNSUPPORTED
                Log.e(TAG, "startAdvertising: FAILED code=$errorCode")
                error = "Advertise failed ($errorCode)"
                latch.countDown()
            }
        }

        advertiser.startAdvertising(settings, data, callback)
        if (!latch.await(startTimeoutMs, TimeUnit.MILLISECONDS)) {
            advertiser.stopAdvertising(callback)
            throw BleFailures.timeout("Advertise start timed out")
        }
        error?.let {
            advertiser.stopAdvertising(callback)
            throw BleFailures.refused(it)
        }

        this.advertiser = advertiser
        this.advertiseCallback = callback
    }

    @JvmStatic
    fun stopAdvertising() = stopAdvertising("the app")

    /** Drops the handles of a Bluetooth stack that went down ([BleState]). */
    internal fun forget() {
        advertiser = null
        advertiseCallback = null
    }

    /** Every stop is logged with who asked: when an advert left the air is worth seeing. */
    private fun stopAdvertising(caller: String) {
        Log.i(TAG, "stopAdvertising ($caller, ${if (advertiser != null) "running" else "none running"})")
        val advertiser = this.advertiser ?: return
        val callback = this.advertiseCallback
        if (callback != null) {
            advertiser.stopAdvertising(callback)
        }
        this.advertiser = null
        this.advertiseCallback = null
    }
}
