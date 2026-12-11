import AVFoundation
import Foundation
import ImageIO
import Photos
import PhotosUI
import UIKit
import UniformTypeIdentifiers

private let mediaQueue = DispatchQueue(label: "amboss.media_library.queue")
private let mimeKindUnknown: UInt8 = 0
private let mimeKindImage: UInt8 = 1
private let mimeKindVideo: UInt8 = 2
private let mimeSubtypeUnknown: UInt8 = 0
private let imageTypeJpeg: UInt8 = 1
private let imageTypePng: UInt8 = 2
private let imageTypeHeic: UInt8 = 3
private let imageTypeHeif: UInt8 = 4
private let imageTypeGif: UInt8 = 5
private let imageTypeWebp: UInt8 = 6
private let imageTypeBmp: UInt8 = 7
private let imageTypeTiff: UInt8 = 8
private let videoTypeMp4: UInt8 = 1
private let videoTypeQuicktime: UInt8 = 2
private let videoTypeMkv: UInt8 = 3
private let videoTypeWebm: UInt8 = 4
private let videoTypeAvi: UInt8 = 5
private let videoTypeM4v: UInt8 = 6
private let refusalKindReadOnly: UInt8 = 0
private let refusalKindRetryable: UInt8 = 1

// The typed failures Rust tells apart (`failure.rs`); every other failure is
// the call's own error.
private let mediaFailurePermissionDenied: Int32 = 0
private let mediaFailureNotFound: Int32 = 1
private let mediaFailureOriginalInCloud: Int32 = 2
private let mediaFailureNoSpace: Int32 = 4

@_cdecl("amboss_media_library_permission_status")
@available(iOS 13.0, *)
public func ambossMediaLibraryPermissionStatus(
    out: AmbossOut, outLength: AmbossOutLength, err: AmbossErr
) -> Int32 {
    return mediaQueue.sync {
        let status = PHPhotoLibrary.authorizationStatus(for: .readWrite)
        return ambossAnswer(Data([permissionCode(status)]), out, outLength, err)
    }
}

@_cdecl("amboss_media_library_request_permission")
@available(iOS 13.0, *)
public func ambossMediaLibraryRequestPermission(
    out: AmbossOut, outLength: AmbossOutLength, err: AmbossErr
) -> Int32 {
    return mediaQueue.sync {
        let semaphore = DispatchSemaphore(value: 0)
        var result: PHAuthorizationStatus = .notDetermined
        PHPhotoLibrary.requestAuthorization(for: .readWrite) { status in
            result = status
            semaphore.signal()
        }
        semaphore.wait()
        return ambossAnswer(Data([permissionCode(result)]), out, outLength, err)
    }
}

@_cdecl("amboss_media_library_request_additional_access")
public func ambossMediaLibraryRequestAdditionalAccess(
    out: AmbossOut, outLength: AmbossOutLength, err: AmbossErr
) -> Int32 {
    guard #available(iOS 14.0, *) else {
        return ambossFail("Limited photo library picker requires iOS 14 or newer", err)
    }
    let presentPicker = { () -> Int32 in
        guard let presenter = activePresenterViewController() else {
            return ambossFail("No active view controller available", err)
        }
        let selector = NSSelectorFromString("presentLimitedLibraryPickerFromViewController:")
        guard PHPhotoLibrary.instancesRespond(to: selector) else {
            return ambossFail(
                "Limited photo library picker is unavailable on this runtime", err)
        }
        PHPhotoLibrary.shared().presentLimitedLibraryPicker(from: presenter)
        return ambossAnswer(true, out, outLength, err)
    }
    if Thread.isMainThread {
        return presentPicker()
    }
    let semaphore = DispatchSemaphore(value: 0)
    var result: Int32?
    DispatchQueue.main.async {
        result = presentPicker()
        semaphore.signal()
    }
    semaphore.wait()
    return result ?? ambossFail("Failed to present limited library picker", err)
}

@_cdecl("amboss_media_library_open_settings")
@available(iOS 13.0, *)
public func ambossMediaLibraryOpenSettings(
    out: AmbossOut, outLength: AmbossOutLength, err: AmbossErr
) -> Int32 {
    guard let url = URL(string: UIApplication.openSettingsURLString) else {
        return ambossFail("Settings URL unavailable", err)
    }
    DispatchQueue.main.async {
        UIApplication.shared.open(url, options: [:], completionHandler: nil)
    }
    return ambossAnswer(true, out, outLength, err)
}

/// UserDefaults keys for the incremental-listing anchor, named by Rust
/// (`stored_names.rs`): the archived `PHPersistentChangeToken` of the last
/// completed listing, the cutoff that listing covered (a later, OLDER cutoff
/// means the review window grew backwards — the change stream cannot
/// resurface old unchanged assets, so that forces one full re-fetch), and
/// when the last full fetch ran.
private struct ListingKeys {
    let changeToken: String
    let lastCutoff: String
    let lastFullFetch: String
}

/// Ceiling on how long incremental listings may run without a re-anchoring
/// full fetch. The persistent change history is not gap-proof in practice
/// (observed: a new photo missing from every subsequent change fetch), and
/// a token that advances past a missed asset skips it forever — the weekly
/// full fetch is the recovery path.
private let mediaFullFetchIntervalMs: Int64 = 7 * 24 * 60 * 60 * 1000

@_cdecl("amboss_media_library_list_since")
@available(iOS 13.0, *)
public func ambossMediaLibraryListSince(
    cutoffEpochMs: Int64, changeTokenKey: UnsafePointer<CChar>,
    lastCutoffKey: UnsafePointer<CChar>, lastFullFetchKey: UnsafePointer<CChar>,
    out: AmbossOut, outLength: AmbossOutLength, err: AmbossErr
) -> Int32 {
    let keys = ListingKeys(
        changeToken: String(cString: changeTokenKey),
        lastCutoff: String(cString: lastCutoffKey),
        lastFullFetch: String(cString: lastFullFetchKey)
    )
    return mediaQueue.sync {
        guard hasReadAccess() else {
            return mediaFail(.permissionDenied, err)
        }
        return ambossAnswer(
            encodeAssets(listedAssets(keys: keys, cutoffEpochMs: cutoffEpochMs)), out, outLength,
            err)
    }
}

/// The listing and which of the ids the app named are gone – one answer,
/// the assets as `amboss_media_library_list_since`'s, then the gone ids
/// (`decode_media_changes` in `src/media_library.rs`).
@_cdecl("amboss_media_library_list_changes_since")
@available(iOS 13.0, *)
public func ambossMediaLibraryListChangesSince(
    cutoffEpochMs: Int64, changeTokenKey: UnsafePointer<CChar>,
    lastCutoffKey: UnsafePointer<CChar>, lastFullFetchKey: UnsafePointer<CChar>,
    encodedKnown: UnsafePointer<UInt8>?, knownLength: Int,
    out: AmbossOut, outLength: AmbossOutLength, err: AmbossErr
) -> Int32 {
    let keys = ListingKeys(
        changeToken: String(cString: changeTokenKey),
        lastCutoff: String(cString: lastCutoffKey),
        lastFullFetch: String(cString: lastFullFetchKey)
    )
    guard let encodedKnown = encodedKnown,
        let known = decodeStringList(Data(bytes: encodedKnown, count: knownLength))
    else {
        return ambossFail("Invalid ID payload", err)
    }
    return mediaQueue.sync {
        guard hasReadAccess() else {
            return mediaFail(.permissionDenied, err)
        }
        var answer = encodeAssets(listedAssets(keys: keys, cutoffEpochMs: cutoffEpochMs))
        let gone = goneIdentifiers(of: known)
        appendU32(UInt32(gone.count), to: &answer)
        for id in gone {
            appendString(id, to: &answer)
        }
        return ambossAnswer(answer, out, outLength, err)
    }
}

