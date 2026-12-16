//! Deleting the app's state at its next open: a marker beside the database
//! asks for it ([`delete_at_next_open`]), and the open that finds it
//! deletes the database and the files beside it before any store opens
//! there ([`delete_if_asked`]) – what an app's "Delete all data" does where
//! its running store cannot be closed in the process.

use std::fmt;
use std::io;
use std::path::{Path, PathBuf};

use crate::reserve::beside;
use crate::set_aside::BESIDE;

/// The marker's suffix after the database's name.
pub(crate) const DELETE_SUFFIX: &str = "-delete";

/// What [`delete_if_asked`] found.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Deletion {
    /// No marker: nothing deleted.
    NotAsked,
    /// The state was deleted, the marker with it: the open starts empty.
    Deleted,
}

/// Why an asked deletion did not end: the path the file system refused to
/// delete. The marker stays, so the next open tries again.
#[derive(Debug)]
pub struct NotDeleted {
    pub path: PathBuf,
    pub error: io::Error,
}

impl fmt::Display for NotDeleted {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{} was not deleted: {}", self.path.display(), self.error)
    }
}

impl std::error::Error for NotDeleted {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        Some(&self.error)
    }
}

/// Asks for the state at `database` to be deleted at its next open: writes
/// the marker `<database>-delete` beside it. The store open now goes on as
/// it is; nothing is deleted before [`delete_if_asked`] runs.
///
/// # Errors
/// The marker that could not be written.
pub fn delete_at_next_open(database: &Path) -> io::Result<()> {
    std::fs::write(beside(database, DELETE_SUFFIX), b"")
}

/// Where the marker of [`delete_at_next_open`] lies: deletes the database
/// at `database`, the files beside it (`-journal`, `-wal`, `-shm`,
/// `-reserve`, the folder `-files`) and the app's own files or folders
/// that belong to the state (`also`), those that are there, then the
/// marker. No store of the state may be open: an app calls it in its open,
/// before the store opens.
///
/// # Errors
/// The first path the file system refused to delete; the marker stays.
pub fn delete_if_asked(database: &Path, also: &[PathBuf]) -> Result<Deletion, NotDeleted> {
    let marker = beside(database, DELETE_SUFFIX);
    if !lies_there(&marker) {
        return Ok(Deletion::NotAsked);
    }
    BESIDE
        .iter()
        .map(|suffix| beside(database, suffix))
        .chain(std::iter::once(database.to_path_buf()))
        .chain(also.iter().cloned())
        .chain(std::iter::once(marker))
        .try_for_each(|path| remove(&path))?;
    Ok(Deletion::Deleted)
}

/// Removes what lies at `path` – a folder with what it holds –; nothing
/// there is nothing to do.
fn remove(path: &Path) -> Result<(), NotDeleted> {
    let removed = match std::fs::symlink_metadata(path) {
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(()),
        Err(error) => Err(error),
        Ok(found) if found.is_dir() => std::fs::remove_dir_all(path),
        Ok(_) => std::fs::remove_file(path),
    };
    removed.map_err(|error| NotDeleted {
        path: path.to_path_buf(),
        error,
    })
}

