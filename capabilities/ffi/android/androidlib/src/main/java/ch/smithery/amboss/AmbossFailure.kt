package ch.smithery.amboss

/**
 * A capability's typed failure: what a Kotlin entry throws when Rust must
 * tell this failure from others. `amboss_ffi_android::jni` maps it to
 * `JniError::Failure { code, msg }`; any other exception stays a Java
 * exception. Each capability numbers its own failures from 0.
 */
class AmbossFailure(@JvmField val code: Int, message: String) : Exception(message)