/// Of `known`, the ids no fetch reaches any more: deleted, in Recently
/// Deleted (hidden from third-party fetches), or – limited access – no
/// longer among the assets the user shares with the app. One fetch for all
/// of them, its cost growing with `known`; a hidden asset is still there.
/// The change history is not asked: it names deletions only on its
/// incremental path, not after a full fetch, and is not gap-proof.
@available(iOS 13.0, *)
private func goneIdentifiers(of known: [String]) -> [String] {
    guard !known.isEmpty else { return [] }
    let options = PHFetchOptions()
    options.includeHiddenAssets = true
    var present = Set<String>()
    PHAsset.fetchAssets(withLocalIdentifiers: known, options: options).enumerateObjects {
        asset, _, _ in
        present.insert(asset.localIdentifier)
    }
    return known.filter { !present.contains($0) }
}

/// Every in-window asset, or the ones changed since the persisted anchor;
/// the caller checked the read access and runs on the media queue.
@available(iOS 13.0, *)
private func listedAssets(keys: ListingKeys, cutoffEpochMs: Int64) -> [MediaInfo] {
    // We filter by `modificationDate`, not `creationDate`, on purpose:
    // - photos saved from messengers (WhatsApp, Telegram, …) on iOS keep
    //   the original EXIF capture date as `creationDate`, so a 2018 photo
    //   "received" yesterday would otherwise be skipped by a 30-day window.
    // - edited photos must re-enter the sharing window when the user
    //   modifies them (intentional product decision: edits propagate).
    // `modificationDate` is the latest of "added to library" and "last
    // edit", which gives the desired semantics for both cases.
    let cutoffDate = Date(timeIntervalSince1970: TimeInterval(cutoffEpochMs) / 1000.0)

    // Incremental path first: a modificationDate predicate makes
    // `PHAsset.fetchAssets` scan the ENTIRE library (~2.5s for a
    // mid-size one, every start). With a persisted change token the
    // Photos library hands us just the assets that changed since the
    // last listing — cost proportional to the day's changes, not to
    // the library.
    if #available(iOS 16.0, *),
        let items = incrementalAssetsSince(
            keys: keys, cutoffEpochMs: cutoffEpochMs, cutoffDate: cutoffDate)
    {
        return items
    }

    // Full fetch: first run, token expired/absent, window grew, or
    // pre-iOS-16. Anchor the token BEFORE fetching so changes landing
    // mid-fetch are re-listed next time (at-least-once; the domain
    // dedupes by platform id).
    var anchor: Data? = nil
    if #available(iOS 16.0, *) {
        anchor = archivedCurrentChangeToken()
    }
    let options = PHFetchOptions()
    options.sortDescriptors = [NSSortDescriptor(key: "modificationDate", ascending: false)]
    options.predicate = NSPredicate(
        format: "(mediaType == %d || mediaType == %d) AND modificationDate >= %@",
        PHAssetMediaType.image.rawValue,
        PHAssetMediaType.video.rawValue,
        cutoffDate as NSDate
    )
    // Be explicit about which Photos sources we want: the user's library
    // (camera roll + iCloud Photos + photos saved from WhatsApp/etc.),
    // iCloud Shared Albums, and historical iTunes-synced assets.
    // Apple's default is "all sources", but spelling it out documents intent
    // and is robust against any future default change.
    options.includeAssetSourceTypes = [.typeUserLibrary, .typeCloudShared, .typeiTunesSynced]
    options.includeHiddenAssets = false
    let fetchStart = Date()
    let results = PHAsset.fetchAssets(with: options)
    let total = results.count
    let fetchElapsed = Date().timeIntervalSince(fetchStart)
    var items: [MediaInfo] = []
    items.reserveCapacity(total)
    results.enumerateObjects { asset, _, _ in
        items.append(buildMediaInfo(asset))
    }
    NSLog(
        "[startup] list_since FULL fetch %.3fs, enumerate %.3fs, %d assets",
        fetchElapsed,
        Date().timeIntervalSince(fetchStart) - fetchElapsed,
        total
    )
    if #available(iOS 16.0, *), let anchor = anchor {
        persistChangeAnchor(keys: keys, tokenData: anchor, cutoffEpochMs: cutoffEpochMs)
        persistFullFetchStamp(keys: keys)
    }
    return items
}

/// Incremental half of the listing: returns the in-window assets that
/// changed since the persisted token, or `nil` when a full fetch is
/// required (no/expired token, or the window start moved older than the
/// one the token covered).
@available(iOS 16.0, *)
private func incrementalAssetsSince(
    keys: ListingKeys, cutoffEpochMs: Int64, cutoffDate: Date
) -> [MediaInfo]? {
    let defaults = UserDefaults.standard
    guard let tokenData = defaults.data(forKey: keys.changeToken),
        let lastCutoff = defaults.object(forKey: keys.lastCutoff) as? NSNumber,
        lastCutoff.int64Value <= cutoffEpochMs,
        let lastFullFetch = defaults.object(forKey: keys.lastFullFetch) as? NSNumber,
        Int64(Date().timeIntervalSince1970 * 1000.0) - lastFullFetch.int64Value
            < mediaFullFetchIntervalMs
    else {
        return nil
    }
    guard
        let token = try? NSKeyedUnarchiver.unarchivedObject(
            ofClass: PHPersistentChangeToken.self, from: tokenData)
    else {
        return nil
    }
    // New anchor read BEFORE consuming changes: anything landing while we
    // process is covered by the next listing (at-least-once).
    guard let newAnchor = archivedCurrentChangeToken() else { return nil }
    var changedIds = Set<String>()
    do {
        let changes = try PHPhotoLibrary.shared().fetchPersistentChanges(since: token)
        var batches = 0
        for change in changes {
            batches += 1
            do {
                let details = try change.changeDetails(for: .asset)
                NSLog(
                    "[startup] change batch: +%d inserted, %d updated, %d deleted",
                    details.insertedLocalIdentifiers.count,
                    details.updatedLocalIdentifiers.count,
                    details.deletedLocalIdentifiers.count
                )
                changedIds.formUnion(details.insertedLocalIdentifiers)
                changedIds.formUnion(details.updatedLocalIdentifiers)
                // Deletions are intentionally ignored: the import flow treats
                // a local delete as "stop offering", never as remote removal,
                // and has no delete handling today.
            } catch {
                NSLog("[startup] changeDetails(.asset) failed: %@", error.localizedDescription)
            }
        }
        NSLog("[startup] fetchPersistentChanges: %d batches", batches)
    } catch {
        // Token expired (library reset, migration) — re-anchor via full fetch.
        NSLog("[startup] list_since change token expired: %@", error.localizedDescription)
        return nil
    }
    persistChangeAnchor(keys: keys, tokenData: newAnchor, cutoffEpochMs: cutoffEpochMs)
    var items: [MediaInfo] = []
    if !changedIds.isEmpty {
        let fetched = PHAsset.fetchAssets(withLocalIdentifiers: Array(changedIds), options: nil)
        let allowedSources: PHAssetSourceType = [
            .typeUserLibrary, .typeCloudShared, .typeiTunesSynced,
        ]
        fetched.enumerateObjects { asset, _, _ in
            guard asset.mediaType == .image || asset.mediaType == .video else { return }
            guard !asset.isHidden else { return }
            guard !allowedSources.intersection(asset.sourceType).isEmpty else { return }
            let modified = asset.modificationDate ?? asset.creationDate ?? Date.distantPast
            guard modified >= cutoffDate else { return }
            items.append(buildMediaInfo(asset))
        }
        // Newest first, mirroring the full fetch's sort.
        items.sort { $0.modifiedAtMs > $1.modifiedAtMs }
    }
    NSLog(
        "[startup] list_since incremental: %d changed ids, %d in window",
        changedIds.count, items.count
    )
    return items
}

@available(iOS 16.0, *)
private func archivedCurrentChangeToken() -> Data? {
    let token = PHPhotoLibrary.shared().currentChangeToken
    return try? NSKeyedArchiver.archivedData(withRootObject: token, requiringSecureCoding: true)
}

