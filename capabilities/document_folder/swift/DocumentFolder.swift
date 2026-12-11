import Foundation
import os

// The document folder on Apple platforms, behind `amboss_document_folder_*`
// (`src/apple.rs`): synchronous – Rust calls each entry on a thread of its
// own. Every read and write goes through `NSFileCoordinator`, so iCloud and
// other apps editing the same files never see half-written data; the
// folder is watched (`FolderWatcher`), and in iCloud what arrives is asked
// to download (`DownloadQuery`). Paths in and out are relative to the
// folder, `/`-separated; `""` is the folder itself. A name goes out in
// Unicode's composed form (NFC): APFS and iCloud take a name in either
// form for one file, but macOS hands it back decomposed – a caller that
// wrote `Café.md` would be told of another file.

/// The typed failures `src/apple.rs` reads.
private let notOpenCode: Int32 = 0
private let notFoundCode: Int32 = 1
private let existsCode: Int32 = 2
private let coordinationCode: Int32 = 3

/// Why a failure lasts – the same call fails again until the user acts;
/// the raw value is the typed failure `src/apple.rs` reads. No folder is
/// told gone here: a deleted folder is made again by the next write, and
/// without iCloud the folder is the local Documents.
private enum Lasting: Int32 {
    case noSpace = 4
    case noPermission = 5
    case readOnly = 6

    /// Why `error` lasts, or nil for one that may pass – its underlying
    /// errors asked too.
    init?(of error: any Error) {
        let error = error as NSError
        if error.domain == NSCocoaErrorDomain {
            switch CocoaError.Code(rawValue: error.code) {
            case .fileWriteOutOfSpace, .ubiquitousFileNotUploadedDueToQuota: self = .noSpace; return
            case .fileWriteNoPermission, .fileReadNoPermission: self = .noPermission; return
            case .fileWriteVolumeReadOnly: self = .readOnly; return
            default: break
            }
        } else if error.domain == NSPOSIXErrorDomain,
            let code = POSIXErrorCode(rawValue: Int32(truncatingIfNeeded: error.code))
        {
            switch code {
            case .ENOSPC, .EDQUOT: self = .noSpace; return
            case .EACCES, .EPERM: self = .noPermission; return
            case .EROFS: self = .readOnly; return
            default: break
            }
        }
        guard let underlying = error.userInfo[NSUnderlyingErrorKey] as? NSError,
            let lasting = Lasting(of: underlying)
        else { return nil }
        self = lasting
    }
}

private enum FolderFailure: Error {
    case notOpen
    case notFound(String)
    case exists(String)
    case coordination(String)
    case lasting(Lasting, String)
    case failed(String)

    func report(_ err: AmbossErr) -> Int32 {
        switch self {
        case .notOpen: return ambossFailWith(notOpenCode, "the folder is not open", err)
        case .notFound(let path): return ambossFailWith(notFoundCode, "\(path) does not exist", err)
        case .exists(let path): return ambossFailWith(existsCode, "\(path) exists", err)
        case .coordination(let reason): return ambossFailWith(coordinationCode, reason, err)
        case .lasting(let lasting, let reason): return ambossFailWith(lasting.rawValue, reason, err)
        case .failed(let reason): return ambossFail(reason, err)
        }
    }
}

/// An entry as the folder has it; `src/wire.rs` reads placeholders and
/// hidden names.
private struct RawEntry: Encodable {
    let name: String
    let isFolder: Bool
    let isDownloaded: Bool
    let hasUnresolvedConflicts: Bool
}

/// A conflict version; `Data` encodes as base64.
private struct RawVersion: Encodable {
    let bytes: Data
    let modifiedMs: Int64?
    let savingDevice: String?
}

@_silgen_name("amboss_document_folder_report_changed")
private func reportChanged(_ relative: UnsafePointer<CChar>?)

/// The folder opened and coordinated access to it.
private final class Folder {
    let url: URL
    let inICloud: Bool
    private var watcher: FolderWatcher?
    private var downloads: DownloadQuery?

    init(url: URL, inICloud: Bool) {
        self.url = url
        self.inICloud = inICloud
    }

