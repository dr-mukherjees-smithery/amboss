package ch.smithery.amboss.hotspot

import android.content.Context
import android.net.ConnectivityManager
import android.net.Network
import android.net.NetworkCapabilities
import android.net.NetworkRequest
import android.net.wifi.WifiConfiguration
import android.net.wifi.WifiManager
import android.net.wifi.WifiNetworkSpecifier
import android.os.Build
import android.os.Handler
import android.os.HandlerThread
import android.util.Log
import ch.smithery.amboss.AmbossFailure
import ch.smithery.amboss.AmbossJni
import java.io.BufferedInputStream
import java.io.BufferedOutputStream
import java.io.ByteArrayOutputStream
import java.io.DataInputStream
import java.io.DataOutputStream
import java.net.Inet4Address
import java.net.InetSocketAddress
import java.net.NetworkInterface
import java.net.ServerSocket
import java.net.Socket
import java.util.concurrent.CountDownLatch
import java.util.concurrent.TimeUnit
import java.util.concurrent.locks.Condition
import java.util.concurrent.locks.ReentrantLock
import kotlin.concurrent.withLock

/**
 * A file transport: a LocalOnlyHotspot (API 26+) with a tiny
 * TCP file protocol on top — one host, N joined clients (star). The host
 * runs a ServerSocket; every transfer is one connection:
 *
 *   SEND: client → host   [op=1][sender][recipient][fileName][data] → [ack]
 *   RECV: client → host   [op=2][recipient][sender][waitMs u32] → [found][sender][fileName][data]?
 *
 * Frames the host should deliver to a client wait in a per-recipient
 * outbound queue; a client's RECV is HELD by the host until a frame for it
 * is queued or `waitMs` passed (then `found = 0`) — a long poll, no
 * reconnecting. Frames addressed to the host land in its inbox, where the
 * host's own receive waits the same way. All strings/blobs use the same
 * big-endian u32-length framing as the BLE/Wi-Fi Aware bridges.
 *
 * SSID/passphrase come from the LocalOnlyHotspot reservation callback and
 * the host IP is read from the hotspot's own network interface at runtime —
 * nothing is hardcoded. Joining uses WifiNetworkSpecifier on API 29+ and
 * the legacy WifiManager.addNetwork path on API 26–28 (the primary test
 * device is API 27).
 *
 * Every entry returns its value or throws; a receive that waited in vain
 * throws [AmbossFailure] with [FAILURE_TIMED_OUT], which Rust tells apart.
 */
object Hotspot {
    private const val TAG = "amboss.hotspot"
    /** [AmbossFailure]'s code: nothing arrived within a receive's wait. */
    const val FAILURE_TIMED_OUT = 1
    private const val OP_SEND: Byte = 1
    private const val OP_RECV: Byte = 2
    private const val START_TIMEOUT_MS = 10_000L
    private const val JOIN_TIMEOUT_MS = 20_000L
    // A join Android 10+ asks the user about waits for the person, like
    // iOS does: the host hears the prompt is up and waits with it.
    private const val JOIN_PROMPT_TIMEOUT_MS = 600_000L
    private const val CONNECT_TIMEOUT_MS = 5_000
    // The legacy join (API < 29) has no callback for the association: it
    // is polled this often, up to JOIN_TIMEOUT_MS.
    private const val LEGACY_JOIN_POLL_MS = 250L
    // A started hotspot gets its interface address with no callback: it
    // is polled this often, up to START_TIMEOUT_MS.
    private const val HOST_IP_POLL_MS = 250L

    private class Frame(
        val senderId: String,
        val recipientId: String,
        val fileName: String,
        val data: ByteArray
    )

    // --- host state ---
    private var reservation: WifiManager.LocalOnlyHotspotReservation? = null
    // Every reservation we ever closed, kept reachable on purpose: on API
    // 26–28 LocalOnlyHotspotReservation.finalize() calls close() again,
    // and close() stops whatever LocalOnlyHotspot request the process
    // holds NOW — a garbage-collected old reservation killed the next
    // hotspot 1.7 s into its start (device 2026-10-06). Later releases
    // guard close() with a closed flag; here the finalizer must never run.
    private val retiredReservations = mutableListOf<WifiManager.LocalOnlyHotspotReservation>()
    private var hostThread: HandlerThread? = null
    private var serverSocket: ServerSocket? = null
    private var acceptThread: Thread? = null
    private var currentCredentials: ByteArray? = null
    // Both boxes, the host's connections and `currentCredentials` change
    // under one lock; `hostChanged` wakes whoever waits for a frame (a
    // host receive, a client's held RECV) — no polling (decided
    // 2026-10-09).
    private val hostLock = ReentrantLock()
    private val hostChanged: Condition = hostLock.newCondition()
    private val hostInbox = mutableListOf<Frame>()
    private val hostOutbox = mutableListOf<Frame>()
    private val hostConnections = mutableListOf<Socket>()

