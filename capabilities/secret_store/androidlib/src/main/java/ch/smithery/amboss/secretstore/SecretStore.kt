package ch.smithery.amboss.secretstore

import android.app.KeyguardManager
import android.os.UserManager
import android.system.ErrnoException
import android.system.Os
import android.system.OsConstants
import androidx.biometric.BiometricManager
import androidx.biometric.BiometricPrompt
import androidx.core.content.ContextCompat
import androidx.fragment.app.FragmentActivity
import ch.smithery.amboss.AmbossFailure
import ch.smithery.amboss.AmbossJni
import java.io.File
import java.io.IOException
import java.util.concurrent.CountDownLatch

/**
 * The secrets kept on this phone alone, the owner's presence and the screen lock.
 *
 * The secrets lie under the no-backup files, `no_backup/<deviceDir>/`
 * (`<app id>.secret_store/device`), which no backup and no move to another phone takes; a new one
 * is written in `no_backup/<asideDir>/` before it replaces another ([DeviceFiles]). Rust names
 * both.
 */
object SecretStore {

    /** The typed failure 0 (Rust `default::LOCKED`): nothing can be read before the first unlock. */
    private const val LOCKED = 0

    /** The secrets kept on this phone alone, under the no-backup files. */
    private fun deviceFiles(deviceDir: String, asideDir: String): DeviceFiles {
        val noBackup = AmbossJni.context().noBackupFilesDir
        return DeviceFiles(
                home = File(noBackup, deviceDir),
                aside = File(noBackup, asideDir),
                disk = AndroidDisk
        )
    }

    /**
     * Throws the typed failure [LOCKED] where the user has not unlocked the phone since it
     * started: the no-backup files lie in the credential-encrypted storage, which Android opens at
     * that unlock – read before it, a secret that stands would be told absent.
     */
    private fun requireUnlocked() {
        val users = AmbossJni.context().getSystemService(UserManager::class.java)
        if (!users.isUserUnlocked) {
            throw AmbossFailure(LOCKED, "the phone is not unlocked since it started")
        }
    }

    /**
     * Replaces what stands under [name] on this phone alone in one step. Before the first unlock
     * since the phone started, the typed failure [LOCKED].
     */
    @JvmStatic
    @Synchronized
    fun devicePut(deviceDir: String, asideDir: String, name: String, bytes: ByteArray) {
        requireUnlocked()
        deviceFiles(deviceDir, asideDir).put(name, bytes)
    }

    /** The bytes stored under [name] on this phone alone, or null where nothing is. */
    @JvmStatic
    @Synchronized
    fun deviceGet(deviceDir: String, asideDir: String, name: String): ByteArray? {
        requireUnlocked()
        return deviceFiles(deviceDir, asideDir).get(name)
    }

    @JvmStatic
    @Synchronized
    fun deviceDelete(deviceDir: String, asideDir: String, name: String) {
        requireUnlocked()
        deviceFiles(deviceDir, asideDir).delete(name)
    }

    /** Whether the device has a screen lock (PIN, pattern, password). */
    @JvmStatic
    fun isDeviceSecure(): Boolean =
            AmbossJni.context().getSystemService(KeyguardManager::class.java)?.isDeviceSecure
                    ?: throw IllegalStateException("No KeyguardManager")

    /**
     * Biometrics, else the device credential. A phone without a screen lock, or a prompt that
     * cannot be shown — no activity on screen that can host it, or the system refuses — is an
     * error, never a silent "confirmed": the gate is only as strong as the lock screen.
     * Blocks the calling (Rust) thread until the user answered; the prompt itself runs on the
     * main thread.
     */
    @JvmStatic
    fun requireUserPresence(reason: String): Boolean {
        val keyguard = AmbossJni.context().getSystemService(KeyguardManager::class.java)
        if (keyguard != null && !keyguard.isDeviceSecure) {
            throw IllegalStateException("The phone has no screen lock")
        }
        val activity =
                AmbossJni.activity() as? FragmentActivity
                        ?: throw IllegalStateException(
                                "No FragmentActivity on screen to show the presence prompt on"
                        )
        val authenticators =
                BiometricManager.Authenticators.BIOMETRIC_WEAK or
                        BiometricManager.Authenticators.DEVICE_CREDENTIAL
        val possible = BiometricManager.from(activity).canAuthenticate(authenticators)
        if (possible != BiometricManager.BIOMETRIC_SUCCESS) {
            throw IllegalStateException("The presence prompt cannot be shown (BiometricManager: $possible)")
        }
        val latch = CountDownLatch(1)
        var granted = false
        activity.runOnUiThread {
            val prompt =
                    BiometricPrompt(
                            activity,
                            ContextCompat.getMainExecutor(activity),
                            object : BiometricPrompt.AuthenticationCallback() {
                                override fun onAuthenticationSucceeded(
                                        result: BiometricPrompt.AuthenticationResult
                                ) {
                                    granted = true
                                    latch.countDown()
                                }

                                override fun onAuthenticationError(
                                        errorCode: Int,
                                        errString: CharSequence
                                ) {
                                    latch.countDown()
                                }
                            }
                    )
            prompt.authenticate(
                    BiometricPrompt.PromptInfo.Builder()
                            .setTitle(reason)
                            .setAllowedAuthenticators(authenticators)
                            .build()
            )
        }
        latch.await()
        return granted
    }
}

private object AndroidDisk : Disk() {
    override fun sync(folder: File) {
        try {
            val descriptor = Os.open(folder.path, OsConstants.O_RDONLY, 0)
            try {
                Os.fsync(descriptor)
            } finally {
                Os.close(descriptor)
            }
        } catch (error: ErrnoException) {
            throw IOException("The secrets' directory could not be synced", error)
        }
    }
}