    /// The iCloud container's `Documents/` if iCloud Drive is available,
    /// else the local Documents; or the folder at `path`.
    static func open(at path: String?) throws -> Folder {
        let manager = FileManager.default
        let folder: Folder
        if let path {
            folder = Folder(url: URL(fileURLWithPath: path, isDirectory: true), inICloud: false)
        } else if let container = manager.url(forUbiquityContainerIdentifier: nil) {
            folder = Folder(url: container.appendingPathComponent("Documents", isDirectory: true), inICloud: true)
        } else {
            guard let documents = manager.urls(for: .documentDirectory, in: .userDomainMask).first else {
                throw FolderFailure.failed("no Documents folder")
            }
            folder = Folder(url: documents, inICloud: false)
        }
        try manager.createDirectory(at: folder.url, withIntermediateDirectories: true)
        return folder
    }

    func url(of path: String) -> URL {
        path.isEmpty ? url : url.appendingPathComponent(path)
    }

    /// The path inside the folder of an item, nil for one outside it.
    func relative(_ item: URL) -> String? {
        let base = url.resolvingSymlinksInPath().pathComponents
        let parts = item.resolvingSymlinksInPath().pathComponents
        guard parts.count > base.count, Array(parts[..<base.count]) == base else { return nil }
        return parts[base.count...].joined(separator: "/").precomposedStringWithCanonicalMapping
    }

    // MARK: - Watching

    func startWatching() {
        guard watcher == nil else { return }
        let watcher = FolderWatcher(folder: url) { [weak self] item in
            guard let relative = self?.relative(item) else { return reportChanged(nil) }
            relative.withCString { reportChanged($0) }
        }
        NSFileCoordinator.addFilePresenter(watcher)
        self.watcher = watcher
        if inICloud {
            let downloads = DownloadQuery()
            downloads.start()
            self.downloads = downloads
        }
    }

    func stopWatching() {
        if let watcher { NSFileCoordinator.removeFilePresenter(watcher) }
        downloads?.stop()
        watcher = nil
        downloads = nil
    }

    // MARK: - Files

    /// iCloud shows an item this device has not downloaded as `.Name.icloud`.
    private static func placeholder(of item: URL) -> URL {
        item.deletingLastPathComponent().appendingPathComponent("." + item.lastPathComponent + ".icloud")
    }

    /// Whether the item is there, downloaded or not.
    static func isThere(_ item: URL) -> Bool {
        let manager = FileManager.default
        return manager.fileExists(atPath: item.path) || manager.fileExists(atPath: placeholder(of: item).path)
    }

    func list(_ folder: String) throws -> [RawEntry] {
        let keys: [URLResourceKey] = [
            .isDirectoryKey, .ubiquitousItemDownloadingStatusKey, .ubiquitousItemHasUnresolvedConflictsKey,
        ]
        let at = url(of: folder)
        var isFolder: ObjCBool = false
        guard FileManager.default.fileExists(atPath: at.path, isDirectory: &isFolder), isFolder.boolValue else {
            throw FolderFailure.notFound(folder)
        }
        return try FileManager.default.contentsOfDirectory(at: at, includingPropertiesForKeys: keys, options: [])
            .map { item in
                let values = try? item.resourceValues(forKeys: Set(keys))
                let status = values?.ubiquitousItemDownloadingStatus
                return RawEntry(
                    name: item.lastPathComponent.precomposedStringWithCanonicalMapping,
                    isFolder: values?.isDirectory ?? false,
                    isDownloaded: status == nil || status == .current,
                    hasUnresolvedConflicts: values?.ubiquitousItemHasUnresolvedConflicts ?? false)
            }
    }

    /// Runs `work` coordinated; the coordinator's own failure is thrown.
    private static func coordinated<T>(_ work: (inout NSError?) -> Result<T, any Error>) throws -> T {
        var coordinationError: NSError?
        let result = work(&coordinationError)
        if let coordinationError {
            if let lasting = Lasting(of: coordinationError) {
                throw FolderFailure.lasting(lasting, coordinationError.localizedDescription)
            }
            throw FolderFailure.coordination(coordinationError.localizedDescription)
        }
        return try result.get()
    }

    func read(_ path: String) throws -> Data {
        let item = url(of: path)
        let manager = FileManager.default
        var isFolder: ObjCBool = false
        if manager.fileExists(atPath: item.path, isDirectory: &isFolder), isFolder.boolValue {
            throw FolderFailure.notFound(path)
        }
        guard Self.isThere(item) else { throw FolderFailure.notFound(path) }
        if !manager.fileExists(atPath: item.path) { try manager.startDownloadingUbiquitousItem(at: item) }
        return try Self.coordinated { error in
            var result: Result<Data, any Error> = .failure(FolderFailure.notFound(path))
            NSFileCoordinator().coordinate(readingItemAt: item, options: [], error: &error) { readURL in
                result = Result { try Data(contentsOf: readURL) }
            }
            return result
        }
    }

