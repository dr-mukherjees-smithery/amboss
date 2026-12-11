package ch.smithery.amboss.ble

import android.bluetooth.BluetoothAdapter
import android.content.BroadcastReceiver
import android.content.Context
import android.content.Intent
import android.content.IntentFilter
import android.util.Log
import java.util.concurrent.CopyOnWriteArrayList

/**
 * Watches the system's Bluetooth state: its process can crash and come
 * back, and the GATT server, advertiser and scans die with it — nothing sets
 * them up again by itself. Down: every handle of the old stack is dropped,
 * the transport hears [BleJni.nativeBluetoothDown] and [BleJni.nativeLinkDown]
 * for every link this phone opened, and the app's own Bluetooth code its
 * down listeners ([addDownListener]). On again after
 * that: reported as a platform event ([BleJni.reportBluetoothBack]) — the app goes
 * on the air again. Watching starts with the first server ([BleServer]).
 */
object BleState {
    private const val TAG = "amboss.ble"

    /** Whether Bluetooth went down since it was last on. */
    @Volatile private var bluetoothDown = false
    private var bluetoothWatch: BroadcastReceiver? = null
    private val downListeners = CopyOnWriteArrayList<Runnable>()

    /** Starts the watch, once per process. */
    @JvmStatic
    fun watch(context: Context) {
        if (bluetoothWatch != null) return
        val receiver = object : BroadcastReceiver() {
            override fun onReceive(context: Context, intent: Intent) {
                val state = intent.getIntExtra(BluetoothAdapter.EXTRA_STATE, BluetoothAdapter.ERROR)
                if (state == BluetoothAdapter.STATE_ON) {
                    if (!bluetoothDown) return
                    bluetoothDown = false
                    Log.i(TAG, "bluetooth: back on")
                    BleJni.reportBluetoothBack()
                } else if (!bluetoothDown) {
                    bluetoothDown = true
                    Log.i(TAG, "bluetooth: went down (state $state) — dropping the old stack")
                    forgetStack()
                }
            }
        }
        context.applicationContext.registerReceiver(
            receiver, IntentFilter(BluetoothAdapter.ACTION_STATE_CHANGED)
        )
        bluetoothWatch = receiver
    }

    /**
     * Runs [listener] whenever Bluetooth went down, after this layer dropped
     * its handles: the app's own handles of the dead stack (its client
     * links) go there.
     */
    @JvmStatic
    fun addDownListener(listener: Runnable) {
        downListeners.add(listener)
    }

    /**
     * Drops every handle of a Bluetooth stack that went down: they belong
     * to the dead stack and are never called again. The server's links went
     * with the stack.
     */
    private fun forgetStack() {
        BleSighting.forget()
        BleAdvertiser.forget()
        BleServer.forget()
        BleClient.forget()
        BleJni.nativeBluetoothDown()
        downListeners.forEach { it.run() }
    }
}
