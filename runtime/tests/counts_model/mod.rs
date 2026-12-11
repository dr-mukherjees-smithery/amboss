use std::collections::HashMap;

use crate::{DomainModel, EventOutcome};

/// The byte path's fixture model: counts per key, and a note no view
/// reads.
#[derive(
    Clone, Debug, Default, PartialEq, serde::Serialize, serde::Deserialize, amboss_generator::Model,
)]
pub struct CountsModel {
    #[persist]
    pub counts: HashMap<u64, Count>,
    /// Ephemeral: changed by `note`, read by no view.
    #[ephemeral]
    pub noted: u32,
}

#[derive(Clone, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct Count {
    pub count: u32,
}

/// A key of at most [`SmallKey::MOST`]: made by its validating function
/// only, so a shell's key is checked by it.
#[amboss_generator::validated(by = try_new)]
#[derive(Clone, Copy, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct SmallKey(u64);

impl SmallKey {
    /// The largest key.
    pub const MOST: u64 = 99;

    pub fn try_new(key: u64) -> Result<Self, KeyTooLarge> {
        if key > Self::MOST {
            return Err(KeyTooLarge { most: Self::MOST });
        }
        Ok(Self(key))
    }
}

/// A key above the most: the error a shell's key is refused with.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct KeyTooLarge {
    pub most: u64,
}

impl std::fmt::Display for KeyTooLarge {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "a key is at most {}", self.most)
    }
}

#[derive(thiserror::Error, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum CountsModelProcessingError {
    #[error("refused to count {0}")]
    Refused(u64),
}

#[amboss_generator::model]
impl CountsModel {
    /// Counts `key` once more.
    pub fn count(
        #[field] counts: &mut HashMap<u64, Count>,
        key: u64,
    ) -> Result<EventOutcome, CountsModelProcessingError> {
        counts.entry(key).or_insert(Count { count: 0 }).count += 1;
        Ok(EventOutcome::no_further_follow_ups())
    }

    /// Refuses to count `key`: a change that fails.
    pub fn refuse(key: u64) -> Result<EventOutcome, CountsModelProcessingError> {
        Err(CountsModelProcessingError::Refused(key))
    }

    /// Changes what no view reads.
    pub fn note(#[field] noted: &mut u32) -> Result<EventOutcome, CountsModelProcessingError> {
        *noted += 1;
        Ok(EventOutcome::no_further_follow_ups())
    }

    /// Counts `key` once more, a key its validating function took.
    pub fn tally(
        #[field] counts: &mut HashMap<u64, Count>,
        key: SmallKey,
    ) -> Result<EventOutcome, CountsModelProcessingError> {
        counts.entry(key.0).or_insert(Count { count: 0 }).count += 1;
        Ok(EventOutcome::no_further_follow_ups())
    }

    /// Every count added up.
    pub fn total(#[field] counts: &HashMap<u64, Count>) -> Result<u32, CountsModelProcessingError> {
        Ok(counts.values().map(|count| count.count).sum())
    }
}
