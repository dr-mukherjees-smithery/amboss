import Foundation
import LocalAuthentication

// The owner's presence and the screen lock; the secrets kept on this phone
// alone are `DeviceSecrets.swift`'s.

/// Whether the device has a passcode (biometrics need one).
@_cdecl("amboss_secret_store_is_device_secure")
public func ambossSecretStoreIsDeviceSecure(out: AmbossOut, outLength: AmbossOutLength, err: AmbossErr) -> Int32 {
    var unavailable: NSError?
    if LAContext().canEvaluatePolicy(.deviceOwnerAuthentication, error: &unavailable) {
        return ambossAnswer(true, out, outLength, err)
    }
    if let unavailable, unavailable.domain == LAErrorDomain,
        unavailable.code == LAError.Code.passcodeNotSet.rawValue
    {
        return ambossAnswer(false, out, outLength, err)
    }
    return ambossFail(
        "Whether the device is locked cannot be told: \(unavailable?.localizedDescription ?? "unknown")", err)
}

/// Biometrics, else the device passcode. A phone without a passcode, or a
/// prompt that cannot be shown for any other reason, is an error, never a
/// silent "confirmed": the gate is only as strong as the lock screen.
/// Blocks the calling (Rust) thread until the user answered.
@_cdecl("amboss_secret_store_require_user_presence")
public func ambossSecretStoreRequireUserPresence(
    reason: UnsafePointer<CChar>, out: AmbossOut, outLength: AmbossOutLength, err: AmbossErr
) -> Int32 {
    let context = LAContext()
    var unavailable: NSError?
    guard context.canEvaluatePolicy(.deviceOwnerAuthentication, error: &unavailable) else {
        if let unavailable, unavailable.domain == LAErrorDomain,
            unavailable.code == LAError.Code.passcodeNotSet.rawValue
        {
            return ambossFail("The phone has no screen lock", err)
        }
        return ambossFail(
            "The presence prompt cannot be shown: \(unavailable?.localizedDescription ?? "unknown")", err)
    }
    let semaphore = DispatchSemaphore(value: 0)
    var granted = false
    context.evaluatePolicy(.deviceOwnerAuthentication, localizedReason: String(cString: reason)) {
        success, _ in
        granted = success
        semaphore.signal()
    }
    semaphore.wait()
    return ambossAnswer(granted, out, outLength, err)
}
