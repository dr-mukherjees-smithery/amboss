package ch.smithery.amboss.ble

import android.bluetooth.BluetoothAdapter
import android.bluetooth.BluetoothDevice
import android.bluetooth.le.BluetoothLeScanner
import android.bluetooth.le.ScanCallback
import android.bluetooth.le.ScanFilter
import android.bluetooth.le.ScanResult
import android.bluetooth.le.ScanSettings
import android.os.Handler
import android.os.Looper
import android.os.ParcelUuid
import android.util.Log
import java.util.ArrayDeque
import java.util.UUID
import java.util.concurrent.ConcurrentHashMap

/**
 * The devices a scan of this process saw, by address: the device of a live
 * [ScanResult] carries the right address type in the stack's cache (iOS
 * peers advertise from random addresses, which a bare
 * `BluetoothAdapter.getRemoteDevice` would treat as public), so a write to
 * one reaches it. The sighting scan remembers every advertiser; an app's
 * own scans remember theirs here too.
 */
object BleDevices {
    private val known = ConcurrentHashMap<String, BluetoothDevice>()

    @JvmStatic
    operator fun get(address: String): BluetoothDevice? = known[address]

    @JvmStatic
    operator fun set(address: String, device: BluetoothDevice) {
        known[address] = device
    }
}

/**
 * The platform's scan budget, shared by every scan of the app: Android (7+)
 * ignores an app's scan start past the budget — logged only as
 * `onScannerRegistered() - status=6`, no onScanFailed — and that scan
 * delivers nothing for its whole window. A scan waits [slotWaitMs] before it
 * starts and notes its start ([noteStart]).
 */
object ScanBudget {
    /** When this app's recent scan starts were, oldest first. */
    private val starts = ArrayDeque<Long>()

    /** A scan starts now. */
    @JvmStatic
    fun noteStart() = synchronized(starts) { starts.addLast(System.currentTimeMillis()) }

    /** How long until a scan start fits [startsPerWindow] starts per [windowMs] again. */
    @JvmStatic
    fun slotWaitMs(startsPerWindow: Int, windowMs: Long): Long = synchronized(starts) {
        val now = System.currentTimeMillis()
        while (starts.isNotEmpty() && now - starts.first() >= windowMs) {
            starts.removeFirst()
        }
        if (starts.size < startsPerWindow) 0L
        else starts.first() + windowMs - now + 50L
    }
}

/**
 * ONE continuous scan for a service: no connection, no read — every
 * advertiser is reported as it is seen ([BleJni.reportSeen]: its address
 * and the 16-bit service UUIDs its advertisement carries), again when those
 * change, and kept in [BleDevices], so a write to it reaches it. One start of
 * the scan budget, at its next free slot.
 *
 * A watchdog keeps it hearing: a sighting that saw nothing for the filter
 * check's wait is checked by an unfiltered scan (a dead hardware filter is
 * reported and the scan matches in software from then on); one that
 * delivered nothing for the deaf window is restarted in the other scan mode,
 * and reported deaf when it stays silent after that.
 */
object BleSighting {
    private const val TAG = "amboss.ble"

    /** The limits the running sighting was started with (`GattLimits`). */
    private class Limits(
        val startsPerWindow: Int,
        val startWindowMs: Long,
        val filterCheckAfterMs: Long,
        val filterCheckMs: Long,
        val deafMs: Long
    ) {
        fun slotWaitMs(): Long = ScanBudget.slotWaitMs(startsPerWindow, startWindowMs)
    }

    /**
     * The running sighting scan's callback (see [startSighting]), and what
     * each address was reported with — reported again only when that
     * changes.
     */
    private var sightingCallback: ScanCallback? = null
    private val sighted = ConcurrentHashMap<String, List<Int>>()
    /** How often each address's advert came since the scan started (logged on a log scale). */
    private val sightingCounts = HashMap<String, Int>()
    private val sightingHandler by lazy { Handler(Looper.getMainLooper()) }

    /**
     * The hardware scan filter proved dead this process: filtered scans can
     * count no result for an hour while a peer advertises, and only a
     * reboot cures it. The sighting scans then run unfiltered and match the
     * service in software until the process dies. Background scans need a
     * hardware filter, so the restart stays the cure.
     */
    @Volatile
    private var softwareFilter = false

    /** The scanner was reported deaf ([BleJni.reportScanDeaf], once per process). */
    @Volatile
    private var scannerDeafTold = false

    private fun scanModeName(mode: Int): String = when (mode) {
        ScanSettings.SCAN_MODE_LOW_LATENCY -> "low latency"
        ScanSettings.SCAN_MODE_BALANCED -> "balanced"
        else -> "mode $mode"
    }

    /** Whether [result] advertises [service] — the software filter. */
    private fun advertises(result: ScanResult, service: ParcelUuid): Boolean =
        result.scanRecord?.serviceUuids?.contains(service) == true

