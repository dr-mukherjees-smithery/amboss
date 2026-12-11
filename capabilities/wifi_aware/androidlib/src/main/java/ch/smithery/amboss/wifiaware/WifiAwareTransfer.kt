package ch.smithery.amboss.wifiaware

import android.content.Context
import android.content.pm.PackageManager
import android.net.ConnectivityManager
import android.net.Network
import android.net.NetworkCapabilities
import android.net.NetworkRequest
import android.net.wifi.aware.AttachCallback
import android.net.wifi.aware.DiscoverySessionCallback
import android.net.wifi.aware.PeerHandle
import android.net.wifi.aware.PublishConfig
import android.net.wifi.aware.PublishDiscoverySession
import android.net.wifi.aware.SubscribeConfig
import android.net.wifi.aware.SubscribeDiscoverySession
import android.net.wifi.aware.WifiAwareManager
import android.net.wifi.aware.WifiAwareNetworkInfo
import android.net.wifi.aware.WifiAwareNetworkSpecifier
import android.net.wifi.aware.WifiAwareSession
import android.os.Build
import android.os.Handler
import android.os.HandlerThread
import android.util.Log
import ch.smithery.amboss.AmbossFailure
import ch.smithery.amboss.AmbossJni
import java.io.BufferedInputStream
import java.io.BufferedOutputStream
import java.io.DataInputStream
import java.io.DataOutputStream
import java.net.Inet6Address
import java.net.InetSocketAddress
import java.net.ServerSocket
import java.net.Socket
import java.util.concurrent.CountDownLatch
import java.util.concurrent.Executors
import java.util.concurrent.TimeUnit
import java.util.concurrent.locks.ReentrantLock
import kotlin.concurrent.withLock

/**
 * The Wi-Fi Aware standard (NAN) on Android: the cross-platform direct
 * wire, one sender to one receiver, as the iOS 26 Wi-Fi Aware wire
 * (`WifiAware.swift`).
 *
 * While the wire runs (from the first send or receive until 30 s without
 * either) this phone stays attached, PUBLISHES the one service Rust names
 * and serves a TCP socket on every data path a subscriber opens to it. A
 * send SUBSCRIBES to the service, opens a data path to each publisher it
 * finds (the subscriber's NAN message asks the publisher for its side of
 * the path), asks it who it is (HELLO) and writes to the one that is the
 * peer, on a socket kept while it stands.
 *
 * Frames ([WifiAwareFrames]) are the iOS wire's: SEND
 * `[op=1][sender][recipient][fileName][data] -> [ack]`, HELLO
 * `[op=2][sender] -> [own id]`, big-endian u32-length-prefixed.
 *
 * Interop with iPhones: the service name, TCP and the frames are the iOS
 * wire's. The data path's security is not: Android to Android uses a
 * passphrase NDP (the passphrase Rust names); an iPhone reaches only
 * PAIRED devices (Wi-Fi Aware pairing with PASN, Apple's Accessory Design
 * Guidelines),
 * which needs the Android 14 pairing API, a PIN exchange in the UI and
 * vendor firmware that meets Apple's guidelines — not built.
 */
object WifiAwareTransfer {
    private const val TAG = "amboss.wifi_aware"

    /** The [AmbossFailure] code of a receive whose wait ran out. */
    private const val RECEIVE_TIMED_OUT = 0
    private const val ATTACH_TIMEOUT_MS = 5_000L
    private const val CONNECT_TIMEOUT_MS = 10_000L
    private const val ACK_TIMEOUT_MS = 10_000
    private const val WRITE_FLOOR_MS = 10_000
    private const val IDLE_MS = 30_000L
    private const val IDLE_CHECK_MS = 5_000L
    private const val MSG_DATA_PATH = 1

    private val lock = ReentrantLock()
    private val inboxChanged = lock.newCondition()
    private var thread: HandlerThread? = null
    private var handler: Handler? = null
    private var session: WifiAwareSession? = null
    private var publish: PublishDiscoverySession? = null
    private var subscribe: SubscribeDiscoverySession? = null
    private var server: ServerSocket? = null
    private var ownId: String? = null

