package ch.smithery.amboss.medialibrary

import android.Manifest
import android.app.Activity
import android.content.ContentResolver
import android.content.ContentUris
import android.content.ContentValues
import android.content.Intent
import android.content.IntentSender
import android.content.pm.PackageManager
import android.graphics.Bitmap
import android.graphics.BitmapFactory
import android.graphics.ImageDecoder
import android.media.MediaCodecList
import android.media.MediaExtractor
import android.media.MediaFormat
import android.os.HandlerThread
import android.media.ThumbnailUtils
import android.net.Uri
import android.os.Build
import android.os.Bundle
import android.os.Environment
import android.provider.MediaStore
import android.provider.Settings
import android.system.ErrnoException
import android.system.OsConstants
import android.util.Size
import androidx.core.app.ActivityCompat
import androidx.core.content.ContextCompat
import androidx.exifinterface.media.ExifInterface
import androidx.media3.common.MediaItem
import androidx.media3.common.MimeTypes
import androidx.media3.transformer.Composition
import androidx.media3.transformer.ExportException
import androidx.media3.transformer.ExportResult
import androidx.media3.transformer.Transformer
import ch.smithery.amboss.AmbossFailure
import ch.smithery.amboss.AmbossJni
import java.io.ByteArrayInputStream
import java.io.ByteArrayOutputStream
import java.io.DataInputStream
import java.io.DataOutputStream
import java.io.File
import java.io.FileNotFoundException
import java.io.IOException
import java.net.URLConnection
import java.util.Locale
import java.util.concurrent.CountDownLatch
import java.util.concurrent.TimeUnit

object MediaLibrary {
    private const val DECODES_HEIC = 0b001
    private const val DECODES_HEVC = 0b010

    private const val PERMISSION_AUTHORIZED = 0
    private const val PERMISSION_LIMITED = 1
    private const val PERMISSION_DENIED = 2
    private const val PERMISSION_NOT_DETERMINED = 3
    private const val PERMISSION_RESTRICTED = 4
    private const val REQUEST_CODE = 9152

    // The preferences file is named by Rust (`stored_names.rs`) and passed
    // to every entry that reads or writes it.
    private const val PREFS_REQUESTED_KEY = "permission_requested"

    // Incremental-listing anchor (mirrors the iOS PHPersistentChangeToken
    // flow): the external-primary MediaStore generation of the last
    // completed listing, the cutoff that listing covered (an OLDER cutoff
    // later means the review window grew backwards — the generation filter
    // cannot resurface old unchanged rows, so that forces one full fetch),
    // the MediaStore version the generation belongs to (version change
    // invalidates all generations), and the last full-fetch stamp.
    private const val PREFS_LAST_GENERATION_KEY = "media_last_generation"
    private const val PREFS_LAST_CUTOFF_MS_KEY = "media_last_cutoff_ms"
    private const val PREFS_LAST_FULL_FETCH_MS_KEY = "media_last_full_fetch_ms"
    private const val PREFS_MEDIA_STORE_VERSION_KEY = "media_store_version"

    /// Ceiling on how long incremental listings may run without a
    /// re-anchoring full fetch. Also the recovery path for rows the
    /// generation anchor cannot see: non-primary volumes (SD cards) count
    /// generations independently of external-primary, so their changes are
    /// only guaranteed to surface via this periodic full fetch.
    private const val FULL_FETCH_INTERVAL_MS = 7L * 24 * 60 * 60 * 1000

    /// The ids one `_ID IN (…)` lookup binds: below SQLite's 999 variables.
    private const val GONE_LOOKUP_BATCH = 500
    private const val REFUSAL_KIND_READ_ONLY = 0
    private const val REFUSAL_KIND_RETRYABLE = 1

    // Wire codes for restoreMedia failures — mirror
    // `TrashRestoreFailureKind` in contract.rs.
    private const val RESTORE_KIND_GONE = 0
    private const val RESTORE_KIND_RETRYABLE = 1
    private const val MIME_KIND_UNKNOWN = 0
    private const val MIME_KIND_IMAGE = 1
    private const val MIME_KIND_VIDEO = 2
    private const val MIME_SUBTYPE_UNKNOWN = 0
    private const val IMAGE_TYPE_JPEG = 1
    private const val IMAGE_TYPE_PNG = 2
    private const val IMAGE_TYPE_HEIC = 3
    private const val IMAGE_TYPE_HEIF = 4
    private const val IMAGE_TYPE_GIF = 5
    private const val IMAGE_TYPE_WEBP = 6
    private const val IMAGE_TYPE_BMP = 7
    private const val IMAGE_TYPE_TIFF = 8
    private const val VIDEO_TYPE_MP4 = 1
    private const val VIDEO_TYPE_QUICKTIME = 2
    private const val VIDEO_TYPE_MKV = 3
    private const val VIDEO_TYPE_WEBM = 4
    private const val VIDEO_TYPE_AVI = 5
    private const val VIDEO_TYPE_M4V = 6

    // The typed failures Rust tells apart (`failure.rs`), thrown as
    // AmbossFailure; every other exception is the call's own error.
    private const val FAILURE_PERMISSION_DENIED = 0
    private const val FAILURE_NOT_FOUND = 1
    private const val FAILURE_READ_FAILED = 3
    private const val FAILURE_NO_SPACE = 4

    private val permissionLatchLock = Any()
    private var permissionLatch: CountDownLatch? = null
    private val trashLatchLock = Any()
    private var trashLatch: CountDownLatch? = null

    @Volatile
    private var trashResultCode: Int = Activity.RESULT_CANCELED

    /// Bridge from the activity's `ActivityResultLauncher<IntentSenderRequest>`
    /// to this module. The activity registers a starter in its `onCreate` that
    /// `launch(...)`es the IntentSender on its launcher; we invoke it via this
    /// callback. Decoupled so [MediaLibrary] can stay activity-agnostic.
    @Volatile
    private var trashRequestStarter: ((IntentSender) -> Unit)? = null

    @JvmStatic
    fun registerTrashRequestStarter(starter: (IntentSender) -> Unit) {
        trashRequestStarter = starter
    }

    @JvmStatic
    fun onTrashResult(resultCode: Int) {
        synchronized(trashLatchLock) {
            trashResultCode = resultCode
            trashLatch?.countDown()
            trashLatch = null
        }
    }

    /**
     * Runs a Rust-facing entry, its failures typed where Rust tells them
     * apart: a refused access (`SecurityException`), a missing file
     * (`FileNotFoundException`), an unreadable request
     * (`IllegalArgumentException`), a full storage (the errno an
     * `IOException` wraps).
     */
    private inline fun <T> typedFailures(entry: () -> T): T {
        try {
            return entry()
        } catch (refused: SecurityException) {
            throw AmbossFailure(FAILURE_PERMISSION_DENIED, refused.message ?: "Permission denied")
        } catch (missing: FileNotFoundException) {
            throw AmbossFailure(FAILURE_NOT_FOUND, missing.message ?: "Media not found")
        } catch (unreadable: IllegalArgumentException) {
            throw AmbossFailure(FAILURE_READ_FAILED, unreadable.message ?: "Invalid request")
        } catch (failed: IOException) {
            if (lacksSpace(failed)) {
                throw AmbossFailure(FAILURE_NO_SPACE, failed.message ?: "No space left on device")
            }
            throw failed
        }
    }

    /** Whether `error`, or one of its causes, says the storage is full. */
    private fun lacksSpace(error: Throwable): Boolean =
        generateSequence(error) { it.cause }.any { cause ->
            cause is ErrnoException && (cause.errno == OsConstants.ENOSPC || cause.errno == OsConstants.EDQUOT)
        }

    private data class MimeDescriptor(
        val kind: Int,
        val subtype: Int,
    )