@available(iOS 16.0, *)
private func persistChangeAnchor(keys: ListingKeys, tokenData: Data, cutoffEpochMs: Int64) {
    let defaults = UserDefaults.standard
    defaults.set(tokenData, forKey: keys.changeToken)
    defaults.set(NSNumber(value: cutoffEpochMs), forKey: keys.lastCutoff)
}

/// Only the FULL fetch calls this — it stamps the weekly re-anchor clock.
@available(iOS 16.0, *)
private func persistFullFetchStamp(keys: ListingKeys) {
    UserDefaults.standard.set(
        NSNumber(value: Int64(Date().timeIntervalSince1970 * 1000.0)),
        forKey: keys.lastFullFetch
    )
}

/// Per-asset half of the two-phase listing: the expensive
/// `PHAssetResource` lookup (file name + exact mime) that
/// `amboss_media_library_list_since` skips. Wire:
/// [file_name string][mime_kind u8][mime_subtype u8]; decoder is
/// `decode_media_file_info` in `src/media_library.rs`.
@_cdecl("amboss_media_library_get_file_info")
@available(iOS 13.0, *)
public func ambossMediaLibraryGetFileInfo(
    assetId: UnsafePointer<CChar>?, out: AmbossOut, outLength: AmbossOutLength, err: AmbossErr
) -> Int32 {
    return mediaQueue.sync {
        guard hasReadAccess() else {
            return mediaFail(.permissionDenied, err)
        }
        guard let assetId = assetId else {
            return ambossFail("Asset ID cannot be null", err)
        }
        let id = String(cString: assetId)
        guard let asset = fetchAsset(id: id) else {
            return mediaFail(.notFound(id), err)
        }
        let resources = PHAssetResource.assetResources(for: asset)
        let fileName = resources.first?.originalFilename ?? ""
        let fallbackMime = asset.mediaType == .video ? "video/*" : "image/*"
        let mimeType = resources.first.map { mimeTypeForResource($0) } ?? fallbackMime
        let descriptor = resolveMimeDescriptor(mimeType: mimeType, fileName: fileName)
        var data = Data()
        appendString(fileName, to: &data)
        appendU8(descriptor.kind, to: &data)
        appendU8(descriptor.subtype, to: &data)
        return ambossAnswer(data, out, outLength, err)
    }
}

@_cdecl("amboss_media_library_get_data")
@available(iOS 13.0, *)
public func ambossMediaLibraryGetData(
    assetId: UnsafePointer<CChar>?, out: AmbossOut, outLength: AmbossOutLength, err: AmbossErr
) -> Int32 {
    return mediaQueue.sync {
        guard hasReadAccess() else {
            return mediaFail(.permissionDenied, err)
        }
        guard let assetId = assetId else {
            return ambossFail("Asset ID cannot be null", err)
        }
        let id = String(cString: assetId)
        guard let asset = fetchAsset(id: id) else {
            return mediaFail(.notFound(id), err)
        }
        switch loadAssetData(asset) {
        case .success(let data):
            return ambossAnswer(data, out, outLength, err)
        case .failure(let error):
            NSLog("MediaLibrary: get_data %@ failed: %@", id, error.message)
            return mediaFail(error, err)
        }
    }
}

/// Downloads from iCloud run here, never on `mediaQueue`: one may take
/// minutes, and reads and thumbnails must not wait behind it.
private let downloadQueue = DispatchQueue(label: "amboss.media_library.download")

/// The original of an asset, fetched from iCloud when it is not on the
/// phone (network allowed, at most 5 minutes). The bytes are the ones
/// `amboss_media_library_get_data` returns once the original is here; Photos
/// keeps the downloaded original, as it does for video playback.
@_cdecl("amboss_media_library_download_original")
@available(iOS 13.0, *)
public func ambossMediaLibraryDownloadOriginal(
    assetId: UnsafePointer<CChar>?, out: AmbossOut, outLength: AmbossOutLength, err: AmbossErr
) -> Int32 {
    return downloadQueue.sync {
        guard hasReadAccess() else {
            return mediaFail(.permissionDenied, err)
        }
        guard let assetId = assetId else {
            return ambossFail("Asset ID cannot be null", err)
        }
        let id = String(cString: assetId)
        guard let asset = fetchAsset(id: id) else {
            return mediaFail(.notFound(id), err)
        }
        guard let resource = primaryResource(for: asset) else {
            return ambossFail("Media resource not available", err)
        }
        switch loadResourceData(resource, networkAllowed: true, timeoutSeconds: 300) {
        case .success(let data):
            return ambossAnswer(data, out, outLength, err)
        case .failure(let error):
            NSLog("MediaLibrary: download_original %@ failed: %@", id, error.message)
            return mediaFail(error, err)
        }
    }
}

@_cdecl("amboss_media_library_get_thumbnail")
@available(iOS 13.0, *)
public func ambossMediaLibraryGetThumbnail(
    assetId: UnsafePointer<CChar>?,
    width: UInt32,
    height: UInt32,
    out: AmbossOut,
    outLength: AmbossOutLength,
    err: AmbossErr
) -> Int32 {
    return mediaQueue.sync {
        guard hasReadAccess() else {
            return mediaFail(.permissionDenied, err)
        }
        guard let assetId = assetId else {
            return ambossFail("Asset ID cannot be null", err)
        }
        let id = String(cString: assetId)
        guard let asset = fetchAsset(id: id) else {
            return mediaFail(.notFound(id), err)
        }
        let targetWidth = max(1, Int(width))
        let targetHeight = max(1, Int(height))
        let targetSize = CGSize(width: targetWidth, height: targetHeight)
    let options = PHImageRequestOptions()
    options.isSynchronous = true
    options.isNetworkAccessAllowed = true
    options.deliveryMode = .opportunistic
    options.resizeMode = .fast
    var imageOut: UIImage?
    var infoOut: [AnyHashable: Any]?
    PHImageManager.default().requestImage(
        for: asset,
        targetSize: targetSize,
        contentMode: .aspectFill,
        options: options
    ) { image, info in
        imageOut = image
        infoOut = info
    }
    if let image = imageOut {
        if let data = image.jpegData(compressionQuality: 0.85) {
            return ambossAnswer(data, out, outLength, err)
        }
    }
    let infoMessage = describeThumbnailInfo(infoOut)
    print("MediaLibrary thumbnail request failed for \(id): \(infoMessage)")
    return ambossFail("Failed to render thumbnail. \(infoMessage)", err)
}
}

/// A `file://` URL inside the Photos container that AVPlayer can open
/// directly, as UTF-8 bytes — so a video streams out of the gallery and
/// is never copied into the app sandbox.
///
/// `requestAVAsset` is the only PhotoKit call that hands back the
/// original's location; `requestExportSession` would write a second copy,
/// which is exactly what this exists to avoid. An asset that yields no
/// URL — an `AVComposition` from an edited or slow-motion video — is
/// reported as an error so the caller keeps the poster frame.
@_cdecl("amboss_media_library_get_playable_uri")
@available(iOS 13.0, *)
public func ambossMediaLibraryGetPlayableUri(
    assetId: UnsafePointer<CChar>?, out: AmbossOut, outLength: AmbossOutLength, err: AmbossErr
) -> Int32 {
    return mediaQueue.sync {
        guard hasReadAccess() else {
            return mediaFail(.permissionDenied, err)
        }
        guard let assetId = assetId else {
            return ambossFail("Asset ID cannot be null", err)
        }
        let id = String(cString: assetId)
        guard let asset = fetchAsset(id: id) else {
            return mediaFail(.notFound(id), err)
        }
        guard asset.mediaType == .video else {
            return ambossFail("Not a video: \(id)", err)
        }

        let options = PHVideoRequestOptions()
        // An iCloud-optimised video is pulled down into the PHOTOS
        // library, not into our sandbox — the same growth the user would
        // see opening it in Photos.app. Our own footprint stays flat.
        options.isNetworkAccessAllowed = true
        options.deliveryMode = .automatic
        options.version = .current

        var urlOut: URL?
        var errorOut: String?
        let semaphore = DispatchSemaphore(value: 0)
        PHImageManager.default().requestAVAsset(
            forVideo: asset,
            options: options
        ) { avAsset, _, info in
            if let urlAsset = avAsset as? AVURLAsset {
                urlOut = urlAsset.url
            } else if avAsset != nil {
                errorOut = "No file-backed URL for \(id) "
                    + "(edited, slow-motion or Live Photo video)"
            } else {
                errorOut = describeThumbnailInfo(info)
            }
            semaphore.signal()
        }
        semaphore.wait()

        if let url = urlOut {
            return ambossAnswer(Data(url.absoluteString.utf8), out, outLength, err)
        }
        let message = errorOut ?? "requestAVAsset returned nothing for \(id)"
        print("MediaLibrary playable-uri request failed for \(id): \(message)")
        return ambossFail(message, err)
    }
}

