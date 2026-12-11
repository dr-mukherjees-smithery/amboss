package ch.smithery.amboss

import android.app.Activity
import android.app.Application
import android.content.Context
import android.os.Bundle
import java.lang.ref.WeakReference

/**
 * Amboss's entry point on Android. The app's activity calls [init] and then
 * [nativeInit] once, before its own native initialisation: Rust keeps the
 * process's JVM and looks up Amboss's classes on this (main) thread.
 */
object AmbossJni {
    @Volatile private var appContext: Context? = null
    @Volatile private var current: WeakReference<Activity> = WeakReference(null)
    @Volatile private var tracking = false

    /**
     * Holds the application context Amboss's capabilities read from, and
     * starts following the app's activities: Android destroys an activity and
     * makes a new one on a rotation, a theme or language change, or after it
     * reclaimed the process's memory — a reference kept from `onCreate` would
     * then point at a dead screen.
     */
    @JvmStatic
    fun init(activity: Activity) {
        appContext = activity.applicationContext
        current = WeakReference(activity)
        if (!tracking) {
            tracking = true
            activity.application.registerActivityLifecycleCallbacks(ActivityTracker)
        }
    }

    @JvmStatic
    fun context(): Context = appContext
        ?: throw IllegalStateException("AmbossJni.init was not called")

    /** The activity the user sees now; null while none is alive. */
    @JvmStatic
    fun activity(): Activity? = current.get()?.takeUnless { it.isFinishing || it.isDestroyed }

    /** Implemented in Rust (`amboss_capabilities`): stores the JVM, caches classes. */
    @JvmStatic external fun nativeInit()

    private object ActivityTracker : Application.ActivityLifecycleCallbacks {
        override fun onActivityCreated(activity: Activity, savedInstanceState: Bundle?) {
            current = WeakReference(activity)
        }

        override fun onActivityResumed(activity: Activity) {
            current = WeakReference(activity)
        }

        override fun onActivityDestroyed(activity: Activity) {
            if (current.get() === activity) current = WeakReference(null)
        }

        override fun onActivityStarted(activity: Activity) {}

        override fun onActivityPaused(activity: Activity) {}

        override fun onActivityStopped(activity: Activity) {}

        override fun onActivitySaveInstanceState(activity: Activity, outState: Bundle) {}
    }
}