    func write(_ data: Data, to path: String, createNew: Bool) throws {
        guard !path.isEmpty else { throw FolderFailure.failed("the folder itself is no file") }
        let item = url(of: path)
        try FileManager.default.createDirectory(
            at: item.deletingLastPathComponent(), withIntermediateDirectories: true)
        try Self.coordinated { error in
            var result: Result<Void, any Error> = .success(())
            NSFileCoordinator().coordinate(writingItemAt: item, options: .forReplacing, error: &error) { writeURL in
                result = Result {
                    if createNew {
                        guard !Self.isThere(writeURL) else { throw FolderFailure.exists(path) }
                        // Atomic, and refused if the name was taken meanwhile:
                        // written beside under a hidden name, then linked to
                        // its own, which fails when that is there. The hidden
                        // name is not the file's: a name APFS's 255 bytes just
                        // hold is created too.
                        let beside = writeURL.deletingLastPathComponent().appendingPathComponent(
                            ".\(UUID().uuidString).tmp")
                        try data.write(to: beside)
                        defer { try? FileManager.default.removeItem(at: beside) }
                        do {
                            try FileManager.default.linkItem(at: beside, to: writeURL)
                        } catch let error as CocoaError where error.code == .fileWriteFileExists {
                            throw FolderFailure.exists(path)
                        }
                    } else {
                        try data.write(to: writeURL, options: .atomic)
                    }
                }
            }
            return result
        }
    }

    /// Writes `data` only if the file still holds `expected`: read, compared
    /// and written in ONE coordination (`.forMerging`, a write that reads
    /// first), so no coordinated writer – iCloud bringing another device's
    /// version, another app – lands between the check and the write. Nil
    /// when written; else what the file holds, left as it is.
    func writeIfUnchanged(_ data: Data, to path: String, expected: Data) throws -> Data? {
        guard !path.isEmpty else { throw FolderFailure.notFound(path) }
        let item = url(of: path)
        guard Self.isThere(item) else { throw FolderFailure.notFound(path) }
        if !FileManager.default.fileExists(atPath: item.path) {
            try FileManager.default.startDownloadingUbiquitousItem(at: item)
        }
        return try Self.coordinated { error in
            var result: Result<Data?, any Error> = .failure(FolderFailure.notFound(path))
            NSFileCoordinator().coordinate(writingItemAt: item, options: .forMerging, error: &error) { writeURL in
                result = Result {
                    let current = try Data(contentsOf: writeURL)
                    guard current == expected else { return current }
                    try data.write(to: writeURL, options: .atomic)
                    return nil
                }
            }
            return result
        }
    }

    /// Removes the file only if it still holds `expected`: read, compared
    /// and removed in ONE coordination (`.forDeleting`), so no coordinated
    /// writer – iCloud bringing another device's version, another app –
    /// lands between the check and the removal. Nil when removed; else what
    /// the file holds, left as it is. A file not downloaded is not compared
    /// and stays; a folder is no file.
    func removeIfUnchanged(_ path: String, expected: Data) throws -> Data? {
        guard !path.isEmpty else { throw FolderFailure.notFound(path) }
        let item = url(of: path)
        let manager = FileManager.default
        var isFolder: ObjCBool = false
        guard manager.fileExists(atPath: item.path, isDirectory: &isFolder) else {
            if Self.isThere(item) { throw FolderFailure.failed("\(path) is not downloaded") }
            throw FolderFailure.notFound(path)
        }
        guard !isFolder.boolValue else { throw FolderFailure.notFound(path) }
        return try Self.coordinated { error in
            var result: Result<Data?, any Error> = .failure(FolderFailure.notFound(path))
            NSFileCoordinator().coordinate(writingItemAt: item, options: .forDeleting, error: &error) { deleteURL in
                result = Result {
                    let current = try Data(contentsOf: deleteURL)
                    guard current == expected else { return current }
                    try manager.removeItem(at: deleteURL)
                    return nil
                }
            }
            return result
        }
    }