@_cdecl("amboss_media_library_delete")
@available(iOS 13.0, *)
public func ambossMediaLibraryDelete(
    encodedIds: UnsafePointer<UInt8>?, length: Int, out: AmbossOut,
    outLength: AmbossOutLength, err: AmbossErr
) -> Int32 {
    return mediaQueue.sync {
        guard hasDeleteAccess() else {
            return mediaFail(.permissionDenied, err)
        }
        guard let encodedIds = encodedIds else {
            return ambossFail("ID payload cannot be null", err)
        }
        let data = Data(bytes: encodedIds, count: length)
        guard let ids = decodeStringList(data) else {
            return ambossFail("Invalid ID payload", err)
        }

        // Look up each id individually so we can report per-id outcomes and
        // partition by `canPerform(.delete)` — Photos refuses items whose
        // owner is not the local user (e.g. shared-album entries another
        // contributor added; an iCloud Shared Library participant's items).
        var deletable: [PHAsset] = []
        // (id, kind, detail). Mirrors the contract's `DeleteRefusal` shape.
        var refusedById: [(String, UInt8, String)] = []
        for id in ids {
            let fetched = PHAsset.fetchAssets(withLocalIdentifiers: [id], options: nil)
            guard let asset = fetched.firstObject else {
                // Treat a missing asset as not-permitted: it's not coming
                // back, retrying won't change that.
                refusedById.append((id, refusalKindReadOnly, "Photo not found in library"))
                continue
            }
            if asset.canPerform(.delete) {
                deletable.append(asset)
            } else {
                refusedById.append((
                    id,
                    refusalKindReadOnly,
                    "Photos refused the delete (owned by another contributor or read-only)"
                ))
            }
        }

        var deleted: [String] = []
        if !deletable.isEmpty {
            let deleteResult = performChangesSync {
                PHAssetChangeRequest.deleteAssets(deletable as NSArray)
            }
            switch deleteResult {
            case .success:
                deleted = deletable.map { $0.localIdentifier }
            case .failure(let failure):
                let message = failure.message
                // performChanges is all-or-nothing within the batch — typical
                // failure here is the user dismissing the system confirmation
                // dialog, which is recoverable on retry. Mark these Transient.
                refusedById.append(contentsOf: deletable.map {
                    ($0.localIdentifier, refusalKindRetryable, message)
                })
            }
        }

        return ambossAnswer(
            encodeDeleteOutcome(deleted: deleted, refused: refusedById), out, outLength, err)
    }
}

@_cdecl("amboss_media_library_save")
@available(iOS 13.0, *)
public func ambossMediaLibrarySave(
    fileName: UnsafePointer<CChar>?,
    data: UnsafePointer<UInt8>?,
    dataLength: Int,
    albumName: UnsafePointer<CChar>?,
    out: AmbossOut,
    outLength: AmbossOutLength,
    err: AmbossErr
) -> Int32 {
    return mediaQueue.sync {
        guard hasAddAccess() else {
            return mediaFail(.permissionDenied, err)
        }
        guard let fileName = fileName else {
            return ambossFail("File name cannot be null", err)
        }
        guard let data = data else {
            return ambossFail("Data cannot be null", err)
        }
        let name = String(cString: fileName)
        let album = albumName.map { String(cString: $0) }
        let payload = Data(bytes: data, count: dataLength)
        let isVideo = isVideoFile(name)

        var createdId: String?
        let existingAlbum = album.flatMap { fetchAlbum(named: $0) }
        let result = performChangesSync {
            let creationRequest = PHAssetCreationRequest.forAsset()
            let resourceType: PHAssetResourceType = isVideo ? .video : .photo
            creationRequest.addResource(with: resourceType, data: payload, options: nil)
            let placeholder = creationRequest.placeholderForCreatedAsset
            createdId = placeholder?.localIdentifier
            if let album = album {
                if let collection = existingAlbum {
                    if let request = PHAssetCollectionChangeRequest(for: collection),
                       let placeholder = placeholder {
                        request.addAssets([placeholder] as NSArray)
                    }
                } else {
                    let request = PHAssetCollectionChangeRequest
                        .creationRequestForAssetCollection(withTitle: album)
                    if let placeholder = placeholder {
                        request.addAssets([placeholder] as NSArray)
                    }
                }
            }
        }

        switch result {
        case .failure(let failure):
            return mediaFail(failure, err)
        case .success:
            return answerSaved(named: createdId, out, outLength, err) { id in
                fetchAsset(id: id).map { encodeAssets([buildMediaInfo($0)]) }
            }
        }
    }
}

// MARK: - Renditions (what a receiver can open)

/// Receiver capability bits — the rendition wire in `src/media_library.rs`.
private let decodesHeic: UInt8 = 0b001
private let decodesHevc: UInt8 = 0b010
private let decodesLivePhoto: UInt8 = 0b100

/// One file of a rendition, as it crosses the FFI.
private struct RenditionResource {
    let mime: MimeDescriptor
    let data: Data
}

@_cdecl("amboss_media_library_decode_capabilities")
public func ambossMediaLibraryDecodeCapabilities(
    out: AmbossOut, outLength: AmbossOutLength, err: AmbossErr
) -> Int32 {
    // Every supported iPhone shows HEIC, HEVC and Live Photos.
    return ambossAnswer(Data([decodesHeic | decodesHevc | decodesLivePhoto]), out, outLength, err)
}

@_cdecl("amboss_media_library_get_rendition")
@available(iOS 13.0, *)
public func ambossMediaLibraryGetRendition(
    assetId: UnsafePointer<CChar>?,
    receiver: UInt8,
    out: AmbossOut,
    outLength: AmbossOutLength,
    err: AmbossErr
) -> Int32 {
    // Reading holds the library queue; converting (seconds for a video)
    // runs after it, so the other library calls keep going meanwhile.
    let loaded: Result<[RenditionResource], MediaLoadError> = mediaQueue.sync {
        guard hasReadAccess() else {
            return .failure(.permissionDenied)
        }
        guard let assetId = assetId else {
            return .failure(MediaLoadError(message: "Asset ID cannot be null"))
        }
        let id = String(cString: assetId)
        guard let asset = fetchAsset(id: id) else {
            return .failure(.notFound(id))
        }
        return originalResources(for: asset, receiver: receiver)
    }
    switch loaded.flatMap({ convertForReceiver($0, receiver: receiver) }) {
    case .success(let resources):
        return ambossAnswer(encodeRendition(resources), out, outLength, err)
    case .failure(let error):
        NSLog("MediaLibrary: get_rendition failed: %@", error.message)
        return mediaFail(error, err)
    }
}

/// The original primary resource and — for a Live Photo to a receiver
/// that shows one — its paired video.
@available(iOS 13.0, *)
private func originalResources(
    for asset: PHAsset,
    receiver: UInt8
) -> Result<[RenditionResource], MediaLoadError> {
    guard let resource = primaryResource(for: asset) else {
        return .failure(MediaLoadError(message: "Media resource not available"))
    }
    let mime = resolveMimeDescriptor(
        mimeType: mimeTypeForResource(resource),
        fileName: resource.originalFilename
    )
    let primary = loadResourceData(resource).map { RenditionResource(mime: mime, data: $0) }
    guard receiver & decodesLivePhoto != 0, asset.mediaSubtypes.contains(.photoLive),
          let paired = PHAssetResource.assetResources(for: asset)
              .first(where: { $0.type == .pairedVideo })
    else {
        return primary.map { [$0] }
    }
    let pairedMime = resolveMimeDescriptor(
        mimeType: mimeTypeForResource(paired),
        fileName: paired.originalFilename
    )
    return primary.flatMap { still in
        loadResourceData(paired).map {
            [still, RenditionResource(mime: pairedMime, data: $0)]
        }
    }
}

