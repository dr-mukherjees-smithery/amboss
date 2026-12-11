package ch.smithery.amboss.backgroundwake

/**
 * A wake that came, reported to Rust (`src/android.rs`): a platform event of
 * the background-wake capability.
 */
object BackgroundWakeJni {
    /** The wake [name] came. */
    @JvmStatic external fun nativeReportWoke(name: String)

    /**
     * [nativeReportWoke]; false where the app's native library is not loaded –
     * a process the alarm started alone, with no app in it to take the wake.
     */
    @JvmStatic
    fun reportWoke(name: String): Boolean = try {
        nativeReportWoke(name)
        true
    } catch (_: UnsatisfiedLinkError) {
        false
    }
}
