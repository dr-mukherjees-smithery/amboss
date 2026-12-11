//! The store's reserve of space: a file beside the database, made while
//! there is room and given up when the storage is full – its blocks are
//! free then, and the write the full storage refused is tried again.
//!
//! The file is `<database file name>-reserve` (as SQLite's `-wal` and
//! `-shm`), exactly its size of a fixed pattern – not zeros: a sparse,
//! deduplicated or compressed file would hold no blocks to free. It is
//! written beside itself (`…-reserve.part`), synced and renamed, so a file
//! of the name and the full length is whole; no flag is kept that could
//! disagree with the file system.

use std::fs::{self, File};
use std::io::{self, Write};
use std::path::{Path, PathBuf};

use crate::{GivenUp, Reserve, ReserveSize};

/// The pattern is written a block at a time; a reserve's size is whole
/// mebibytes, so whole blocks.
const BLOCK: usize = 64 * 1024;

/// The reserve's file name after the database's: `<name>-reserve`.
pub(crate) const RESERVE_SUFFIX: &str = "-reserve";

/// A reserve file and how it stands.
pub(crate) struct ReserveFile {
    path: PathBuf,
    size: ReserveSize,
    standing: Reserve,
}

impl ReserveFile {
    /// The reserve beside `database`, at the store's open: found whole it
    /// is left as it is (one `stat`); missing, cut short or of another
    /// size it is made. A half-made one a kill left is removed first.
    /// Never fails: a reserve that cannot be made is [`Reserve::Spent`]
    /// (no space) or [`Reserve::None`] (anything else, logged).
    pub(crate) fn open(database: &Path, size: ReserveSize) -> Self {
        let mut reserve = Self {
            path: beside(database, RESERVE_SUFFIX),
            size,
            standing: Reserve::None,
        };
        let _ = fs::remove_file(reserve.part());
        reserve.restore();
        reserve
    }

    pub(crate) fn standing(&self) -> Reserve {
        self.standing
    }

    /// Removes the file: its space is free.
    pub(crate) fn give_up(&mut self) -> GivenUp {
        match fs::remove_file(&self.path) {
            Ok(()) => {
                self.standing = Reserve::Spent;
                GivenUp::Freed
            }
            Err(error) => {
                if error.kind() != io::ErrorKind::NotFound {
                    log::warn!("the reserve {:?} was not given up: {error}", self.path);
                }
                GivenUp::Nothing
            }
        }
    }

    /// Makes the file unless it is there and whole; answers how the
    /// reserve stands after it.
    pub(crate) fn restore(&mut self) -> Reserve {
        self.standing = if self.is_whole() {
            Reserve::Kept
        } else {
            match self.make() {
                Ok(()) => Reserve::Kept,
                Err(error) => {
                    let standing = missing(&error);
                    if standing == Reserve::None {
                        log::warn!("the reserve {:?} was not made: {error}", self.path);
                    }
                    standing
                }
            }
        };
        self.standing
    }

    fn part(&self) -> PathBuf {
        beside(&self.path, ".part")
    }

    fn is_whole(&self) -> bool {
        fs::metadata(&self.path).is_ok_and(|file| file.is_file() && file.len() == self.size.bytes())
    }

    /// Writes the file beside itself and renames it; what a failed try
    /// wrote is removed.
    fn make(&self) -> io::Result<()> {
        let part = self.part();
        let made =
            write_pattern(&part, self.size.bytes()).and_then(|()| fs::rename(&part, &self.path));
        if made.is_err() {
            let _ = fs::remove_file(&part);
        }
        made
    }
}

/// How a reserve stands that could not be made: for lack of space it is
/// spent – the storage is full –, for anything else the store keeps none.
pub(crate) fn missing(error: &io::Error) -> Reserve {
    match error.kind() {
        io::ErrorKind::StorageFull | io::ErrorKind::QuotaExceeded => Reserve::Spent,
        _ => Reserve::None,
    }
}

/// `path` with `suffix` after its file name.
pub(crate) fn beside(path: &Path, suffix: &str) -> PathBuf {
    let mut name = path.as_os_str().to_owned();
    name.push(suffix);
    PathBuf::from(name)
}