    func move(_ from: String, to: String, missingOk: Bool) throws {
        let source = url(of: from)
        let target = url(of: to)
        guard Self.isThere(source) else {
            if missingOk { return }
            throw FolderFailure.notFound(from)
        }
        guard !Self.isThere(target) else { throw FolderFailure.exists(to) }
        try FileManager.default.createDirectory(
            at: target.deletingLastPathComponent(), withIntermediateDirectories: true)
        // A file not downloaded moves as its placeholder.
        let (moving, landing) =
            FileManager.default.fileExists(atPath: source.path)
            ? (source, target) : (Self.placeholder(of: source), Self.placeholder(of: target))
        try Self.coordinated { error in
            var result: Result<Void, any Error> = .success(())
            NSFileCoordinator().coordinate(
                writingItemAt: moving, options: .forMoving, writingItemAt: landing, options: .forReplacing,
                error: &error
            ) { fromURL, toURL in
                result = Result { try FileManager.default.moveItem(at: fromURL, to: toURL) }
            }
            return result
        }
    }

    func remove(_ path: String, missingOk: Bool) throws {
        let item = url(of: path)
        let manager = FileManager.default
        let present = [item, Self.placeholder(of: item)].filter { manager.fileExists(atPath: $0.path) }
        guard !present.isEmpty else {
            if missingOk { return }
            throw FolderFailure.notFound(path)
        }
        for target in present {
            try Self.coordinated { error in
                var result: Result<Void, any Error> = .success(())
                NSFileCoordinator().coordinate(writingItemAt: target, options: .forDeleting, error: &error) {
                    deleteURL in
                    result = Result { try manager.removeItem(at: deleteURL) }
                }
                return result
            }
        }
    }

    func conflictVersions(of path: String) throws -> [RawVersion] {
        guard let versions = NSFileVersion.unresolvedConflictVersionsOfItem(at: url(of: path)) else { return [] }
        return try versions.map { version in
            let bytes: Data = try Self.coordinated { error in
                var result: Result<Data, any Error> = .failure(FolderFailure.notFound(path))
                NSFileCoordinator().coordinate(readingItemAt: version.url, options: [], error: &error) { readURL in
                    result = Result { try Data(contentsOf: readURL) }
                }
                return result
            }
            return RawVersion(
                bytes: bytes,
                modifiedMs: version.modificationDate.map { Int64(($0.timeIntervalSince1970 * 1000).rounded()) },
                savingDevice: version.localizedNameOfSavingComputer)
        }
    }

    func resolveConflicts(of path: String) throws {
        let item = url(of: path)
        try Self.coordinated { error in
            var result: Result<Void, any Error> = .success(())
            NSFileCoordinator().coordinate(writingItemAt: item, options: .forDeleting, error: &error) { writeURL in
                result = Result {
                    for version in NSFileVersion.unresolvedConflictVersionsOfItem(at: writeURL) ?? [] {
                        version.isResolved = true
                    }
                    try NSFileVersion.removeOtherVersionsOfItem(at: writeURL)
                }
            }
            return result
        }
    }
}

/// The folder watched for changes made elsewhere – another device through
/// iCloud, another app: an `NSFilePresenter` on the folder, reporting each
/// item changed, appeared, moved (its old and its new place) or given a
/// conflict version. Callbacks come on the presenter's own queue.
private final class FolderWatcher: NSObject, NSFilePresenter {
    let folder: URL
    let presentedItemOperationQueue: OperationQueue
    private let report: (URL) -> Void

    init(folder: URL, report: @escaping (URL) -> Void) {
        self.folder = folder
        self.report = report
        let queue = OperationQueue()
        queue.maxConcurrentOperationCount = 1
        presentedItemOperationQueue = queue
    }

    var presentedItemURL: URL? { folder }

    func presentedSubitemDidChange(at url: URL) { report(url) }
    func presentedSubitemDidAppear(at url: URL) { report(url) }
    func presentedSubitem(at oldURL: URL, didMoveTo newURL: URL) {
        report(oldURL)
        report(newURL)
    }
    func presentedSubitem(at url: URL, didGain version: NSFileVersion) { report(url) }
}

/// Asks iCloud to download what arrives in the folder: an `NSMetadataQuery`
/// on the container's documents that starts the download of each item not
/// yet current, once per item and modification date. Without it a change
/// from another device waits until iCloud downloads it on its own, and only
/// then reaches the watcher. Each request is traced (`download asked:
/// <file>`), so device logs measure how long it took to arrive.
private final class DownloadQuery {
    private let query = NSMetadataQuery()
    private let queue: OperationQueue
    /// The modification date each item was asked to download at.
    private var asked: [URL: Date] = [:]
    private var observers: [any NSObjectProtocol] = []

    private static let log = Logger(subsystem: "ch.smithery.amboss", category: "document_folder")

