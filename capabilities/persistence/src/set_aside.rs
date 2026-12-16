//! Setting the app's state aside: the database and the files beside it
//! renamed to a name of their own, so the next open starts empty and the
//! old state stays whole – what an app offers when its state does not
//! load. Nothing is deleted, nothing overwritten. A deletion asked for the
//! next open ([`crate::delete_at_next_open`]) is part of the state: its
//! marker is set aside with it, so the open after it starts empty instead
//! of trying the deletion again.

use std::fmt;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::Mutex;

use crate::deletion::DELETE_SUFFIX;
use crate::folder::FILES_SUFFIX;
use crate::reserve::{RESERVE_SUFFIX, beside};

/// The files SQLite and the store keep beside the database, each named by
/// its suffix after the database's name: the rollback journal (`-journal`;
/// a hot one belongs to the database it would roll back), the write-ahead
/// log (`-wal`, which may hold transactions not yet in the database), its
/// index (`-shm`), the reserve of space (`-reserve`) and the folder of
/// the values kept in files (`-files`). Renamed with the same suffix, so
/// the set-aside database opens with its own.
pub(crate) const BESIDE: [&str; 5] = ["-journal", "-wal", "-shm", RESERVE_SUFFIX, FILES_SUFFIX];

/// One setting aside at a time in the process: the name it picks is free
/// until it renamed the files.
static SETTING_ASIDE: Mutex<()> = Mutex::new(());

/// A state set aside ([`set_aside_state`]): where its database lies now –
/// beside the old path, with the files that were beside it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SetAside {
    pub path: PathBuf,
}

/// Why a state was not set aside ([`set_aside_state`]).
#[derive(Debug)]
pub enum NotSetAside {
    /// Nothing lies at the path, nor beside it: there is no state – the
    /// next open starts empty all the same.
    NoState { path: PathBuf },
    /// Every name to set the state aside under is taken – the time's and
    /// each count after it.
    NoFreeName { path: PathBuf },
    /// The file system refused a rename. What was renamed before it was
    /// renamed back, and the state lies where it lay – but the files in
    /// `left`, whose rename back was refused too: they lie under their new
    /// names.
    NotRenamed {
        from: PathBuf,
        to: PathBuf,
        error: io::Error,
        left: Vec<PathBuf>,
    },
}

impl fmt::Display for NotSetAside {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::NoState { path } => {
                write!(
                    f,
                    "no state lies at {}: nothing to set aside",
                    path.display()
                )
            }
            Self::NoFreeName { path } => write!(
                f,
                "the state at {} was not set aside: every name for it is taken",
                path.display()
            ),
            Self::NotRenamed {
                from,
                to,
                error,
                left,
            } => {
                write!(
                    f,
                    "{} was not renamed to {}: {error}",
                    from.display(),
                    to.display()
                )?;
                if !left.is_empty() {
                    let left: Vec<String> =
                        left.iter().map(|path| path.display().to_string()).collect();
                    write!(f, "; not renamed back: {}", left.join(", "))?;
                }
                Ok(())
            }
        }
    }
}

impl std::error::Error for NotSetAside {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::NoState { .. } | Self::NoFreeName { .. } => None,
            Self::NotRenamed { error, .. } => Some(error),
        }
    }
}

/// Sets the state at `database` aside: renames it and the files beside it
/// (`-journal`, `-wal`, `-shm`, `-reserve`, the folder `-files`, the marker
/// of a deletion asked `-delete`, those that are there) to
/// `<name>.set-aside-<UTC time>` beside it – `at_ms` the time, in
/// milliseconds since 1970-01-01 UTC, written `YYYYMMDDThhmmssZ` –, a
/// name of which no file lies there yet: `.2`, `.3` … follow the time
/// where it is taken, as for a second setting aside in the same second.
/// The files beside the database are renamed first and the database last,
/// so a kill on the way leaves no log of the old state beside a new one. A
/// rename refused undoes the renames before it.
///
/// No store of the state may be open: an app sets aside after an open that
/// failed – which closed the store it opened –, before it opens again.
/// Only this process is kept from taking the name it picks before it
/// renamed the files. The time is the caller's (its clock capability's
/// `now_ms`, a platform's clock): the store reads no clock.
pub fn set_aside_state(database: &Path, at_ms: i64) -> Result<SetAside, NotSetAside> {
    let _one_at_a_time = SETTING_ASIDE
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    if !files_of(database).any(|path| lies_there(&path)) {
        return Err(NotSetAside::NoState {
            path: database.to_path_buf(),
        });
    }
    let target = free_name(database, at_ms).ok_or_else(|| NotSetAside::NoFreeName {
        path: database.to_path_buf(),
    })?;
    let mut renamed: Vec<(PathBuf, PathBuf)> = Vec::new();
    for (from, to) in files_of(database).zip(files_of(&target)) {
        if !lies_there(&from) {
            continue;
        }
        if let Err(error) = std::fs::rename(&from, &to) {
            let left = undo(&renamed);
            return Err(NotSetAside::NotRenamed {
                from,
                to,
                error,
                left,
            });
        }
        renamed.push((from, to));
    }
    Ok(SetAside { path: target })
}

