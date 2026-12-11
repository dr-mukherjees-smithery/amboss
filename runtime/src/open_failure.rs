//! Why an open failed, read off what failed: the store that did not open,
//! the state that did not load ([`store_failed`], [`reason_of_store`]), the
//! migrations that did not run ([`MigrationFailure`]), the open that
//! panicked ([`panicked`]). Each is an [`OpenFailed`]: its
//! [`OpenFailure`] and the app's error, whose text keeps what SQLite, the
//! file system or the migrations said.

use std::fmt;
use std::io;

use amboss_core::{CoreError, OpenFailed, OpenFailure};
use amboss_persistence::PersistenceError;
use rusqlite::ErrorCode;

/// The open failed at the store – it did not open, or the state did not
/// load: why ([`reason_of_store`]), and the app's error (`not_opened`)
/// with the reason, the store's text and what it says it came from.
pub fn store_failed<E: CoreError>(error: &PersistenceError) -> OpenFailed<E> {
    not_opened(reason_of_store(error), text_of(error))
}

/// The open panicked with `message`: a bug ([`OpenFailure::Panicked`]),
/// the app's error its `not_opened` with the panic's text.
pub fn panicked<E: CoreError>(message: &str) -> OpenFailed<E> {
    not_opened(OpenFailure::Panicked, message.to_string())
}

/// The open's failure for `reason`: the app's error (`not_opened`) names
/// the reason beside `text`.
fn not_opened<E: CoreError>(reason: OpenFailure, text: String) -> OpenFailed<E> {
    OpenFailed {
        reason,
        error: E::not_opened(reason, text),
    }
}

/// Why the store failed at the open:
///
/// - SQLite's code ([`reason_of_sqlite`]) where SQLite failed;
/// - the file system's ([`io::ErrorKind`]) where a file or a folder did
///   not open: no space (`StorageFull`, `QuotaExceeded`) is
///   [`OpenFailure::StorageFull`]; no permission, a read-only file system,
///   a file or folder busy, a folder where a file belongs or a file where
///   a folder does (`PermissionDenied`, `ReadOnlyFilesystem`,
///   `ResourceBusy`, `IsADirectory`, `NotADirectory`, `AlreadyExists`),
///   and a path that is not there ([`PersistenceError::FileNotFound`]) are
///   [`OpenFailure::NoAccess`]; any other kind is [`OpenFailure::Other`].
pub fn reason_of_store(error: &PersistenceError) -> OpenFailure {
    match error {
        PersistenceError::SqlError(error, _) => reason_of_sqlite(error),
        PersistenceError::IOError(error, _) => reason_of_io(error),
        PersistenceError::FileNotFound(_) => OpenFailure::NoAccess,
    }
}

/// Why SQLite failed at the open, by its result code
/// (<https://sqlite.org/rescode.html>) or rusqlite's error:
///
/// - `SQLITE_FULL`, and `SQLITE_IOERR_SHMSIZE` – the shared-memory file
///   not grown, which SQLite says "may indicate that the underlying
///   filesystem volume is out of space" –: [`OpenFailure::StorageFull`];
/// - `SQLITE_PERM`, `SQLITE_READONLY`, `SQLITE_BUSY`, `SQLITE_LOCKED`,
///   `SQLITE_CANTOPEN`, `SQLITE_PROTOCOL` (a lock lost to another
///   connection) and every other `SQLITE_IOERR` (the operating system
///   refused a read, a write, a lock – a device's data protection while it
///   is locked among them): [`OpenFailure::NoAccess`];
/// - `SQLITE_CORRUPT`, `SQLITE_NOTADB` – a damaged file, a file that is no
///   database –, and what the state's values or its schema give this build
///   that it cannot take: `SQLITE_ERROR` (a table or a column missing),
///   `SQLITE_CONSTRAINT`, `SQLITE_MISMATCH`, `SQLITE_TOOBIG`, and
///   rusqlite's conversions of a value read (`FromSqlConversionFailure`,
///   `IntegralValueOutOfRange`, `Utf8Error`, `InvalidColumnType`,
///   `InvalidColumnIndex`, `InvalidColumnName`, `QueryReturnedNoRows`):
///   [`OpenFailure::Unreadable`];
/// - any other – memory, an interruption, a misuse, a code SQLite adds –:
///   [`OpenFailure::Other`].
pub fn reason_of_sqlite(error: &rusqlite::Error) -> OpenFailure {
    // SQLite's own failure, the source of rusqlite's `SqliteFailure` and of
    // its `SqlInputError` (where SQLite names the statement's place).
    let failure = std::error::Error::source(error)
        .and_then(|source| source.downcast_ref::<rusqlite::ffi::Error>());
    if let Some(failure) = failure {
        return match failure.code {
            ErrorCode::DiskFull => OpenFailure::StorageFull,
            ErrorCode::SystemIoFailure
                if failure.extended_code == rusqlite::ffi::SQLITE_IOERR_SHMSIZE =>
            {
                OpenFailure::StorageFull
            }
            ErrorCode::PermissionDenied
            | ErrorCode::ReadOnly
            | ErrorCode::DatabaseBusy
            | ErrorCode::DatabaseLocked
            | ErrorCode::CannotOpen
            | ErrorCode::FileLockingProtocolFailed
            | ErrorCode::SystemIoFailure => OpenFailure::NoAccess,
            ErrorCode::DatabaseCorrupt
            | ErrorCode::NotADatabase
            | ErrorCode::Unknown
            | ErrorCode::ConstraintViolation
            | ErrorCode::TypeMismatch
            | ErrorCode::TooBig => OpenFailure::Unreadable,
            _ => OpenFailure::Other,
        };
    }
    match error {
        rusqlite::Error::FromSqlConversionFailure(..)
        | rusqlite::Error::IntegralValueOutOfRange(..)
        | rusqlite::Error::Utf8Error(_)
        | rusqlite::Error::InvalidColumnType(..)
        | rusqlite::Error::InvalidColumnIndex(_)
        | rusqlite::Error::InvalidColumnName(_)
        | rusqlite::Error::QueryReturnedNoRows => OpenFailure::Unreadable,
        _ => OpenFailure::Other,
    }
}