    init() {
        let queue = OperationQueue()
        queue.maxConcurrentOperationCount = 1
        self.queue = queue
        query.operationQueue = queue
        query.searchScopes = [NSMetadataQueryUbiquitousDocumentsScope]
        query.predicate = NSPredicate(format: "%K LIKE '*'", NSMetadataItemFSNameKey)
    }

    func start() {
        queue.addOperation { [self] in
            for name in [Notification.Name.NSMetadataQueryDidFinishGathering, .NSMetadataQueryDidUpdate] {
                observers.append(
                    NotificationCenter.default.addObserver(forName: name, object: query, queue: queue) {
                        [self] _ in askForDownloads()
                    })
            }
            query.start()
        }
    }

    func stop() {
        queue.addOperation { [self] in
            query.stop()
            for observer in observers { NotificationCenter.default.removeObserver(observer) }
            observers = []
        }
    }

    private func askForDownloads() {
        query.disableUpdates()
        defer { query.enableUpdates() }
        for item in query.results.compactMap({ $0 as? NSMetadataItem }) {
            guard let url = item.value(forAttribute: NSMetadataItemURLKey) as? URL,
                item.value(forAttribute: NSMetadataUbiquitousItemDownloadingStatusKey) as? String
                    != NSMetadataUbiquitousItemDownloadingStatusCurrent
            else { continue }
            let modified = item.value(forAttribute: NSMetadataItemFSContentChangeDateKey) as? Date ?? .distantPast
            guard asked[url] != modified else { continue }
            asked[url] = modified
            do {
                try FileManager.default.startDownloadingUbiquitousItem(at: url)
                Self.log.info("download asked: \(url.lastPathComponent, privacy: .public)")
            } catch {
                Self.log.info("download not asked: \(url.lastPathComponent, privacy: .public)")
            }
        }
    }
}

// MARK: - The one open folder

/// The folder `amboss_document_folder_open` opened; every other entry works
/// on it. Guarded: Rust calls from several threads.
private let folderLock = NSLock()
nonisolated(unsafe) private var openFolder: Folder?

private func withFolder<T>(_ work: (Folder) throws -> T) throws -> T {
    folderLock.lock()
    let folder = openFolder
    folderLock.unlock()
    guard let folder else { throw FolderFailure.notOpen }
    return try work(folder)
}

/// Runs `work` and reports its answer or failure through the out-pointers.
private func entry(
    _ out: AmbossOut, _ outLength: AmbossOutLength, _ err: AmbossErr, _ work: () throws -> Data
) -> Int32 {
    entryOrNothing(out, outLength, err) { try work() }
}

/// As `entry`, for an answer that may be nothing (`ambossNothing`).
private func entryOrNothing(
    _ out: AmbossOut, _ outLength: AmbossOutLength, _ err: AmbossErr, _ work: () throws -> Data?
) -> Int32 {
    do {
        guard let answer = try work() else { return ambossNothing() }
        return ambossAnswer(answer, out, outLength, err)
    } catch let failure as FolderFailure {
        return failure.report(err)
    } catch let error as CocoaError where error.code == .fileWriteFileExists {
        return FolderFailure.exists(error.filePath ?? "").report(err)
    } catch let error as CocoaError where error.code == .fileReadNoSuchFile || error.code == .fileNoSuchFile {
        return FolderFailure.notFound(error.filePath ?? "").report(err)
    } catch {
        if let lasting = Lasting(of: error) {
            return FolderFailure.lasting(lasting, error.localizedDescription).report(err)
        }
        return ambossFail(error.localizedDescription, err)
    }
}

private func text(_ pointer: UnsafePointer<CChar>?) -> String {
    pointer.map { String(cString: $0) } ?? ""
}

@_cdecl("amboss_document_folder_open")
public func ambossDocumentFolderOpen(
    at: UnsafePointer<CChar>?, out: AmbossOut, outLength: AmbossOutLength, err: AmbossErr
) -> Int32 {
    entry(out, outLength, err) {
        let folder = try Folder.open(at: at.map { String(cString: $0) })
        folderLock.lock()
        let previous = openFolder
        openFolder = folder
        folderLock.unlock()
        previous?.stopWatching()
        folder.startWatching()
        return Data((folder.inICloud ? "iCloud" : "local").utf8)
    }
}