    private data class MediaInfo(
        val id: String,
        val uri: String,
        val fileName: String,
        val mimeKind: Int,
        val mimeSubtype: Int,
        /// EXIF / `MediaStore.DATE_TAKEN`; null when the MediaStore row has
        /// no capture metadata (typical for messenger-saved photos and
        /// screenshots without EXIF).
        val takenAtMs: Long?,
        /// `MediaStore.DATE_MODIFIED * 1000`. Always set.
        val modifiedAtMs: Long,
        val width: Int,
        val height: Int,
        val sizeBytes: Long,
        /// `MediaStore.MediaColumns.DURATION`, already in ms. Null for
        /// stills, and on API < 29 where the column is not projected at
        /// all (see `queryMediaStore`).
        val durationMs: Long?,
    )

    @JvmStatic
    fun listMediaSince(prefsName: String, cutoffEpochMs: Long): ByteArray {
        return typedFailures {
            val context = AmbossJni.context()
            val resolver = context.contentResolver

            // Incremental path first: the DATE_MODIFIED window scan touches
            // every row in the window on every listing. With a persisted
            // generation anchor MediaStore hands us just the rows whose
            // GENERATION_MODIFIED advanced since the last listing — cost
            // proportional to the day's changes, not to the window. Generation
            // also bumps on trash/restore transitions, which DATE_MODIFIED may
            // not reflect — recovered photos surface immediately here.
            if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.R) {
                val incremental = listIncrementalSince(context, resolver, prefsName, cutoffEpochMs)
                if (incremental != null) {
                    return encodeAssets(incremental)
                }
            }

            // Full fetch: first run, anchor invalid/expired, window grew, or
            // pre-API-30. Anchor the generation BEFORE fetching so changes
            // landing mid-fetch are re-listed next time (at-least-once; the
            // domain dedupes by platform id).
            val anchor = if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.R) {
                currentGenerationAnchor(context)
            } else {
                null
            }
            val photos = queryMediaStore(
                resolver,
                selection = windowSelection(),
                selectionArgs = windowSelectionArgs(cutoffEpochMs),
            )
            if (anchor != null) {
                persistGenerationAnchor(context, prefsName, anchor, cutoffEpochMs)
                persistFullFetchStamp(context, prefsName)
            }
            return encodeAssets(photos)
        }
    }

    /**
     * The listing and which of the ids the app named are gone – one
     * answer, the assets as [listMediaSince]'s, then the gone ids
     * (`decode_media_changes` in `src/media_library.rs`).
     */
    @JvmStatic
    fun listMediaChangesSince(prefsName: String, cutoffEpochMs: Long, encodedKnown: ByteArray): ByteArray {
        return typedFailures {
            val known = decodeStringList(encodedKnown)
            val assets = listMediaSince(prefsName, cutoffEpochMs)
            val gone = goneIds(AmbossJni.context().contentResolver, known)
            val buffer = ByteArrayOutputStream()
            buffer.write(assets)
            DataOutputStream(buffer).use { out ->
                out.writeInt(gone.size)
                for (id in gone) {
                    out.writeString(id)
                }
            }
            buffer.toByteArray()
        }
    }

    /**
     * Of `known`, the ids MediaStore no longer has a row for: deleted, in
     * the system trash (a default query leaves trashed rows out, API 30+),
     * or – partial access, Android 14 – no longer among the ones the user
     * shares; an id no row can have is gone too. The generation anchor
     * names no deletion (a deleted row is gone, a trashed one is filtered),
     * so each id is looked up, `_ID IN (…)` in batches: the cost grows with
     * `known`, not with the gallery.
     */
    private fun goneIds(resolver: ContentResolver, known: List<String>): List<String> {
        val present = mutableSetOf<String>()
        known.filter { it.toLongOrNull() != null }
            .chunked(GONE_LOOKUP_BATCH)
            .forEach { batch ->
                resolver.query(
                    MediaStore.Files.getContentUri("external"),
                    arrayOf(MediaStore.MediaColumns._ID),
                    "${MediaStore.MediaColumns._ID} IN (${batch.joinToString(",") { "?" }})",
                    batch.toTypedArray(),
                    null,
                )?.use { cursor ->
                    val idIndex = cursor.getColumnIndexOrThrow(MediaStore.MediaColumns._ID)
                    while (cursor.moveToNext()) {
                        present.add(cursor.getLong(idIndex).toString())
                    }
                }
            }
        return known.filter { it !in present }
    }

    // We filter and sort by `date_modified` so messenger-saved photos
    // (often missing `date_taken`) and freshly edited photos surface
    // in the review window. Capture time (`date_taken`) is reported
    // separately so the domain can use it for circle-window matching
    // (vacation grouping etc.) — see MediaAsset.taken_at_ms.
    // The cutoff compares in SECONDS on the bare column: selection args
    // always bind as TEXT, and SQLite coerces them to numbers only next
    // to a column with INTEGER affinity. An expression like
    // `date_modified*1000` has no affinity, so its comparison would be
    // INTEGER-vs-TEXT — always false, matching zero rows.
    private fun windowSelection(): String =
        "(${MediaStore.Files.FileColumns.MEDIA_TYPE}=? OR ${MediaStore.Files.FileColumns.MEDIA_TYPE}=?) AND ${MediaStore.MediaColumns.DATE_MODIFIED} >= ?"

    private fun windowSelectionArgs(cutoffEpochMs: Long): Array<String> = arrayOf(
        MediaStore.Files.FileColumns.MEDIA_TYPE_IMAGE.toString(),
        MediaStore.Files.FileColumns.MEDIA_TYPE_VIDEO.toString(),
        (cutoffEpochMs / 1000).toString(),
    )

    private data class GenerationAnchor(
        val generation: Long,
        val mediaStoreVersion: String,
    )

    @android.annotation.TargetApi(Build.VERSION_CODES.R)
    private fun currentGenerationAnchor(context: android.content.Context): GenerationAnchor? {
        return try {
            GenerationAnchor(
                generation = MediaStore.getGeneration(
                    context,
                    MediaStore.VOLUME_EXTERNAL_PRIMARY,
                ),
                mediaStoreVersion = MediaStore.getVersion(context),
            )
        } catch (_: IllegalArgumentException) {
            // Volume not mounted — no anchor, next listing stays full.
            null
        }
    }

    private fun persistGenerationAnchor(
        context: android.content.Context,
        prefsName: String,
        anchor: GenerationAnchor,
        cutoffEpochMs: Long,
    ) {
        context.getSharedPreferences(prefsName, Activity.MODE_PRIVATE)
            .edit()
            .putLong(PREFS_LAST_GENERATION_KEY, anchor.generation)
            .putString(PREFS_MEDIA_STORE_VERSION_KEY, anchor.mediaStoreVersion)
            .putLong(PREFS_LAST_CUTOFF_MS_KEY, cutoffEpochMs)
            .apply()
    }

    private fun persistFullFetchStamp(context: android.content.Context, prefsName: String) {
        context.getSharedPreferences(prefsName, Activity.MODE_PRIVATE)
            .edit()
            .putLong(PREFS_LAST_FULL_FETCH_MS_KEY, System.currentTimeMillis())
            .apply()
    }

    /// Incremental half of the listing: returns the in-window rows whose
    /// generation advanced since the persisted anchor, or `null` when a
    /// full fetch is required (no/invalid anchor, MediaStore version
    /// changed, generation reset by a volume remount, window start moved
    /// older than the anchored one, or re-anchor interval elapsed).
    /// Anchored on VOLUME_EXTERNAL_PRIMARY only; non-primary volumes are
    /// covered by the periodic full fetch (see FULL_FETCH_INTERVAL_MS).
    @android.annotation.TargetApi(Build.VERSION_CODES.R)
    private fun listIncrementalSince(
        context: android.content.Context,
        resolver: ContentResolver,
        prefsName: String,
        cutoffEpochMs: Long,
    ): List<MediaInfo>? {
        val prefs = context.getSharedPreferences(prefsName, Activity.MODE_PRIVATE)
        if (!prefs.contains(PREFS_LAST_GENERATION_KEY)) {
            return null
        }
        val lastGeneration = prefs.getLong(PREFS_LAST_GENERATION_KEY, 0)
        if (prefs.getLong(PREFS_LAST_CUTOFF_MS_KEY, Long.MAX_VALUE) > cutoffEpochMs) {
            return null
        }
        val lastFullFetchMs = prefs.getLong(PREFS_LAST_FULL_FETCH_MS_KEY, 0)
        if (System.currentTimeMillis() - lastFullFetchMs >= FULL_FETCH_INTERVAL_MS) {
            return null
        }
        val anchor = currentGenerationAnchor(context) ?: return null
        if (anchor.mediaStoreVersion != prefs.getString(PREFS_MEDIA_STORE_VERSION_KEY, null)) {
            return null
        }
        if (anchor.generation < lastGeneration) {
            return null
        }
        // New anchor read BEFORE querying: rows landing while we process
        // are covered by the next listing (at-least-once).
        val photos = queryMediaStore(
            resolver,
            selection =
                "${windowSelection()} AND ${MediaStore.MediaColumns.GENERATION_MODIFIED} > ?",
            selectionArgs = windowSelectionArgs(cutoffEpochMs) + lastGeneration.toString(),
        )
        persistGenerationAnchor(context, prefsName, anchor, cutoffEpochMs)
        return photos
    }

    private fun queryMediaStore(
        resolver: ContentResolver,
        selection: String,
        selectionArgs: Array<String>,
    ): List<MediaInfo> {
        val uri = MediaStore.Files.getContentUri("external")
        val sortOrder = "${MediaStore.MediaColumns.DATE_MODIFIED} DESC"
        // DURATION landed on MediaColumns in API 29. Projecting it on an
        // older device risks an "unknown column" IllegalArgumentException
        // that would break the WHOLE listing, so pre-29 simply reports no
        // duration (the video tile keeps its play badge, without a time).
        val projection = buildList {
            add(MediaStore.MediaColumns._ID)
            add(MediaStore.MediaColumns.DISPLAY_NAME)
            add(MediaStore.MediaColumns.MIME_TYPE)
            add(MediaStore.MediaColumns.DATE_TAKEN)
            add(MediaStore.MediaColumns.DATE_MODIFIED)
            add(MediaStore.MediaColumns.WIDTH)
            add(MediaStore.MediaColumns.HEIGHT)
            add(MediaStore.MediaColumns.SIZE)
            add(MediaStore.Files.FileColumns.MEDIA_TYPE)
            if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.Q) {
                add(MediaStore.MediaColumns.DURATION)
            }
        }.toTypedArray()
        val cursor = if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.O) {
            val args = Bundle().apply {
                putString(ContentResolver.QUERY_ARG_SQL_SORT_ORDER, sortOrder)
                putString(ContentResolver.QUERY_ARG_SQL_SELECTION, selection)
                putStringArray(ContentResolver.QUERY_ARG_SQL_SELECTION_ARGS, selectionArgs)
            }
            resolver.query(uri, projection, args, null)
        } else {
            resolver.query(uri, projection, selection, selectionArgs, sortOrder)
        }

        val photos = mutableListOf<MediaInfo>()
        cursor?.use {
            val idIndex = it.getColumnIndexOrThrow(MediaStore.MediaColumns._ID)
            val nameIndex = it.getColumnIndexOrThrow(MediaStore.MediaColumns.DISPLAY_NAME)
            val mimeIndex = it.getColumnIndexOrThrow(MediaStore.MediaColumns.MIME_TYPE)
            val dateTakenIndex = it.getColumnIndexOrThrow(MediaStore.MediaColumns.DATE_TAKEN)
            val dateModifiedIndex =
                it.getColumnIndexOrThrow(MediaStore.MediaColumns.DATE_MODIFIED)
            val widthIndex = it.getColumnIndexOrThrow(MediaStore.MediaColumns.WIDTH)
            val heightIndex = it.getColumnIndexOrThrow(MediaStore.MediaColumns.HEIGHT)
            val sizeIndex = it.getColumnIndexOrThrow(MediaStore.MediaColumns.SIZE)
            val mediaTypeIndex = it.getColumnIndexOrThrow(MediaStore.Files.FileColumns.MEDIA_TYPE)
            // -1 when the column was not projected (API < 29).
            val durationIndex = it.getColumnIndex(MediaStore.MediaColumns.DURATION)
            while (it.moveToNext()) {
                val id = it.getLong(idIndex)
                val contentUri = ContentUris.withAppendedId(uri, id)
                val fileName = it.getString(nameIndex) ?: ""
                val mediaType = it.getInt(mediaTypeIndex)
                val fallbackMime = when (mediaType) {
                    MediaStore.Files.FileColumns.MEDIA_TYPE_VIDEO -> "video/*"
                    MediaStore.Files.FileColumns.MEDIA_TYPE_IMAGE -> "image/*"
                    else -> "*/*"
                }
                val mimeType = it.getString(mimeIndex) ?: fallbackMime
                val mimeDescriptor = resolveMimeDescriptor(mimeType, fileName)
                // DATE_TAKEN is already in ms; null/0 means MediaStore has no
                // capture metadata for this row. Treat 0 as null too — the
                // column is reported as 0 (not NULL) when EXIF was missing.
                val takenAtMs = if (it.isNull(dateTakenIndex)) {
                    null
                } else {
                    val raw = it.getLong(dateTakenIndex)
                    if (raw == 0L) null else raw
                }
                val modifiedAtMs = it.getLong(dateModifiedIndex) * 1000
                val width = it.getInt(widthIndex)
                val height = it.getInt(heightIndex)
                val sizeBytes = it.getLong(sizeIndex)
                // MediaStore reports 0 (not NULL) for stills, so 0 folds
                // into "no duration" — a zero-length video is not worth
                // distinguishing from a photo here.
                val durationMs = if (durationIndex < 0 || it.isNull(durationIndex)) {
                    null
                } else {
                    it.getLong(durationIndex).takeIf { value -> value > 0 }
                }
                photos.add(
                    MediaInfo(
                        id = id.toString(),
                        uri = contentUri.toString(),
                        fileName = fileName,
                        mimeKind = mimeDescriptor.kind,
                        mimeSubtype = mimeDescriptor.subtype,
                        takenAtMs = takenAtMs,
                        modifiedAtMs = modifiedAtMs,
                        width = width,
                        height = height,
                        sizeBytes = sizeBytes,
                        durationMs = durationMs,
                    ),
                )
            }
        }

        return photos
    }

    // True when MediaStore supports the system trash (API 30+): deletions
    // land there and the user can restore them. Older APIs delete
    // permanently — the app then only offers circle recovery.
    @JvmStatic
    fun hasOsTrash(): Boolean = Build.VERSION.SDK_INT >= Build.VERSION_CODES.R

    // In-app untrash needs the same API level that introduced the system
    // trash (MediaStore.createTrashRequest, API 30+) — separate capability
    // from [hasOsTrash] because the two can diverge on other platforms
    // (iOS: trash yes, restore API no).
    @JvmStatic
    fun supportsInAppTrashRestore(): Boolean = Build.VERSION.SDK_INT >= Build.VERSION_CODES.R

    @JvmStatic
    fun permissionStatus(prefsName: String): Int {
        return typedFailures {
            val context = AmbossJni.context()
            val fullReadPermissions = readPermissionNames()
            if (fullReadPermissions.isEmpty()) {
                return PERMISSION_RESTRICTED
            }
            val grantedCount = fullReadPermissions.count { permission ->
                ContextCompat.checkSelfPermission(
                    context,
                    permission,
                ) == PackageManager.PERMISSION_GRANTED
            }
            if (grantedCount == fullReadPermissions.size) {
                return PERMISSION_AUTHORIZED
            }
            val hasUserSelectedAccess = hasUserSelectedVisualMediaPermission(context)
            if (grantedCount > 0 || hasUserSelectedAccess) {
                return PERMISSION_LIMITED
            }
            val prefs = context.getSharedPreferences(prefsName, Activity.MODE_PRIVATE)
            val requested = prefs.getBoolean(PREFS_REQUESTED_KEY, false)
            return if (requested) {
                PERMISSION_DENIED
            } else {
                PERMISSION_NOT_DETERMINED
            }
        }
    }

    @JvmStatic
    fun requestPermission(prefsName: String): Int {
        return typedFailures {
            val current = permissionStatus(prefsName)
            if (current == PERMISSION_AUTHORIZED) {
                return current
            }
            return requestMissingPermissions(prefsName)
        }
    }

    @JvmStatic
    fun requestAdditionalAccess(prefsName: String) {
        typedFailures {
            val current = permissionStatus(prefsName)
            if (current == PERMISSION_AUTHORIZED) {
                return
            }
            if (supportsLimitedVisualMediaSelection() && current == PERMISSION_LIMITED) {
                requestPermissions(prefsName, requestPermissionNames(), onlyMissing = false)
                return
            }
            requestMissingPermissions(prefsName)
        }
    }

    private fun requestMissingPermissions(prefsName: String): Int {
        return requestPermissions(prefsName, requestPermissionNames(), onlyMissing = true)
    }

    private fun requestPermissions(
        prefsName: String,
        permissions: List<String>,
        onlyMissing: Boolean,
    ): Int {
        val context = AmbossJni.context()
        // The screen the user sees now: one held from onCreate is dead after a
        // rotation or a theme change, and its dialog would never show.
        val activity = AmbossJni.activity() ?: return PERMISSION_RESTRICTED
        if (permissions.isEmpty()) {
            return PERMISSION_RESTRICTED
        }
        val permissionsToRequest = if (onlyMissing) {
            permissions.filter { permission ->
                ContextCompat.checkSelfPermission(
                    context,
                    permission,
                ) != PackageManager.PERMISSION_GRANTED
            }
        } else {
            permissions
        }
        if (permissionsToRequest.isEmpty()) {
            return permissionStatus(prefsName)
        }
        context.getSharedPreferences(prefsName, Activity.MODE_PRIVATE)
            .edit()
            .putBoolean(PREFS_REQUESTED_KEY, true)
            .apply()
        val latch = CountDownLatch(1)
        synchronized(permissionLatchLock) {
            permissionLatch = latch
        }
        activity.runOnUiThread {
            ActivityCompat.requestPermissions(
                activity,
                permissionsToRequest.toTypedArray(),
                REQUEST_CODE,
            )
        }
        latch.await(10, TimeUnit.SECONDS)
        return permissionStatus(prefsName)
    }

    @JvmStatic
    fun openSettings() {
        typedFailures {
            val context = AmbossJni.context()
            val intent = Intent(
                Settings.ACTION_APPLICATION_DETAILS_SETTINGS,
                Uri.fromParts("package", context.packageName, null),
            ).apply {
                addFlags(Intent.FLAG_ACTIVITY_NEW_TASK)
            }
            context.startActivity(intent)
        }
    }

    @JvmStatic
    fun onRequestPermissionsResult(
        requestCode: Int,
        permissions: Array<out String>,
        grantResults: IntArray,
    ): Boolean {
        if (requestCode != REQUEST_CODE) {
            return false
        }
        synchronized(permissionLatchLock) {
            permissionLatch?.countDown()
            permissionLatch = null
        }
        return true
    }

    /**
     * The MediaStore content URI for [id], as UTF-8 bytes — a handle
     * ExoPlayer opens through the ContentResolver, so the video streams
     * out of the gallery and is never copied into app storage.
     *
     * Rebuilt from the id rather than read from a stored URI: a recovered
     * tombstone carries no URI. No IO happens here; a caller that cannot
     * actually read the asset finds out when the player opens it.
     */
    @JvmStatic
    fun getPlayableUri(id: String): ByteArray {
        return typedFailures {
            val contentUri = ContentUris.withAppendedId(
                MediaStore.Files.getContentUri("external"),
                parseId(id),
            )
            return contentUri.toString().toByteArray(Charsets.UTF_8)
        }
    }

    @JvmStatic
    fun getMediaData(id: String): ByteArray {
        return typedFailures {
            val context = AmbossJni.context()
            val resolver = context.contentResolver
            val contentUri = ContentUris.withAppendedId(
                MediaStore.Files.getContentUri("external"),
                parseId(id),
            )
            resolver.openInputStream(contentUri)?.use { stream ->
                return stream.readBytes()
            }
            throw IllegalStateException("Unable to open media $id")
        }
    }

    /**
     * What this phone can show, as the rendition wire's bits (bit 0 HEIC,
     * bit 1 HEVC, bit 2 Live Photo — never on Android). HEIF decoding
     * arrived in API 28; HEVC depends on the device's codecs.
     */
    @JvmStatic
    fun decodeCapabilities(): Int {
        return typedFailures {
            val heic = if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.P) DECODES_HEIC else 0
            val hevc = if (hasHevcDecoder()) DECODES_HEVC else 0
            return heic or hevc
        }
    }

    private fun hasHevcDecoder(): Boolean =
        MediaCodecList(MediaCodecList.REGULAR_CODECS).codecInfos.any { codec ->
            !codec.isEncoder && codec.supportedTypes.any { it.equals("video/hevc", ignoreCase = true) }
        }

    /**
     * The bytes to serve for [id] to a receiver with the [receiver]
     * capability bits: the original, converted where the receiver cannot
     * decode it — a HEIC/HEIF still into JPEG (EXIF kept), an HEVC video
     * into H.264. Android has no Live Photos, so one file only.
     */
    @JvmStatic
    fun getMediaRendition(id: String, receiver: Int): ByteArray {
        return typedFailures {
            val data = getMediaData(id)
            val mime = sniffMimeType(data)
            val primary = when {
                (mime == "image/heic" || mime == "image/heif") && receiver and DECODES_HEIC == 0 ->
                    RenditionResource(resolveMimeDescriptor("image/jpeg", ""), jpegFromHeif(data))
                mime != null && mime.startsWith("video/") && receiver and DECODES_HEVC == 0 &&
                    isHevcVideo(id) ->
                    RenditionResource(resolveMimeDescriptor("video/mp4", ""), h264FromVideo(id))
                else -> RenditionResource(resolveMimeDescriptor(mime ?: "", ""), data)
            }
            return encodeRendition(listOf(primary))
        }
    }

    private val EXIF_TAGS_KEPT = listOf(
        ExifInterface.TAG_DATETIME,
        ExifInterface.TAG_DATETIME_ORIGINAL,
        ExifInterface.TAG_DATETIME_DIGITIZED,
        ExifInterface.TAG_OFFSET_TIME,
        ExifInterface.TAG_OFFSET_TIME_ORIGINAL,
        ExifInterface.TAG_MAKE,
        ExifInterface.TAG_MODEL,
        ExifInterface.TAG_GPS_LATITUDE,
        ExifInterface.TAG_GPS_LATITUDE_REF,
        ExifInterface.TAG_GPS_LONGITUDE,
        ExifInterface.TAG_GPS_LONGITUDE_REF,
        ExifInterface.TAG_GPS_ALTITUDE,
        ExifInterface.TAG_GPS_ALTITUDE_REF,
        ExifInterface.TAG_GPS_TIMESTAMP,
        ExifInterface.TAG_GPS_DATESTAMP,
    )

    /**
     * HEIC/HEIF → JPEG. The decoder applies the orientation, so the JPEG
     * is written upright and tagged normal; date, camera and GPS travel.
     * A phone that shoots HEIC is API 28+; below it there is no decoder.
     */
    private fun jpegFromHeif(data: ByteArray): ByteArray {
        if (Build.VERSION.SDK_INT < Build.VERSION_CODES.P) {
            throw IllegalStateException("this phone cannot decode HEIC")
        }
        val bitmap = ImageDecoder.decodeBitmap(
            ImageDecoder.createSource(java.nio.ByteBuffer.wrap(data)),
        )
        val context = AmbossJni.context()
        val file = File.createTempFile("rendition", ".jpg", context.cacheDir)
        try {
            file.outputStream().use { out ->
                bitmap.compress(Bitmap.CompressFormat.JPEG, 92, out)
            }
            bitmap.recycle()
            val source = ExifInterface(ByteArrayInputStream(data))
            val target = ExifInterface(file.absolutePath)
            EXIF_TAGS_KEPT.forEach { tag ->
                source.getAttribute(tag)?.let { target.setAttribute(tag, it) }
            }
            target.setAttribute(
                ExifInterface.TAG_ORIENTATION,
                ExifInterface.ORIENTATION_NORMAL.toString(),
            )
            target.saveAttributes()
            return file.readBytes()
        } finally {
            file.delete()
        }
    }

    private fun isHevcVideo(id: String): Boolean {
        val extractor = MediaExtractor()
        return try {
            extractor.setDataSource(AmbossJni.context(), mediaUri(id), null)
            (0 until extractor.trackCount).any { index ->
                extractor.getTrackFormat(index).getString(MediaFormat.KEY_MIME)
                    .equals(MimeTypes.VIDEO_H265, ignoreCase = true)
            }
        } finally {
            extractor.release()
        }
    }

    /**
     * HEVC → H.264 with Media3 Transformer. It runs on its own looper
     * thread; this call (an effect, outside the model locks) waits, bounded
     * — a long clip takes a while, a stuck one must not hold the serve.
     */
    private fun h264FromVideo(id: String): ByteArray {
        val context = AmbossJni.context()
        val output = File.createTempFile("rendition", ".mp4", context.cacheDir)
        val thread = HandlerThread("rendition-transformer").apply { start() }
        val done = CountDownLatch(1)
        var failure: Exception? = null
        try {
            android.os.Handler(thread.looper).post {
                Transformer.Builder(context)
                    .setLooper(thread.looper)
                    .setVideoMimeType(MimeTypes.VIDEO_H264)
                    .addListener(object : Transformer.Listener {
                        override fun onCompleted(composition: Composition, result: ExportResult) {
                            done.countDown()
                        }

                        override fun onError(
                            composition: Composition,
                            result: ExportResult,
                            exception: ExportException,
                        ) {
                            failure = exception
                            done.countDown()
                        }
                    })
                    .build()
                    .start(MediaItem.fromUri(mediaUri(id)), output.absolutePath)
            }
            if (!done.await(600, TimeUnit.SECONDS)) {
                throw IllegalStateException("converting the video timed out")
            }
            failure?.let { throw IllegalStateException("converting the video failed: ${it.message}") }
            return output.readBytes()
        } finally {
            thread.quitSafely()
            output.delete()
        }
    }

    private fun mediaUri(id: String): Uri = ContentUris.withAppendedId(
        MediaStore.Files.getContentUri("external"),
        parseId(id),
    )

    /** Android has no Live Photos: the primary file alone is saved. */
    @JvmStatic
    fun saveMediaRendition(
        prefsName: String,
        fileName: String,
        payload: ByteArray,
        album: String?,
    ): ByteArray {
        return typedFailures {
            val primary = decodeRendition(payload).firstOrNull()
                ?: throw IllegalArgumentException("empty rendition")
            return saveMedia(prefsName, fileName, primary.data, album)
        }
    }

    private class RenditionResource(val mime: MimeDescriptor, val data: ByteArray)

    // [has_paired_video u8] then each resource
    // [mime_kind u8][mime_subtype u8][len u32][bytes] — the rendition wire
    // in `src/media_library.rs`.
    private fun encodeRendition(resources: List<RenditionResource>): ByteArray {
        val buffer = ByteArrayOutputStream()
        DataOutputStream(buffer).use { out ->
            out.writeByte(if (resources.size > 1) 1 else 0)
            resources.take(2).forEach { resource ->
                out.writeByte(resource.mime.kind)
                out.writeByte(resource.mime.subtype)
                out.writeInt(resource.data.size)
                out.write(resource.data)
            }
        }
        return buffer.toByteArray()
    }

    private fun decodeRendition(payload: ByteArray): List<RenditionResource> {
        DataInputStream(ByteArrayInputStream(payload)).use { input ->
            val count = if (input.readUnsignedByte() != 0) 2 else 1
            return (0 until count).map {
                val kind = input.readUnsignedByte()
                val subtype = input.readUnsignedByte()
                val data = ByteArray(input.readInt())
                input.readFully(data)
                RenditionResource(MimeDescriptor(kind, subtype), data)
            }
        }
    }

    @JvmStatic
    fun getMediaThumbnail(id: String, width: Int, height: Int): ByteArray {
        return typedFailures {
            val context = AmbossJni.context()
            val resolver = context.contentResolver
            val contentUri = ContentUris.withAppendedId(
                MediaStore.Files.getContentUri("external"),
                parseId(id),
            )
            val targetWidth = width.coerceAtLeast(1)
            val targetHeight = height.coerceAtLeast(1)
            val bitmap = if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.Q) {
                resolver.loadThumbnail(contentUri, Size(targetWidth, targetHeight), null)
            } else {
                val isVideo = resolveMediaType(resolver, contentUri) ==
                    MediaStore.Files.FileColumns.MEDIA_TYPE_VIDEO
                val thumb = if (isVideo) {
                    MediaStore.Video.Thumbnails.getThumbnail(
                        resolver,
                        parseId(id),
                        MediaStore.Video.Thumbnails.MINI_KIND,
                        null,
                    )
                } else {
                    MediaStore.Images.Thumbnails.getThumbnail(
                        resolver,
                        parseId(id),
                        MediaStore.Images.Thumbnails.MINI_KIND,
                        null,
                    )
                } ?: throw IllegalStateException("Thumbnail not available for $id")
                ThumbnailUtils.extractThumbnail(thumb, targetWidth, targetHeight)
            }
            return compressBitmap(bitmap)
        }
    }

    @JvmStatic
    fun deleteMedia(prefsName: String, encodedIds: ByteArray): ByteArray {
        return typedFailures {
            val ids = decodeStringList(encodedIds)
            val context = AmbossJni.context()
            val resolver = context.contentResolver
            val baseUri = MediaStore.Files.getContentUri("external")

            // Partition out unparseable ids up front; the rest go to either the
            // system-trash flow (API 30+) or the legacy permanent delete.
            val deleted = mutableListOf<String>()
            val refused = mutableListOf<Triple<String, Int, String>>()
            val parseable = mutableListOf<Pair<String, Uri>>()
            for (id in ids) {
                val parsed = id.toLongOrNull()
                if (parsed == null) {
                    refused.add(Triple(id, REFUSAL_KIND_READ_ONLY, "Invalid media id"))
                } else {
                    parseable.add(id to ContentUris.withAppendedId(baseUri, parsed))
                }
            }

            if (parseable.isNotEmpty()) {
                if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.R) {
                    // API 30+: route through the system Trash. The user gets a
                    // single "Move N items to trash?" dialog. Trashed items are
                    // recoverable for ~30 days from Files / Photos apps —
                    // matches iOS's Recently Deleted semantics.
                    val trashed = sendToSystemTrash(resolver, parseable.map { it.second })
                    if (trashed) {
                        deleted.addAll(parseable.map { it.first })
                    } else {
                        parseable.forEach {
                            refused.add(
                                Triple(
                                    it.first,
                                    REFUSAL_KIND_RETRYABLE,
                                    "User dismissed the move-to-trash confirmation",
                                ),
                            )
                        }
                    }
                } else {
                    // API < 30: no system trash — deletes go straight through
                    // MediaStore (permanent!), guarded by WRITE_EXTERNAL_STORAGE:
                    // one system grant dialog, once ever, then batches delete
                    // silently. The manifest's requestLegacyExternalStorage keeps
                    // API 29 out of scoped storage so the direct delete works
                    // there too; where scoped storage still bites (API 29 edge
                    // cases), the per-photo consent fallback in [deleteLegacy]
                    // asks via RecoverableSecurityException.
                    if (!hasWriteStoragePermission(context)) {
                        requestPermissions(
                            prefsName,
                            listOf(Manifest.permission.WRITE_EXTERNAL_STORAGE),
                            onlyMissing = true,
                        )
                    }
                    if (!hasWriteStoragePermission(context)) {
                        parseable.forEach {
                            refused.add(
                                Triple(
                                    it.first,
                                    REFUSAL_KIND_RETRYABLE,
                                    "Storage write permission denied",
                                ),
                            )
                        }
                    } else {
                        for ((id, contentUri) in parseable) {
                            deleteLegacy(resolver, id, contentUri, deleted, refused)
                        }
                    }
                }
            }

            return encodeDeleteOutcome(deleted, refused)
        }
    }

    @android.annotation.TargetApi(Build.VERSION_CODES.R)
    private fun sendToSystemTrash(resolver: ContentResolver, uris: List<Uri>): Boolean {
        val pendingIntent = MediaStore.createTrashRequest(resolver, uris, true)
        return launchIntentSenderAndAwait(pendingIntent.intentSender)
    }

    /// Launches [intentSender] through the activity-registered launcher and
    /// blocks until its result lands (30 s cap). Shared by the API 30+
    /// trash request and the API 29 recoverable-delete consent — both are
    /// system consent dialogs answering with an activity result.
    private fun launchIntentSenderAndAwait(intentSender: IntentSender): Boolean {
        val starter = trashRequestStarter
            ?: throw IllegalStateException(
                "Trash request launcher not registered. " +
                    "Activity must call MediaLibrary.registerTrashRequestStarter in onCreate.",
            )
        val latch = CountDownLatch(1)
        synchronized(trashLatchLock) {
            trashLatch = latch
            trashResultCode = Activity.RESULT_CANCELED
        }
        starter(intentSender)
        latch.await(30, TimeUnit.SECONDS)
        val finalCode = synchronized(trashLatchLock) {
            val code = trashResultCode
            trashLatch = null
            code
        }
        return finalCode == Activity.RESULT_OK
    }

    /// Direct MediaStore delete for devices without the system trash
    /// (API < 30). On API 29 deleting media the app doesn't own can throw
    /// [android.app.RecoverableSecurityException] when scoped storage is
    /// active despite the legacy opt-out — its embedded IntentSender is the
    /// system's per-photo "allow delete?" consent; granted → retry once.
    private fun deleteLegacy(
        resolver: ContentResolver,
        id: String,
        contentUri: Uri,
        deleted: MutableList<String>,
        refused: MutableList<Triple<String, Int, String>>,
    ) {
        try {
            if (resolver.delete(contentUri, null, null) > 0) {
                deleted.add(id)
            } else {
                refused.add(Triple(id, REFUSAL_KIND_READ_ONLY, "Media not found"))
            }
        } catch (security: SecurityException) {
            val recoverable = if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.Q) {
                security as? android.app.RecoverableSecurityException
            } else {
                null
            }
            if (recoverable == null) {
                refused.add(
                    Triple(
                        id,
                        REFUSAL_KIND_READ_ONLY,
                        security.message ?: security.javaClass.simpleName,
                    ),
                )
                return
            }
            val consented = launchIntentSenderAndAwait(
                recoverable.userAction.actionIntent.intentSender,
            )
            if (!consented) {
                refused.add(
                    Triple(
                        id,
                        REFUSAL_KIND_RETRYABLE,
                        "User dismissed the delete confirmation",
                    ),
                )
                return
            }
            try {
                if (resolver.delete(contentUri, null, null) > 0) {
                    deleted.add(id)
                } else {
                    refused.add(Triple(id, REFUSAL_KIND_READ_ONLY, "Media not found"))
                }
            } catch (retry: SecurityException) {
                refused.add(
                    Triple(
                        id,
                        REFUSAL_KIND_READ_ONLY,
                        retry.message ?: retry.javaClass.simpleName,
                    ),
                )
            }
        }
    }

    /// Restores trashed assets back into the gallery — the inverse of
    /// [sendToSystemTrash]: `createTrashRequest` with `isTrashed = false`,
    /// one system consent dialog per batch (none once the user grants the
    /// MANAGE_MEDIA special access in Settings). Per-id outcome on the same
    /// wire shape as [deleteMedia]; kind GONE is the definitive "the trash
    /// no longer holds this entry" signal (expired or emptied early).
    @JvmStatic
    fun restoreMedia(encodedIds: ByteArray): ByteArray {
        return typedFailures {
            if (Build.VERSION.SDK_INT < Build.VERSION_CODES.R) {
                throw IllegalStateException("restoreMedia requires the system trash (API 30+)")
            }
            val ids = decodeStringList(encodedIds)
            val resolver = AmbossJni.context().contentResolver
            val baseUri = MediaStore.Files.getContentUri("external")

            val restored = mutableListOf<String>()
            val failed = mutableListOf<Triple<String, Int, String>>()
            val parseable = mutableListOf<Pair<String, Uri>>()
            for (id in ids) {
                val parsed = id.toLongOrNull()
                if (parsed == null) {
                    failed.add(Triple(id, RESTORE_KIND_GONE, "Invalid media id"))
                } else {
                    parseable.add(id to ContentUris.withAppendedId(baseUri, parsed))
                }
            }
            if (parseable.isNotEmpty()) {
                restoreBatch(resolver, parseable, restored, failed)
            }
            return encodeDeleteOutcome(restored, failed)
        }
    }

    @android.annotation.TargetApi(Build.VERSION_CODES.R)
    private fun restoreBatch(
        resolver: ContentResolver,
        entries: List<Pair<String, Uri>>,
        restored: MutableList<String>,
        failed: MutableList<Triple<String, Int, String>>,
    ) {
        val consented = try {
            val pendingIntent =
                MediaStore.createTrashRequest(resolver, entries.map { it.second }, false)
            launchIntentSenderAndAwait(pendingIntent.intentSender)
        } catch (rejected: Exception) {
            // createTrashRequest may reject the whole batch when an id no
            // longer exists (trash entry expired / emptied). Retry per id so
            // one purged entry doesn't sink the rest; a single-id rejection
            // is that id's definitive "gone".
            if (entries.size == 1) {
                failed.add(
                    Triple(
                        entries[0].first,
                        RESTORE_KIND_GONE,
                        rejected.message ?: rejected.javaClass.simpleName,
                    ),
                )
            } else {
                for (entry in entries) {
                    restoreBatch(resolver, listOf(entry), restored, failed)
                }
            }
            return
        }
        if (!consented) {
            entries.forEach {
                failed.add(
                    Triple(
                        it.first,
                        RESTORE_KIND_RETRYABLE,
                        "User dismissed the restore confirmation",
                    ),
                )
            }
            return
        }
        // Consent granted — verify per id: an untrashed row is visible to a
        // plain query again, while a row the trash had already purged stays
        // invisible (the dialog silently skips ids it cannot restore).
        for ((id, uri) in entries) {
            val visible = resolver.query(
                uri,
                arrayOf(MediaStore.MediaColumns._ID),
                null,
                null,
                null,
            )?.use { it.moveToFirst() } ?: false
            if (visible) {
                restored.add(id)
            } else {
                failed.add(
                    Triple(
                        id,
                        RESTORE_KIND_GONE,
                        "Not in the trash any more — entry expired or the trash was emptied",
                    ),
                )
            }
        }
    }

    private fun uniqueFile(dir: File, fileName: String): File {
        val first = File(dir, fileName)
        if (!first.exists()) return first
        val dot = fileName.lastIndexOf('.')
        val stem = if (dot > 0) fileName.substring(0, dot) else fileName
        val ext = if (dot > 0) fileName.substring(dot) else ""
        var n = 1
        while (true) {
            val candidate = File(dir, "$stem ($n)$ext")
            if (!candidate.exists()) return candidate
            n++
        }
    }

    private fun hasWriteStoragePermission(context: android.content.Context): Boolean {
        return ContextCompat.checkSelfPermission(
            context,
            Manifest.permission.WRITE_EXTERNAL_STORAGE,
        ) == PackageManager.PERMISSION_GRANTED
    }

    @JvmStatic
    fun saveMedia(prefsName: String, fileName: String, data: ByteArray, album: String?): ByteArray {
        return typedFailures {
            val context = AmbossJni.context()
            // Below scoped storage a MediaStore insert needs the write grant
            // (one system dialog, once); without it the insert throws
            // SecurityException and the received photo is lost.
            if (Build.VERSION.SDK_INT < Build.VERSION_CODES.Q && !hasWriteStoragePermission(context)) {
                requestPermissions(
                    prefsName,
                    listOf(Manifest.permission.WRITE_EXTERNAL_STORAGE),
                    onlyMissing = true,
                )
                if (!hasWriteStoragePermission(context)) {
                    throw SecurityException("storage write permission denied")
                }
            }
            val resolver = context.contentResolver
            val mimeType = mediaMimeType(fileName, data)
            val isVideo = mimeType.startsWith("video/")
            val (width, height) = if (isVideo) 0 to 0 else readImageBounds(data)
            val collection = if (isVideo) {
                MediaStore.Video.Media.EXTERNAL_CONTENT_URI
            } else {
                MediaStore.Images.Media.EXTERNAL_CONTENT_URI
            }
            val baseDir = if (isVideo) {
                Environment.DIRECTORY_MOVIES
            } else {
                Environment.DIRECTORY_PICTURES
            }
            val values = ContentValues().apply {
                put(MediaStore.MediaColumns.DISPLAY_NAME, fileName)
                put(MediaStore.MediaColumns.MIME_TYPE, mimeType)
                if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.Q) {
                    if (!album.isNullOrBlank()) {
                        put(
                            MediaStore.MediaColumns.RELATIVE_PATH,
                            "$baseDir/$album",
                        )
                    }
                    put(MediaStore.MediaColumns.IS_PENDING, 1)
                } else {
                    val legacyDir = Environment.getExternalStoragePublicDirectory(baseDir)
                    val targetDir = if (album.isNullOrBlank()) legacyDir else File(legacyDir, album)
                    if (!targetDir.exists()) {
                        targetDir.mkdirs()
                    }
                    // A file of that name may already sit there (the same photo
                    // received before a reinstall): MediaStore refuses a second
                    // row on the same path, so the copy takes the next free name
                    // — Q+ uniquifies by itself.
                    put(MediaStore.MediaColumns.DATA, uniqueFile(targetDir, fileName).absolutePath)
                }
            }
            val uri = resolver.insert(collection, values)
                ?: throw IllegalStateException("Failed to create MediaStore entry")
            try {
                resolver.openOutputStream(uri)?.use { out ->
                    out.write(data)
                } ?: throw IllegalStateException("Failed to open output stream")
            } catch (failed: Exception) {
                // A write that failed halfway – a full storage – leaves no
                // pending row behind for the next save to trip over.
                runCatching { resolver.delete(uri, null, null) }
                throw failed
            }

            return answerSaved(
                publish = {
                    if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.Q) {
                        val update = ContentValues().apply {
                            put(MediaStore.MediaColumns.IS_PENDING, 0)
                        }
                        resolver.update(uri, update, null, null)
                    }
                },
                takeBack = { resolver.delete(uri, null, null) > 0 },
                id = { ContentUris.parseId(uri).toString() },
                readBack = { id ->
                    val mimeDescriptor = resolveMimeDescriptor(mimeType, fileName)
                    val now = System.currentTimeMillis()
                    val asset = MediaInfo(
                        id = id,
                        uri = uri.toString(),
                        fileName = fileName,
                        mimeKind = mimeDescriptor.kind,
                        mimeSubtype = mimeDescriptor.subtype,
                        // Just-saved local file: capture and modification coincide.
                        takenAtMs = now,
                        modifiedAtMs = now,
                        width = width,
                        height = height,
                        sizeBytes = data.size.toLong(),
                        // Not probed on save: the next listing pass reads the real
                        // duration off MediaStore.
                        durationMs = null,
                    )
                    encodeAssets(listOf(asset))
                },
            )
        }
    }

    private fun encodeAssets(assets: List<MediaInfo>): ByteArray {
        val buffer = ByteArrayOutputStream()
        DataOutputStream(buffer).use { out ->
            out.writeInt(assets.size)
            for (asset in assets) {
                out.writeString(asset.id)
                out.writeString(asset.uri)
                out.writeString(asset.fileName)
                out.writeByte(asset.mimeKind)
                out.writeByte(asset.mimeSubtype)
                // Wire: u8 presence + i64 value for `taken_at_ms` (always
                // write i64 so the buffer stays fixed-width), then i64
                // `modified_at_ms`. Decoder lives in `src/media_library.rs`.
                if (asset.takenAtMs != null) {
                    out.writeByte(1)
                    out.writeLong(asset.takenAtMs)
                } else {
                    out.writeByte(0)
                    out.writeLong(0)
                }
                out.writeLong(asset.modifiedAtMs)
                out.writeInt(asset.width)
                out.writeInt(asset.height)
                out.writeLong(asset.sizeBytes)
                // Same presence + always-written-i64 shape as takenAtMs.
                if (asset.durationMs != null) {
                    out.writeByte(1)
                    out.writeLong(asset.durationMs)
                } else {
                    out.writeByte(0)
                    out.writeLong(0)
                }
            }
        }
        return buffer.toByteArray()
    }

    private fun encodeDeleteOutcome(
        deleted: List<String>,
        refused: List<Triple<String, Int, String>>,
    ): ByteArray {
        val buffer = ByteArrayOutputStream()
        DataOutputStream(buffer).use { out ->
            out.writeInt(deleted.size)
            for (id in deleted) {
                out.writeString(id)
            }
            out.writeInt(refused.size)
            for ((id, kind, detail) in refused) {
                out.writeString(id)
                out.writeByte(kind)
                out.writeString(detail)
            }
        }
        return buffer.toByteArray()
    }

    private fun decodeStringList(payload: ByteArray): List<String> {
        val input = DataInputStream(ByteArrayInputStream(payload))
        val count = input.readInt()
        if (count < 0) {
            throw IllegalArgumentException("Invalid list length")
        }
        val items = ArrayList<String>(count)
        repeat(count) {
            val len = input.readInt()
            if (len < 0) {
                throw IllegalArgumentException("Invalid string length")
            }
            val bytes = ByteArray(len)
            input.readFully(bytes)
            items.add(String(bytes, Charsets.UTF_8))
        }
        return items
    }

    private fun DataOutputStream.writeString(value: String) {
        val bytes = value.toByteArray(Charsets.UTF_8)
        writeInt(bytes.size)
        write(bytes)
    }

    private fun compressBitmap(bitmap: Bitmap): ByteArray {
        val output = ByteArrayOutputStream()
        bitmap.compress(Bitmap.CompressFormat.JPEG, 85, output)
        return output.toByteArray()
    }

    private fun readImageBounds(data: ByteArray): Pair<Int, Int> {
        val options = BitmapFactory.Options().apply { inJustDecodeBounds = true }
        BitmapFactory.decodeByteArray(data, 0, data.size, options)
        return options.outWidth.coerceAtLeast(0) to options.outHeight.coerceAtLeast(0)
    }

    private fun parseId(id: String): Long {
        return id.toLongOrNull() ?: throw IllegalArgumentException("Invalid media id: $id")
    }

    /**
     * The MIME a saved file is registered under: what the bytes say first
     * (a HEIC named `.jpg` is still HEIC), then the extension. Never a
     * silent `image/jpeg` — Android 8.1 knows no `.heic`, and a HEIC
     * registered as JPEG is a photo no viewer opens. Unknown → the save
     * fails loudly.
     */
    private fun mediaMimeType(fileName: String, data: ByteArray): String {
        return sniffMimeType(data)
            ?: mimeTypeForExtension(fileName)
            ?: URLConnection.guessContentTypeFromName(fileName)?.lowercase(Locale.ROOT)
            ?: throw IllegalArgumentException("unknown media type: $fileName")
    }

    private fun sniffMimeType(data: ByteArray): String? {
        fun at(offset: Int, ascii: String): Boolean =
            data.size >= offset + ascii.length &&
                ascii.indices.all { data[offset + it] == ascii[it].code.toByte() }
        return when {
            data.size >= 3 && data[0] == 0xFF.toByte() && data[1] == 0xD8.toByte() &&
                data[2] == 0xFF.toByte() -> "image/jpeg"
            at(0, "\u0089PNG") -> "image/png"
            at(0, "GIF8") -> "image/gif"
            at(0, "RIFF") && at(8, "WEBP") -> "image/webp"
            at(4, "ftyp") -> when {
                at(8, "heic") || at(8, "heix") || at(8, "heim") || at(8, "heis") -> "image/heic"
                at(8, "mif1") || at(8, "msf1") || at(8, "heif") -> "image/heif"
                at(8, "qt  ") -> "video/quicktime"
                at(8, "avif") || at(8, "avis") -> "image/avif"
                at(8, "M4V ") -> "video/x-m4v"
                else -> "video/mp4"
            }
            else -> null
        }
    }

    private fun mimeTypeForExtension(fileName: String): String? {
        return when (fileName.substringAfterLast('.', "").lowercase(Locale.ROOT)) {
            "jpg", "jpeg" -> "image/jpeg"
            "png" -> "image/png"
            "heic" -> "image/heic"
            "heif" -> "image/heif"
            "gif" -> "image/gif"
            "webp" -> "image/webp"
            "mov" -> "video/quicktime"
            "mp4" -> "video/mp4"
            "m4v" -> "video/x-m4v"
            else -> null
        }
    }

    private fun resolveMimeDescriptor(mimeType: String, fileName: String): MimeDescriptor {
        val normalized = mimeType.trim().lowercase(Locale.ROOT)
        val fromMime = mimeDescriptorFromMime(normalized)
        if (fromMime != null && fromMime.subtype != MIME_SUBTYPE_UNKNOWN) {
            return fromMime
        }
        val fromExt = mimeDescriptorFromExtension(fileName)
        return when {
            fromMime != null && fromExt != null && fromMime.kind == fromExt.kind ->
                if (fromExt.subtype != MIME_SUBTYPE_UNKNOWN) fromExt else fromMime
            fromMime != null -> fromMime
            fromExt != null -> fromExt
            else -> MimeDescriptor(MIME_KIND_UNKNOWN, MIME_SUBTYPE_UNKNOWN)
        }
    }

    private fun mimeDescriptorFromMime(mimeType: String): MimeDescriptor? {
        return when {
            mimeType.startsWith("image/") ->
                MimeDescriptor(MIME_KIND_IMAGE, imageSubtypeForMime(mimeType))
            mimeType.startsWith("video/") ->
                MimeDescriptor(MIME_KIND_VIDEO, videoSubtypeForMime(mimeType))
            else -> null
        }
    }

    private fun imageSubtypeForMime(mimeType: String): Int {
        return when (mimeType) {
            "image/jpeg", "image/jpg" -> IMAGE_TYPE_JPEG
            "image/png" -> IMAGE_TYPE_PNG
            "image/heic" -> IMAGE_TYPE_HEIC
            "image/heif" -> IMAGE_TYPE_HEIF
            "image/gif" -> IMAGE_TYPE_GIF
            "image/webp" -> IMAGE_TYPE_WEBP
            "image/bmp" -> IMAGE_TYPE_BMP
            "image/tiff", "image/tif" -> IMAGE_TYPE_TIFF
            else -> MIME_SUBTYPE_UNKNOWN
        }
    }

    private fun videoSubtypeForMime(mimeType: String): Int {
        return when (mimeType) {
            "video/mp4" -> VIDEO_TYPE_MP4
            "video/quicktime" -> VIDEO_TYPE_QUICKTIME
            "video/x-matroska", "video/mkv" -> VIDEO_TYPE_MKV
            "video/webm" -> VIDEO_TYPE_WEBM
            "video/x-msvideo", "video/avi" -> VIDEO_TYPE_AVI
            "video/x-m4v", "video/m4v" -> VIDEO_TYPE_M4V
            else -> MIME_SUBTYPE_UNKNOWN
        }
    }

    private fun mimeDescriptorFromExtension(fileName: String): MimeDescriptor? {
        val ext = fileName.substringAfterLast('.', "").lowercase(Locale.ROOT)
        if (ext.isEmpty()) {
            return null
        }
        return when (ext) {
            "jpg", "jpeg" -> MimeDescriptor(MIME_KIND_IMAGE, IMAGE_TYPE_JPEG)
            "png" -> MimeDescriptor(MIME_KIND_IMAGE, IMAGE_TYPE_PNG)
            "heic" -> MimeDescriptor(MIME_KIND_IMAGE, IMAGE_TYPE_HEIC)
            "heif" -> MimeDescriptor(MIME_KIND_IMAGE, IMAGE_TYPE_HEIF)
            "gif" -> MimeDescriptor(MIME_KIND_IMAGE, IMAGE_TYPE_GIF)
            "webp" -> MimeDescriptor(MIME_KIND_IMAGE, IMAGE_TYPE_WEBP)
            "bmp" -> MimeDescriptor(MIME_KIND_IMAGE, IMAGE_TYPE_BMP)
            "tif", "tiff" -> MimeDescriptor(MIME_KIND_IMAGE, IMAGE_TYPE_TIFF)
            "mp4" -> MimeDescriptor(MIME_KIND_VIDEO, VIDEO_TYPE_MP4)
            "mov" -> MimeDescriptor(MIME_KIND_VIDEO, VIDEO_TYPE_QUICKTIME)
            "m4v" -> MimeDescriptor(MIME_KIND_VIDEO, VIDEO_TYPE_M4V)
            "mkv" -> MimeDescriptor(MIME_KIND_VIDEO, VIDEO_TYPE_MKV)
            "webm" -> MimeDescriptor(MIME_KIND_VIDEO, VIDEO_TYPE_WEBM)
            "avi" -> MimeDescriptor(MIME_KIND_VIDEO, VIDEO_TYPE_AVI)
            else -> null
        }
    }

    private fun readPermissionNames(): List<String> {
        return if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.TIRAMISU) {
            listOf(
                Manifest.permission.READ_MEDIA_IMAGES,
                Manifest.permission.READ_MEDIA_VIDEO,
            )
        } else {
            listOf(Manifest.permission.READ_EXTERNAL_STORAGE)
        }
    }

    private fun requestPermissionNames(): List<String> {
        return if (supportsLimitedVisualMediaSelection()) {
            readPermissionNames() + Manifest.permission.READ_MEDIA_VISUAL_USER_SELECTED
        } else {
            readPermissionNames()
        }
    }

    private fun supportsLimitedVisualMediaSelection(): Boolean {
        return Build.VERSION.SDK_INT >= Build.VERSION_CODES.UPSIDE_DOWN_CAKE
    }

    private fun hasUserSelectedVisualMediaPermission(context: android.content.Context): Boolean {
        if (!supportsLimitedVisualMediaSelection()) {
            return false
        }
        return ContextCompat.checkSelfPermission(
            context,
            Manifest.permission.READ_MEDIA_VISUAL_USER_SELECTED,
        ) == PackageManager.PERMISSION_GRANTED
    }

    private fun resolveMediaType(resolver: ContentResolver, contentUri: Uri): Int? {
        val projection = arrayOf(
            MediaStore.Files.FileColumns.MEDIA_TYPE,
            MediaStore.MediaColumns.MIME_TYPE,
        )
        resolver.query(contentUri, projection, null, null, null)?.use { cursor ->
            if (cursor.moveToFirst()) {
                val typeIndex = cursor.getColumnIndexOrThrow(
                    MediaStore.Files.FileColumns.MEDIA_TYPE,
                )
                return cursor.getInt(typeIndex)
            }
        }
        return null
    }
}
