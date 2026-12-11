//! The store's folder of files beside the database: `<database>-files/`
//! (as SQLite's `-wal` and the reserve's `-reserve`), a file per key
//! ([`FileKey::hex`]). A file is written beside itself (`.<key>.part`),
//! synced and renamed over its name, so a file of a key's name is whole;
//! the folder is synced after, so the rename outlives a power loss.
//!
//! The folder is kept out of the device's backups – what it holds comes
//! again another way, and a backup of the database stays small: on Apple
//! platforms by the resource value `isExcludedFromBackup`
//! (`kCFURLIsExcludedFromBackupKey`), set when the folder is made and at
//! every open. Android has no such mark: an app's backup rules leave the
//! folder out – rules that include the database by its name only, or an
//! `<exclude>` of the folder beside an include of the whole domain.

use std::fs::{self, File};
use std::io::{self, ErrorKind, Write};
use std::path::{Path, PathBuf};

use log::warn;

use crate::FileKey;
use crate::reserve::beside;

/// The folder's name after the database's: `<name>-files`.
pub(crate) const FILES_SUFFIX: &str = "-files";

/// The suffix of a file being written: a leading dot and this, so it is
/// never a key's name.
const PART: &str = ".part";

pub(crate) struct FilesFolder {
    dir: PathBuf,
}

impl FilesFolder {
    /// The folder beside `database`, at the store's open: where it lies, its
    /// mark against the backups set again, and what a kill left half
    /// written removed. Made at the first write.
    pub(crate) fn beside(database: &Path) -> Self {
        let folder = Self {
            dir: beside(database, FILES_SUFFIX),
        };
        if folder.dir.is_dir() {
            folder.keep_out_of_backups();
            folder.remove_parts();
        }
        folder
    }

    pub(crate) fn dir(&self) -> &Path {
        &self.dir
    }

    /// The file of `key` holds `bytes`, whole and synced.
    pub(crate) fn write(&self, key: &FileKey, bytes: &[u8]) -> io::Result<()> {
        if !self.dir.is_dir() {
            fs::create_dir_all(&self.dir)?;
            self.keep_out_of_backups();
        }
        let part = self.dir.join(format!(".{}{PART}", key.hex()));
        let written = write_synced(&part, bytes)
            .and_then(|()| fs::rename(&part, self.path_of(key)))
            .and_then(|()| sync_folder(&self.dir));
        if written.is_err() {
            let _ = fs::remove_file(&part);
        }
        written
    }

    /// The bytes of the file of `key`; none when there is no such file.
    pub(crate) fn read(&self, key: &FileKey) -> io::Result<Option<Vec<u8>>> {
        match fs::read(self.path_of(key)) {
            Ok(bytes) => Ok(Some(bytes)),
            Err(error) if error.kind() == ErrorKind::NotFound => Ok(None),
            Err(error) => Err(error),
        }
    }

    /// The file of `key` removed; none there is no failure.
    pub(crate) fn remove(&self, key: &FileKey) -> io::Result<()> {
        match fs::remove_file(self.path_of(key)) {
            Err(error) if error.kind() != ErrorKind::NotFound => Err(error),
            _ => Ok(()),
        }
    }

    /// The keys of the files there; no folder: none.
    pub(crate) fn keys(&self) -> io::Result<Vec<FileKey>> {
        let entries = match fs::read_dir(&self.dir) {
            Ok(entries) => entries,
            Err(error) if error.kind() == ErrorKind::NotFound => return Ok(Vec::new()),
            Err(error) => return Err(error),
        };
        let mut keys = Vec::new();
        for entry in entries {
            if let Some(key) = entry?.file_name().to_str().and_then(FileKey::from_hex) {
                keys.push(key);
            }
        }
        Ok(keys)
    }

    fn path_of(&self, key: &FileKey) -> PathBuf {
        self.dir.join(key.hex())
    }

    /// Files a kill left half written: never a key's, removed.
    fn remove_parts(&self) {
        let Ok(entries) = fs::read_dir(&self.dir) else {
            return;
        };
        for entry in entries.flatten() {
            if entry
                .file_name()
                .to_str()
                .is_some_and(|name| name.starts_with('.') && name.ends_with(PART))
            {
                let _ = fs::remove_file(entry.path());
            }
        }
    }

    /// The folder marked to stay out of the device's backups; a mark that
    /// is refused is logged – the files are written all the same.
    fn keep_out_of_backups(&self) {
        if let Err(error) = backup::exclude(&self.dir) {
            warn!(
                "the store's files at {} are not kept out of the backups: {error}",
                self.dir.display()
            );
        }
    }
}

/// `bytes` written whole into a new file at `path`, synced.
fn write_synced(path: &Path, bytes: &[u8]) -> io::Result<()> {
    let mut file = File::create(path)?;
    file.write_all(bytes)?;
    file.sync_all()
}

