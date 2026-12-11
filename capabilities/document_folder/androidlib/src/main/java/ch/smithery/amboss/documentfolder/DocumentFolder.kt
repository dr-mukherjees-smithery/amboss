package ch.smithery.amboss.documentfolder

import android.content.Context
import android.net.Uri
import android.provider.DocumentsContract
import android.system.ErrnoException
import android.system.OsConstants
import androidx.documentfile.provider.DocumentFile
import ch.smithery.amboss.AmbossFailure
import ch.smithery.amboss.AmbossJni
import org.json.JSONArray
import org.json.JSONObject
import java.io.File
import java.util.UUID

/** The typed failures `src/android.rs` reads. */
private const val NOT_FOUND = 1
private const val EXISTS = 2
private const val NO_SPACE = 4
private const val NO_PERMISSION = 5
private const val READ_ONLY = 6
private const val FOLDER_GONE = 7

/**
 * The lasting failure `error` – or one of its causes – is, null for one
 * that may pass: the app lost its grant (`SecurityException`), the storage
 * is full, the app may not write, the volume is read-only (the errno an
 * `IOException` wraps).
 */
private fun lastingCode(error: Throwable): Int? =
    generateSequence(error) { it.cause }.firstNotNullOfOrNull { cause ->
        when {
            cause is SecurityException -> NO_PERMISSION
            cause is ErrnoException -> when (cause.errno) {
                OsConstants.ENOSPC, OsConstants.EDQUOT -> NO_SPACE
                OsConstants.EACCES, OsConstants.EPERM -> NO_PERMISSION
                OsConstants.EROFS -> READ_ONLY
                else -> null
            }
            else -> null
        }
    }

/**
 * A folder the user picked (Storage Access Framework): any folder a
 * document provider offers — the phone's storage, a synced folder, a
 * cloud's. It is no path, so it is reached through its tree URI; paths are
 * relative to it, `/`-separated, `""` the folder itself. Public: an app
 * moving its files into a picked folder writes through it too.
 */
class PickedFolder(private val context: Context, private val tree: Uri) {
    private val root: DocumentFile =
        DocumentFile.fromTreeUri(context, tree) ?: throw IllegalArgumentException("not a folder: $tree")

    /**
     * What a failure of a call on the folder is: lasting by its own kind
     * ([lastingCode]); or, when the folder itself cannot be reached any
     * more, lasting too – the app's grant gone (no permission), or the
     * folder deleted, its provider uninstalled (gone). Otherwise `error` as
     * it was: the folder's answer, or a failure that may pass.
     */
    fun told(error: Exception): Exception {
        if (error is AmbossFailure && error.code == EXISTS) return error
        lastingCode(error)?.let { return AmbossFailure(it, error.message ?: "refused") }
        if (runCatching { root.exists() && root.isDirectory }.getOrDefault(false)) return error
        val granted = context.contentResolver.persistedUriPermissions.any { it.uri == tree && it.isWritePermission }
        return if (granted) {
            AmbossFailure(FOLDER_GONE, "the picked folder cannot be reached: ${error.message}")
        } else {
            AmbossFailure(NO_PERMISSION, "the picked folder's grant is gone: ${error.message}")
        }
    }

    private fun segments(path: String): List<String> = path.split('/').filter { it.isNotEmpty() }

    /** The item at `path`, null when there is none. */
    fun find(path: String): DocumentFile? =
        segments(path).fold(root as DocumentFile?) { folder, name -> folder?.findFile(name) }?.takeIf { it.exists() }

    private fun folderFor(path: String): DocumentFile =
        segments(path).fold(root) { folder, name ->
            folder.findFile(name)?.takeIf { it.isDirectory }
                ?: folder.createDirectory(name)
                ?: throw IllegalStateException("could not make the folder $name")
        }

    private fun notFound(path: String): Nothing = throw AmbossFailure(NOT_FOUND, "$path does not exist")

    fun open() {
        if (!root.exists() || !root.isDirectory) throw IllegalStateException("the picked folder is gone")
    }