    /** The service published and subscribed to, while the wire runs. */
    private var serviceName: String? = null

    /**
     * The NDP passphrase between two Android phones, while the wire runs.
     * App-wide: the frames may carry sealed payloads, the Wi-Fi layer's key
     * is defence in depth.
     */
    private var passphrase: String? = null
    private val discovered = LinkedHashSet<PeerHandle>()
    private val discoveredChanged = lock.newCondition()

    /** Who each publisher said it is: a send tries the peer's own first. */
    private val peerIds = HashMap<PeerHandle, String>()
    private val responders = HashMap<PeerHandle, ConnectivityManager.NetworkCallback>()
    private val outbound = HashMap<String, Link>()
    private val inbox = ArrayDeque<WifiAwareFrames.Received>()
    private var busy = 0
    private var lastUse = System.currentTimeMillis()
    private val sendLock = ReentrantLock()
    private val idleTimer = Executors.newSingleThreadScheduledExecutor()
    private val serving = Executors.newCachedThreadPool()

    private class Link(
        val socket: Socket,
        val input: DataInputStream,
        val output: DataOutputStream,
        val callback: ConnectivityManager.NetworkCallback,
    )

    init {
        idleTimer.scheduleWithFixedDelay(::stopIfIdle, IDLE_CHECK_MS, IDLE_CHECK_MS, TimeUnit.MILLISECONDS)
    }

    // Availability gate for every Wi-Fi Aware transfer. MUST never throw:
    // the domain branches on the answer. False below API 29 (the socket data
    // path — WifiAwareNetworkSpecifier with a port — needs Q) and when the
    // hardware feature or the system service is missing or switched off.
    @JvmStatic
    fun isAvailable(): Boolean = runCatching {
        if (Build.VERSION.SDK_INT < Build.VERSION_CODES.Q) {
            return@runCatching false
        }
        val context = AmbossJni.context()
        if (!context.packageManager.hasSystemFeature(PackageManager.FEATURE_WIFI_AWARE)) {
            return@runCatching false
        }
        val manager = context.getSystemService(Context.WIFI_AWARE_SERVICE) as? WifiAwareManager
        manager?.isAvailable == true
    }.getOrDefault(false)

    /**
     * Delivers one file to the phone that is [peerId], on [serviceName] with
     * [passphrase]; returns once it acknowledged it, else throws.
     */
    @JvmStatic
    fun sendFile(
        serviceName: String,
        passphrase: String,
        ownId: String,
        peerId: String,
        fileName: String,
        data: ByteArray,
    ) {
        sendLock.withLock {
            lock.withLock {
                start(ownId, serviceName, passphrase)
                busy += 1
            }
            try {
                val frame = WifiAwareFrames.send(ownId, peerId, fileName, data)
                val kept = lock.withLock { outbound[peerId] }
                if (kept != null) {
                    try {
                        deliver(kept, frame, fileName, data.size, peerId)
                        return
                    } catch (error: Exception) {
                        Log.i(TAG, "kept link to ${short(peerId)} failed ($error) — reconnecting")
                        drop(peerId)
                    }
                }
                val link = connect(ownId, peerId, passphrase)
                lock.withLock { outbound[peerId] = link }
                try {
                    deliver(link, frame, fileName, data.size, peerId)
                } catch (error: Exception) {
                    drop(peerId)
                    throw error
                }
            } finally {
                lock.withLock {
                    busy -= 1
                    lastUse = System.currentTimeMillis()
                }
            }
        }
    }

    /**
     * The oldest file that arrived for [ownId] on [serviceName], framed
     * `[sender][fileName][data]` for the Rust side; an [AmbossFailure]
     * [RECEIVE_TIMED_OUT] once [timeoutMs] passed without one (mapped to a
     * quiet timeout).
     */
    @JvmStatic
    fun receiveFile(
        serviceName: String,
        passphrase: String,
        ownId: String,
        timeoutMs: Long,
    ): ByteArray {
        lock.withLock {
            start(ownId, serviceName, passphrase)
            busy += 1
            try {
                var remaining = TimeUnit.MILLISECONDS.toNanos(timeoutMs)
                while (inbox.isEmpty() && remaining > 0) {
                    remaining = inboxChanged.awaitNanos(remaining)
                }
                val file = inbox.removeFirstOrNull()
                    ?: throw AmbossFailure(RECEIVE_TIMED_OUT, "Receive timed out")
                return WifiAwareFrames.received(file)
            } finally {
                busy -= 1
                lastUse = System.currentTimeMillis()
            }
        }
    }