@_cdecl("amboss_document_folder_path")
public func ambossDocumentFolderPath(out: AmbossOut, outLength: AmbossOutLength, err: AmbossErr) -> Int32 {
    entry(out, outLength, err) { try withFolder { Data($0.url.path.utf8) } }
}

@_cdecl("amboss_document_folder_list")
public func ambossDocumentFolderList(
    folder: UnsafePointer<CChar>?, out: AmbossOut, outLength: AmbossOutLength, err: AmbossErr
) -> Int32 {
    entry(out, outLength, err) { try JSONEncoder().encode(try withFolder { try $0.list(text(folder)) }) }
}

@_cdecl("amboss_document_folder_read")
public func ambossDocumentFolderRead(
    path: UnsafePointer<CChar>?, out: AmbossOut, outLength: AmbossOutLength, err: AmbossErr
) -> Int32 {
    entry(out, outLength, err) { try withFolder { try $0.read(text(path)) } }
}

@_cdecl("amboss_document_folder_write")
public func ambossDocumentFolderWrite(
    path: UnsafePointer<CChar>?, bytes: UnsafePointer<UInt8>?, length: Int, createNew: Bool, out: AmbossOut,
    outLength: AmbossOutLength, err: AmbossErr
) -> Int32 {
    let data = bytes.map { Data(bytes: $0, count: length) } ?? Data()
    return entry(out, outLength, err) {
        try withFolder { try $0.write(data, to: text(path), createNew: createNew) }
        return Data()
    }
}

/// Answers nothing when written, else the bytes the file holds instead.
@_cdecl("amboss_document_folder_write_if_unchanged")
public func ambossDocumentFolderWriteIfUnchanged(
    path: UnsafePointer<CChar>?, expected: UnsafePointer<UInt8>?, expectedLength: Int, bytes: UnsafePointer<UInt8>?,
    length: Int, out: AmbossOut, outLength: AmbossOutLength, err: AmbossErr
) -> Int32 {
    let expectedData = expected.map { Data(bytes: $0, count: expectedLength) } ?? Data()
    let data = bytes.map { Data(bytes: $0, count: length) } ?? Data()
    return entryOrNothing(out, outLength, err) {
        try withFolder { try $0.writeIfUnchanged(data, to: text(path), expected: expectedData) }
    }
}

/// Answers nothing when removed, else the bytes the file holds instead.
@_cdecl("amboss_document_folder_remove_if_unchanged")
public func ambossDocumentFolderRemoveIfUnchanged(
    path: UnsafePointer<CChar>?, expected: UnsafePointer<UInt8>?, expectedLength: Int, out: AmbossOut,
    outLength: AmbossOutLength, err: AmbossErr
) -> Int32 {
    let expectedData = expected.map { Data(bytes: $0, count: expectedLength) } ?? Data()
    return entryOrNothing(out, outLength, err) {
        try withFolder { try $0.removeIfUnchanged(text(path), expected: expectedData) }
    }
}

@_cdecl("amboss_document_folder_move")
public func ambossDocumentFolderMove(
    from: UnsafePointer<CChar>?, to: UnsafePointer<CChar>?, missingOk: Bool, out: AmbossOut,
    outLength: AmbossOutLength, err: AmbossErr
) -> Int32 {
    entry(out, outLength, err) {
        try withFolder { try $0.move(text(from), to: text(to), missingOk: missingOk) }
        return Data()
    }
}

@_cdecl("amboss_document_folder_remove")
public func ambossDocumentFolderRemove(
    path: UnsafePointer<CChar>?, missingOk: Bool, out: AmbossOut, outLength: AmbossOutLength, err: AmbossErr
) -> Int32 {
    entry(out, outLength, err) {
        try withFolder { try $0.remove(text(path), missingOk: missingOk) }
        return Data()
    }
}

@_cdecl("amboss_document_folder_conflict_versions")
public func ambossDocumentFolderConflictVersions(
    path: UnsafePointer<CChar>?, out: AmbossOut, outLength: AmbossOutLength, err: AmbossErr
) -> Int32 {
    entry(out, outLength, err) { try JSONEncoder().encode(try withFolder { try $0.conflictVersions(of: text(path)) }) }
}

@_cdecl("amboss_document_folder_resolve_conflicts")
public func ambossDocumentFolderResolveConflicts(
    path: UnsafePointer<CChar>?, out: AmbossOut, outLength: AmbossOutLength, err: AmbossErr
) -> Int32 {
    entry(out, outLength, err) {
        try withFolder { try $0.resolveConflicts(of: text(path)) }
        return Data()
    }
}