    /** The entries directly in `folder`: name and kind. */
    fun list(folder: String): List<Pair<String, Boolean>> {
        val found = find(folder)?.takeIf { it.isDirectory } ?: notFound(folder)
        return found.listFiles().mapNotNull { item -> item.name?.let { it to item.isDirectory } }
    }

    fun read(path: String): ByteArray {
        val file = find(path)?.takeIf { it.isFile } ?: notFound(path)
        return context.contentResolver.openInputStream(file.uri)?.use { it.readBytes() }
            ?: throw IllegalStateException("could not read $path")
    }

    fun write(path: String, bytes: ByteArray, createNew: Boolean) {
        val names = segments(path)
        require(names.isNotEmpty()) { "the folder itself is no file" }
        val parent = folderFor(names.dropLast(1).joinToString("/"))
        val name = names.last()
        val there = parent.findFile(name)
        if (there != null && createNew) throw AmbossFailure(EXISTS, "$path exists")
        // octet-stream: the provider keeps the name as given, adds no extension.
        val file = there ?: parent.createFile("application/octet-stream", name)
            ?: throw IllegalStateException("could not make $path")
        context.contentResolver.openOutputStream(file.uri, "wt")?.use { it.write(bytes) }
            ?: throw IllegalStateException("could not write $path")
    }

    /**
     * Writes `bytes` only if the file still holds `expected`: null when
     * written, else what it holds, left as it is. Copy-on-write as far as
     * the Storage Access Framework goes: the bytes go to a hidden temporary
     * document beside first, the file is read again and compared, and only
     * then written – in place (`"wt"`), as SAF renames no document over
     * another (`renameDocument` and `moveDocument` keep or refuse a taken
     * name) and a swap would give the file a new document (a provider's id,
     * its history). The temporary copy stays beside should that write
     * break halfway; the moment between the read and the write stays open.
     */
    fun writeIfUnchanged(path: String, expected: ByteArray, bytes: ByteArray): ByteArray? {
        val names = segments(path)
        val file = find(path)?.takeIf { it.isFile } ?: notFound(path)
        val parent = find(names.dropLast(1).joinToString("/")) ?: notFound(path)
        // Hidden, and not named after the file: a name the file system's
        // 255 bytes just hold is written too.
        val temporary = parent.createFile("application/octet-stream", ".${UUID.randomUUID()}.tmp")
            ?: throw IllegalStateException("could not make a copy beside $path")
        val current = try {
            context.contentResolver.openOutputStream(temporary.uri, "wt")?.use { it.write(bytes) }
                ?: throw IllegalStateException("could not write a copy beside $path")
            context.contentResolver.openInputStream(file.uri)?.use { it.readBytes() }
                ?: throw IllegalStateException("could not read $path")
        } catch (error: Exception) {
            temporary.delete()
            throw error
        }
        if (!current.contentEquals(expected)) {
            temporary.delete()
            return current
        }
        // A write that breaks here leaves the copy beside.
        context.contentResolver.openOutputStream(file.uri, "wt")?.use { it.write(bytes) }
            ?: throw IllegalStateException("could not write $path")
        temporary.delete()
        return null
    }

    /** Moves an item, never replacing one; its folders are made. */
    fun move(from: String, to: String, missingOk: Boolean) {
        val source = find(from) ?: if (missingOk) return else notFound(from)
        if (find(to) != null) throw AmbossFailure(EXISTS, "$to exists")
        val fromNames = segments(from)
        val toNames = segments(to)
        val fromParent = fromNames.dropLast(1).joinToString("/")
        val toParent = toNames.dropLast(1).joinToString("/")
        var moved = source
        if (fromParent != toParent) {
            val sourceFolder = find(fromParent) ?: notFound(fromParent)
            val target = folderFor(toParent)
            DocumentsContract.moveDocument(context.contentResolver, source.uri, sourceFolder.uri, target.uri)
                ?: throw IllegalStateException("could not move $from")
            if (fromNames.last() == toNames.last()) return
            // A single document cannot be renamed through DocumentFile; the
            // moved item is found again in its folder.
            moved = target.findFile(fromNames.last()) ?: throw IllegalStateException("lost $from")
        }
        if (!moved.renameTo(toNames.last())) throw IllegalStateException("could not rename $from")
    }