    // --- sending ----------------------------------------------------------

    private fun deliver(link: Link, frame: ByteArray, fileName: String, size: Int, peerId: String) {
        val started = System.currentTimeMillis()
        link.socket.soTimeout = WRITE_FLOOR_MS + frame.size / 1_000
        link.output.write(frame)
        link.output.flush()
        link.socket.soTimeout = ACK_TIMEOUT_MS
        val ack = link.input.readUnsignedByte()
        if (ack != 1) {
            throw IllegalStateException("${short(peerId)} is not listening under its id")
        }
        Log.i(TAG, "sent $fileName $size B to ${short(peerId)} in ${System.currentTimeMillis() - started} ms")
    }

    /**
     * Subscribes, and opens a data path to each publisher found until one
     * says it is [peerId] — within [CONNECT_TIMEOUT_MS].
     */
    private fun connect(ownId: String, peerId: String, passphrase: String): Link {
        val started = System.currentTimeMillis()
        val deadline = started + CONNECT_TIMEOUT_MS
        val tried = HashSet<PeerHandle>()
        var failure: String? = null
        val sub = lock.withLock {
            ensureSubscribe()
            subscribe
        } ?: throw IllegalStateException("Wi-Fi Aware subscribe failed")
        while (System.currentTimeMillis() < deadline) {
            val next = lock.withLock {
                var candidate = pick(peerId, tried)
                while (candidate == null && System.currentTimeMillis() < deadline) {
                    discoveredChanged.await(deadline - System.currentTimeMillis(), TimeUnit.MILLISECONDS)
                    candidate = pick(peerId, tried)
                }
                candidate
            } ?: break
            tried.add(next)
            try {
                val link = openDataPath(sub, next, passphrase, deadline - System.currentTimeMillis())
                val answer = hello(ownId, link)
                lock.withLock { peerIds[next] = answer }
                if (answer == peerId) {
                    Log.i(TAG, "connected to ${short(peerId)} in ${System.currentTimeMillis() - started} ms")
                    return link
                }
                close(link)
            } catch (error: Exception) {
                failure = error.toString()
            }
        }
        throw IllegalStateException(failure ?: "${short(peerId)} not found within $CONNECT_TIMEOUT_MS ms")
    }

    /** Under [lock]: the peer's own publisher first, then any not known to be someone else. */
    private fun pick(peerId: String, tried: Set<PeerHandle>): PeerHandle? {
        val untried = discovered.filter { it !in tried && (peerIds[it] == null || peerIds[it] == peerId) }
        return untried.firstOrNull { peerIds[it] == peerId } ?: untried.firstOrNull()
    }

