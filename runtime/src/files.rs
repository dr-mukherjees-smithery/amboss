//! The values the models keep in files (`FileBytes`): what the runtime
//! knows of their files beside the store.
//!
//! A save writes the file of every value that has none yet – content
//! addressed, so an unchanged value is never written again and a value
//! moved between variants keeps its file –, then the rows, which name each
//! file by its key; once they landed, the files no row names any more are
//! removed. A failed file write fails the save, as a failed transaction
//! does: the rows never name a file that is not there.
//!
//! The load reads no file: the rows' values wait for theirs
//! (`FileBytes::Loading`), and the runtime's job `app files` reads them
//! after the start, lands them on the values that still wait, then removes
//! every file no row names – what a kill between a file and its rows left.
//! A save meanwhile writes a waiting value as its key: its file is neither
//! written nor removed.

use std::collections::{HashMap, HashSet};
use std::hash::Hash;

use amboss_core::{CoreSnapshot, FileKey};
use amboss_persistence::{PersistenceEffects, PersistenceError};

/// What the runtime knows of the files: which are there, which the saved
/// rows name, and whether their read is due.
pub(crate) struct FileBook<K> {
    /// The keys whose file is there: written by a save, or found by the
    /// read.
    on_disk: HashSet<FileKey>,
    /// The keys each model's saved rows name.
    named: HashMap<K, HashSet<FileKey>>,
    /// The files' read is due: after the load, after a reload.
    read_due: bool,
}

/// The keys a snapshot's rows name, by model – the files a save wrote for
/// it among them.
pub(crate) struct Named<K>(HashMap<K, HashSet<FileKey>>);

impl<K: Copy + Eq + Hash> FileBook<K> {
    /// The book after the load: the rows name `loading`, none of their
    /// files read yet. Their read is due, the sweep after it – for an app
    /// with a model that holds a value kept in a file.
    pub(crate) fn loaded(loading: Vec<(K, HashSet<FileKey>)>) -> Self {
        Self {
            read_due: !loading.is_empty(),
            named: loading.into_iter().collect(),
            on_disk: HashSet::new(),
        }
    }

    pub(crate) fn read_due(&self) -> bool {
        self.read_due
    }

    /// A reload of models from the store: their values wait for their
    /// files again.
    pub(crate) fn reloaded(&mut self) {
        self.read_due = !self.named.is_empty();
    }

    /// The files of `snapshot`'s values that have none yet, written; each
    /// value named by its key. The first failed write ends the save.
    pub(crate) fn write_files<A, S, P>(
        &mut self,
        store: &mut P,
        snapshot: &mut S,
    ) -> Result<Named<K>, PersistenceError>
    where
        A: amboss_core::Core<ModelKind = K>,
        S: CoreSnapshot<A>,
        P: PersistenceEffects,
    {
        let mut named: HashMap<K, HashSet<FileKey>> = snapshot
            .models_with_files()
            .into_iter()
            .map(|model| (model, HashSet::new()))
            .collect();
        let mut failed = None;
        snapshot.files_mut(&mut |model, value| {
            if failed.is_some() {
                return;
            }
            let Some((key, bytes)) = value.amboss_name_by_key() else {
                return;
            };
            named.entry(model).or_default().insert(key);
            if let Some(bytes) = bytes
                && !self.on_disk.contains(&key)
            {
                match store.write_file(&key, &bytes) {
                    Ok(()) => {
                        self.on_disk.insert(key);
                    }
                    Err(error) => failed = Some(error),
                }
            }
        });
        match failed {
            Some(error) => Err(error),
            None => Ok(Named(named)),
        }
    }

    /// The rows of `saved` landed: what they name is the models' now, and
    /// a file no row names any more is removed. A refused removal is
    /// logged – the next start's sweep removes it.
    pub(crate) fn saved<P: PersistenceEffects>(&mut self, store: &mut P, saved: Named<K>) {
        let mut no_longer = HashSet::new();
        for (model, keys) in saved.0 {
            if let Some(before) = self.named.insert(model, keys.clone()) {
                no_longer.extend(before.difference(&keys).copied());
            }
        }
        for key in no_longer {
            if !self.is_named(&key) {
                self.remove(store, &key);
            }
        }
    }

    /// The files read are there – those the rows still name.
    pub(crate) fn found(&mut self, keys: impl IntoIterator<Item = FileKey>) {
        let found: Vec<FileKey> = keys.into_iter().filter(|key| self.is_named(key)).collect();
        self.on_disk.extend(found);
    }

    /// Every file no row names removed – the read ended. Ends the read's
    /// due.
    pub(crate) fn sweep<P: PersistenceEffects>(
        &mut self,
        store: &mut P,
    ) -> Result<usize, PersistenceError> {
        let unnamed: Vec<FileKey> = store
            .file_keys()?
            .into_iter()
            .filter(|key| !self.is_named(key))
            .collect();
        for key in &unnamed {
            self.remove(store, key);
        }
        self.read_due = false;
        Ok(unnamed.len())
    }

    fn is_named(&self, key: &FileKey) -> bool {
        self.named.values().any(|keys| keys.contains(key))
    }

    fn remove<P: PersistenceEffects>(&mut self, store: &mut P, key: &FileKey) {
        self.on_disk.remove(key);
        if let Err(error) = store.remove_file(key) {
            log::warn!("the file of {key:?}, named by no row, was not removed: {error}");
        }
    }
}