    fun remove(path: String, missingOk: Boolean) {
        val found = find(path) ?: if (missingOk) return else notFound(path)
        if (!found.delete()) throw IllegalStateException("could not remove $path")
    }

    /**
     * Deletes the file only if it still holds `expected`: null when
     * deleted, else what it holds, left as it is. The Storage Access
     * Framework has no delete that compares: the file is read and deleted
     * right after, the moment between stays open. A folder is no file.
     */
    fun removeIfUnchanged(path: String, expected: ByteArray): ByteArray? {
        val file = find(path)?.takeIf { it.isFile } ?: notFound(path)
        val current = context.contentResolver.openInputStream(file.uri)?.use { it.readBytes() }
            ?: throw IllegalStateException("could not read $path")
        if (!current.contentEquals(expected)) return current
        if (!file.delete()) throw IllegalStateException("could not remove $path")
        return null
    }
}

/** The calls `src/android.rs` makes. */
object DocumentFolder {
    private fun picked(tree: String) = PickedFolder(AmbossJni.context(), Uri.parse(tree))

    /**
     * Runs `work` on the picked folder; a failure is thrown as
     * [PickedFolder.told] tells it – lasting ones typed. A tree no folder
     * stands for is gone.
     */
    private fun <T> on(tree: String, work: (PickedFolder) -> T): T {
        val folder = try {
            picked(tree)
        } catch (error: IllegalArgumentException) {
            throw AmbossFailure(FOLDER_GONE, error.message ?: "no folder: $tree")
        }
        return try {
            work(folder)
        } catch (error: Exception) {
            throw folder.told(error)
        }
    }

    /** The app's own folder for its documents: its external files folder. */
    @JvmStatic
    fun appFolder(): String {
        val context = AmbossJni.context()
        return (context.getExternalFilesDir(null) ?: context.filesDir).absolutePath
    }

    /** Opens the picked folder and starts watching it ([FolderWatch]). */
    @JvmStatic
    fun open(tree: String) {
        on(tree) { it.open() }
        FolderWatch.watchTree(AmbossJni.context(), Uri.parse(tree))
    }

    /** Starts watching the folder at `path` ([FolderWatch]); `src/android.rs` opened it. */
    @JvmStatic
    fun watchPath(path: String) = FolderWatch.watchPath(File(path))

    /** What the watcher saw change: a path inside the folder (`src/android.rs`). */
    @JvmStatic
    external fun nativeChanged(relative: String)

    /** The entries as JSON: `[{"name": …, "isFolder": …}]`. */
    @JvmStatic
    fun list(tree: String, folder: String): String =
        JSONArray(
            on(tree) { it.list(folder) }.map { (name, isFolder) ->
                JSONObject().put("name", name).put("isFolder", isFolder)
            }
        ).toString()

    @JvmStatic
    fun read(tree: String, path: String): ByteArray = on(tree) { it.read(path) }

    @JvmStatic
    fun write(tree: String, path: String, bytes: ByteArray, createNew: Boolean) =
        on(tree) { it.write(path, bytes, createNew) }

    /** Null when written, else the bytes the file holds instead. */
    @JvmStatic
    fun writeIfUnchanged(tree: String, path: String, expected: ByteArray, bytes: ByteArray): ByteArray? =
        on(tree) { it.writeIfUnchanged(path, expected, bytes) }

    /** Null when removed, else the bytes the file holds instead. */
    @JvmStatic
    fun removeIfUnchanged(tree: String, path: String, expected: ByteArray): ByteArray? =
        on(tree) { it.removeIfUnchanged(path, expected) }

    @JvmStatic
    fun move(tree: String, from: String, to: String, missingOk: Boolean) =
        on(tree) { it.move(from, to, missingOk) }

    @JvmStatic
    fun remove(tree: String, path: String, missingOk: Boolean) = on(tree) { it.remove(path, missingOk) }
}
