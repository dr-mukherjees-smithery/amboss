import Foundation

// Secrets kept on this phone alone: a file each under Application Support,
// in the folder Rust names (`<app id>.secret_store/device`), in no backup and
// moved to no other phone – `isExcludedFromBackup` is set on the folders and
// on the file at each save –, readable from the first unlock since the phone
// started (`completeUntilFirstUserAuthentication`). A new one is written
// whole in the aside folder, synced, and renamed over the old one: cut short
// at any step, the old one is read or the new one. What lies aside is read by
// nobody. Before the first unlock a file cannot be opened: that is the typed
// failure `deviceLocked`, never "nothing there".

/// The capability's typed failure 0 (Rust `default::LOCKED`).
private let deviceLocked: Int32 = 0

private enum DeviceFileError: Error {
    case locked(String)
    case failed(String)
}

/// The failure of the POSIX call `what` that just set `errno`: a file of a
/// protected class before the first unlock answers EPERM.
private func posixFailure(_ what: String) -> DeviceFileError {
    let code = errno
    let text = "\(what): \(String(cString: strerror(code)))"
    return code == EPERM ? .locked(text) : .failed(text)
}

/// Whether a Foundation error is the file system's EPERM underneath.
private func isEPERM(_ error: Error) -> Bool {
    let error = error as NSError
    if error.domain == NSPOSIXErrorDomain { return error.code == Int(EPERM) }
    return (error.userInfo[NSUnderlyingErrorKey] as? NSError).map(isEPERM) ?? false
}

private func answerFailure(_ error: Error, _ err: AmbossErr) -> Int32 {
    switch error {
    case DeviceFileError.locked(let text): return ambossFailWith(deviceLocked, text, err)
    case DeviceFileError.failed(let text): return ambossFail(text, err)
    default:
        let text = "The secret's file: \(error.localizedDescription)"
        return isEPERM(error) ? ambossFailWith(deviceLocked, text, err) : ambossFail(text, err)
    }
}

/// Out of every backup, from now on: set at each save, as the system may drop it.
private func excludeFromBackup(_ url: URL) throws {
    var url = url
    var values = URLResourceValues()
    values.isExcludedFromBackup = true
    try url.setResourceValues(values)
}

/// The folder `relative` under Application Support, made where it is not,
/// out of every backup with the folder it lies in. Only Rust's two levels
/// (`<app id>.secret_store/<kind>`) are named.
private func folder(_ relative: String) throws -> URL {
    let support = try FileManager.default.url(
        for: .applicationSupportDirectory, in: .userDomainMask, appropriateFor: nil, create: true)
    let url = support.appendingPathComponent(relative, isDirectory: true)
    try FileManager.default.createDirectory(
        at: url, withIntermediateDirectories: true,
        attributes: [.protectionKey: FileProtectionType.completeUntilFirstUserAuthentication])
    try excludeFromBackup(url.deletingLastPathComponent())
    try excludeFromBackup(url)
    return url
}

/// What was written, renamed and deleted at `url` outlives a power loss.
private func sync(_ url: URL) throws {
    let descriptor = open(url.path, O_RDONLY)
    guard descriptor >= 0 else { throw posixFailure("open \(url.lastPathComponent)") }
    defer { close(descriptor) }
    guard fcntl(descriptor, F_FULLFSYNC) == 0 else {
        throw posixFailure("sync \(url.lastPathComponent)")
    }
}

/// Deletes what a kill left aside, of whichever secret.
private func clearAside(_ aside: URL) throws {
    let left = try FileManager.default.contentsOfDirectory(
        at: aside, includingPropertiesForKeys: nil)
    for file in left where unlink(file.path) != 0 && errno != ENOENT {
        throw posixFailure("delete \(file.lastPathComponent)")
    }
}

private func put(_ data: Data, home: URL, aside: URL, name: String) throws {
    try clearAside(aside)
    let written = aside.appendingPathComponent(name)
    do {
        try data.write(to: written, options: [.completeFileProtectionUntilFirstUserAuthentication])
        try excludeFromBackup(written)
        try sync(written)
        guard rename(written.path, home.appendingPathComponent(name).path) == 0 else {
            throw posixFailure("rename \(name)")
        }
    } catch {
        unlink(written.path)
        throw error
    }
    try sync(home)
}

/// Stores the bytes under `name` in the folder `home`, written whole in the
/// folder `aside` first. An error before the renaming leaves the old one to
/// be read; one after it – the folder not synced – the new one.
@_cdecl("amboss_secret_store_device_put")
public func ambossSecretStoreDevicePut(
    home: UnsafePointer<CChar>, aside: UnsafePointer<CChar>, name: UnsafePointer<CChar>,
    bytes: UnsafePointer<UInt8>, length: Int, out: AmbossOut, outLength: AmbossOutLength,
    err: AmbossErr
) -> Int32 {
    do {
        try put(
            Data(bytes: bytes, count: length), home: folder(String(cString: home)),
            aside: folder(String(cString: aside)), name: String(cString: name))
        return ambossAnswer(true, out, outLength, err)
    } catch {
        return answerFailure(error, err)
    }
}

/// The bytes under `name` in the folder `home`; nothing where none are.
@_cdecl("amboss_secret_store_device_get")
public func ambossSecretStoreDeviceGet(
    home: UnsafePointer<CChar>, name: UnsafePointer<CChar>, out: AmbossOut,
    outLength: AmbossOutLength, err: AmbossErr
) -> Int32 {
    do {
        let file = try folder(String(cString: home)).appendingPathComponent(String(cString: name))
        let descriptor = open(file.path, O_RDONLY)
        if descriptor < 0 {
            if errno == ENOENT { return ambossNothing() }
            throw posixFailure("open \(file.lastPathComponent)")
        }
        let handle = FileHandle(fileDescriptor: descriptor, closeOnDealloc: true)
        return ambossAnswer(try handle.readToEnd() ?? Data(), out, outLength, err)
    } catch {
        return answerFailure(error, err)
    }
}

/// Deletes what is under `name` in the folder `home`; nothing there counts as
/// deleted. Cut short, it stands whole or is gone.
@_cdecl("amboss_secret_store_device_delete")
public func ambossSecretStoreDeviceDelete(
    home: UnsafePointer<CChar>, aside: UnsafePointer<CChar>, name: UnsafePointer<CChar>,
    out: AmbossOut, outLength: AmbossOutLength, err: AmbossErr
) -> Int32 {
    do {
        let homeFolder = try folder(String(cString: home))
        try clearAside(try folder(String(cString: aside)))
        if unlink(homeFolder.appendingPathComponent(String(cString: name)).path) != 0 {
            guard errno == ENOENT else { throw posixFailure("delete \(String(cString: name))") }
            return ambossAnswer(true, out, outLength, err)
        }
        try sync(homeFolder)
        return ambossAnswer(true, out, outLength, err)
    } catch {
        return answerFailure(error, err)
    }
}
