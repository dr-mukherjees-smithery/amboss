use std::collections::HashMap;

use crate::{DomainModel, EventOutcome};

/// The transport's fixture model, the runtime's byte tests' own: counts per
/// key, and a note no view reads.
#[derive(
    Clone, Debug, Default, PartialEq, serde::Serialize, serde::Deserialize, amboss_generator::Model,
)]
pub struct CountsModel {
    #[persist]
    pub counts: HashMap<u64, Count>,
    /// Ephemeral: changed by `note`, read by no view.
    #[ephemeral]
    pub noted: u32,
    /// Ephemeral: what `tell` told last, which a view holds as its phrase.
    #[ephemeral]
    pub told: Option<CountNotice>,
}

/// What the counts tell the user, as a value (`#[amboss::worded]`): a shell
/// is handed it as its phrase, which the bridge's phrasing writes.
#[amboss_generator::worded]
#[derive(Clone, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
pub enum CountNotice {
    Told { key: u64 },
}

#[derive(Clone, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct Count {
    pub count: u32,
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

    /// Tells the user of `key`: a value the view `last_told` holds.
    pub fn tell(
        #[field] told: &mut Option<CountNotice>,
        key: u64,
    ) -> Result<EventOutcome, CountsModelProcessingError> {
        *told = Some(CountNotice::Told { key });
        Ok(EventOutcome::no_further_follow_ups())
    }

    /// Every count added up.
    pub fn total(#[field] counts: &HashMap<u64, Count>) -> Result<u32, CountsModelProcessingError> {
        Ok(counts.values().map(|count| count.count).sum())
    }
}