/// The files of a state at `database`: those beside it – the marker of a
/// deletion asked among them –, then the database itself.
fn files_of(database: &Path) -> impl Iterator<Item = PathBuf> + '_ {
    BESIDE
        .iter()
        .chain(std::iter::once(&DELETE_SUFFIX))
        .map(|suffix| beside(database, suffix))
        .chain(std::iter::once(database.to_path_buf()))
}

/// Whether anything lies at `path` – a link that leads nowhere among it.
fn lies_there(path: &Path) -> bool {
    std::fs::symlink_metadata(path).is_ok()
}

/// The set-aside database's path: the first of `<name>.set-aside-<time>`,
/// `….2`, `….3` … of which no file of a state lies there; none when every
/// one is taken.
fn free_name(database: &Path, at_ms: i64) -> Option<PathBuf> {
    let stamped = beside(database, &format!(".set-aside-{}", utc_stamp(at_ms)));
    std::iter::once(stamped.clone())
        .chain((2_u32..).map(|count| beside(&stamped, &format!(".{count}"))))
        .find(|candidate| !files_of(candidate).any(|path| lies_there(&path)))
}

/// Renames back what was renamed, the last first. A rename back that is
/// refused leaves that file under its new name, never lost: the refusal
/// names it ([`NotSetAside::NotRenamed`]'s text).
fn undo(renamed: &[(PathBuf, PathBuf)]) -> Vec<PathBuf> {
    renamed
        .iter()
        .rev()
        .filter(|(from, to)| std::fs::rename(to, from).is_err())
        .map(|(_, to)| to.clone())
        .collect()
}

/// `at_ms` as `YYYYMMDDThhmmssZ`, in UTC (the proleptic Gregorian
/// calendar; the civil date from the day count, after Howard Hinnant's
/// `civil_from_days`).
fn utc_stamp(at_ms: i64) -> String {
    let seconds = at_ms.div_euclid(1000);
    let days = seconds.div_euclid(86_400);
    let of_day = seconds.rem_euclid(86_400);
    let (year, month, day) = civil_from_days(days);
    format!(
        "{year:04}{month:02}{day:02}T{:02}{:02}{:02}Z",
        of_day / 3600,
        of_day % 3600 / 60,
        of_day % 60
    )
}