    // --- client state ---
    private var joinCallback: ConnectivityManager.NetworkCallback? = null

    /// Bumped by [abortJoin]: a join that started under an older value
    /// stops — a new join aborts the old one, and so does a leave
    /// (decided 2026-10-08).
    private val joinEpoch = java.util.concurrent.atomic.AtomicLong(0)
    @Volatile
    private var pendingJoinLatch: CountDownLatch? = null

    @JvmStatic
    fun abortJoin() {
        joinEpoch.incrementAndGet()
        pendingJoinLatch?.countDown()
        Log.i(TAG, "join: the running join is aborted")
    }
    private var joinedNetwork: Network? = null
    private var legacyNetId: Int? = null

    // Availability gate for the host role. MUST never throw: the Rust
    // domain branches on the answer when picking the transport ladder rung.
    @JvmStatic
    fun canHost(): Boolean = runCatching {
        if (Build.VERSION.SDK_INT < Build.VERSION_CODES.O) {
            return@runCatching false
        }
        val context = AmbossJni.context()
        context.applicationContext.getSystemService(Context.WIFI_SERVICE) is WifiManager
    }.getOrDefault(false)

    /** Encoded credentials: ssid, passphrase, hostIp (strings) + port (i32). */
    @JvmStatic
    fun startHosting(): ByteArray {
        currentCredentials?.let { return it }
        if (Build.VERSION.SDK_INT < Build.VERSION_CODES.O) {
            throw IllegalStateException("LocalOnlyHotspot requires API 26+")
        }
        val context = AmbossJni.context()
        val wifiManager = context.applicationContext
            .getSystemService(Context.WIFI_SERVICE) as? WifiManager
            ?: throw IllegalStateException("Wi-Fi service not available")

        val interfacesBefore = ipv4InterfaceNames()

        val thread = HandlerThread("amboss.hotspot.host")
        thread.start()
        val handler = Handler(thread.looper)

        val latch = CountDownLatch(1)
        var newReservation: WifiManager.LocalOnlyHotspotReservation? = null
        var error: String? = null
        wifiManager.startLocalOnlyHotspot(
            object : WifiManager.LocalOnlyHotspotCallback() {
                override fun onStarted(r: WifiManager.LocalOnlyHotspotReservation) {
                    newReservation = r
                    latch.countDown()
                }

                override fun onStopped() {
                    // Forget the session, so the next start brings up a
                    // new hotspot instead of handing out dead credentials.
                    Log.w(TAG, "host: the system stopped the hotspot")
                    stopHosting()
                    // A platform event: the domain closes the wires on it and
                    // tells the peers at once.
                    HotspotJni.reportStopped()
                }

                override fun onFailed(reason: Int) {
                    // 1=NO_CHANNEL 2=GENERIC 3=INCOMPATIBLE_MODE 4=TETHERING_DISALLOWED
                    Log.e(TAG, "host: start FAILED reason=$reason")
                    error = "LocalOnlyHotspot failed (reason $reason)"
                    latch.countDown()
                }
            },
            handler
        )
        if (!latch.await(START_TIMEOUT_MS, TimeUnit.MILLISECONDS)) {
            thread.quitSafely()
            throw IllegalStateException("LocalOnlyHotspot start timed out")
        }
        val r = newReservation ?: run {
            thread.quitSafely()
            throw IllegalStateException(error ?: "LocalOnlyHotspot start failed")
        }

        try {
            val (ssid, passphrase) = reservationCredentials(r)
            val hostIp = awaitHotspotIp(interfacesBefore)
            val server = ServerSocket(0)
            val accept = Thread({ acceptLoop(server) }, "amboss.hotspot.accept")
            accept.isDaemon = true
            accept.start()

            reservation = r
            hostThread = thread
            serverSocket = server
            acceptThread = accept
            synchronized(hostInbox) { hostInbox.clear() }
            synchronized(hostOutbox) { hostOutbox.clear() }

            Log.i(TAG, "host: started ssid=$ssid ip=$hostIp port=${server.localPort}")
            val credentials = encodeCredentials(ssid, passphrase, hostIp, server.localPort)
            currentCredentials = credentials
            return credentials
        } catch (failure: Exception) {
            Log.e(TAG, "host: setup failed: ${failure.message}")
            retire(r)
            thread.quitSafely()
            throw failure
        }
    }

