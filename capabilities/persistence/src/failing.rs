//! A persistence double for tests: SQLite in memory that a test makes
//! fail, fill and hold – the store an app's scenarios of a failing save
//! run on, and the runtime's own.

use std::collections::HashMap;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError, TryLockError};
use std::time::{Duration, Instant};

use rusqlite::Connection;

use crate::{
    FailureKind, FileKey, GivenUp, LastingCause, PersistenceEffects, PersistenceError, Reserve,
};

const PATH: &str = "memory://failing";

/// [`PersistenceEffects`] over SQLite in memory, shared with the test:
/// cloned handles are one store, so a test keeps one and hands the other
/// to the app. On the test's request
///
/// * every write fails, passing or lasting ([`Self::fail_writes`]) – or
///   only the rows' transaction, after the files landed
///   ([`Self::fail_rows`]: a kill between the two);
/// * the storage is full ([`Self::fill`],
///   [`Self::fill_beyond_the_reserve`]), with or without a reserve of
///   space ([`Self::with_reserve`]) – what a full storage is to
///   [`crate::SqlitePersistence`];
/// * the writes land again ([`Self::let_writes_land`]);
/// * a write waits inside the store, made and not committed
///   ([`Self::hold_writes`], [`Self::release_writes`]) – the test waits
///   for it by [`Self::wait_for_write`], woken when it comes, no sleep.
///
/// The test reads what landed past the app ([`Self::read`]) and counts the
/// transactions tried and the askings for the reserve
/// ([`Self::transactions`], [`Self::give_ups`], [`Self::restores`]). The
/// values kept in files lie in memory beside the database: written, read,
/// removed and listed as a folder's ([`Self::file_writes`],
/// [`Self::lose_files`] – a backup restored without them).
#[derive(Clone)]
pub struct FailingPersistence(Arc<Shared>);

struct Shared {
    /// Not `Sync` by itself; an app's runtime shares its capabilities
    /// across threads.
    connection: Mutex<Connection>,
    state: Mutex<State>,
    /// Woken when a write comes to wait, and when the gate opens.
    told: Condvar,
    transactions: AtomicUsize,
    give_ups: AtomicUsize,
    restores: AtomicUsize,
    /// The values kept in files.
    files: Mutex<HashMap<FileKey, Vec<u8>>>,
    file_writes: AtomicUsize,
}

struct State {
    /// While set, every write fails as this ([`FailingPersistence::fail_writes`]).
    failing: Option<FailureKind>,
    /// While set, the rows' transactions fail as this, the files land
    /// ([`FailingPersistence::fail_rows`]).
    failing_rows: Option<FailureKind>,
    space: Space,
    reserve: Reserve,
    /// Closed: a write waits before its commit.
    held: bool,
    /// The writes waiting in the gate now.
    waiting: usize,
}

/// The storage the store stands on.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Space {
    /// Room for everything.
    Free,
    /// Writes land; there is no room to make a reserve.
    Tight,
    /// Full: every write is refused, until the reserve's space is free.
    Full,
    /// Full, and more than the reserve holds is needed.
    FullBeyondTheReserve,
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

fn sqlite_error(error: rusqlite::Error) -> PersistenceError {
    PersistenceError::SqlError(error, PATH.to_owned())
}

/// SQLite's own failure of `code`, as the store's.
fn sqlite_failure(code: std::ffi::c_int) -> PersistenceError {
    sqlite_error(rusqlite::Error::SqliteFailure(
        rusqlite::ffi::Error::new(code),
        None,
    ))
}

/// A failure a caller reads as `kind` ([`PersistenceError::kind`]).
fn failure_of(kind: FailureKind) -> PersistenceError {
    match kind {
        FailureKind::Passing => PersistenceError::IOError(
            std::io::Error::other("the write was interrupted"),
            PATH.to_owned(),
        ),
        FailureKind::Lasting(LastingCause::NoSpace) => sqlite_failure(rusqlite::ffi::SQLITE_FULL),
        FailureKind::Lasting(LastingCause::NoPermission) => {
            sqlite_failure(rusqlite::ffi::SQLITE_PERM)
        }
        FailureKind::Lasting(LastingCause::ReadOnly) => {
            sqlite_failure(rusqlite::ffi::SQLITE_READONLY)
        }
    }
}

impl Default for FailingPersistence {
    fn default() -> Self {
        Self::new()
    }
}

impl FailingPersistence {
    /// A store with room for everything, keeping no reserve; its writes
    /// land.
    ///
    /// # Panics
    /// When SQLite opens no database in memory.
    pub fn new() -> Self {
        Self::standing_on(Reserve::None)
    }