/// The year, month (1–12) and day (1–31) of the day `days` after
/// 1970-01-01.
fn civil_from_days(days: i64) -> (i64, i64, i64) {
    let shifted = days + 719_468;
    let era = shifted.div_euclid(146_097);
    let of_era = shifted.rem_euclid(146_097);
    let year_of_era = (of_era - of_era / 1460 + of_era / 36_524 - of_era / 146_096) / 365;
    let day_of_year = of_era - (365 * year_of_era + year_of_era / 4 - year_of_era / 100);
    let month_index = (5 * day_of_year + 2) / 153;
    let day = day_of_year - (153 * month_index + 2) / 5 + 1;
    let month = if month_index < 10 {
        month_index + 3
    } else {
        month_index - 9
    };
    let year = year_of_era + era * 400 + i64::from(month <= 2);
    (year, month, day)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{PersistenceEffects, ReserveSize, SqlitePersistence};
    use rusqlite::Connection;
    use rusqlite::config::DbConfig;
    use std::num::NonZeroU8;
    use std::sync::atomic::{AtomicUsize, Ordering};

    static NEXT_ID: AtomicUsize = AtomicUsize::new(0);

    /// 2026-11-28, 10:35:29.250 UTC.
    const AT_MS: i64 = 1_795_862_129_250;

    /// A folder of the test's own, with the database's path in it.
    fn temp_database() -> (PathBuf, PathBuf) {
        let id = NEXT_ID.fetch_add(1, Ordering::Relaxed);
        let folder =
            std::env::temp_dir().join(format!("amboss_set_aside_test_{}_{id}", std::process::id()));
        let _ = std::fs::remove_dir_all(&folder);
        std::fs::create_dir_all(&folder).expect("a temp folder");
        let database = folder.join("state.db");
        (folder, database)
    }

    /// A state as a phone leaves it: the store's database with its reserve
    /// and a value kept in a file, a count saved, and a second count only
    /// in the write-ahead log – the
    /// connection closed without a checkpoint, so `-wal` and `-shm` lie
    /// beside the database, as after a kill.
    fn a_state_at(database: &Path, counts: [i64; 2]) {
        let mut store =
            SqlitePersistence::with_reserve(database, ReserveSize::mebibytes(NonZeroU8::MIN))
                .expect("the store opens");
        store
            .with_transaction(|tx| {
                tx.execute_batch("CREATE TABLE counts (count INTEGER NOT NULL);")?;
                tx.execute("INSERT INTO counts VALUES (?1)", [counts[0]])
            })
            .expect("a count saved");
        store
            .write_file(&crate::FileKey::of(b"kept"), b"kept")
            .expect("a value kept in a file");
        drop(store);
        let connection = Connection::open(database).expect("the database opens");
        connection
            .set_db_config(DbConfig::SQLITE_DBCONFIG_NO_CKPT_ON_CLOSE, true)
            .expect("no checkpoint on close");
        connection
            .execute("INSERT INTO counts VALUES (?1)", [counts[1]])
            .expect("a count in the log");
        drop(connection);
        for suffix in ["-wal", "-shm", RESERVE_SUFFIX, FILES_SUFFIX] {
            assert!(beside(database, suffix).exists(), "{suffix} lies beside");
        }
    }

    /// The counts of the database at `path`, through SQLite – its log read.
    fn counts_at(path: &Path) -> Vec<i64> {
        let connection = Connection::open(path).expect("the database opens");
        let mut statement = connection
            .prepare("SELECT count FROM counts ORDER BY rowid")
            .expect("the table is there");
        statement
            .query_map([], |row| row.get(0))
            .expect("the counts")
            .collect::<Result<_, _>>()
            .expect("each count")
    }

    /// The tables of the database at `path`.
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

    /// Every file of a state at `database`: beside it and itself.
    fn present(database: &Path) -> Vec<PathBuf> {
        files_of(database).filter(|path| lies_there(path)).collect()
    }

    // Scenario: an app's state did not open; the user sets it aside. The
    // database and every file beside it – the log holding a transaction
    // not yet in the database, its index, the reserve, the folder of the
    // values kept in files – lie under the
    // set-aside name now, the time's in UTC; nothing lies at the old path.
    // The next open there starts empty; the set-aside database opens as the
    // old state, the log's count among it.
    #[test]
    fn setting_aside_renames_every_file_and_the_next_open_starts_empty() {
        let (folder, database) = temp_database();
        a_state_at(&database, [3, 4]);

        let set_aside = set_aside_state(&database, AT_MS).expect("set aside");

        assert_eq!(
            set_aside.path,
            folder.join("state.db.set-aside-20261128T103529Z")
        );
        assert!(present(&database).is_empty(), "nothing at the old path");
        assert_eq!(
            present(&set_aside.path),
            ["-wal", "-shm", RESERVE_SUFFIX, FILES_SUFFIX]
                .iter()
                .map(|suffix| beside(&set_aside.path, suffix))
                .chain([set_aside.path.clone()])
                .collect::<Vec<_>>()
        );
        let store = SqlitePersistence::new(&database).expect("the next open");
        drop(store);
        assert!(tables_at(&database).is_empty(), "an empty state");
        assert_eq!(counts_at(&set_aside.path), [3, 4]);
        let _ = std::fs::remove_dir_all(folder);
    }

    // Scenario: a state is set aside, the app starts empty, fails again
    // within the same second and is set aside again: the second lies under
    // the time's name with `.2` after it, the first one untouched; a third
    // takes `.3`.
    #[test]
    fn a_second_setting_aside_in_the_same_second_overwrites_nothing() {
        let (folder, database) = temp_database();
        a_state_at(&database, [1, 2]);
        let first = set_aside_state(&database, AT_MS).expect("set aside");
        a_state_at(&database, [5, 6]);
        let second = set_aside_state(&database, AT_MS + 500).expect("set aside again");
        a_state_at(&database, [7, 8]);
        let third = set_aside_state(&database, AT_MS).expect("set aside a third time");

        assert_eq!(second.path, beside(&first.path, ".2"));
        assert_eq!(third.path, beside(&first.path, ".3"));
        assert_eq!(counts_at(&first.path), [1, 2]);
        assert_eq!(counts_at(&second.path), [5, 6]);
        assert_eq!(counts_at(&third.path), [7, 8]);
        let _ = std::fs::remove_dir_all(folder);
    }

    // Scenario: a file of the time's name lies there already – the user
    // copied one there, or a log alone was left –: the state is set aside
    // under the next name, that file untouched.
    #[test]
    fn a_name_one_file_of_which_lies_there_is_taken() {
        let (folder, database) = temp_database();
        a_state_at(&database, [1, 2]);
        let stamped = folder.join("state.db.set-aside-20261128T103529Z");
        std::fs::write(beside(&stamped, "-wal"), b"someone's").expect("a file");

        let set_aside = set_aside_state(&database, AT_MS).expect("set aside");

        assert_eq!(set_aside.path, beside(&stamped, ".2"));
        assert_eq!(
            std::fs::read(beside(&stamped, "-wal")).expect("still there"),
            b"someone's"
        );
        assert_eq!(counts_at(&set_aside.path), [1, 2]);
        let _ = std::fs::remove_dir_all(folder);
    }

    // Scenario: nothing lies at the path – the app never saved, or set
    // its state aside already –: no state to set aside, nothing renamed.
    #[test]
    fn no_state_is_nothing_to_set_aside() {
        let (folder, database) = temp_database();
        assert!(matches!(
            set_aside_state(&database, AT_MS),
            Err(NotSetAside::NoState { path }) if path == database
        ));
        assert_eq!(
            std::fs::read_dir(&folder).expect("the folder").count(),
            0,
            "nothing made"
        );
        let _ = std::fs::remove_dir_all(folder);
    }

    // Scenario: the folder lets no file be renamed in it: the state is not
    // set aside, the refusal names the rename, and every file lies where it
    // lay.
    #[cfg(unix)]
    #[test]
    fn a_rename_refused_leaves_the_state_where_it_lay() {
        use std::os::unix::fs::PermissionsExt;
        let (folder, database) = temp_database();
        a_state_at(&database, [1, 2]);
        let before = present(&database);
        std::fs::set_permissions(&folder, std::fs::Permissions::from_mode(0o555))
            .expect("read-only");

        let refused = set_aside_state(&database, AT_MS);

        std::fs::set_permissions(&folder, std::fs::Permissions::from_mode(0o755))
            .expect("writable again");
        let Err(refused @ NotSetAside::NotRenamed { .. }) = refused else {
            panic!("a rename refused: {refused:?}");
        };
        assert!(
            refused.to_string().contains("was not renamed to"),
            "{refused}"
        );
        assert_eq!(present(&database), before);
        assert_eq!(counts_at(&database), [1, 2]);
        let _ = std::fs::remove_dir_all(folder);
    }

    // Scenario: the user deleted all data, and the next open's deletion was
    // refused – the app does not start. "Start fresh" sets the state aside:
    // the marker goes with it, so the open after it finds no deletion asked
    // and starts empty; the set-aside state keeps the ask.
    #[test]
    fn a_deletion_asked_is_set_aside_with_the_state() {
        let (folder, database) = temp_database();
        a_state_at(&database, [1, 2]);
        crate::delete_at_next_open(&database).expect("the marker");

        let set_aside = set_aside_state(&database, AT_MS).expect("set aside");

        assert!(!lies_there(&beside(&database, DELETE_SUFFIX)));
        assert!(lies_there(&beside(&set_aside.path, DELETE_SUFFIX)));
        assert_eq!(
            crate::delete_if_asked(&database, &[]).expect("nothing asked"),
            crate::Deletion::NotAsked
        );
        assert_eq!(counts_at(&set_aside.path), [1, 2]);
        let _ = std::fs::remove_dir_all(folder);
    }

    // Scenario: the set-aside name's time, in UTC: the epoch, a leap day,
    // a day before the epoch, and a time's milliseconds dropped.
    #[test]
    fn the_time_is_written_in_utc() {
        assert_eq!(utc_stamp(0), "19700101T000000Z");
        assert_eq!(utc_stamp(951_868_799_000), "20000229T235959Z");
        assert_eq!(utc_stamp(-86_400_000), "19691231T000000Z");
        assert_eq!(utc_stamp(AT_MS), "20261128T103529Z");
    }
}