    private fun openDataPath(
        sub: SubscribeDiscoverySession,
        peer: PeerHandle,
        passphrase: String,
        timeoutMs: Long,
    ): Link {
        // The publisher opens its side of the path when asked.
        sub.sendMessage(peer, MSG_DATA_PATH, byteArrayOf(MSG_DATA_PATH.toByte()))
        val specifier = WifiAwareNetworkSpecifier.Builder(sub, peer)
            .setPskPassphrase(passphrase)
            .build()
        val request = NetworkRequest.Builder()
            .addTransportType(NetworkCapabilities.TRANSPORT_WIFI_AWARE)
            .setNetworkSpecifier(specifier)
            .build()
        val latch = CountDownLatch(1)
        var network: Network? = null
        var address: Inet6Address? = null
        var port = 0
        val callback = object : ConnectivityManager.NetworkCallback() {
            override fun onAvailable(net: Network) {
                network = net
            }

            override fun onCapabilitiesChanged(net: Network, caps: NetworkCapabilities) {
                val info = caps.transportInfo as? WifiAwareNetworkInfo ?: return
                address = info.peerIpv6Addr
                port = info.port
                if (address != null && port > 0) latch.countDown()
            }

            override fun onUnavailable() {
                latch.countDown()
            }
        }
        val connectivity = connectivity()
        connectivity.requestNetwork(request, callback, handler ?: throw IllegalStateException("not attached"))
        val ready = latch.await(timeoutMs.coerceAtLeast(1_000), TimeUnit.MILLISECONDS)
        val path = network
        val peerAddress = address
        if (!ready || path == null || peerAddress == null) {
            connectivity.unregisterNetworkCallback(callback)
            throw IllegalStateException("no Wi-Fi Aware data path to the publisher")
        }
        try {
            val socket = path.socketFactory.createSocket()
            socket.connect(InetSocketAddress(peerAddress, port), timeoutMs.coerceAtLeast(1_000).toInt())
            return Link(
                socket,
                DataInputStream(BufferedInputStream(socket.getInputStream())),
                DataOutputStream(BufferedOutputStream(socket.getOutputStream())),
                callback,
            )
        } catch (error: Exception) {
            connectivity.unregisterNetworkCallback(callback)
            throw error
        }
    }

    private fun hello(ownId: String, link: Link): String {
        link.socket.soTimeout = ACK_TIMEOUT_MS
        link.output.write(WifiAwareFrames.hello(ownId))
        link.output.flush()
        return WifiAwareFrames.readString(link.input)
    }

    private fun drop(peerId: String) {
        lock.withLock { outbound.remove(peerId) }?.let(::close)
    }

    private fun close(link: Link) {
        runCatching { link.socket.close() }
        runCatching { connectivity().unregisterNetworkCallback(link.callback) }
    }

    // --- publishing -------------------------------------------------------

    /**
     * Under [lock]: attached and publishing [service] as [id]; another id,
     * service or passphrase starts over.
     */
    private fun start(id: String, service: String, pass: String) {
        if (ownId == id && serviceName == service && passphrase == pass && publish != null && server != null) {
            return
        }
        stopLocked()
        if (Build.VERSION.SDK_INT < Build.VERSION_CODES.Q) {
            throw IllegalStateException("Wi-Fi Aware data path requires API 29+")
        }
        val manager = AmbossJni.context().getSystemService(Context.WIFI_AWARE_SERVICE) as? WifiAwareManager
            ?: throw IllegalStateException("Wi-Fi Aware not supported")
        if (!manager.isAvailable) throw IllegalStateException("Wi-Fi Aware not available")
        ownId = id
        serviceName = service
        passphrase = pass
        lastUse = System.currentTimeMillis()
        val thread = HandlerThread(TAG).also { it.start() }
        this.thread = thread
        val handler = Handler(thread.looper)
        this.handler = handler
        val session = attach(manager, handler)
        this.session = session
        val server = ServerSocket(0)
        this.server = server
        serving.execute { acceptLoop(server, id) }
        val started = CountDownLatch(1)
        session.publish(
            PublishConfig.Builder().setServiceName(service).build(),
            object : DiscoverySessionCallback() {
                override fun onPublishStarted(published: PublishDiscoverySession) {
                    publish = published
                    started.countDown()
                }

                override fun onSessionConfigFailed() {
                    started.countDown()
                }

                override fun onMessageReceived(peer: PeerHandle, message: ByteArray?) {
                    openResponder(peer)
                }
            },
            handler,
        )
        lock.unlock()
        try {
            started.await(ATTACH_TIMEOUT_MS, TimeUnit.MILLISECONDS)
        } finally {
            lock.lock()
        }
        if (publish == null) {
            stopLocked()
            throw IllegalStateException("Wi-Fi Aware publish failed")
        }
        Log.i(TAG, "publishing as ${short(id)} on port ${server.localPort}")
    }

