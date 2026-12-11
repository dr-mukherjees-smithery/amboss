import Foundation
#if os(iOS)
    import UIKit
#endif

// What only the SDK tells about this device. Every answer is UTF-8 text.

/// The name the user gave the device: `UIDevice.name` on iOS (the model's
/// name from iOS 16 on, without the entitlement), the host's name on macOS
/// and Mac Catalyst.
@_cdecl("amboss_device_info_name")
public func ambossDeviceInfoName(out: AmbossOut, outLength: AmbossOutLength, err: AmbossErr)
    -> Int32
{
    #if targetEnvironment(macCatalyst)
        // UIKit takes a Catalyst app for an iPad's: `UIDevice.name` is
        // "iPad" there, and `Host` is not available.
        let name = macName(hostName: ProcessInfo.processInfo.hostName)
    #elseif os(iOS)
        // Read from whichever thread Rust calls on (Swift 5 mode, as the
        // build compiles it); `name` is a plain property read.
        let name = UIDevice.current.name
    #else
        let name = Host.current().localizedName ?? ProcessInfo.processInfo.hostName
    #endif
    return ambossAnswer(name, out, outLength, err)
}

/// A Mac's name from its host name: without the `.local` of Bonjour, and
/// "Mac" where the host has no name of its own.
func macName(hostName: String) -> String {
    let suffix = ".local"
    let name = hostName.hasSuffix(suffix) ? String(hostName.dropLast(suffix.count)) : hostName
    return name.isEmpty || name == "localhost" ? "Mac" : name
}

/// The app's version and build, `version (build)`.
@_cdecl("amboss_device_info_app_version")
public func ambossDeviceInfoAppVersion(
    out: AmbossOut, outLength: AmbossOutLength, err: AmbossErr
) -> Int32 {
    let info = Bundle.main.infoDictionary
    let version = info?["CFBundleShortVersionString"] as? String ?? "unknown"
    let build = info?["CFBundleVersion"] as? String ?? "unknown"
    return ambossAnswer("\(version) (\(build))", out, outLength, err)
}

/// The OS release, `major.minor.patch`.
@_cdecl("amboss_device_info_os_version")
public func ambossDeviceInfoOsVersion(
    out: AmbossOut, outLength: AmbossOutLength, err: AmbossErr
) -> Int32 {
    let version = ProcessInfo.processInfo.operatingSystemVersion
    return ambossAnswer(
        "\(version.majorVersion).\(version.minorVersion).\(version.patchVersion)", out, outLength,
        err)
}
