package ch.smithery.amboss.backgroundwake

import android.app.AlarmManager
import android.app.PendingIntent
import android.content.BroadcastReceiver
import android.content.Context
import android.content.Intent
import android.net.Uri
import android.os.PowerManager
import android.os.SystemClock
import ch.smithery.amboss.AmbossJni

/**
 * The app's wakes at a time while the device sleeps: an inexact alarm per
 * name (`setAndAllowWhileIdle`, ELAPSED_REALTIME_WAKEUP, no permission). The
 * clock of `Handler.postDelayed` and `Thread.sleep` stops in deep sleep, so
 * timed work on it never comes; on this alarm an hourly step came 2 of 2 on
 * a phone unplugged and locked, up to 4.6 min late (an app's measurement,
 * round 2 – the shape measured there, `AlarmSteps.kt`).
 *
 * The alarm's broadcast reaches [BackgroundWakeReceiver], which keeps the
 * device awake (a partial wake lock) and reports the wake to Rust; the hold
 * ends when the app arms the name's next wake or cancels it, at
 * [HOLD_MOST_MS] at the latest. Called from Rust (`src/android.rs`).
 */
object BackgroundWake {
    /** How long a wake keeps the device awake at most: the measured step's bound. */
    private const val HOLD_MOST_MS = 60_000L

    /** The wakes' data URIs: a PendingIntent per name, told apart by its data. */
    internal const val SCHEME = "amboss-wake"

    /** Each name's hold, from the wake's coming until the app's next call for it. */
    private val holds = HashMap<String, PowerManager.WakeLock>()

    /** Arms the wake [name] for [atMs] (epoch ms), replacing the one armed; ends its hold. */
    @JvmStatic
    fun wakeAt(name: String, atMs: Long) {
        val context = AmbossJni.context()
        val delayMs = (atMs - System.currentTimeMillis()).coerceAtLeast(0L)
        manager(context).setAndAllowWhileIdle(
            AlarmManager.ELAPSED_REALTIME_WAKEUP,
            SystemClock.elapsedRealtime() + delayMs,
            intent(context, name),
        )
        endHold(name)
    }

    /** Takes the wake [name] back; ends its hold. */
    @JvmStatic
    fun cancel(name: String) {
        val context = AmbossJni.context()
        manager(context).cancel(intent(context, name))
        endHold(name)
    }

    /** The alarm came: the device held awake, then the app told – or, without it, let go. */
    internal fun fire(context: Context, name: String) {
        val lock = (context.getSystemService(Context.POWER_SERVICE) as PowerManager)
            .newWakeLock(PowerManager.PARTIAL_WAKE_LOCK, "amboss:wake:$name")
            .apply {
                // Released whether held or timed out, without an under-lock.
                setReferenceCounted(false)
                acquire(HOLD_MOST_MS)
            }
        synchronized(holds) { holds.put(name, lock) }?.release()
        if (!BackgroundWakeJni.reportWoke(name)) endHold(name)
    }

    private fun endHold(name: String) {
        synchronized(holds) { holds.remove(name) }?.release()
    }

    private fun manager(context: Context) =
        context.getSystemService(Context.ALARM_SERVICE) as AlarmManager

    private fun intent(context: Context, name: String): PendingIntent = PendingIntent.getBroadcast(
        context,
        0,
        Intent(context, BackgroundWakeReceiver::class.java)
            .setData(Uri.fromParts(SCHEME, name, null)),
        PendingIntent.FLAG_UPDATE_CURRENT or PendingIntent.FLAG_IMMUTABLE,
    )
}

/** The alarm's broadcast (declared in the library's manifest, not exported). */
class BackgroundWakeReceiver : BroadcastReceiver() {
    override fun onReceive(context: Context, intent: Intent) {
        val name = intent.data
            ?.takeIf { it.scheme == BackgroundWake.SCHEME }
            ?.schemeSpecificPart
            ?: return
        BackgroundWake.fire(context.applicationContext, name)
    }
}