/// Why the file system failed at the open ([`reason_of_store`]).
fn reason_of_io(error: &io::Error) -> OpenFailure {
    match error.kind() {
        io::ErrorKind::StorageFull | io::ErrorKind::QuotaExceeded => OpenFailure::StorageFull,
        io::ErrorKind::PermissionDenied
        | io::ErrorKind::ReadOnlyFilesystem
        | io::ErrorKind::ResourceBusy
        | io::ErrorKind::IsADirectory
        | io::ErrorKind::NotADirectory
        | io::ErrorKind::AlreadyExists
        | io::ErrorKind::NotFound => OpenFailure::NoAccess,
        _ => OpenFailure::Other,
    }
}

/// `error`'s text and that of each error it came from, where its own does
/// not hold it already: what a user copies to report.
fn text_of(error: &(dyn std::error::Error + 'static)) -> String {
    let mut text = error.to_string();
    let mut source = error.source();
    while let Some(cause) = source {
        let said = cause.to_string();
        if !text.contains(&said) {
            text.push_str(": ");
            text.push_str(&said);
        }
        source = cause.source();
    }
    text
}

/// Why the app's migrations did not run on the state ([`crate::Migrate`]):
/// made by [`Self::newer_version`], [`Self::store`] or
/// [`Self::not_applicable`] – with the `refinery` feature, by
/// `run_refinery` –, its reason one of three.
#[derive(Debug)]
pub struct MigrationFailure {
    reason: OpenFailure,
    text: String,
}

impl MigrationFailure {
    /// The state was migrated by a newer build of the app: its last
    /// migration, `applied`, is past this build's last, `known`
    /// ([`OpenFailure::NewerVersion`]).
    pub fn newer_version(applied: u32, known: u32) -> Self {
        Self {
            reason: OpenFailure::NewerVersion,
            text: format!(
                "the state was migrated to version {applied} by a newer build; this build knows up to {known}"
            ),
        }
    }

    /// SQLite refused a statement of the migrations: why, as at any other
    /// part of the open ([`reason_of_sqlite`]).
    pub fn store(error: &rusqlite::Error) -> Self {
        Self {
            reason: reason_of_sqlite(error),
            text: text_of(error),
        }
    }

    /// The migrations do not apply to the state – one applied differs from
    /// this build's, one this build has was never applied, a migration of
    /// its own failed –: `text` says what ([`OpenFailure::Unreadable`]).
    pub fn not_applicable(text: impl Into<String>) -> Self {
        Self {
            reason: OpenFailure::Unreadable,
            text: text.into(),
        }
    }

    /// Why the open failed.
    pub fn reason(&self) -> OpenFailure {
        self.reason
    }

    /// The open's failure: why, and the app's error (`not_opened`) with
    /// the reason and the text.
    pub fn open_failed<E: CoreError>(self) -> OpenFailed<E> {
        not_opened(self.reason, self.text)
    }
}

impl fmt::Display for MigrationFailure {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.text)
    }
}

impl std::error::Error for MigrationFailure {}

/// SQLite's error in a migration: [`MigrationFailure::store`], so a
/// migration function can `?` its statements.
impl From<rusqlite::Error> for MigrationFailure {
    fn from(error: rusqlite::Error) -> Self {
        Self::store(&error)
    }
}