    /// A store that keeps a reserve of space, whole.
    ///
    /// # Panics
    /// When SQLite opens no database in memory.
    pub fn with_reserve() -> Self {
        Self::standing_on(Reserve::Kept)
    }

    fn standing_on(reserve: Reserve) -> Self {
        let connection =
            Connection::open_in_memory().expect("SQLite opens a database in memory for a test");
        Self(Arc::new(Shared {
            connection: Mutex::new(connection),
            state: Mutex::new(State {
                failing: None,
                failing_rows: None,
                space: Space::Free,
                reserve,
                held: false,
                waiting: 0,
            }),
            told: Condvar::new(),
            transactions: AtomicUsize::new(0),
            give_ups: AtomicUsize::new(0),
            restores: AtomicUsize::new(0),
            files: Mutex::new(HashMap::new()),
            file_writes: AtomicUsize::new(0),
        }))
    }

    /// From now on every write fails as `kind` – a failure that may pass,
    /// or one that lasts for its cause – and writes nothing, whatever the
    /// storage: giving up a reserve does not help it. Until
    /// [`Self::let_writes_land`].
    pub fn fail_writes(&self, kind: FailureKind) {
        lock(&self.0.state).failing = Some(kind);
    }

    /// From now on the rows' transactions fail as `kind`, while the files
    /// of the values kept in files land – what a kill between the file and
    /// the row leaves. Until [`Self::let_writes_land`].
    pub fn fail_rows(&self, kind: FailureKind) {
        lock(&self.0.state).failing_rows = Some(kind);
    }

    /// From now on the storage is full: every write is refused
    /// ([`LastingCause::NoSpace`]) until the store's reserve is given up
    /// – then writes land, and there is no room to make the reserve again
    /// – or [`Self::let_writes_land`]. A store without a reserve stays
    /// full.
    pub fn fill(&self) {
        lock(&self.0.state).space = Space::Full;
    }

    /// From now on the storage is full and needs more than the reserve
    /// holds: giving it up frees nothing a write could use.
    pub fn fill_beyond_the_reserve(&self) {
        lock(&self.0.state).space = Space::FullBeyondTheReserve;
    }

    /// The writes land again: no failure ([`Self::fail_writes`]), room for
    /// everything ([`Self::fill`]) – also for making a spent reserve again.
    pub fn let_writes_land(&self) {
        let mut state = lock(&self.0.state);
        state.failing = None;
        state.failing_rows = None;
        state.space = Space::Free;
    }

    /// From now on a write waits inside the store: its transaction made,
    /// not committed – nothing of it has landed, and what the app changes
    /// meanwhile is not in it. A write that fails does not wait.
    pub fn hold_writes(&self) {
        lock(&self.0.state).held = true;
    }

    /// The waiting writes commit, and every later one at once
    /// ([`Self::hold_writes`]).
    pub fn release_writes(&self) {
        lock(&self.0.state).held = false;
        self.0.told.notify_all();
    }

    /// How many writes wait in the store right now.
    pub fn waiting_writes(&self) -> usize {
        lock(&self.0.state).waiting
    }

    /// Waits until a write waits in the store, at most `within`; whether
    /// one does. A test holds the writes, lets the app go on, and asks
    /// this before it looks at the app – instead of sleeping and hoping.
    pub fn wait_for_write(&self, within: Duration) -> bool {
        let deadline = Instant::now() + within;
        let mut state = lock(&self.0.state);
        while state.waiting == 0 {
            let left = deadline.saturating_duration_since(Instant::now());
            if left.is_zero() {
                return false;
            }
            state = self
                .0
                .told
                .wait_timeout(state, left)
                .unwrap_or_else(PoisonError::into_inner)
                .0;
        }
        true
    }

    /// The transactions tried so far – landed, failed or refused.
    pub fn transactions(&self) -> usize {
        self.0.transactions.load(Ordering::SeqCst)
    }

    /// How often the reserve was asked to be given up.
    pub fn give_ups(&self) -> usize {
        self.0.give_ups.load(Ordering::SeqCst)
    }

    /// How often the reserve was asked to be made again.
    pub fn restores(&self) -> usize {
        self.0.restores.load(Ordering::SeqCst)
    }

    /// The files written so far – landed or refused.
    pub fn file_writes(&self) -> usize {
        self.0.file_writes.load(Ordering::SeqCst)
    }