/// Converts what the receiver cannot decode: a HEIC/HEIF still into JPEG
/// (EXIF, GPS and orientation kept), an HEVC video into H.264 (MP4). A
/// paired video only travels to a receiver that shows Live Photos, which
/// decodes HEVC too.
@available(iOS 13.0, *)
private func convertForReceiver(
    _ resources: [RenditionResource],
    receiver: UInt8
) -> Result<[RenditionResource], MediaLoadError> {
    guard var primary = resources.first else {
        return .failure(MediaLoadError(message: "Media resource not available"))
    }
    let isHeic = primary.mime.kind == mimeKindImage
        && (primary.mime.subtype == imageTypeHeic || primary.mime.subtype == imageTypeHeif)
    if isHeic && receiver & decodesHeic == 0 {
        switch jpegFromImage(primary.data) {
        case .success(let jpeg):
            primary = RenditionResource(
                mime: MimeDescriptor(kind: mimeKindImage, subtype: imageTypeJpeg),
                data: jpeg
            )
        case .failure(let error):
            return .failure(error)
        }
    } else if primary.mime.kind == mimeKindVideo && receiver & decodesHevc == 0 {
        switch h264FromVideoIfHevc(primary.data) {
        case .success(.some(let mp4)):
            primary = RenditionResource(
                mime: MimeDescriptor(kind: mimeKindVideo, subtype: videoTypeMp4),
                data: mp4
            )
        case .success(.none):
            break
        case .failure(let error):
            return .failure(error)
        }
    }
    return .success([primary] + resources.dropFirst())
}

private func jpegFromImage(_ data: Data) -> Result<Data, MediaLoadError> {
    guard let source = CGImageSourceCreateWithData(data as CFData, nil) else {
        return .failure(MediaLoadError(message: "the photo could not be decoded"))
    }
    let output = NSMutableData()
    guard let destination = CGImageDestinationCreateWithData(
        output, "public.jpeg" as CFString, 1, nil
    ) else {
        return .failure(MediaLoadError(message: "JPEG encoder unavailable"))
    }
    // From the source: the image's properties (EXIF, GPS, orientation)
    // travel with it.
    CGImageDestinationAddImageFromSource(
        destination,
        source,
        0,
        [kCGImageDestinationLossyCompressionQuality: 0.92] as CFDictionary
    )
    guard CGImageDestinationFinalize(destination) else {
        return .failure(MediaLoadError(message: "converting the photo to JPEG failed"))
    }
    return .success(output as Data)
}

/// H.264 (MP4) bytes when `data` is an HEVC video, `nil` when it is not.
private func h264FromVideoIfHevc(_ data: Data) -> Result<Data?, MediaLoadError> {
    let directory = FileManager.default.temporaryDirectory
    let input = directory.appendingPathComponent("rendition-\(UUID().uuidString).mov")
    let output = directory.appendingPathComponent("rendition-\(UUID().uuidString).mp4")
    defer {
        try? FileManager.default.removeItem(at: input)
        try? FileManager.default.removeItem(at: output)
    }
    do {
        try data.write(to: input)
    } catch {
        return .failure(MediaLoadError(message: "staging the video failed: \(error.localizedDescription)"))
    }
    let asset = AVURLAsset(url: input)
    let isHevc = asset.tracks(withMediaType: .video).contains { track in
        track.formatDescriptions.contains { description in
            CMFormatDescriptionGetMediaSubType(description as! CMFormatDescription)
                == kCMVideoCodecType_HEVC
        }
    }
    guard isHevc else {
        return .success(nil)
    }
    // The non-HEVC "highest quality" preset encodes H.264.
    guard let export = AVAssetExportSession(asset: asset, presetName: AVAssetExportPresetHighestQuality) else {
        return .failure(MediaLoadError(message: "video converter unavailable"))
    }
    export.outputURL = output
    export.outputFileType = .mp4
    export.shouldOptimizeForNetworkUse = true
    let done = DispatchSemaphore(value: 0)
    export.exportAsynchronously { done.signal() }
    // A long clip takes a while; a stuck export must not hold the serve
    // chain for good.
    if done.wait(timeout: .now() + .seconds(600)) == .timedOut {
        export.cancelExport()
        return .failure(MediaLoadError(message: "converting the video timed out"))
    }
    guard export.status == .completed else {
        return .failure(MediaLoadError(
            message: "converting the video failed: \(export.error?.localizedDescription ?? "unknown")"
        ))
    }
    do {
        return .success(try Data(contentsOf: output))
    } catch {
        return .failure(MediaLoadError(message: "reading the converted video failed"))
    }
}

@_cdecl("amboss_media_library_save_rendition")
@available(iOS 13.0, *)
public func ambossMediaLibrarySaveRendition(
    fileName: UnsafePointer<CChar>?,
    payload: UnsafePointer<UInt8>?,
    payloadLength: Int,
    albumName: UnsafePointer<CChar>?,
    out: AmbossOut,
    outLength: AmbossOutLength,
    err: AmbossErr
) -> Int32 {
    return mediaQueue.sync {
        guard hasAddAccess() else {
            return mediaFail(.permissionDenied, err)
        }
        guard let fileName = fileName, let payload = payload else {
            return ambossFail("File name and payload cannot be null", err)
        }
        let name = String(cString: fileName)
        let album = albumName.map { String(cString: $0) }
        guard let resources = decodeRendition(Data(bytes: payload, count: payloadLength)),
              let primary = resources.first
        else {
            return ambossFail("Rendition payload malformed", err)
        }
        let pairedVideo = resources.count > 1 ? resources[1] : nil

        var createdId: String?
        let existingAlbum = album.flatMap { fetchAlbum(named: $0) }
        let result = performChangesRetryingInterrupted {
            let creationRequest = PHAssetCreationRequest.forAsset()
            let primaryOptions = PHAssetResourceCreationOptions()
            primaryOptions.originalFilename = name
            let primaryType: PHAssetResourceType =
                primary.mime.kind == mimeKindVideo ? .video : .photo
            creationRequest.addResource(with: primaryType, data: primary.data, options: primaryOptions)
            // A Live Photo: the still and its paired video carry the same
            // content identifier, so Photos pairs them into one asset.
            if let pairedVideo = pairedVideo {
                creationRequest.addResource(with: .pairedVideo, data: pairedVideo.data, options: nil)
            }
            let placeholder = creationRequest.placeholderForCreatedAsset
            createdId = placeholder?.localIdentifier
            if let album = album, let placeholder = placeholder {
                if let collection = existingAlbum {
                    PHAssetCollectionChangeRequest(for: collection)?
                        .addAssets([placeholder] as NSArray)
                } else {
                    PHAssetCollectionChangeRequest
                        .creationRequestForAssetCollection(withTitle: album)
                        .addAssets([placeholder] as NSArray)
                }
            }
        }

        switch result {
        case .failure(let failure):
            return mediaFail(failure, err)
        case .success:
            return answerSaved(named: createdId, out, outLength, err) { id in
                fetchAsset(id: id).map { encodeAssets([buildMediaInfo($0)]) }
            }
        }
    }
}

/// [has_paired_video u8] then each resource
/// [mime_kind u8][mime_subtype u8][len u32][bytes].
private func encodeRendition(_ resources: [RenditionResource]) -> Data {
    var data = Data()
    appendU8(resources.count > 1 ? 1 : 0, to: &data)
    for resource in resources.prefix(2) {
        appendU8(resource.mime.kind, to: &data)
        appendU8(resource.mime.subtype, to: &data)
        appendU32(UInt32(resource.data.count), to: &data)
        data.append(resource.data)
    }
    return data
}