    /** The publisher's side of a data path a subscriber asked for. */
    private fun openResponder(peer: PeerHandle) {
        lock.withLock {
            val pub = publish ?: return
            val server = server ?: return
            val pass = passphrase ?: return
            if (responders.containsKey(peer)) return
            val specifier = WifiAwareNetworkSpecifier.Builder(pub, peer)
                .setPskPassphrase(pass)
                .setPort(server.localPort)
                .build()
            val request = NetworkRequest.Builder()
                .addTransportType(NetworkCapabilities.TRANSPORT_WIFI_AWARE)
                .setNetworkSpecifier(specifier)
                .build()
            val callback = object : ConnectivityManager.NetworkCallback() {
                override fun onLost(network: Network) {
                    lock.withLock { responders.remove(peer) }
                }

                override fun onUnavailable() {
                    lock.withLock { responders.remove(peer) }
                }
            }
            responders[peer] = callback
            connectivity().requestNetwork(request, callback, handler ?: return)
        }
    }

    /** Under [lock]: the subscription a send finds publishers through. */
    private fun ensureSubscribe() {
        if (subscribe != null) return
        val service = serviceName ?: return
        val session = session ?: return
        val handler = handler ?: return
        val started = CountDownLatch(1)
        session.subscribe(
            SubscribeConfig.Builder().setServiceName(service).build(),
            object : DiscoverySessionCallback() {
                override fun onSubscribeStarted(subscribed: SubscribeDiscoverySession) {
                    subscribe = subscribed
                    started.countDown()
                }

                override fun onSessionConfigFailed() {
                    started.countDown()
                }

                override fun onServiceDiscovered(
                    peer: PeerHandle,
                    info: ByteArray?,
                    matchFilter: List<ByteArray>?,
                ) {
                    lock.withLock {
                        discovered.add(peer)
                        discoveredChanged.signalAll()
                    }
                }

                override fun onServiceLost(peer: PeerHandle, reason: Int) {
                    lock.withLock { discovered.remove(peer) }
                }
            },
            handler,
        )
        lock.unlock()
        try {
            started.await(ATTACH_TIMEOUT_MS, TimeUnit.MILLISECONDS)
        } finally {
            lock.lock()
        }
    }

    private fun acceptLoop(server: ServerSocket, id: String) {
        while (!server.isClosed) {
            val socket = runCatching { server.accept() }.getOrNull() ?: return
            serving.execute { serve(socket, id) }
        }
    }

    /** Reads frames off one incoming socket until it ends. */
    private fun serve(socket: Socket, id: String) {
        var from = "?"
        socket.use {
            val input = DataInputStream(BufferedInputStream(socket.getInputStream()))
            val output = DataOutputStream(BufferedOutputStream(socket.getOutputStream()))
            while (true) {
                try {
                    socket.soTimeout = (2 * IDLE_MS).toInt()
                    when (val frame = WifiAwareFrames.read(input)) {
                        is WifiAwareFrames.Frame.Hello -> {
                            from = short(frame.sender)
                            output.write(WifiAwareFrames.string(id))
                            output.flush()
                            Log.i(TAG, "$from asked who we are")
                        }
                        is WifiAwareFrames.Frame.Send -> {
                            from = short(frame.file.sender)
                            val taken = lock.withLock {
                                val ours = frame.recipient == id && ownId == id
                                if (ours) {
                                    inbox.addLast(frame.file)
                                    lastUse = System.currentTimeMillis()
                                    inboxChanged.signalAll()
                                }
                                ours
                            }
                            Log.i(
                                TAG,
                                if (taken) "received ${frame.file.fileName} ${frame.file.data.size} B from $from"
                                else "refused ${frame.file.fileName} from $from — addressed to ${short(frame.recipient)}",
                            )
                            output.write(if (taken) 1 else 0)
                            output.flush()
                        }
                    }
                } catch (error: Exception) {
                    Log.i(TAG, "link from $from ended: $error")
                    return
                }
            }
        }
    }

    // --- lifetime ---------------------------------------------------------

    private fun stopIfIdle() {
        lock.withLock {
            if (ownId != null && busy == 0 && System.currentTimeMillis() - lastUse >= IDLE_MS) {
                stopLocked()
            }
        }
    }