    /// Every file of the values kept in files is gone – a backup restored
    /// without them, a folder deleted –; the rows stay.
    pub fn lose_files(&self) {
        lock(&self.0.files).clear();
    }

    /// What landed in the store, read past the app: `read` runs in a
    /// transaction of its own, which is rolled back.
    ///
    /// # Panics
    /// When a write is held open ([`Self::hold_writes`]) – it holds the
    /// database, so the read would wait for a release the test has not
    /// made: release first –, and when SQLite begins no transaction.
    pub fn read<T>(&self, read: impl FnOnce(&rusqlite::Transaction<'_>) -> T) -> T {
        let mut connection = match self.0.connection.try_lock() {
            Ok(connection) => connection,
            Err(TryLockError::Poisoned(poisoned)) => poisoned.into_inner(),
            Err(TryLockError::WouldBlock) => {
                assert_eq!(
                    self.waiting_writes(),
                    0,
                    "a write is held open: release the writes before reading the store"
                );
                lock(&self.0.connection)
            }
        };
        let tx = connection
            .transaction()
            .expect("SQLite begins a transaction on the test's store");
        read(&tx)
    }

    /// Waits in the gate while it is closed.
    fn wait_while_held(&self) {
        let mut state = lock(&self.0.state);
        if !state.held {
            return;
        }
        state.waiting += 1;
        self.0.told.notify_all();
        while state.held {
            state = self
                .0
                .told
                .wait(state)
                .unwrap_or_else(PoisonError::into_inner);
        }
        state.waiting -= 1;
    }

    /// What the store answers a write of the rows with before it is
    /// tried, if it fails now.
    fn refusal(&self) -> Option<PersistenceError> {
        let failing_rows = lock(&self.0.state).failing_rows;
        if let Some(kind) = failing_rows {
            return Some(failure_of(kind));
        }
        self.file_refusal()
    }

    /// What the store answers any write with – a file's too – before it is
    /// tried, if it fails now.
    fn file_refusal(&self) -> Option<PersistenceError> {
        let state = lock(&self.0.state);
        if let Some(kind) = state.failing {
            return Some(failure_of(kind));
        }
        matches!(state.space, Space::Full | Space::FullBeyondTheReserve)
            .then(|| sqlite_failure(rusqlite::ffi::SQLITE_FULL))
    }
}

impl PersistenceEffects for FailingPersistence {
    fn with_transaction<F, T>(&mut self, f: F) -> Result<T, PersistenceError>
    where
        F: FnOnce(&mut rusqlite::Transaction) -> rusqlite::Result<T>,
    {
        self.0.transactions.fetch_add(1, Ordering::SeqCst);
        if let Some(refused) = self.refusal() {
            return Err(refused);
        }
        let mut connection = lock(&self.0.connection);
        let mut tx = connection.transaction().map_err(sqlite_error)?;
        let value = f(&mut tx).map_err(sqlite_error)?;
        self.wait_while_held();
        tx.commit().map_err(sqlite_error)?;
        Ok(value)
    }

    fn migrate<F>(&mut self, apply: F) -> Result<(), PersistenceError>
    where
        F: FnOnce(&mut rusqlite::Connection) -> Result<(), String>,
    {
        apply(&mut lock(&self.0.connection))
            .map_err(|error| PersistenceError::IOError(std::io::Error::other(error), PATH.into()))
    }

    fn reserve(&self) -> Reserve {
        lock(&self.0.state).reserve
    }

    fn give_up_reserve(&mut self) -> GivenUp {
        self.0.give_ups.fetch_add(1, Ordering::SeqCst);
        let mut state = lock(&self.0.state);
        if state.reserve != Reserve::Kept {
            return GivenUp::Nothing;
        }
        state.reserve = Reserve::Spent;
        if state.space == Space::Full {
            state.space = Space::Tight;
        }
        GivenUp::Freed
    }

    fn restore_reserve(&mut self) -> Reserve {
        self.0.restores.fetch_add(1, Ordering::SeqCst);
        let mut state = lock(&self.0.state);
        if state.reserve == Reserve::Spent && state.space == Space::Free {
            state.reserve = Reserve::Kept;
        }
        state.reserve
    }

    fn write_file(&mut self, key: &FileKey, bytes: &[u8]) -> Result<(), PersistenceError> {
        self.0.file_writes.fetch_add(1, Ordering::SeqCst);
        if let Some(refused) = self.file_refusal() {
            return Err(refused);
        }
        lock(&self.0.files).insert(*key, bytes.to_vec());
        Ok(())
    }

