package ch.smithery.amboss.documentfolder

import android.content.Context
import android.database.ContentObserver
import android.database.Cursor
import android.net.Uri
import android.os.FileObserver
import android.os.Handler
import android.os.HandlerThread
import android.provider.DocumentsContract
import android.provider.DocumentsContract.Document
import android.util.Log
import java.io.File

private const val TAG = "AmbossFolderWatch"

/**
 * Watches the opened folder and reports what changed in it – a path inside
 * the folder, `/`-separated – through [DocumentFolder.nativeChanged] into
 * the platform events' registry, as Apple's file presenter does. This app's own
 * writes come back too. One watch per process, on a thread of its own: a
 * later open replaces it.
 */
internal object FolderWatch {
    private val handler: Handler = Handler(HandlerThread("amboss-folder-watch").apply { start() }.looper)
    private var watch: Watch? = null

    /** A folder the user picked: what its provider notifies. */
    fun watchTree(context: Context, tree: Uri) {
        handler.post { replace(TreeWatch(context.applicationContext, tree, handler)) }
    }

    /** A folder at a path: what the file system tells (inotify). */
    fun watchPath(root: File) {
        handler.post { replace(PathWatch(root, handler)) }
    }

    private fun replace(next: Watch) {
        watch?.stop()
        watch = next
        try {
            next.start()
        } catch (error: Exception) {
            // No watcher: the app learns of changes when it reads again.
            Log.w(TAG, "the folder is not watched: $error")
        }
    }
}

internal fun reportChanged(path: String) {
    DocumentFolder.nativeChanged(path)
}

/** A watcher's step on the handler thread: a failure there would end the app. */
private fun guarded(what: String, step: () -> Unit) {
    try {
        step()
    } catch (error: Exception) {
        Log.w(TAG, "$what: $error")
    }
}

private fun joined(folder: String, name: String): String = if (folder.isEmpty()) name else "$folder/$name"

private fun inside(path: String, folder: String): Boolean = path == folder || path.startsWith("$folder/")

private interface Watch {
    fun start()

    fun stop()
}

/**
 * A folder of the file system: a [FileObserver] per folder (inotify sees
 * one folder, not what lies deeper), a folder made inside watched as it
 * appears.
 */
private class PathWatch(private val root: File, private val handler: Handler) : Watch {
    private val observers = mutableMapOf<String, FileObserver>()

    override fun start() = watch("")

    override fun stop() {
        observers.values.forEach { it.stopWatching() }
        observers.clear()
    }

    private fun watch(folder: String) {
        val directory = if (folder.isEmpty()) root else File(root, folder)
        if (folder in observers || !directory.isDirectory) return
        // The path constructor: the File one is API 29.
        @Suppress("DEPRECATION")
        val observer =
            object : FileObserver(directory.path, EVENTS) {
                override fun onEvent(event: Int, name: String?) {
                    if (name == null) return
                    handler.post { guarded("a change in '$folder'") { changed(folder, event and ALL_EVENTS, name) } }
                }
            }
        observers[folder] = observer
        observer.startWatching()
        directory.listFiles()?.filter { it.isDirectory }?.forEach { watch(joined(folder, it.name)) }
    }

    private fun changed(folder: String, event: Int, name: String) {
        if (folder !in observers) return
        val path = joined(folder, name)
        if (event and (FileObserver.CREATE or FileObserver.MOVED_TO) != 0) watch(path)
        if (event and (FileObserver.DELETE or FileObserver.MOVED_FROM) != 0) unwatch(path)
        reportChanged(path)
    }

    private fun unwatch(folder: String) {
        observers.keys.filter { inside(it, folder) }.forEach { observers.remove(it)?.stopWatching() }
    }

    companion object {
        // CREATE: a file linked into its name (a new file's write) closes no
        // write under that name.
        private const val EVENTS =
            FileObserver.CLOSE_WRITE or FileObserver.CREATE or FileObserver.MOVED_TO or
                FileObserver.MOVED_FROM or FileObserver.DELETE
    }
}

/**
 * A folder the user picked (Storage Access Framework). A provider tells
 * that a folder's children changed, never which one, and some only while
 * a cursor of them is open (the phone's storage observes a folder while
 * its listing is held): each folder's listing is held open and observed,
 * and on a notification listed anew and compared – every file that
 * appeared, changed or went is reported. A provider may tell nothing at
 * all; the app then learns of a change when it reads the file.
 */
private class TreeWatch(context: Context, private val tree: Uri, private val handler: Handler) : Watch {
    private val resolver = context.contentResolver
    private val folders = mutableMapOf<String, Listed>()
    private val pending = mutableMapOf<String, Runnable>()
    private val treeObserver = observer("the tree") { uri -> changedAt(uri) }

    private data class Entry(val documentId: String, val isFolder: Boolean, val modified: Long?, val size: Long?) {
        /** Without a time and a size a change cannot be told: it counts as changed. */
        fun same(other: Entry?): Boolean = other == this && (modified != null || size != null)
    }