/// Runs refinery's `runner` on the state and says why it did not, as an
/// open's reason (refinery-core 0.8's `Runner::run`; the runner as
/// `refinery::embed_migrations!` makes it, aborting on a missing or a
/// divergent migration, refinery's default):
///
/// - a migration the state holds that this build lacks
///   (`Kind::MissingVersion` of an applied one) whose version is past this
///   build's last: [`MigrationFailure::newer_version`], with the state's
///   last applied version;
/// - SQLite's error under a statement (`Kind::Connection`, its source
///   rusqlite's): [`MigrationFailure::store`];
/// - any other – an applied migration this build's differs from
///   (`DivergentVersion`), one missing below this build's last, a
///   migration's name or version refinery refuses –:
///   [`MigrationFailure::not_applicable`] with refinery's text.
#[cfg(feature = "refinery")]
pub fn run_refinery(
    runner: &refinery_core::Runner,
    connection: &mut rusqlite::Connection,
) -> Result<(), MigrationFailure> {
    use refinery_core::error::Kind;

    let error = match runner.run(connection) {
        Ok(_) => return Ok(()),
        Err(error) => error,
    };
    let known = runner
        .get_migrations()
        .iter()
        .map(refinery_core::Migration::version)
        .max();
    Err(match error.kind() {
        Kind::MissingVersion(missing)
            if missing.applied_on().is_some()
                && known.is_none_or(|known| missing.version() > known) =>
        {
            let applied = runner
                .get_last_applied_migration(connection)
                .ok()
                .flatten()
                .map_or(missing.version(), |last| last.version());
            MigrationFailure::newer_version(applied, known.unwrap_or(0))
        }
        Kind::Connection(_, source) => match source.downcast_ref::<rusqlite::Error>() {
            Some(sqlite) => MigrationFailure {
                reason: reason_of_sqlite(sqlite),
                text: text_of(&error),
            },
            None => MigrationFailure::not_applicable(text_of(&error)),
        },
        _ => MigrationFailure::not_applicable(text_of(&error)),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sqlite(code: std::ffi::c_int) -> rusqlite::Error {
        rusqlite::Error::SqliteFailure(rusqlite::ffi::Error::new(code), None)
    }

    // Scenario: SQLite fails at an open with each result code a phone's
    // store gives; the open's reason follows the code: full, no access,
    // unreadable – and a cause Amboss names none for is other.
    #[test]
    fn sqlite_s_code_names_the_reason() {
        use rusqlite::ffi;
        let cases = [
            (ffi::SQLITE_FULL, OpenFailure::StorageFull),
            (ffi::SQLITE_IOERR_SHMSIZE, OpenFailure::StorageFull),
            (ffi::SQLITE_PERM, OpenFailure::NoAccess),
            (ffi::SQLITE_READONLY, OpenFailure::NoAccess),
            (ffi::SQLITE_BUSY, OpenFailure::NoAccess),
            (ffi::SQLITE_LOCKED, OpenFailure::NoAccess),
            (ffi::SQLITE_CANTOPEN, OpenFailure::NoAccess),
            (ffi::SQLITE_PROTOCOL, OpenFailure::NoAccess),
            (ffi::SQLITE_IOERR_READ, OpenFailure::NoAccess),
            (ffi::SQLITE_CORRUPT, OpenFailure::Unreadable),
            (ffi::SQLITE_NOTADB, OpenFailure::Unreadable),
            (ffi::SQLITE_ERROR, OpenFailure::Unreadable),
            (ffi::SQLITE_CONSTRAINT, OpenFailure::Unreadable),
            (ffi::SQLITE_MISMATCH, OpenFailure::Unreadable),
            (ffi::SQLITE_NOMEM, OpenFailure::Other),
            (ffi::SQLITE_INTERRUPT, OpenFailure::Other),
            (ffi::SQLITE_MISUSE, OpenFailure::Other),
        ];
        for (code, reason) in cases {
            assert_eq!(reason_of_sqlite(&sqlite(code)), reason, "code {code}");
        }
        assert_eq!(
            reason_of_sqlite(&rusqlite::Error::InvalidColumnType(
                0,
                "pages".to_string(),
                rusqlite::types::Type::Text
            )),
            OpenFailure::Unreadable
        );
        assert_eq!(
            reason_of_sqlite(&rusqlite::Error::QueryReturnedNoRows),
            OpenFailure::Unreadable
        );
    }

    // Scenario: the file system refuses a folder or a file of the store;
    // its kind names the reason, and the store's text keeps the system's.
    #[test]
    fn the_file_system_s_kind_names_the_reason() {
        let io = |kind: io::ErrorKind| {
            PersistenceError::IOError(io::Error::new(kind, "the system says so"), "x".into())
        };
        let cases = [
            (io(io::ErrorKind::StorageFull), OpenFailure::StorageFull),
            (io(io::ErrorKind::QuotaExceeded), OpenFailure::StorageFull),
            (io(io::ErrorKind::PermissionDenied), OpenFailure::NoAccess),
            (io(io::ErrorKind::ReadOnlyFilesystem), OpenFailure::NoAccess),
            (io(io::ErrorKind::NotADirectory), OpenFailure::NoAccess),
            (io(io::ErrorKind::AlreadyExists), OpenFailure::NoAccess),
            (
                PersistenceError::FileNotFound("x".into()),
                OpenFailure::NoAccess,
            ),
            (io(io::ErrorKind::Other), OpenFailure::Other),
        ];
        for (error, reason) in cases {
            assert_eq!(reason_of_store(&error), reason, "{error:?}");
        }
        assert_eq!(
            text_of(&io(io::ErrorKind::PermissionDenied)),
            "Cannot read the file from path: x: the system says so"
        );
    }

    // Scenario: a migration function tells why it did not run: a state of
    // a newer build, SQLite's error, migrations that do not apply – each
    // its reason, its text the open's.
    #[test]
    fn a_migration_failure_keeps_its_reason_and_text() {
        let newer = MigrationFailure::newer_version(5, 3);
        assert_eq!(newer.reason(), OpenFailure::NewerVersion);
        assert_eq!(
            newer.to_string(),
            "the state was migrated to version 5 by a newer build; this build knows up to 3"
        );
        assert_eq!(
            MigrationFailure::from(sqlite(rusqlite::ffi::SQLITE_FULL)).reason(),
            OpenFailure::StorageFull
        );
        let refused = MigrationFailure::not_applicable("V2 differs");
        assert_eq!(
            (refused.reason(), refused.to_string()),
            (OpenFailure::Unreadable, "V2 differs".to_string())
        );
    }

    #[cfg(feature = "refinery")]
    mod refinery {
        use super::super::*;
        use refinery_core::{Migration, Runner};

        fn migration(name: &str, sql: &str) -> Migration {
            Migration::unapplied(name, sql).expect("a migration's name")
        }

        fn first() -> Migration {
            migration("V1__first", "CREATE TABLE first (x INTEGER);")
        }

        fn second() -> Migration {
            migration("V2__second", "CREATE TABLE second (x INTEGER);")
        }

        // Scenario: a build of migrations 1 and 2 migrated the state; a
        // build of migration 1 runs on it: the state is of a newer version,
        // 2 past 1. A build of all three runs on it: migrated, no failure.
        #[test]
        fn a_state_a_newer_build_migrated_is_of_a_newer_version() {
            let mut connection = rusqlite::Connection::open_in_memory().expect("a database");
            run_refinery(&Runner::new(&[first(), second()]), &mut connection)
                .expect("the newer build migrates");
            let failure =
                run_refinery(&Runner::new(&[first()]), &mut connection).expect_err("too old");
            assert_eq!(failure.reason(), OpenFailure::NewerVersion);
            assert!(failure.to_string().contains("version 2"), "{failure}");
            assert!(failure.to_string().contains("up to 1"), "{failure}");
            let third = migration("V3__third", "CREATE TABLE third (x INTEGER);");
            run_refinery(&Runner::new(&[first(), second(), third]), &mut connection)
                .expect("a newest build migrates");
        }

        // Scenario: the state holds migration 1 as another build wrote it;
        // this build's migration 1 differs: the migrations do not apply,
        // the state is unreadable for this build, refinery's text kept. A
        // migration 2 whose statement SQLite refuses is unreadable too.
        #[test]
        fn migrations_that_do_not_apply_leave_the_state_unreadable() {
            let mut connection = rusqlite::Connection::open_in_memory().expect("a database");
            run_refinery(&Runner::new(&[first()]), &mut connection).expect("migrated");
            let other = migration("V1__first", "CREATE TABLE other (x INTEGER);");
            let failure =
                run_refinery(&Runner::new(&[other]), &mut connection).expect_err("divergent");
            assert_eq!(failure.reason(), OpenFailure::Unreadable);
            assert!(failure.to_string().contains("different"), "{failure}");
            let broken = migration("V2__broken", "CREATE TABLE first (x INTEGER);");
            let failure = run_refinery(&Runner::new(&[first(), broken]), &mut connection)
                .expect_err("a table twice");
            assert_eq!(failure.reason(), OpenFailure::Unreadable);
            assert!(failure.to_string().contains("already exists"), "{failure}");
        }
    }
}