private func decodeRendition(_ data: Data) -> [RenditionResource]? {
    guard !data.isEmpty else { return nil }
    var offset = 0
    let hasPairedVideo = data[offset] != 0
    offset += 1
    var resources: [RenditionResource] = []
    for _ in 0..<(hasPairedVideo ? 2 : 1) {
        guard offset + 2 <= data.count else { return nil }
        let mime = MimeDescriptor(kind: data[offset], subtype: data[offset + 1])
        offset += 2
        guard let length = readU32(from: data, offset: &offset),
              offset + Int(length) <= data.count
        else { return nil }
        resources.append(RenditionResource(mime: mime, data: data.subdata(in: offset..<(offset + Int(length)))))
        offset += Int(length)
    }
    return resources
}

@available(iOS 13.0, *)
private func hasReadAccess() -> Bool {
    let status = PHPhotoLibrary.authorizationStatus(for: .readWrite)
    return status == .authorized || status == .limited
}

@available(iOS 13.0, *)
private func hasDeleteAccess() -> Bool {
    let status = PHPhotoLibrary.authorizationStatus(for: .readWrite)
    return status == .authorized
}

@available(iOS 14.0, *)
private func hasAddOnlyAccess() -> Bool {
    let status = PHPhotoLibrary.authorizationStatus(for: .addOnly)
    return status == .authorized
}

@available(iOS 13.0, *)
private func hasAddAccess() -> Bool {
    if #available(iOS 14.0, *) {
        if hasAddOnlyAccess() {
            return true
        }
    }
    let status = PHPhotoLibrary.authorizationStatus(for: .readWrite)
    return status == .authorized
}

private func activePresenterViewController() -> UIViewController? {
    let scenes = UIApplication.shared.connectedScenes.compactMap { $0 as? UIWindowScene }
    let activeScenes = scenes.filter {
        $0.activationState == .foregroundActive || $0.activationState == .foregroundInactive
    }
    let windows = activeScenes.flatMap(\.windows)
    let root = windows.first(where: \.isKeyWindow)?.rootViewController ?? windows.first?.rootViewController
    return topViewController(from: root)
}

private func topViewController(from root: UIViewController?) -> UIViewController? {
    if let navigation = root as? UINavigationController {
        return topViewController(from: navigation.visibleViewController)
    }
    if let tab = root as? UITabBarController {
        return topViewController(from: tab.selectedViewController)
    }
    if let presented = root?.presentedViewController {
        return topViewController(from: presented)
    }
    return root
}

@available(iOS 13.0, *)
private func fetchAsset(id: String) -> PHAsset? {
    let results = PHAsset.fetchAssets(withLocalIdentifiers: [id], options: nil)
    return results.firstObject
}

@available(iOS 13.0, *)
private func fetchAlbum(named name: String) -> PHAssetCollection? {
    let options = PHFetchOptions()
    options.predicate = NSPredicate(format: "title = %@", name)
    let results = PHAssetCollection.fetchAssetCollections(
        with: .album,
        subtype: .any,
        options: options
    )
    return results.firstObject
}

private struct MediaInfo {
    let id: String
    let uri: String
    let fileName: String
    let mimeKind: UInt8
    let mimeSubtype: UInt8
    /// `PHAsset.creationDate` (EXIF). nil for assets without capture
    /// metadata (typical for messenger imports and screenshots that
    /// stripped EXIF).
    let takenAtMs: Int64?
    /// `PHAsset.modificationDate`, falling back to `creationDate` when
    /// PHAsset has no modification date recorded. Always set.
    let modifiedAtMs: Int64
    let width: Int
    let height: Int
    let sizeBytes: UInt64
    /// `PHAsset.duration` in ms, videos only. A cheap PHAsset property —
    /// NOT the ~4ms `assetResources` catalog IO that keeps `fileName` out
    /// of this struct.
    let durationMs: Int64?
}

private struct MimeDescriptor {
    let kind: UInt8
    let subtype: UInt8
}

@available(iOS 13.0, *)
private func buildMediaInfo(_ asset: PHAsset) -> MediaInfo {
    // Cheap PHAsset properties only. `PHAssetResource.assetResources` costs
    // ~4ms of resource-catalog IO PER asset (3.9s for a 1000-asset window),
    // so file name + exact mime are deliberately left empty here and
    // resolved lazily per NEW item via `amboss_media_library_get_file_info`
    // (two-phase listing; the Rust side only asks for items it hasn't
    // imported yet).
    let fileName = ""
    let fallbackMime = asset.mediaType == .video ? "video/*" : "image/*"
    let mimeDescriptor = resolveMimeDescriptor(mimeType: fallbackMime, fileName: fileName)
    // `takenAtMs` carries the EXIF capture date so the domain can route
    // photos into time-bounded circles (vacation grouping etc.) even
    // after later edits. `modifiedAtMs` drives the review-window filter
    // (and matches what the predicate above selects on) so messenger
    // imports and edits still surface.
    let takenAtMs: Int64?
    if let creation = asset.creationDate {
        takenAtMs = Int64(creation.timeIntervalSince1970 * 1000.0)
    } else {
        takenAtMs = nil
    }
    let modifiedDate = asset.modificationDate ?? asset.creationDate
    let modifiedAtMs: Int64
    if let date = modifiedDate {
        modifiedAtMs = Int64(date.timeIntervalSince1970 * 1000.0)
    } else {
        modifiedAtMs = 0
    }
    // `duration` is 0 for stills; only videos report a length, and a
    // non-positive one folds into "unknown" so the tile just keeps its
    // play badge.
    let durationMs: Int64?
    if asset.mediaType == .video, asset.duration > 0 {
        durationMs = Int64(asset.duration * 1000.0)
    } else {
        durationMs = nil
    }
    return MediaInfo(
        id: asset.localIdentifier,
        uri: "ph://\(asset.localIdentifier)",
        fileName: fileName,
        mimeKind: mimeDescriptor.kind,
        mimeSubtype: mimeDescriptor.subtype,
        takenAtMs: takenAtMs,
        modifiedAtMs: modifiedAtMs,
        width: asset.pixelWidth,
        height: asset.pixelHeight,
        sizeBytes: 0,
        durationMs: durationMs
    )
}

private struct MediaLoadError: Error {
    let message: String
    /// The typed failure Rust tells apart, if it is one.
    var code: Int32? = nil

    static let permissionDenied = MediaLoadError(
        message: "Permission denied", code: mediaFailurePermissionDenied)
    static let originalInCloud = MediaLoadError(
        message: "the original is in iCloud, not on this phone", code: mediaFailureOriginalInCloud)

    /// No asset has `id`; the message is the id.
    static func notFound(_ id: String) -> MediaLoadError {
        MediaLoadError(message: id, code: mediaFailureNotFound)
    }
}

/// Reports `error` to Rust: typed when it is one Rust tells apart.
private func mediaFail(_ error: MediaLoadError, _ err: AmbossErr) -> Int32 {
    guard let code = error.code else {
        return ambossFail(error.message, err)
    }
    return ambossFailWith(code, error.message, err)
}

@available(iOS 13.0, *)
private func loadAssetData(_ asset: PHAsset) -> Result<Data, MediaLoadError> {
    guard let resource = primaryResource(for: asset) else {
        return .failure(MediaLoadError(message: "Media resource not available"))
    }
    return loadResourceData(resource)
}