/// `bytes` of the pattern in a new file at `path`, on the disk when it
/// returns.
fn write_pattern(path: &Path, bytes: u64) -> io::Result<()> {
    let mut file = File::create(path)?;
    let mut block = vec![0_u8; BLOCK];
    let mut state = PATTERN_SEED;
    for _ in 0..bytes / BLOCK as u64 {
        for word in block.as_chunks_mut::<8>().0 {
            state = next_word(state);
            *word = state.to_le_bytes();
        }
        file.write_all(&block)?;
    }
    file.sync_all()
}

/// Where the pattern starts: any number but zero.
const PATTERN_SEED: u64 = 0x9E37_79B9_7F4A_7C15;

/// The pattern's next word (xorshift): no two blocks alike, nothing a
/// file system could store in less than its length.
fn next_word(word: u64) -> u64 {
    let word = word ^ (word << 13);
    let word = word ^ (word >> 7);
    word ^ (word << 17)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{PersistenceEffects, SqlitePersistence};
    use std::num::NonZeroU8;
    use std::sync::atomic::{AtomicUsize, Ordering};

    static NEXT_ID: AtomicUsize = AtomicUsize::new(0);

    /// A folder of the test's own, with the database's path in it.
    fn temp_database() -> (PathBuf, PathBuf) {
        let id = NEXT_ID.fetch_add(1, Ordering::Relaxed);
        let folder =
            std::env::temp_dir().join(format!("amboss_reserve_test_{}_{id}", std::process::id()));
        fs::create_dir_all(&folder).expect("a temp folder");
        let database = folder.join("state.db");
        (folder, database)
    }

    fn one_mebibyte() -> ReserveSize {
        ReserveSize::mebibytes(NonZeroU8::MIN)
    }

    fn reserve_path(database: &Path) -> PathBuf {
        beside(database, "-reserve")
    }

    // Scenario: an app opens its store with a reserve for the first time,
    // on a phone with room. The file is there beside the database, of its
    // size, not zeros, nothing half-made left; the reserve is kept.
    #[test]
    fn the_reserve_is_made_whole_at_the_open() {
        let (folder, database) = temp_database();
        let store = SqlitePersistence::with_reserve(&database, one_mebibyte()).expect("open");
        assert_eq!(store.reserve(), Reserve::Kept);
        let bytes = fs::read(reserve_path(&database)).expect("the reserve file");
        assert_eq!(bytes.len() as u64, one_mebibyte().bytes());
        assert!(bytes.iter().any(|byte| *byte != 0), "not zeros");
        let half = bytes.len() / 2;
        assert_ne!(
            bytes.get(..BLOCK),
            bytes.get(half..half + BLOCK),
            "no two blocks alike"
        );
        assert!(!beside(&reserve_path(&database), ".part").exists());
        drop(store);
        let _ = fs::remove_dir_all(folder);
    }

    // Scenario: the app starts again; its reserve is whole. Nothing is
    // written: a byte changed inside the file meanwhile is still changed.
    #[test]
    fn a_whole_reserve_is_left_as_it_is() {
        let (folder, database) = temp_database();
        let reserve = ReserveFile::open(&database, one_mebibyte());
        assert_eq!(reserve.standing(), Reserve::Kept);
        let mut bytes = fs::read(reserve_path(&database)).expect("the reserve file");
        if let Some(first) = bytes.first_mut() {
            *first ^= 0xFF;
        }
        fs::write(reserve_path(&database), &bytes).expect("the marked file");
        let again = ReserveFile::open(&database, one_mebibyte());
        assert_eq!(again.standing(), Reserve::Kept);
        assert_eq!(
            fs::read(reserve_path(&database)).expect("the reserve file"),
            bytes,
            "not written again"
        );
        let _ = fs::remove_dir_all(folder);
    }

    // Scenario: the app was killed while it made its reserve, or the file
    // was cut short, or the app asks for another size now. The start
    // removes what was half-made and makes the reserve anew.
    #[test]
    fn a_cut_or_half_made_reserve_is_made_anew() {
        let (folder, database) = temp_database();
        let path = reserve_path(&database);
        let part = beside(&path, ".part");
        fs::write(&path, b"cut short").expect("a short file");
        fs::write(&part, b"half made").expect("a leftover part");
        let reserve = ReserveFile::open(&database, one_mebibyte());
        assert_eq!(reserve.standing(), Reserve::Kept);
        assert_eq!(
            fs::metadata(&path).expect("the reserve file").len(),
            one_mebibyte().bytes()
        );
        assert!(!part.exists());

        let two = ReserveSize::mebibytes(NonZeroU8::new(2).expect("two is not zero"));
        let larger = ReserveFile::open(&database, two);
        assert_eq!(larger.standing(), Reserve::Kept);
        assert_eq!(
            fs::metadata(&path).expect("the reserve file").len(),
            two.bytes()
        );
        let _ = fs::remove_dir_all(folder);
    }

    // Scenario: the storage is full and a write was refused: the reserve
    // is given up – the file is gone, the reserve spent; asked again
    // there is nothing to give. Once there is room it is made again.
    #[test]
    fn a_reserve_given_up_is_gone_and_made_again() {
        let (folder, database) = temp_database();
        let mut store = SqlitePersistence::with_reserve(&database, one_mebibyte()).expect("open");
        assert_eq!(store.give_up_reserve(), GivenUp::Freed);
        assert_eq!(store.reserve(), Reserve::Spent);
        assert!(!reserve_path(&database).exists());
        assert_eq!(store.give_up_reserve(), GivenUp::Nothing);
        assert_eq!(store.reserve(), Reserve::Spent);
        assert_eq!(store.restore_reserve(), Reserve::Kept);
        assert_eq!(store.reserve(), Reserve::Kept);
        assert!(reserve_path(&database).exists());
        drop(store);
        let _ = fs::remove_dir_all(folder);
    }

    // Scenario: the reserve cannot be made – a folder stands where its
    // file goes. The store opens all the same, without a reserve, and
    // its writes work.
    #[test]
    fn a_reserve_not_made_never_fails_the_open() {
        let (folder, database) = temp_database();
        fs::create_dir_all(reserve_path(&database).join("in the way")).expect("a folder");
        let mut store = SqlitePersistence::with_reserve(&database, one_mebibyte())
            .expect("the open does not fail for its reserve");
        assert_eq!(store.reserve(), Reserve::None);
        assert_eq!(store.give_up_reserve(), GivenUp::Nothing);
        store
            .with_transaction(|tx| tx.execute_batch("CREATE TABLE kept (id INTEGER)"))
            .expect("the store writes");
        assert!(!beside(&reserve_path(&database), ".part").exists());
        drop(store);
        let _ = fs::remove_dir_all(folder);
    }

    // Scenario: a store opened without a reserve – a test, a CLI – keeps
    // none and leaves no file.
    #[test]
    fn a_store_not_asked_for_a_reserve_keeps_none() {
        let (folder, database) = temp_database();
        let mut store = SqlitePersistence::new(&database).expect("open");
        assert_eq!(store.reserve(), Reserve::None);
        assert_eq!(store.give_up_reserve(), GivenUp::Nothing);
        assert_eq!(store.restore_reserve(), Reserve::None);
        assert!(!reserve_path(&database).exists());
        drop(store);
        let _ = fs::remove_dir_all(folder);
    }

    // Scenario: the first launch on a full phone – the reserve cannot be
    // written for lack of space: it reads as spent (the storage is full).
    // Not written for another reason, the store keeps none.
    #[test]
    fn no_space_for_the_reserve_reads_as_spent() {
        for kind in [io::ErrorKind::StorageFull, io::ErrorKind::QuotaExceeded] {
            assert_eq!(missing(&io::Error::from(kind)), Reserve::Spent);
        }
        assert_eq!(
            missing(&io::Error::from(io::ErrorKind::PermissionDenied)),
            Reserve::None
        );
    }
}