    fn read_file(&self, key: &FileKey) -> Result<Option<Vec<u8>>, PersistenceError> {
        Ok(lock(&self.0.files).get(key).cloned())
    }

    fn remove_file(&mut self, key: &FileKey) -> Result<(), PersistenceError> {
        lock(&self.0.files).remove(key);
        Ok(())
    }

    fn file_keys(&self) -> Result<Vec<FileKey>, PersistenceError> {
        Ok(lock(&self.0.files).keys().copied().collect())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const WITHIN: Duration = Duration::from_secs(5);

    fn migrated() -> FailingPersistence {
        let mut store = FailingPersistence::new();
        store
            .migrate(|connection| {
                connection
                    .execute_batch("CREATE TABLE notes (id INTEGER PRIMARY KEY, text TEXT);")
                    .map_err(|error| error.to_string())
            })
            .expect("the table is made");
        store
    }

    fn write(store: &mut FailingPersistence, text: &str) -> Result<(), PersistenceError> {
        store.with_transaction(|tx| {
            tx.execute("INSERT INTO notes (text) VALUES (?1)", [text])
                .map(|_| ())
        })
    }

    fn notes(store: &FailingPersistence) -> Vec<String> {
        store.read(|tx| {
            let mut rows = tx
                .prepare("SELECT text FROM notes ORDER BY id")
                .expect("the query");
            rows.query_map([], |row| row.get(0))
                .expect("the rows")
                .collect::<Result<_, _>>()
                .expect("the texts")
        })
    }

    // Scenario: a test hands the app one handle of the store and keeps the
    // other. What the app writes through its handle, the test reads past
    // it; every transaction is counted; a read leaves nothing behind.
    #[test]
    fn a_write_lands_and_is_read_past_the_app() {
        let store = migrated();
        let mut apps = store.clone();
        write(&mut apps, "a").expect("lands");
        write(&mut apps, "b").expect("lands");
        assert_eq!(notes(&store), ["a", "b"]);
        assert_eq!(store.transactions(), 2);
        store.read(|tx| tx.execute("DELETE FROM notes", []).expect("deleted"));
        assert_eq!(notes(&store), ["a", "b"], "a read is rolled back");
    }

    // Scenario: the writes fail on request – passing, then lasting for
    // each cause. A caller reads the failure as the kind the test named,
    // nothing is written, the transaction is counted as tried; let land
    // again, the write lands.
    #[test]
    fn writes_fail_as_the_kind_named_and_write_nothing() {
        let mut store = migrated();
        for kind in [
            FailureKind::Passing,
            FailureKind::Lasting(LastingCause::NoSpace),
            FailureKind::Lasting(LastingCause::NoPermission),
            FailureKind::Lasting(LastingCause::ReadOnly),
        ] {
            store.fail_writes(kind);
            let failed = write(&mut store, "lost").expect_err("the write fails");
            assert_eq!(failed.kind(), kind, "{failed}");
        }
        assert_eq!(store.transactions(), 4);
        assert!(notes(&store).is_empty());
        store.let_writes_land();
        write(&mut store, "kept").expect("lands");
        assert_eq!(notes(&store), ["kept"]);
    }

    // Scenario: the storage fills up under a store that keeps a reserve.
    // A write is refused for lack of space; the reserve given up, the
    // write lands, and the reserve cannot be made again while the storage
    // is that tight – only once there is room.
    #[test]
    fn a_full_storage_refuses_until_the_reserve_is_given_up() {
        let mut store = FailingPersistence::with_reserve();
        store.fill();
        let refused = store.with_transaction(|_| Ok(())).expect_err("full");
        assert_eq!(refused.kind(), FailureKind::Lasting(LastingCause::NoSpace));
        assert_eq!(store.give_up_reserve(), GivenUp::Freed);
        assert_eq!(store.reserve(), Reserve::Spent);
        store
            .with_transaction(|_| Ok(()))
            .expect("lands on the freed space");
        assert_eq!(store.give_up_reserve(), GivenUp::Nothing, "spent already");
        assert_eq!(store.restore_reserve(), Reserve::Spent, "no room for it");
        store.let_writes_land();
        assert_eq!(store.restore_reserve(), Reserve::Kept);
        assert_eq!((store.give_ups(), store.restores()), (2, 2));
    }

    // Scenario: the storage is full beyond what the reserve holds, and a
    // store without a reserve stands on a full storage: giving up frees
    // nothing a write could use, the writes stay refused.
    #[test]
    fn a_reserve_does_not_help_beyond_its_size_and_none_is_given_where_none_is() {
        let mut store = FailingPersistence::with_reserve();
        store.fill_beyond_the_reserve();
        assert_eq!(store.give_up_reserve(), GivenUp::Freed);
        assert!(store.with_transaction(|_| Ok(())).is_err());

        let mut bare = FailingPersistence::new();
        bare.fill();
        assert_eq!(bare.give_up_reserve(), GivenUp::Nothing);
        assert_eq!(bare.reserve(), Reserve::None);
        assert!(bare.with_transaction(|_| Ok(())).is_err());
    }

    // Scenario: the disk is slow. With the writes held, a write waits
    // inside the store – the test sees it waiting, no sleep –, made and
    // not committed. Let go, it commits and is read; a later write does
    // not wait.
    #[test]
    fn a_held_write_waits_before_its_commit_until_let_go() {
        let store = migrated();
        store.hold_writes();
        std::thread::scope(|scope| {
            let mut apps = store.clone();
            let writing = scope.spawn(move || write(&mut apps, "slow"));
            assert!(store.wait_for_write(WITHIN), "the write waits");
            assert_eq!(store.waiting_writes(), 1);
            assert!(!writing.is_finished(), "the write is held");
            store.release_writes();
            writing.join().expect("no panic").expect("lands");
        });
        assert_eq!(store.waiting_writes(), 0);
        assert_eq!(notes(&store), ["slow"]);
        let mut apps = store.clone();
        write(&mut apps, "fast").expect("lands at once");
        assert!(!store.wait_for_write(Duration::from_millis(20)));
    }

    // Scenario: the writes are held and made to fail. A failing write
    // does not wait – it was never made –, and nothing waits in the store.
    #[test]
    fn a_failing_write_does_not_wait_in_the_hold() {
        let mut store = migrated();
        store.hold_writes();
        store.fail_writes(FailureKind::Passing);
        assert!(write(&mut store, "lost").is_err());
        assert_eq!(store.waiting_writes(), 0);
        store.release_writes();
        store.let_writes_land();
        assert!(notes(&store).is_empty());
    }

    // Scenario: a test reads the store while a write is held open. The
    // write holds the database, so the read would never return: it says
    // so instead of hanging the test.
    #[test]
    fn reading_while_a_write_is_held_open_says_so() {
        let store = migrated();
        store.hold_writes();
        std::thread::scope(|scope| {
            let mut apps = store.clone();
            let writing = scope.spawn(move || write(&mut apps, "slow"));
            assert!(store.wait_for_write(WITHIN));
            let read = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| notes(&store)));
            let message = read.expect_err("the read is refused");
            let message = message
                .downcast_ref::<String>()
                .cloned()
                .unwrap_or_default();
            assert!(message.contains("a write is held open"), "{message}");
            store.release_writes();
            writing.join().expect("no panic").expect("lands");
        });
    }