    /**
     * Starts the sighting scan for [serviceId] within the scan budget
     * ([startsPerWindow] starts per [startWindowMs]), checking the hardware
     * filter after [filterCheckAfterMs] of silence for [filterCheckMs] and
     * restarting a scan deaf for [deafMs]. Returns at once; a no-op while
     * one runs. Throws a [BleFailures] failure when it cannot.
     */
    @JvmStatic
    fun startSighting(
        serviceId: String,
        startsPerWindow: Int,
        startWindowMs: Long,
        filterCheckAfterMs: Long,
        filterCheckMs: Long,
        deafMs: Long
    ) {
        if (sightingCallback != null) return
        val adapter = BluetoothAdapter.getDefaultAdapter()
            ?: throw BleFailures.notSupported("Bluetooth not supported")
        if (!adapter.isEnabled) {
            throw BleFailures.poweredOff()
        }
        val scanner = adapter.bluetoothLeScanner
            ?: throw BleFailures.notSupported("BLE scanner not available")
        val limits = Limits(startsPerWindow, startWindowMs, filterCheckAfterMs, filterCheckMs, deafMs)
        val service = ParcelUuid(UUID.fromString(serviceId))
        val filter = ScanFilter.Builder()
            .setServiceUuid(service)
            .build()
        val settings = ScanSettings.Builder()
            .setScanMode(ScanSettings.SCAN_MODE_LOW_LATENCY)
            .build()
        val callback = object : ScanCallback() {
            override fun onScanResult(callbackType: Int, result: ScanResult) {
                if (softwareFilter && !advertises(result, service)) return
                val address = result.device.address ?: return
                val uuids16 = Uuids16.of(result)
                BleDevices[address] = result.device
                val seen = uuids16.toList()
                // Every result counts, reported or not: whether a phone's
                // advert still comes shows in the log. The 1st, 10th, 100th,
                // … result of an address is logged.
                val count = (sightingCounts[address] ?: 0) + 1
                sightingCounts[address] = count
                if (count == 1 || count == 10 || count == 100 || count % 1000 == 0) {
                    Log.i(TAG, "sighting: $address seen $count times (${uuids16.size} 16-bit UUIDs)")
                }
                if (sighted.put(address, seen) != seen) {
                    Log.i(TAG, "sighting: $address advertises ${uuids16.size} 16-bit UUIDs")
                    BleJni.reportSeen(address, uuids16)
                }
            }

            override fun onScanFailed(errorCode: Int) {
                Log.e(TAG, "sighting: onScanFailed code=$errorCode")
            }
        }
        sightingCallback = callback
        sighted.clear()
        sightingCounts.clear()
        val start = Runnable {
            if (sightingCallback !== callback) return@Runnable
            ScanBudget.noteStart()
            val filters = if (softwareFilter) emptyList() else listOf(filter)
            Log.i(TAG, "sighting: starting for $serviceId" + if (softwareFilter) " (software filter)" else "")
            try {
                scanner.startScan(filters, settings, callback)
            } catch (error: RuntimeException) {
                Log.w(TAG, "sighting: start refused: $error")
                return@Runnable
            }
            // Nothing at all in its first wait: is the hardware filter dead?
            sightingHandler.postDelayed({
                if (sightingCallback === callback && sightingCounts.isEmpty() && !softwareFilter) {
                    checkFilter(scanner, service, settings, callback, limits)
                }
            }, limits.filterCheckAfterMs)
            sightingHandler.postDelayed(
                sightingWatchdog(scanner, filter, callback, limits),
                limits.deafMs
            )
        }
        sightingHandler.postDelayed(start, limits.slotWaitMs())
    }

    /**
     * The watchdog of the sighting scan run by [callback]: every deaf window
     * it looks whether results came; none — the scan restarts in the other
     * scan mode, budget-aware; none after that restart either — the scanner
     * is deaf, told once per process, and the next window restarts again.
     * Results resuming start over. Ends with the scan.
     */
    private fun sightingWatchdog(
        scanner: BluetoothLeScanner,
        filter: ScanFilter,
        callback: ScanCallback,
        limits: Limits
    ): Runnable = object : Runnable {
        var mode = ScanSettings.SCAN_MODE_LOW_LATENCY
        var seen = 0
        var restarted = false

        override fun run() {
            if (sightingCallback !== callback) return
            val total = sightingCounts.values.sum()
            when {
                total > seen -> {
                    seen = total
                    restarted = false
                }
                !restarted -> {
                    mode = if (mode == ScanSettings.SCAN_MODE_LOW_LATENCY) {
                        ScanSettings.SCAN_MODE_BALANCED
                    } else {
                        ScanSettings.SCAN_MODE_LOW_LATENCY
                    }
                    restarted = true
                    Log.w(TAG, "sighting: deaf for ${limits.deafMs / 1000} s — restarting (mode ${scanModeName(mode)})")
                    restartSighting(scanner, filter, mode, callback, limits)
                }
                else -> {
                    Log.w(TAG, "sighting: still deaf after a restart (mode ${scanModeName(mode)})")
                    if (!scannerDeafTold) {
                        scannerDeafTold = true
                        BleJni.reportScanDeaf(BleJni.SCAN_DEAF_SCANNER)
                    }
                    restarted = false
                }
            }
            sightingHandler.postDelayed(this, limits.deafMs)
        }
    }