    private class Listed(val documentId: String, var cursor: Cursor, val observer: ContentObserver, var entries: Map<String, Entry>)

    override fun start() {
        // The provider's notifications on the tree's URIs, at any depth.
        val treeUri = DocumentsContract.buildTreeDocumentUri(tree.authority, DocumentsContract.getTreeDocumentId(tree))
        resolver.registerContentObserver(treeUri, true, treeObserver)
        watch("", DocumentsContract.getTreeDocumentId(tree))
    }

    override fun stop() {
        resolver.unregisterContentObserver(treeObserver)
        folders.keys.toList().forEach(::unwatch)
        pending.values.forEach(handler::removeCallbacks)
        pending.clear()
    }

    private fun observer(route: String, react: (Uri?) -> Unit): ContentObserver =
        object : ContentObserver(handler) {
            override fun onChange(selfChange: Boolean) = onChange(selfChange, null)

            override fun onChange(selfChange: Boolean, uri: Uri?) {
                Log.d(TAG, "notified through $route: $uri")
                guarded("a notification through $route") { react(uri) }
            }
        }

    private fun children(documentId: String): Uri = DocumentsContract.buildChildDocumentsUriUsingTree(tree, documentId)

    private fun listing(documentId: String): Cursor? = resolver.query(children(documentId), PROJECTION, null, null, null)

    private fun entries(cursor: Cursor): Map<String, Entry> {
        val found = mutableMapOf<String, Entry>()
        cursor.moveToPosition(-1)
        while (cursor.moveToNext()) {
            val name = cursor.getString(1) ?: continue
            found[name] =
                Entry(
                    documentId = cursor.getString(0) ?: continue,
                    isFolder = cursor.getString(2) == Document.MIME_TYPE_DIR,
                    modified = if (cursor.isNull(3)) null else cursor.getLong(3),
                    size = if (cursor.isNull(4)) null else cursor.getLong(4),
                )
        }
        return found
    }

    private fun watch(folder: String, documentId: String) {
        if (folder in folders) return
        val cursor = listing(documentId) ?: return
        val observer = observer("the listing of '$folder'") { schedule(folder) }
        cursor.registerContentObserver(observer)
        val listed = Listed(documentId, cursor, observer, entries(cursor))
        folders[folder] = listed
        listed.entries.filter { it.value.isFolder }.forEach { (name, entry) -> watch(joined(folder, name), entry.documentId) }
    }

    private fun unwatch(folder: String) {
        folders.keys.filter { inside(it, folder) }.forEach { path ->
            folders.remove(path)?.let { listed ->
                listed.cursor.unregisterContentObserver(listed.observer)
                listed.cursor.close()
            }
        }
    }

    /** A notification on the tree: the folder whose children it names, else every folder. */
    private fun changedAt(uri: Uri?) {
        val documentId = uri?.let { runCatching { DocumentsContract.getDocumentId(it) }.getOrNull() }
        val folder = folders.entries.firstOrNull { it.value.documentId == documentId }?.key
        if (folder != null) schedule(folder) else folders.keys.toList().forEach(::schedule)
    }

    /** Listed anew once the notifications pause: a write notifies more than once. */
    private fun schedule(folder: String) {
        pending.remove(folder)?.let(handler::removeCallbacks)
        val relist = Runnable {
            pending.remove(folder)
            guarded("listing '$folder' anew") { relist(folder) }
        }
        pending[folder] = relist
        handler.postDelayed(relist, PAUSE_MS)
    }

    private fun relist(folder: String) {
        val listed = folders[folder] ?: return
        val fresh =
            try {
                listing(listed.documentId)
            } catch (error: Exception) {
                null
            }
        if (fresh == null) {
            // The folder went; its parent's listing reports it.
            unwatch(folder)
            return
        }
        // The new listing is observed before the old one closes: a provider
        // that observes while a listing is open never stops.
        fresh.registerContentObserver(listed.observer)
        listed.cursor.unregisterContentObserver(listed.observer)
        listed.cursor.close()
        listed.cursor = fresh
        val before = listed.entries
        val after = entries(fresh)
        listed.entries = after
        (before.keys + after.keys).filterNot { after[it]?.same(before[it]) == true }.forEach { name ->
            val path = joined(folder, name)
            val entry = after[name]
            when {
                entry == null -> unwatch(path)
                entry.isFolder -> watch(path, entry.documentId)
            }
            reportChanged(path)
        }
    }

    companion object {
        private const val PAUSE_MS = 200L
        private val PROJECTION =
            arrayOf(
                Document.COLUMN_DOCUMENT_ID,
                Document.COLUMN_DISPLAY_NAME,
                Document.COLUMN_MIME_TYPE,
                Document.COLUMN_LAST_MODIFIED,
                Document.COLUMN_SIZE,
            )
    }
}