    // Scenario: the values kept in files lie beside the rows, shared by
    // the handles. A full storage and failing writes refuse a file too;
    // failing rows let the files land – what a kill between the two
    // leaves. Lost, the files are gone and the rows stay; every write is
    // counted.
    #[test]
    fn files_land_beside_the_rows_and_fail_as_writes_do() {
        let store = migrated();
        let mut apps = store.clone();
        let key = FileKey::of(b"thumbnail");
        apps.write_file(&key, b"thumbnail").expect("lands");
        assert_eq!(
            store.read_file(&key).expect("read"),
            Some(b"thumbnail".to_vec())
        );
        assert_eq!(store.file_keys().expect("listed"), vec![key]);

        store.fill();
        let refused = apps.write_file(&FileKey::of(b"b"), b"b");
        assert_eq!(
            refused.expect_err("full").kind(),
            FailureKind::Lasting(LastingCause::NoSpace)
        );
        store.let_writes_land();
        store.fail_writes(FailureKind::Passing);
        assert!(apps.write_file(&FileKey::of(b"b"), b"b").is_err());
        store.let_writes_land();

        store.fail_rows(FailureKind::Passing);
        apps.write_file(&FileKey::of(b"c"), b"c")
            .expect("a file lands while the rows fail");
        assert!(write(&mut apps, "row").is_err(), "the rows fail");
        store.let_writes_land();

        write(&mut apps, "kept").expect("lands");
        store.lose_files();
        assert_eq!(store.file_keys().expect("listed"), Vec::new());
        assert_eq!(notes(&store), ["kept"], "the rows stay");
        apps.remove_file(&key).expect("none there is no failure");
        assert_eq!(store.file_writes(), 4);
    }
}
