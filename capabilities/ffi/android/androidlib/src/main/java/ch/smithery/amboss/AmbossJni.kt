package ch.smithery.amboss

import android.app.Activity
import android.app.Application
import android.content.Context
import android.os.Bundle
import java.lang.ref.WeakReference

/**
 * Amboss's entry point on Android. The app calls [init] and then [nativeInit]
 * once, before its own native initialisation: Rust keeps the process's JVM
 * and looks up Amboss's classes on this (main) thread. Whatever made the
 * process may call them – the activity, or a broadcast receiver or a service
 * that woke a process with no screen.
 */
object AmbossJni {
    @Volatile private var appContext: Context? = null
    @Volatile private var current: WeakReference<Activity> = WeakReference(null)
    private var tracking = false

    /**
     * Holds the application context Amboss's capabilities read from, and
     * starts following the app's activities: Android destroys an activity and
     * makes a new one on a rotation, a theme or language change, or after it
     * reclaimed the process's memory — a reference kept from `onCreate` would
     * then point at a dead screen.
     *
     * [context] is any of the app's: an activity's – attached as the one on
     * screen ([attach]) – or the application's, where no screen is there (a
     * broadcast receiver's, a service's). Without an activity the
     * capabilities run, but what needs a screen – a permission's dialog, the
     * presence prompt, a purchase – is refused or answered as not possible
     * until one attaches: an activity made later attaches by itself as it is
     * created and resumed. A second call changes nothing but the activity
     * it attaches.
     */
    @JvmStatic
    @Synchronized
    fun init(context: Context) {
        val application = context.applicationContext ?: context
        appContext = application
        if (context is Activity) attach(context)
        if (!tracking && application is Application) {
            tracking = true
            application.registerActivityLifecycleCallbacks(ActivityTracker)
        }
    }

    @JvmStatic
    fun context(): Context = appContext
        ?: throw IllegalStateException("AmbossJni.init was not called")

    /** The activity the user sees now; null while none is attached and alive. */
    @JvmStatic
    fun activity(): Activity? = current.get()?.takeUnless { it.isFinishing || it.isDestroyed }

    /**
     * [activity] is the screen the user sees from now on: where a prompt
     * shows. [init] follows the app's activities and calls it as each is
     * created and resumed; an app calls it itself only for an activity that
     * existed before [init] ran with another context.
     */
    @JvmStatic
    fun attach(activity: Activity) {
        current = WeakReference(activity)
    }

    /**
     * [activity] is gone: nothing shows on it any more. Another attached
     * meanwhile stays. [init]'s following calls it as an activity is
     * destroyed.
     */
    @JvmStatic
    fun detach(activity: Activity) {
        if (current.get() === activity) current = WeakReference(null)
    }

    /** Implemented in Rust (`amboss_capabilities`): stores the JVM, caches classes. */
    @JvmStatic external fun nativeInit()

    private object ActivityTracker : Application.ActivityLifecycleCallbacks {
        override fun onActivityCreated(activity: Activity, savedInstanceState: Bundle?) = attach(activity)

        override fun onActivityResumed(activity: Activity) = attach(activity)

        override fun onActivityDestroyed(activity: Activity) = detach(activity)

        override fun onActivityStarted(activity: Activity) {}

        override fun onActivityPaused(activity: Activity) {}

        override fun onActivityStopped(activity: Activity) {}

        override fun onActivitySaveInstanceState(activity: Activity, outState: Bundle) {}
    }
}