fn lies_there(path: &Path) -> bool {
    std::fs::symlink_metadata(path).is_ok()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::folder::FILES_SUFFIX;
    use crate::reserve::RESERVE_SUFFIX;
    use crate::{PersistenceEffects, ReserveSize, SqlitePersistence};
    use rusqlite::Connection;
    use std::num::NonZeroU8;
    use std::sync::atomic::{AtomicUsize, Ordering};

    static NEXT_ID: AtomicUsize = AtomicUsize::new(0);

    fn temp_database() -> (PathBuf, PathBuf) {
        let id = NEXT_ID.fetch_add(1, Ordering::Relaxed);
        let folder =
            std::env::temp_dir().join(format!("amboss_deletion_test_{}_{id}", std::process::id()));
        let _ = std::fs::remove_dir_all(&folder);
        std::fs::create_dir_all(&folder).expect("a temp folder");
        let database = folder.join("state.db");
        (folder, database)
    }

    /// A state with its reserve, a value kept in a file and a table, and an
    /// app's folder beside it holding a file.
    fn a_state_at(database: &Path, app_folder: &Path) {
        let mut store =
            SqlitePersistence::with_reserve(database, ReserveSize::mebibytes(NonZeroU8::MIN))
                .expect("the store opens");
        store
            .with_transaction(|tx| tx.execute_batch("CREATE TABLE counts (count INTEGER);"))
            .expect("a table");
        store
            .write_file(&crate::FileKey::of(b"kept"), b"kept")
            .expect("a value kept in a file");
        drop(store);
        std::fs::create_dir_all(app_folder).expect("the app's folder");
        std::fs::write(app_folder.join("block"), b"block").expect("a block");
    }

    fn tables_at(path: &Path) -> Vec<String> {
        let connection = Connection::open(path).expect("the database opens");
        let mut statement = connection
            .prepare("SELECT name FROM sqlite_master WHERE type = 'table'")
            .expect("the schema");
        statement
            .query_map([], |row| row.get(0))
            .expect("the tables")
            .collect::<Result<_, _>>()
            .expect("each table")
    }

    // Scenario: the user deleted all data; the app wrote the marker while
    // its store stayed open, and ended. The next open finds the marker:
    // the database, the files beside it, the app's folder and the marker
    // are gone, and the store that opens then starts empty. An open after
    // it finds no marker and deletes nothing.
    #[test]
    fn the_open_after_the_marker_deletes_the_state_once() {
        let (folder, database) = temp_database();
        let app_folder = folder.join("state.staging");
        a_state_at(&database, &app_folder);
        std::fs::write(folder.join("other"), b"not the state's").expect("another file");

        delete_at_next_open(&database).expect("the marker");
        assert!(beside(&database, DELETE_SUFFIX).exists());

        assert_eq!(
            delete_if_asked(&database, std::slice::from_ref(&app_folder)).expect("deleted"),
            Deletion::Deleted
        );
        for path in [
            database.clone(),
            beside(&database, RESERVE_SUFFIX),
            beside(&database, FILES_SUFFIX),
            beside(&database, DELETE_SUFFIX),
            app_folder.clone(),
        ] {
            assert!(!lies_there(&path), "{} is gone", path.display());
        }
        assert!(folder.join("other").exists(), "nothing else is deleted");
        let store = SqlitePersistence::new(&database).expect("the next open");
        drop(store);
        assert!(tables_at(&database).is_empty(), "an empty state");

        assert_eq!(
            delete_if_asked(&database, &[]).expect("nothing asked"),
            Deletion::NotAsked
        );
        assert!(database.exists(), "the new state stays");
        let _ = std::fs::remove_dir_all(folder);
    }

    // Scenario: no marker – an ordinary open: nothing is deleted.
    #[test]
    fn without_the_marker_nothing_is_deleted() {
        let (folder, database) = temp_database();
        let app_folder = folder.join("state.staging");
        a_state_at(&database, &app_folder);

        assert_eq!(
            delete_if_asked(&database, std::slice::from_ref(&app_folder)).expect("nothing asked"),
            Deletion::NotAsked
        );
        assert_eq!(tables_at(&database), ["counts"]);
        assert!(app_folder.join("block").exists());
        let _ = std::fs::remove_dir_all(folder);
    }

    // Scenario: the folder lets nothing be deleted in it: the deletion
    // names the path refused, and the marker stays for the next open.
    #[cfg(unix)]
    #[test]
    fn a_refused_deletion_keeps_the_marker() {
        use std::os::unix::fs::PermissionsExt;
        let (folder, database) = temp_database();
        a_state_at(&database, &folder.join("state.staging"));
        delete_at_next_open(&database).expect("the marker");
        std::fs::set_permissions(&folder, std::fs::Permissions::from_mode(0o555))
            .expect("read-only");

        let refused = delete_if_asked(&database, &[]);

        std::fs::set_permissions(&folder, std::fs::Permissions::from_mode(0o755))
            .expect("writable again");
        let Err(refused) = refused else {
            panic!("a deletion refused: {refused:?}");
        };
        assert!(refused.to_string().contains("was not deleted"), "{refused}");
        assert!(
            beside(&database, DELETE_SUFFIX).exists(),
            "the marker stays"
        );
        let _ = std::fs::remove_dir_all(folder);
    }
}
