use std::collections::HashMap;

use serde::{Deserialize, Serialize};

use crate::sealed_parts_file::Label;
use crate::{DomainModel, EventOutcome};

// A model of the composite shape whose fields are private: the store a
// newtype with a private map, keyed by a struct with private fields, its
// values' payloads private too – each holds its key, the load puts it
// back through the store's `insert_entry`.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize, amboss_generator::Model)]
pub struct LedgerModel {
    #[persist]
    entries: Entries,
    #[ephemeral]
    opened: u32,
    #[persist]
    access: Access,
}

#[amboss_generator::validated]
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Entries {
    store: HashMap<EntryKey, Entry>,
}

impl Entries {
    pub fn insert_entry(&mut self, entry: Entry) {
        let key = match &entry {
            Entry::Lost(lost) => lost.key.clone(),
            Entry::Kept(kept) => kept.key.clone(),
        };
        self.store.insert(key, entry);
    }
}

#[amboss_generator::validated]
#[derive(Clone, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct EntryKey {
    book: u64,
    serial: u64,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub enum Entry {
    Lost(LostEntry),
    Kept(KeptEntry),
}

#[amboss_generator::validated]
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct LostEntry {
    key: EntryKey,
    reason: String,
}

#[amboss_generator::validated]
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct KeptEntry {
    key: EntryKey,
    title: Label,
    copies: u32,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub enum Access {
    #[default]
    Open,
    Closed,
}

#[derive(thiserror::Error, Debug, Clone, PartialEq, Serialize, Deserialize)]
pub enum LedgerModelProcessingError {}

impl LedgerModel {
    /// Keeps an entry, marks the one after it lost, closes the ledger.
    pub fn keep(
        &mut self,
        book: u64,
        serial: u64,
        title: String,
    ) -> Result<EventOutcome, LedgerModelProcessingError> {
        self.entries.insert_entry(Entry::Kept(KeptEntry {
            key: EntryKey { book, serial },
            title: Label::new(&title),
            copies: 3,
        }));
        self.entries.insert_entry(Entry::Lost(LostEntry {
            key: EntryKey {
                book,
                serial: serial + 1,
            },
            reason: "torn".to_string(),
        }));
        self.access = Access::Closed;
        self.opened += 1;
        Ok(EventOutcome::no_further_follow_ups())
    }

    /// Every entry as text, by its key, and the access.
    pub fn kept(&self) -> Result<String, LedgerModelProcessingError> {
        let mut entries: Vec<_> = self
            .entries
            .store
            .iter()
            .map(|(key, entry)| {
                let shown = match entry {
                    Entry::Lost(lost) => format!("lost, {}", lost.reason),
                    Entry::Kept(kept) => format!("{} x{}", kept.title.text(), kept.copies),
                };
                format!("{}/{}: {shown}", key.book, key.serial)
            })
            .collect();
        entries.sort();
        Ok(format!("{entries:?} {:?} {}", self.access, self.opened))
    }
}