    /**
     * Stops the sighting scan run by [callback] and starts it again in
     * [mode] at the scan budget's next free slot.
     */
    private fun restartSighting(
        scanner: BluetoothLeScanner,
        filter: ScanFilter,
        mode: Int,
        callback: ScanCallback,
        limits: Limits
    ) {
        try {
            scanner.stopScan(callback)
        } catch (error: RuntimeException) {
            Log.w(TAG, "sighting: stop for the restart refused: $error")
        }
        val settings = ScanSettings.Builder().setScanMode(mode).build()
        sightingHandler.postDelayed({
            if (sightingCallback !== callback) return@postDelayed
            ScanBudget.noteStart()
            val filters = if (softwareFilter) emptyList() else listOf(filter)
            try {
                scanner.startScan(filters, settings, callback)
                Log.i(TAG, "sighting: restarted (mode ${scanModeName(mode)})" + if (softwareFilter) " (software filter)" else "")
            } catch (error: RuntimeException) {
                Log.w(TAG, "sighting: restart refused: $error")
            }
        }, limits.slotWaitMs())
    }

    /**
     * A filtered sighting saw nothing: an unfiltered scan for the check's
     * length matches [service] in software. A match proves the hardware
     * filter dead — reported once ([BleJni.reportScanDeaf]), the match
     * handed to the sighting as its result, the running sighting restarted
     * unfiltered. No match: no phone is on the air.
     */
    private fun checkFilter(
        scanner: BluetoothLeScanner,
        service: ParcelUuid,
        settings: ScanSettings,
        sighting: ScanCallback,
        limits: Limits
    ) {
        Log.i(TAG, "sighting: nothing in ${limits.filterCheckAfterMs / 1000} s — an unfiltered scan checks the filter")
        val check = object : ScanCallback() {
            override fun onScanResult(callbackType: Int, result: ScanResult) {
                if (!advertises(result, service)) return
                if (!softwareFilter) {
                    softwareFilter = true
                    Log.w(TAG, "sighting: the unfiltered scan saw ${result.device.address} — the hardware scan filter is dead")
                    BleJni.reportScanDeaf(BleJni.SCAN_DEAF_FILTER)
                }
                sighting.onScanResult(callbackType, result)
            }

            override fun onScanFailed(errorCode: Int) {
                Log.e(TAG, "sighting: unfiltered check onScanFailed code=$errorCode")
            }
        }
        val end = Runnable {
            try {
                scanner.stopScan(check)
            } catch (error: RuntimeException) {
                Log.w(TAG, "sighting: unfiltered check stop refused: $error")
            }
            Log.i(TAG, "sighting: unfiltered check ended — filter ${if (softwareFilter) "dead" else "not proven dead"}")
            if (softwareFilter && sightingCallback === sighting) {
                try {
                    scanner.stopScan(sighting)
                    ScanBudget.noteStart()
                    scanner.startScan(emptyList<ScanFilter>(), settings, sighting)
                    Log.i(TAG, "sighting: restarted with the software filter")
                } catch (error: RuntimeException) {
                    Log.w(TAG, "sighting: unfiltered restart refused: $error")
                }
            }
        }
        sightingHandler.postDelayed({
            ScanBudget.noteStart()
            try {
                scanner.startScan(emptyList<ScanFilter>(), settings, check)
            } catch (error: RuntimeException) {
                Log.w(TAG, "sighting: unfiltered check refused: $error")
                return@postDelayed
            }
            sightingHandler.postDelayed(end, limits.filterCheckMs)
        }, limits.slotWaitMs())
    }

    /** Ends the scan [startSighting] started; a no-op when none runs. */
    @JvmStatic
    fun stopSighting() {
        val callback = sightingCallback ?: return
        sightingCallback = null
        val scanner = BluetoothAdapter.getDefaultAdapter()?.bluetoothLeScanner ?: return
        sightingHandler.post {
            try {
                scanner.stopScan(callback)
            } catch (error: RuntimeException) {
                Log.w(TAG, "sighting: stop refused: $error")
            }
            Log.i(TAG, "sighting: stopped")
        }
    }

    /** Drops the handles of a Bluetooth stack that went down ([BleState]). */
    internal fun forget() {
        sightingCallback = null
        sighted.clear()
    }
}
