package ch.smithery.amboss.hotspot

/**
 * What the hotspot's platform observed, reported to Rust the moment it lands
 * (`src/android.rs`): a platform event of the hotspot capability.
 */
object HotspotJni {
    /** The system stopped the hotspot this phone hosted. */
    @JvmStatic external fun nativeReportStopped()

    /** [nativeReportStopped], safe without the native library (host-side tests). */
    @JvmStatic
    fun reportStopped() {
        try {
            nativeReportStopped()
        } catch (_: UnsatisfiedLinkError) {
            // No native library: nobody takes it.
        }
    }
}