@available(iOS 13.0, *)
private func loadResourceData(
    _ resource: PHAssetResource, networkAllowed: Bool = false, timeoutSeconds: Int = 120
) -> Result<Data, MediaLoadError> {
    let options = PHAssetResourceRequestOptions()
    // By default what is ON the phone, only: an original kept in iCloud
    // ("Optimize iPhone Storage") would be fetched over the internet —
    // which a phone on a peer's hotspot does not have, and the request
    // hung for good. Without network access it fails at once, with a
    // reason. Only `download_original` allows the network.
    options.isNetworkAccessAllowed = networkAllowed
    var data = Data()
    var failure: MediaLoadError?
    let semaphore = DispatchSemaphore(value: 0)
    let request = PHAssetResourceManager.default().requestData(
        for: resource,
        options: options,
        dataReceivedHandler: { chunk in
            data.append(chunk)
        },
        completionHandler: { error in
            if let error = error {
                failure = mediaReadError(error)
            }
            semaphore.signal()
        }
    )
    // A read that neither delivers nor fails holds the library for every
    // other caller; a local original is read in seconds.
    if semaphore.wait(timeout: .now() + .seconds(timeoutSeconds)) == .timedOut {
        PHAssetResourceManager.default().cancelDataRequest(request)
        return .failure(MediaLoadError(message: "reading the original timed out"))
    }
    if let failure = failure {
        return .failure(failure)
    }
    return .success(data)
}

/// Names the one failure a user can act on — the original lives in
/// iCloud, not on this phone — and passes every other one through.
@available(iOS 13.0, *)
private func mediaReadError(_ error: Error) -> MediaLoadError {
    let nsError = error as NSError
    if #available(iOS 14.0, *),
        nsError.domain == PHPhotosErrorDomain,
        nsError.code == PHPhotosError.networkAccessRequired.rawValue
    {
        return .originalInCloud
    }
    return MediaLoadError(message: error.localizedDescription)
}

@available(iOS 13.0, *)
private func primaryResource(for asset: PHAsset) -> PHAssetResource? {
    let resources = PHAssetResource.assetResources(for: asset)
    if asset.mediaType == .video {
        return resources.first(where: { $0.type == .video }) ?? resources.first
    }
    return resources.first(where: { $0.type == .fullSizePhoto || $0.type == .photo })
        ?? resources.first
}

private func mimeTypeForResource(_ resource: PHAssetResource) -> String {
    let uti = resource.uniformTypeIdentifier
    if #available(iOS 14.0, *) {
        return UTType(uti)?.preferredMIMEType ?? uti
    }
    return uti
}

private func resolveMimeDescriptor(mimeType: String, fileName: String) -> MimeDescriptor {
    let normalized = mimeType.trimmingCharacters(in: .whitespacesAndNewlines).lowercased()
    let fromMime = mimeDescriptorFromMime(normalized)
    if let fromMime = fromMime, fromMime.subtype != mimeSubtypeUnknown {
        return fromMime
    }
    let fromExt = mimeDescriptorFromFileName(fileName)
    if let fromMime = fromMime, let fromExt = fromExt, fromMime.kind == fromExt.kind {
        return fromExt.subtype != mimeSubtypeUnknown ? fromExt : fromMime
    }
    return fromMime ?? fromExt ?? MimeDescriptor(kind: mimeKindUnknown, subtype: mimeSubtypeUnknown)
}

private func mimeDescriptorFromMime(_ mimeType: String) -> MimeDescriptor? {
    if mimeType.hasPrefix("image/") {
        return MimeDescriptor(kind: mimeKindImage, subtype: imageSubtypeForMime(mimeType))
    }
    if mimeType.hasPrefix("video/") {
        return MimeDescriptor(kind: mimeKindVideo, subtype: videoSubtypeForMime(mimeType))
    }
    return nil
}

private func imageSubtypeForMime(_ mimeType: String) -> UInt8 {
    switch mimeType {
    case "image/jpeg", "image/jpg":
        return imageTypeJpeg
    case "image/png":
        return imageTypePng
    case "image/heic":
        return imageTypeHeic
    case "image/heif":
        return imageTypeHeif
    case "image/gif":
        return imageTypeGif
    case "image/webp":
        return imageTypeWebp
    case "image/bmp":
        return imageTypeBmp
    case "image/tiff", "image/tif":
        return imageTypeTiff
    default:
        return mimeSubtypeUnknown
    }
}

private func videoSubtypeForMime(_ mimeType: String) -> UInt8 {
    switch mimeType {
    case "video/mp4":
        return videoTypeMp4
    case "video/quicktime":
        return videoTypeQuicktime
    case "video/x-matroska", "video/mkv":
        return videoTypeMkv
    case "video/webm":
        return videoTypeWebm
    case "video/x-msvideo", "video/avi":
        return videoTypeAvi
    case "video/x-m4v", "video/m4v":
        return videoTypeM4v
    default:
        return mimeSubtypeUnknown
    }
}

private func mimeDescriptorFromFileName(_ fileName: String) -> MimeDescriptor? {
    let ext = URL(fileURLWithPath: fileName).pathExtension.lowercased()
    if ext.isEmpty {
        return nil
    }
    switch ext {
    case "jpg", "jpeg":
        return MimeDescriptor(kind: mimeKindImage, subtype: imageTypeJpeg)
    case "png":
        return MimeDescriptor(kind: mimeKindImage, subtype: imageTypePng)
    case "heic":
        return MimeDescriptor(kind: mimeKindImage, subtype: imageTypeHeic)
    case "heif":
        return MimeDescriptor(kind: mimeKindImage, subtype: imageTypeHeif)
    case "gif":
        return MimeDescriptor(kind: mimeKindImage, subtype: imageTypeGif)
    case "webp":
        return MimeDescriptor(kind: mimeKindImage, subtype: imageTypeWebp)
    case "bmp":
        return MimeDescriptor(kind: mimeKindImage, subtype: imageTypeBmp)
    case "tif", "tiff":
        return MimeDescriptor(kind: mimeKindImage, subtype: imageTypeTiff)
    case "mp4":
        return MimeDescriptor(kind: mimeKindVideo, subtype: videoTypeMp4)
    case "mov":
        return MimeDescriptor(kind: mimeKindVideo, subtype: videoTypeQuicktime)
    case "m4v":
        return MimeDescriptor(kind: mimeKindVideo, subtype: videoTypeM4v)
    case "mkv":
        return MimeDescriptor(kind: mimeKindVideo, subtype: videoTypeMkv)
    case "webm":
        return MimeDescriptor(kind: mimeKindVideo, subtype: videoTypeWebm)
    case "avi":
        return MimeDescriptor(kind: mimeKindVideo, subtype: videoTypeAvi)
    default:
        return nil
    }
}

private func isVideoFile(_ fileName: String) -> Bool {
    let lower = fileName.lowercased()
    if #available(iOS 14.0, *) {
        let ext = URL(fileURLWithPath: lower).pathExtension
        if let type = UTType(filenameExtension: ext) {
            return type.conforms(to: .movie)
        }
    }
    return lower.hasSuffix(".mp4") ||
        lower.hasSuffix(".mov") ||
        lower.hasSuffix(".m4v")
}

@available(iOS 13.0, *)
private func describeThumbnailInfo(_ info: [AnyHashable: Any]?) -> String {
    guard let info = info else {
        return "info=nil"
    }
    var parts: [String] = []
    if let error = info[PHImageErrorKey] as? NSError {
        parts.append("error=\(error.localizedDescription)")
    }
    if let cancelled = info[PHImageCancelledKey] as? Bool {
        parts.append("cancelled=\(cancelled)")
    }
    if let inCloud = info[PHImageResultIsInCloudKey] as? Bool {
        parts.append("inCloud=\(inCloud)")
    }
    if let degraded = info[PHImageResultIsDegradedKey] as? Bool {
        parts.append("degraded=\(degraded)")
    }
    if let requestId = info[PHImageResultRequestIDKey] {
        parts.append("requestId=\(requestId)")
    }
    if parts.isEmpty {
        return "info=\(info)"
    }
    return parts.joined(separator: ", ")
}


private func permissionCode(_ status: PHAuthorizationStatus) -> UInt8 {
    switch status {
    case .authorized:
        return 0
    case .limited:
        return 1
    case .denied:
        return 2
    case .notDetermined:
        return 3
    case .restricted:
        return 4
    @unknown default:
        return 2
    }
}