    // Closes `r` and keeps it from ever being finalized (see
    // `retiredReservations`).
    private fun retire(r: WifiManager.LocalOnlyHotspotReservation) {
        r.close()
        synchronized(retiredReservations) { retiredReservations.add(r) }
    }

    @JvmStatic
    fun stopHosting() {
        Log.i(TAG, "host: stopping (reservation ${if (reservation != null) "present" else "absent"})")
        runCatching { serverSocket?.close() }
        acceptThread?.interrupt()
        reservation?.let { retire(it) }
        hostThread?.quitSafely()
        serverSocket = null
        acceptThread = null
        reservation = null
        hostThread = null
        // Under the lock, then a wake-up: every held receive ends now
        // ("Not hosting"), every held connection is closed.
        hostLock.withLock {
            currentCredentials = null
            hostInbox.clear()
            hostOutbox.clear()
            hostConnections.forEach { runCatching { it.close() } }
            hostConnections.clear()
            hostChanged.signalAll()
        }
    }

    // Whether a join asks the user first: the network-request panel of
    // Android 10+; below, the app adds the network itself.
    @JvmStatic
    fun joinPrompts(): Boolean = Build.VERSION.SDK_INT >= Build.VERSION_CODES.Q

    @JvmStatic
    fun join(ssid: String, passphrase: String, hostIp: String, port: Int) {
        if (joinedNetwork != null || legacyNetId != null) {
            // Idempotent: already on a hotspot — re-joining the same one is
            // the common retry path.
            return
        }
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.Q) {
            joinViaSpecifier(ssid, passphrase)
        } else {
            joinLegacy(ssid, passphrase)
        }
    }

    @JvmStatic
    fun leave(ssid: String) {
        val context = AmbossJni.context()
        joinCallback?.let { callback ->
            val connectivity =
                context.getSystemService(Context.CONNECTIVITY_SERVICE) as ConnectivityManager
            runCatching { connectivity.unregisterNetworkCallback(callback) }
        }
        joinCallback = null
        joinedNetwork = null
        legacyNetId?.let { netId ->
            val wifiManager = context.applicationContext
                .getSystemService(Context.WIFI_SERVICE) as? WifiManager
            runCatching {
                wifiManager?.removeNetwork(netId)
                wifiManager?.reconnect()
            }
        }
        legacyNetId = null
    }

    // --- host-side transfer ---

    @JvmStatic
    fun hostSendFile(
        senderId: String,
        recipientId: String,
        fileName: String,
        data: ByteArray
    ) {
        if (reservation == null) {
            throw IllegalStateException("Not hosting")
        }
        hostLock.withLock {
            hostOutbox.add(Frame(senderId, recipientId, fileName, data))
            hostChanged.signalAll()
        }
    }

    @JvmStatic
    fun hostReceiveFile(recipientId: String, senderId: String, timeoutMs: Long): ByteArray {
        val frame = takeFrame(hostInbox, recipientId, senderId, timeoutMs)
            ?: throw AmbossFailure(FAILURE_TIMED_OUT, "hotspot receive timed out")
        return encodeReceivedFile(frame.senderId, frame.fileName, frame.data)
    }

    // The first frame in `box` for `recipientId` from `senderId`, waiting
    // up to `waitMs` for one to be queued; null when the wait ran out.
    // Hosting that stops meanwhile ends the wait with "Not hosting".
    private fun takeFrame(
        box: MutableList<Frame>,
        recipientId: String,
        senderId: String,
        waitMs: Long
    ): Frame? {
        val deadline = System.currentTimeMillis() + waitMs
        hostLock.withLock {
            while (true) {
                if (currentCredentials == null) {
                    throw IllegalStateException("Not hosting")
                }
                val idx = box.indexOfFirst {
                    it.recipientId == recipientId && it.senderId == senderId
                }
                if (idx >= 0) {
                    return box.removeAt(idx)
                }
                val remaining = deadline - System.currentTimeMillis()
                if (remaining <= 0) {
                    return null
                }
                hostChanged.await(remaining, TimeUnit.MILLISECONDS)
            }
        }
    }

    // --- client-side transfer ---

    @JvmStatic
    fun clientSendFile(
        hostIp: String,
        port: Int,
        senderId: String,
        recipientId: String,
        fileName: String,
        data: ByteArray
    ) {
        openSocket(hostIp, port).use { socket ->
            val out = DataOutputStream(BufferedOutputStream(socket.getOutputStream()))
            out.writeByte(OP_SEND.toInt())
            writeString(out, senderId)
            writeString(out, recipientId)
            writeString(out, fileName)
            writeBytes(out, data)
            out.flush()
            val ack = DataInputStream(BufferedInputStream(socket.getInputStream())).readByte()
            if (ack.toInt() != 1) {
                throw IllegalStateException("host did not acknowledge the transfer")
            }
        }
    }

    // One connection, held by the host until a frame is there or
    // `timeoutMs` passed (the RECV request carries the wait): no polling,
    // no reconnecting (decided 2026-10-09).
    @JvmStatic
    fun clientReceiveFile(
        hostIp: String,
        port: Int,
        recipientId: String,
        senderId: String,
        timeoutMs: Long
    ): ByteArray {
        openSocket(hostIp, port).use { socket ->
            socket.soTimeout = (timeoutMs + CONNECT_TIMEOUT_MS).coerceAtMost(Int.MAX_VALUE.toLong()).toInt()
            val out = DataOutputStream(BufferedOutputStream(socket.getOutputStream()))
            out.writeByte(OP_RECV.toInt())
            writeString(out, recipientId)
            writeString(out, senderId)
            out.writeInt(timeoutMs.coerceIn(0, Int.MAX_VALUE.toLong()).toInt())
            out.flush()
            val input = DataInputStream(BufferedInputStream(socket.getInputStream()))
            if (input.readByte().toInt() != 1) {
                throw AmbossFailure(FAILURE_TIMED_OUT, "hotspot receive timed out")
            }
            val frameSender = readString(input)
            val fileName = readString(input)
            val data = readBytes(input)
            return encodeReceivedFile(frameSender, fileName, data)
        }
    }

    // --- internals ---

    private fun acceptLoop(server: ServerSocket) {
        while (!server.isClosed) {
            val socket = try {
                server.accept()
            } catch (_: Exception) {
                return
            }
            // One connection per transfer or held receive, each on its own
            // thread: a client whose request stalls must not stop the host
            // accepting the others (nor the same client's next one).
            Log.d(TAG, "host: client connected from ${socket.inetAddress?.hostAddress}")
            hostLock.withLock { hostConnections.add(socket) }
            Thread({
                try {
                    socket.use { handleConnection(it) }
                } catch (failure: Exception) {
                    Log.w(TAG, "host: connection dropped: ${failure.message}")
                    // A malformed/broken connection must not kill the server.
                } finally {
                    hostLock.withLock { hostConnections.remove(socket) }
                }
            }, "amboss.hotspot.connection").start()
        }
    }

    private fun handleConnection(socket: Socket) {
        socket.soTimeout = CONNECT_TIMEOUT_MS
        val input = DataInputStream(BufferedInputStream(socket.getInputStream()))
        val out = DataOutputStream(BufferedOutputStream(socket.getOutputStream()))
        // A connect that closes before an op is the iOS join probing that
        // the host answers over the new network — not a dropped transfer.
        val op = input.read()
        if (op < 0) return
        when (op.toByte()) {
            OP_SEND -> {
                val senderId = readString(input)
                val recipientId = readString(input)
                val fileName = readString(input)
                // How long the bytes took on the link (device 2026-10-10: a
                // 4 MB original took ~22 s — the link or the sides?).
                val readStarted = System.nanoTime()
                val data = readBytes(input)
                val readMs = (System.nanoTime() - readStarted) / 1_000_000
                hostLock.withLock {
                    hostInbox.add(Frame(senderId, recipientId, fileName, data))
                    hostChanged.signalAll()
                }
                Log.i(TAG, "host: inbox took $fileName (${data.size} B in $readMs ms, " +
                    "${if (readMs > 0) data.size / readMs else data.size} KB/s) " +
                    "from $senderId for $recipientId")
                out.writeByte(1)
                out.flush()
            }

            OP_RECV -> {
                val recipientId = readString(input)
                val senderId = readString(input)
                // The client's wait: the connection is held until a frame
                // for it is queued or the wait ran out.
                val waitMs = input.readInt().toLong() and 0xFFFF_FFFFL
                val frame = runCatching { takeFrame(hostOutbox, recipientId, senderId, waitMs) }
                    .getOrNull()
                if (frame != null) {
                    out.writeByte(1)
                    writeString(out, frame.senderId)
                    writeString(out, frame.fileName)
                    writeBytes(out, frame.data)
                } else {
                    out.writeByte(0)
                }
                out.flush()
            }

            else -> {
                out.writeByte(0)
                out.flush()
            }
        }
    }

    private fun openSocket(hostIp: String, port: Int): Socket {
        // On the specifier path the hotspot network carries no internet, so
        // sockets must be created through it explicitly; the legacy path
        // rides the system-wide Wi-Fi connection.
        val socket = joinedNetwork?.socketFactory?.createSocket() ?: Socket()
        socket.connect(InetSocketAddress(hostIp, port), CONNECT_TIMEOUT_MS)
        return socket
    }

    private fun joinViaSpecifier(ssid: String, passphrase: String) {
        val context = AmbossJni.context()
        val connectivity =
            context.getSystemService(Context.CONNECTIVITY_SERVICE) as ConnectivityManager
        val specifier = WifiNetworkSpecifier.Builder()
            .setSsid(ssid)
            .setWpa2Passphrase(passphrase)
            .build()
        val request = NetworkRequest.Builder()
            .addTransportType(NetworkCapabilities.TRANSPORT_WIFI)
            .removeCapability(NetworkCapabilities.NET_CAPABILITY_INTERNET)
            .setNetworkSpecifier(specifier)
            .build()

        val epoch = joinEpoch.get()
        val latch = CountDownLatch(1)
        var network: Network? = null
        var error: String? = null
        val callback = object : ConnectivityManager.NetworkCallback() {
            override fun onAvailable(net: Network) {
                network = net
                latch.countDown()
            }

            override fun onUnavailable() {
                error = "hotspot network unavailable (user declined or out of range)"
                latch.countDown()
            }
        }
        pendingJoinLatch = latch
        connectivity.requestNetwork(request, callback)
        val answered = latch.await(JOIN_PROMPT_TIMEOUT_MS, TimeUnit.MILLISECONDS)
        pendingJoinLatch = null
        if (joinEpoch.get() != epoch) {
            // Aborted: the request is withdrawn, its panel closes.
            runCatching { connectivity.unregisterNetworkCallback(callback) }
            throw IllegalStateException("hotspot join aborted")
        }
        if (!answered) {
            connectivity.unregisterNetworkCallback(callback)
            throw IllegalStateException("hotspot join timed out")
        }
        val net = network ?: run {
            connectivity.unregisterNetworkCallback(callback)
            throw IllegalStateException(error ?: "hotspot join failed")
        }
        joinCallback = callback
        joinedNetwork = net
    }

    @Suppress("DEPRECATION")
    private fun joinLegacy(ssid: String, passphrase: String) {
        val context = AmbossJni.context()
        val wifiManager = context.applicationContext
            .getSystemService(Context.WIFI_SERVICE) as? WifiManager
            ?: throw IllegalStateException("Wi-Fi service not available")
        if (!wifiManager.isWifiEnabled) {
            throw IllegalStateException("Wi-Fi is turned off")
        }
        val quoted = "\"$ssid\""
        val config = WifiConfiguration().apply {
            SSID = quoted
            preSharedKey = "\"$passphrase\""
            allowedKeyManagement.set(WifiConfiguration.KeyMgmt.WPA_PSK)
        }
        val netId = wifiManager.addNetwork(config)
        if (netId < 0) {
            throw IllegalStateException("addNetwork failed for the hotspot")
        }
        if (!wifiManager.enableNetwork(netId, true)) {
            wifiManager.removeNetwork(netId)
            throw IllegalStateException("enableNetwork failed for the hotspot")
        }
        wifiManager.reconnect()
        val epoch = joinEpoch.get()
        val deadline = System.currentTimeMillis() + JOIN_TIMEOUT_MS
        while (wifiManager.connectionInfo?.ssid != quoted) {
            if (joinEpoch.get() != epoch) {
                wifiManager.removeNetwork(netId)
                throw IllegalStateException("hotspot join aborted")
            }
            if (System.currentTimeMillis() >= deadline) {
                wifiManager.removeNetwork(netId)
                throw IllegalStateException("hotspot association timed out")
            }
            Thread.sleep(LEGACY_JOIN_POLL_MS)
        }
        legacyNetId = netId
    }

    @Suppress("DEPRECATION")
    private fun reservationCredentials(
        reservation: WifiManager.LocalOnlyHotspotReservation
    ): Pair<String, String> {
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.R) {
            val soft = reservation.softApConfiguration
            val ssid = if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.TIRAMISU) {
                soft.wifiSsid?.toString()?.removeSurrounding("\"")
            } else {
                soft.ssid
            }
            val passphrase = soft.passphrase
            if (ssid != null && passphrase != null) {
                return ssid to passphrase
            }
        }
        val config = reservation.wifiConfiguration
            ?: throw IllegalStateException("hotspot reservation carries no configuration")
        val ssid = config.SSID?.removeSurrounding("\"")
            ?: throw IllegalStateException("hotspot reservation carries no SSID")
        val passphrase = config.preSharedKey?.removeSurrounding("\"")
            ?: throw IllegalStateException("hotspot reservation carries no passphrase")
        return ssid to passphrase
    }

    private fun ipv4InterfaceNames(): Set<String> =
        ipv4Interfaces().map { it.first }.toSet()

    /** All up, non-loopback interfaces with a site-local IPv4 address. */
    private fun ipv4Interfaces(): List<Pair<String, Inet4Address>> {
        val result = mutableListOf<Pair<String, Inet4Address>>()
        val interfaces = runCatching { NetworkInterface.getNetworkInterfaces() }
            .getOrNull() ?: return result
        for (nif in interfaces) {
            if (runCatching { !nif.isUp || nif.isLoopback }.getOrDefault(true)) continue
            for (address in nif.inetAddresses) {
                if (address is Inet4Address && address.isSiteLocalAddress) {
                    result.add(nif.name to address)
                }
            }
        }
        return result
    }

    /**
     * The hotspot brings up its own interface (swlan0/ap0/… depending on
     * vendor); wait for a NEW site-local IPv4 interface relative to the
     * pre-start snapshot and read the host address from it — never a
     * hardcoded 192.168.x.1. Falls back to name-prefix matching if the
     * interface existed before (hotspot restart).
     */
    private fun awaitHotspotIp(interfacesBefore: Set<String>): String {
        val deadline = System.currentTimeMillis() + START_TIMEOUT_MS
        while (true) {
            val candidates = ipv4Interfaces()
            val fresh = candidates.firstOrNull { it.first !in interfacesBefore }
            if (fresh != null) {
                return fresh.second.hostAddress ?: fresh.second.hostName
            }
            val byName = candidates.firstOrNull { (name, _) ->
                name.startsWith("swlan") || name.startsWith("ap") || name.startsWith("softap")
            }
            if (byName != null) {
                return byName.second.hostAddress ?: byName.second.hostName
            }
            if (System.currentTimeMillis() >= deadline) {
                throw IllegalStateException("could not determine the hotspot's host IP")
            }
            Thread.sleep(HOST_IP_POLL_MS)
        }
    }

    private fun encodeCredentials(
        ssid: String,
        passphrase: String,
        hostIp: String,
        port: Int
    ): ByteArray {
        val out = ByteArrayOutputStream()
        val data = DataOutputStream(out)
        writeString(data, ssid)
        writeString(data, passphrase)
        writeString(data, hostIp)
        data.writeInt(port)
        return out.toByteArray()
    }

    private fun encodeReceivedFile(senderId: String, fileName: String, data: ByteArray): ByteArray {
        val out = ByteArrayOutputStream()
        val stream = DataOutputStream(out)
        writeString(stream, senderId)
        writeString(stream, fileName)
        writeBytes(stream, data)
        return out.toByteArray()
    }

    private fun writeString(stream: DataOutputStream, value: String) {
        writeBytes(stream, value.toByteArray(Charsets.UTF_8))
    }

    private fun writeBytes(stream: DataOutputStream, value: ByteArray) {
        stream.writeInt(value.size)
        stream.write(value)
    }

    private fun readString(stream: DataInputStream): String =
        readBytes(stream).toString(Charsets.UTF_8)

    private fun readBytes(stream: DataInputStream): ByteArray {
        val len = stream.readInt()
        if (len < 0) {
            throw IllegalStateException("Invalid payload length")
        }
        val data = ByteArray(len)
        stream.readFully(data)
        return data
    }
}
