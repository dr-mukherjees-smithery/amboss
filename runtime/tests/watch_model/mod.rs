use std::collections::HashMap;

use crate::{DomainModel, EventOutcome, WatchModelRingOnFollowUps};

/// The watching fixture's model: counts per key, the totals a watcher
/// noted of them, a field no watcher watches, and a bell whose watcher
/// rings it again – a cycle through a declared follow-up, its end marked.
#[derive(
    Clone, Debug, Default, PartialEq, serde::Serialize, serde::Deserialize, amboss_generator::Model,
)]
pub struct WatchModel {
    #[persist]
    pub counts: HashMap<u64, Count>,
    /// Ephemeral: what `note_total` noted, a total per firing.
    #[ephemeral]
    pub totals: Vec<u32>,
    /// Ephemeral: watched by nobody.
    #[ephemeral]
    pub primed: bool,
    /// Ephemeral: how often the bell rang.
    #[ephemeral]
    pub rings: u32,
}

#[derive(Clone, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct Count {
    pub count: u32,
}

#[derive(thiserror::Error, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum WatchModelProcessingError {
    #[error("refused to count {0}")]
    Refused(u64),
}

#[amboss_generator::model]
impl WatchModel {
    /// Counts `key` once more – a change of the counts.
    pub fn count(
        #[field] counts: &mut HashMap<u64, Count>,
        key: u64,
    ) -> Result<EventOutcome, WatchModelProcessingError> {
        counts.entry(key).or_insert(Count { count: 0 }).count += 1;
        Ok(EventOutcome::no_further_follow_ups())
    }

    /// Counts `key`, then panics while holding the model – the change must
    /// not survive, and the reload fires nothing.
    pub fn count_and_panic(
        #[field] counts: &mut HashMap<u64, Count>,
        key: u64,
    ) -> Result<EventOutcome, WatchModelProcessingError> {
        counts.entry(key).or_insert(Count { count: 0 }).count += 1;
        panic!("the fixture's planned panic");
    }

    /// Changes a field no watcher watches.
    pub fn prime(#[field] primed: &mut bool) -> Result<EventOutcome, WatchModelProcessingError> {
        *primed = true;
        Ok(EventOutcome::no_further_follow_ups())
    }

    /// Notes the total of the counts, whenever they changed: watches the
    /// counts (`&`), changes the totals (`&mut`) – which fires it never.
    #[amboss_generator::watch]
    pub fn note_total(
        #[field] counts: &HashMap<u64, Count>,
        #[field] totals: &mut Vec<u32>,
    ) -> Result<EventOutcome, WatchModelProcessingError> {
        totals.push(counts.values().map(|count| count.count).sum());
        Ok(EventOutcome::no_further_follow_ups())
    }

    /// Rings the bell once.
    pub fn ring(#[field] rings: &mut u32) -> Result<EventOutcome, WatchModelProcessingError> {
        *rings += 1;
        Ok(EventOutcome::no_further_follow_ups())
    }

    /// Rings the bell again whenever it rang – a declared follow-up that
    /// changes what the watcher watches: a cycle the generator accepts
    /// only with its end marked, and whose end here never comes – the
    /// runtime's bound cuts it.
    #[amboss_generator::watch]
    #[amboss_generator::follows(ring)]
    #[amboss_generator::cycle_ends("the fixture's cycle: it rings until the runtime's bound")]
    pub fn ring_on(
        #[field] rings: &u32,
    ) -> Result<EventOutcome<WatchModelRingOnFollowUps>, WatchModelProcessingError> {
        if *rings == 0 {
            return Ok(WatchModelRingOnFollowUps::no_further_follow_ups());
        }
        Ok(WatchModelRingOnFollowUps::follow_up_events_in_sequence([
            WatchModelRingOnFollowUps::Ring,
        ])
        .no_further_follow_ups())
    }

    pub fn totals(&self) -> Result<Vec<u32>, WatchModelProcessingError> {
        Ok(self.totals.clone())
    }

    pub fn rings(&self) -> Result<u32, WatchModelProcessingError> {
        Ok(self.rings)
    }
}