private enum ChangeResult {
    case success
    case failure(MediaLoadError)
}

/// What a failed change means to Rust: a full storage and a refused access
/// typed – no retry helps until the user acts –, any other the call's own
/// error, which may pass.
@available(iOS 13.0, *)
private func changeFailure(_ error: Error?) -> MediaLoadError {
    guard let error = error else {
        return MediaLoadError(message: "Unknown Photos error")
    }
    let message = error.localizedDescription
    if lacksSpace(error) {
        return MediaLoadError(message: message, code: mediaFailureNoSpace)
    }
    if deniesAccess(error) {
        return MediaLoadError(message: message, code: mediaFailurePermissionDenied)
    }
    return MediaLoadError(message: message)
}

/// Whether `error`, or an error under it, says the storage is full.
private func lacksSpace(_ error: Error) -> Bool {
    let error = error as NSError
    let full: Bool
    switch error.domain {
    case PHPhotosErrorDomain:
        if #available(iOS 15.0, *) {
            full = error.code == PHPhotosError.notEnoughSpace.rawValue
        } else {
            full = false
        }
    case NSCocoaErrorDomain:
        full = error.code == CocoaError.fileWriteOutOfSpace.rawValue
    case NSPOSIXErrorDomain:
        full = error.code == Int(ENOSPC) || error.code == Int(EDQUOT)
    default:
        full = false
    }
    guard !full, let underlying = error.userInfo[NSUnderlyingErrorKey] as? NSError else {
        return full
    }
    return lacksSpace(underlying)
}

/// Whether `error` says the app may not change the library: the user
/// denied it, or a restriction (parental controls) forbids it.
private func deniesAccess(_ error: Error) -> Bool {
    let error = error as NSError
    guard #available(iOS 14.0, *), error.domain == PHPhotosErrorDomain else {
        return false
    }
    return [PHPhotosError.accessUserDenied.rawValue, PHPhotosError.accessRestricted.rawValue]
        .contains(error.code)
}

@available(iOS 13.0, *)
private func performChangesSync(_ changes: @escaping () -> Void) -> ChangeResult {
    let semaphore = DispatchSemaphore(value: 0)
    var result: ChangeResult = .success
    PHPhotoLibrary.shared().performChanges(changes) { success, error in
        if !success {
            result = .failure(changeFailure(error))
        }
        semaphore.signal()
    }
    semaphore.wait()
    return result
}

/// `performChangesSync`, retried while Photos reports the change as
/// interrupted (`PHPhotosError.operationInterrupted`, 3301 — "transient";
/// device 2026-10-03: a received photo's save failed with it). Up to three
/// attempts, half a second apart.
private func performChangesRetryingInterrupted(_ changes: @escaping () -> Void) -> ChangeResult {
    var attempt = 0
    while true {
        attempt += 1
        let semaphore = DispatchSemaphore(value: 0)
        var failure: Error?
        var succeeded = false
        PHPhotoLibrary.shared().performChanges(changes) { success, error in
            succeeded = success
            failure = error
            semaphore.signal()
        }
        semaphore.wait()
        if succeeded {
            return .success
        }
        let nsError = failure as NSError?
        // 3301: `PHPhotosError.operationInterrupted` (the enum case needs
        // iOS 15; the raw code reads the same everywhere).
        let interrupted = nsError?.domain == PHPhotosErrorDomain && nsError?.code == 3301
        if !interrupted || attempt >= 3 {
            return .failure(changeFailure(failure))
        }
        NSLog("MediaLibrary: save interrupted (attempt %d), retrying", attempt)
        Thread.sleep(forTimeInterval: 0.5)
    }
}

private func encodeAssets(_ assets: [MediaInfo]) -> Data {
    var data = Data()
    appendU32(UInt32(assets.count), to: &data)
    for asset in assets {
        appendString(asset.id, to: &data)
        appendString(asset.uri, to: &data)
        appendString(asset.fileName, to: &data)
        appendU8(asset.mimeKind, to: &data)
        appendU8(asset.mimeSubtype, to: &data)
        // Wire: u8 presence + i64 value for `taken_at_ms` (always write
        // i64 so the buffer stays fixed-width), then i64 `modified_at_ms`.
        // Decoder lives in `src/media_library.rs`.
        if let taken = asset.takenAtMs {
            appendU8(1, to: &data)
            appendI64(taken, to: &data)
        } else {
            appendU8(0, to: &data)
            appendI64(0, to: &data)
        }
        appendI64(asset.modifiedAtMs, to: &data)
        appendU32(UInt32(asset.width), to: &data)
        appendU32(UInt32(asset.height), to: &data)
        appendU64(asset.sizeBytes, to: &data)
        // Same presence + always-written-i64 shape as takenAtMs.
        if let duration = asset.durationMs {
            appendU8(1, to: &data)
            appendI64(duration, to: &data)
        } else {
            appendU8(0, to: &data)
            appendI64(0, to: &data)
        }
    }
    return data
}

private func encodeDeleteOutcome(
    deleted: [String],
    refused: [(String, UInt8, String)]
) -> Data {
    var data = Data()
    appendU32(UInt32(deleted.count), to: &data)
    for id in deleted {
        appendString(id, to: &data)
    }
    appendU32(UInt32(refused.count), to: &data)
    for (id, kind, detail) in refused {
        appendString(id, to: &data)
        appendU8(kind, to: &data)
        appendString(detail, to: &data)
    }
    return data
}

private func decodeStringList(_ data: Data) -> [String]? {
    var offset = 0
    guard let count = readU32(from: data, offset: &offset) else { return nil }
    var result: [String] = []
    result.reserveCapacity(Int(count))
    for _ in 0..<count {
        guard let value = readString(from: data, offset: &offset) else { return nil }
        result.append(value)
    }
    return result
}

private func appendU32(_ value: UInt32, to data: inout Data) {
    var big = value.bigEndian
    withUnsafeBytes(of: &big) { bytes in
        data.append(contentsOf: bytes)
    }
}

private func appendU8(_ value: UInt8, to data: inout Data) {
    data.append(value)
}

private func appendU64(_ value: UInt64, to data: inout Data) {
    var big = value.bigEndian
    withUnsafeBytes(of: &big) { bytes in
        data.append(contentsOf: bytes)
    }
}

private func appendI64(_ value: Int64, to data: inout Data) {
    var big = value.bigEndian
    withUnsafeBytes(of: &big) { bytes in
        data.append(contentsOf: bytes)
    }
}

private func appendString(_ value: String, to data: inout Data) {
    let bytes = Array(value.utf8)
    appendU32(UInt32(bytes.count), to: &data)
    data.append(contentsOf: bytes)
}

private func readU32(from data: Data, offset: inout Int) -> UInt32? {
    guard offset + 4 <= data.count else { return nil }
    let value = data[offset..<(offset + 4)].withUnsafeBytes { ptr -> UInt32 in
        let raw = ptr.load(as: UInt32.self)
        return UInt32(bigEndian: raw)
    }
    offset += 4
    return value
}

private func readU64(from data: Data, offset: inout Int) -> UInt64? {
    guard offset + 8 <= data.count else { return nil }
    let value = data[offset..<(offset + 8)].withUnsafeBytes { ptr -> UInt64 in
        let raw = ptr.load(as: UInt64.self)
        return UInt64(bigEndian: raw)
    }
    offset += 8
    return value
}

private func readI64(from data: Data, offset: inout Int) -> Int64? {
    guard offset + 8 <= data.count else { return nil }
    let value = data[offset..<(offset + 8)].withUnsafeBytes { ptr -> Int64 in
        let raw = ptr.load(as: Int64.self)
        return Int64(bigEndian: raw)
    }
    offset += 8
    return value
}

private func readString(from data: Data, offset: inout Int) -> String? {
    guard let len = readU32(from: data, offset: &offset) else { return nil }
    let length = Int(len)
    guard offset + length <= data.count else { return nil }
    let slice = data[offset..<(offset + length)]
    offset += length
    return String(bytes: slice, encoding: .utf8)
}
