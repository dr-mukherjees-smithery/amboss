package ch.smithery.amboss.deviceinfo

import android.os.Build
import android.provider.Settings
import ch.smithery.amboss.AmbossJni

/** What only the SDK tells about the device; the rest Rust reads itself. */
object DeviceInfo {
    /** The name the user gave the device (API 25+), else the model. */
    @JvmStatic
    fun name(): String {
        val given = if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.N_MR1) {
            Settings.Global.getString(AmbossJni.context().contentResolver, Settings.Global.DEVICE_NAME)
        } else {
            null
        }
        return given?.takeIf { it.isNotBlank() } ?: Build.MODEL
    }

    /** The app's version name and build number, `name (code)`. */
    @JvmStatic
    fun appVersion(): String {
        val context = AmbossJni.context()
        val info = context.packageManager.getPackageInfo(context.packageName, 0)
        @Suppress("DEPRECATION")
        val code = if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.P) {
            info.longVersionCode
        } else {
            info.versionCode.toLong()
        }
        return "${info.versionName} ($code)"
    }
}