    /** Under [lock]: the publication, the subscription, the paths and the inbox go. */
    private fun stopLocked() {
        ownId?.let { Log.i(TAG, "stopped publishing as ${short(it)}") }
        outbound.values.forEach(::close)
        outbound.clear()
        responders.values.forEach { runCatching { connectivity().unregisterNetworkCallback(it) } }
        responders.clear()
        runCatching { server?.close() }
        server = null
        publish?.close()
        publish = null
        subscribe?.close()
        subscribe = null
        session?.close()
        session = null
        thread?.quitSafely()
        thread = null
        handler = null
        discovered.clear()
        peerIds.clear()
        inbox.clear()
        ownId = null
        serviceName = null
        passphrase = null
    }

    private fun attach(manager: WifiAwareManager, handler: Handler): WifiAwareSession {
        val latch = CountDownLatch(1)
        var attached: WifiAwareSession? = null
        manager.attach(
            object : AttachCallback() {
                override fun onAttached(session: WifiAwareSession) {
                    attached = session
                    latch.countDown()
                }

                override fun onAttachFailed() {
                    latch.countDown()
                }
            },
            handler,
        )
        latch.await(ATTACH_TIMEOUT_MS, TimeUnit.MILLISECONDS)
        return attached ?: throw IllegalStateException("Wi-Fi Aware attach failed")
    }

    private fun connectivity(): ConnectivityManager =
        AmbossJni.context().getSystemService(Context.CONNECTIVITY_SERVICE) as ConnectivityManager

    private fun short(id: String) = id.take(8)
}

/**
 * The Wi-Fi Aware wire's frames, the iOS wire's (`WifiAware.swift`):
 * big-endian u32-length-prefixed strings / blob.
 */
object WifiAwareFrames {
    const val OP_SEND = 1
    const val OP_HELLO = 2

    /** Longer than any frame we send: a broken stream, not a buffer to allocate. */
    private const val MAX_FRAME_BYTES = 256 * 1024 * 1024

    class Received(val sender: String, val fileName: String, val data: ByteArray)

    sealed interface Frame {
        class Send(val recipient: String, val file: Received) : Frame
        class Hello(val sender: String) : Frame
    }

    fun send(sender: String, recipient: String, fileName: String, data: ByteArray): ByteArray =
        build {
            writeByte(OP_SEND)
            writeBlob(sender.toByteArray(Charsets.UTF_8))
            writeBlob(recipient.toByteArray(Charsets.UTF_8))
            writeBlob(fileName.toByteArray(Charsets.UTF_8))
            writeBlob(data)
        }

    fun hello(sender: String): ByteArray = build {
        writeByte(OP_HELLO)
        writeBlob(sender.toByteArray(Charsets.UTF_8))
    }

    fun string(value: String): ByteArray = build { writeBlob(value.toByteArray(Charsets.UTF_8)) }

    /** What the Rust side decodes: `[sender][fileName][data]`. */
    fun received(file: Received): ByteArray = build {
        writeBlob(file.sender.toByteArray(Charsets.UTF_8))
        writeBlob(file.fileName.toByteArray(Charsets.UTF_8))
        writeBlob(file.data)
    }

    fun read(input: DataInputStream): Frame =
        when (val op = input.readUnsignedByte()) {
            OP_SEND -> {
                val sender = readString(input)
                val recipient = readString(input)
                val fileName = readString(input)
                Frame.Send(recipient, Received(sender, fileName, readBlob(input)))
            }
            OP_HELLO -> Frame.Hello(readString(input))
            else -> throw IllegalStateException("unknown op $op")
        }

    fun readString(input: DataInputStream): String = readBlob(input).toString(Charsets.UTF_8)

    private fun readBlob(input: DataInputStream): ByteArray {
        val length = input.readInt()
        if (length < 0 || length > MAX_FRAME_BYTES) throw IllegalStateException("invalid frame length")
        return ByteArray(length).also(input::readFully)
    }

    private fun DataOutputStream.writeBlob(value: ByteArray) {
        writeInt(value.size)
        write(value)
    }

    private fun build(write: DataOutputStream.() -> Unit): ByteArray {
        val bytes = java.io.ByteArrayOutputStream()
        DataOutputStream(bytes).use(write)
        return bytes.toByteArray()
    }
}