/// The folder's entries synced, so a rename in it outlives a power loss.
#[cfg(unix)]
fn sync_folder(dir: &Path) -> io::Result<()> {
    File::open(dir)?.sync_all()
}

#[cfg(not(unix))]
fn sync_folder(_dir: &Path) -> io::Result<()> {
    Ok(())
}

/// The backups' mark on Apple platforms: CoreFoundation's resource value
/// `kCFURLIsExcludedFromBackupKey` (Foundation's `isExcludedFromBackup`),
/// which iCloud Backup and the computer's backups honour for the folder
/// and all it holds. Apple calls it guidance for the backup, not a
/// guarantee.
#[cfg(any(target_os = "ios", target_os = "macos"))]
pub(crate) mod backup {
    use std::ffi::c_void;
    use std::os::unix::ffi::OsStrExt;
    use std::path::Path;

    type CFTypeRef = *const c_void;
    type Boolean = u8;

    #[link(name = "CoreFoundation", kind = "framework")]
    unsafe extern "C" {
        static kCFURLIsExcludedFromBackupKey: CFTypeRef;
        static kCFBooleanTrue: CFTypeRef;
        fn CFURLCreateFromFileSystemRepresentation(
            allocator: CFTypeRef,
            buffer: *const u8,
            length: isize,
            is_directory: Boolean,
        ) -> CFTypeRef;
        fn CFURLSetResourcePropertyForKey(
            url: CFTypeRef,
            key: CFTypeRef,
            value: CFTypeRef,
            error: *mut CFTypeRef,
        ) -> Boolean;
        fn CFRelease(object: CFTypeRef);
    }

    // What a test reads the mark back with.
    #[cfg(test)]
    #[link(name = "CoreFoundation", kind = "framework")]
    unsafe extern "C" {
        fn CFURLCopyResourcePropertyForKey(
            url: CFTypeRef,
            key: CFTypeRef,
            value: *mut CFTypeRef,
            error: *mut CFTypeRef,
        ) -> Boolean;
        fn CFBooleanGetValue(boolean: CFTypeRef) -> Boolean;
    }

    /// The URL of the folder at `path`, released when dropped.
    struct FolderUrl(CFTypeRef);

    impl FolderUrl {
        fn of(path: &Path) -> Result<Self, String> {
            let bytes = path.as_os_str().as_bytes();
            let length = isize::try_from(bytes.len()).map_err(|error| error.to_string())?;
            // SAFETY: the buffer and its length are the path's bytes, alive
            // for the call; a null allocator is the default one.
            let url = unsafe {
                CFURLCreateFromFileSystemRepresentation(std::ptr::null(), bytes.as_ptr(), length, 1)
            };
            if url.is_null() {
                Err(format!("no URL of {}", path.display()))
            } else {
                Ok(Self(url))
            }
        }
    }

    impl Drop for FolderUrl {
        fn drop(&mut self) {
            // SAFETY: the URL was created by this value and is released once.
            unsafe { CFRelease(self.0) }
        }
    }

    /// The folder at `path` kept out of the backups.
    pub(crate) fn exclude(path: &Path) -> Result<(), String> {
        let url = FolderUrl::of(path)?;
        // SAFETY: the URL is alive; the key and the value are
        // CoreFoundation's constants; no error object is asked for.
        let set = unsafe {
            CFURLSetResourcePropertyForKey(
                url.0,
                kCFURLIsExcludedFromBackupKey,
                kCFBooleanTrue,
                std::ptr::null_mut(),
            )
        };
        if set == 0 {
            Err(format!("the mark was refused for {}", path.display()))
        } else {
            Ok(())
        }
    }

    /// Whether the folder at `path` is kept out of the backups.
    #[cfg(test)]
    pub(crate) fn is_excluded(path: &Path) -> bool {
        let Ok(url) = FolderUrl::of(path) else {
            return false;
        };
        let mut value: CFTypeRef = std::ptr::null();
        // SAFETY: the URL is alive; the copied value is owned by this call
        // and released once.
        unsafe {
            let read = CFURLCopyResourcePropertyForKey(
                url.0,
                kCFURLIsExcludedFromBackupKey,
                &mut value,
                std::ptr::null_mut(),
            );
            if read == 0 || value.is_null() {
                return false;
            }
            let excluded = CFBooleanGetValue(value) != 0;
            CFRelease(value);
            excluded
        }
    }
}

/// No mark where the platform has none: Android's backup rules are the
/// app's (see the module's docs).
#[cfg(not(any(target_os = "ios", target_os = "macos")))]
pub(crate) mod backup {
    use std::path::Path;

    pub(crate) fn exclude(_path: &Path) -> Result<(), String> {
        Ok(())
    }
}
