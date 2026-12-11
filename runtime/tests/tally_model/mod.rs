use std::collections::HashMap;

use crate::outside_model::OutsideModel;
use crate::{DomainModel, EventOutcome, TallyModelCommand};

/// The fixture app's one model: counts per key.
#[derive(
    Clone, Debug, Default, PartialEq, serde::Serialize, serde::Deserialize, amboss_generator::Model,
)]
pub struct TallyModel {
    #[persist]
    pub tallies: HashMap<u64, Tally>,
    /// Ephemeral – re-probed at every start, as a device's state: `prime`
    /// sets it, a reload from the database clears it.
    #[ephemeral]
    pub primed: bool,
    /// Ephemeral: the keys that arrived, a batch each.
    #[ephemeral]
    pub arrived: Vec<KeyBatch>,
}

#[derive(Clone, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct Tally {
    pub count: u32,
}

/// A batch of keys that arrived, with what the outside had noted when it
/// was taken.
#[derive(Clone, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct KeyBatch {
    pub keys: Vec<u64>,
    pub noted: Vec<String>,
}

#[derive(thiserror::Error, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum TallyModelProcessingError {
    #[error("refused to count {0}")]
    Refused(u64),
}

#[amboss_generator::model]
impl TallyModel {
    fn bump(&mut self, key: u64) -> EventOutcome {
        self.tallies.entry(key).or_insert(Tally { count: 0 }).count += 1;
        EventOutcome::no_further_follow_ups()
    }

    pub fn count(&mut self, key: u64) -> Result<EventOutcome, TallyModelProcessingError> {
        Ok(self.bump(key))
    }

    /// Counts `first`, then each of `then` as a follow-up, one after the other.
    pub fn count_then(
        &mut self,
        first: u64,
        then: Vec<u64>,
    ) -> Result<EventOutcome, TallyModelProcessingError> {
        self.bump(first);
        Ok(EventOutcome::plan()
            .follow_up_events_in_sequence(then.into_iter().map(TallyModelCommand::Count))
            .no_further_follow_ups())
    }

    /// Counts `first`; each chain of `then` is a follow-up that counts the
    /// chain's first key and names its other keys as its own follow-ups –
    /// a fact whose steps schedule more.
    pub fn count_chains(
        &mut self,
        first: u64,
        then: Vec<Vec<u64>>,
    ) -> Result<EventOutcome, TallyModelProcessingError> {
        self.bump(first);
        Ok(EventOutcome::plan()
            .follow_up_events_in_sequence(then.into_iter().filter_map(|chain| {
                let (head, rest) = chain.split_first()?;
                Some(TallyModelCommand::CountThen(*head, rest.to_vec()))
            }))
            .no_further_follow_ups())
    }

    /// Counts each of `keys` as follow-ups that run at the same time.
    pub fn count_at_once(
        &mut self,
        keys: Vec<u64>,
    ) -> Result<EventOutcome, TallyModelProcessingError> {
        Ok(EventOutcome::follow_up_events_in_parallel(
            keys.into_iter().map(TallyModelCommand::Count),
        )
        .no_further_follow_ups())
    }

    /// Counts `first`; once that count is saved, each of `then` arrives – a
    /// batch of its own, in the order named. What may only be said after
    /// the store holds the count.
    pub fn count_once_saved(
        &mut self,
        first: u64,
        then: Vec<u64>,
    ) -> Result<EventOutcome, TallyModelProcessingError> {
        self.bump(first);
        Ok(EventOutcome::plan()
            .follow_up_events_once_saved(
                then.into_iter()
                    .map(|key| TallyModelCommand::KeysArrived(vec![key])),
            )
            .no_further_follow_ups())
    }

    /// The user's "Pause" on the saving's line, as a command: the outcome
    /// asks the runtime to pause the app state's saving.
    pub fn pause_saving() -> Result<EventOutcome, TallyModelProcessingError> {
        Ok(EventOutcome::pause_app_state_saving().no_further_follow_ups())
    }

    /// The user's "Resume": the outcome asks the runtime to resume it.
    pub fn resume_saving() -> Result<EventOutcome, TallyModelProcessingError> {
        Ok(EventOutcome::resume_app_state_saving().no_further_follow_ups())
    }

    /// The user's "Solved": the outcome asks the runtime to check the
    /// saving now.
    pub fn check_saving() -> Result<EventOutcome, TallyModelProcessingError> {
        Ok(EventOutcome::check_app_state_saving().no_further_follow_ups())
    }

    /// Borrows nothing of its model – changes nothing –, and names each of
    /// `then` to arrive once that is saved.
    pub fn once_saved(then: Vec<u64>) -> Result<EventOutcome, TallyModelProcessingError> {
        Ok(EventOutcome::follow_up_events_once_saved(
            then.into_iter()
                .map(|key| TallyModelCommand::KeysArrived(vec![key])),
        )
        .no_further_follow_ups())
    }

    /// Sets `key`'s count – the shell's last set or clear of a key wins, so
    /// they run in the order emitted, per key.
    #[amboss_generator::ordered(tally, by_id = key)]
    pub fn set(&mut self, key: u64, count: u32) -> Result<EventOutcome, TallyModelProcessingError> {
        self.tallies.insert(key, Tally { count });
        Ok(EventOutcome::no_further_follow_ups())
    }

    /// Shows `count` for `key` – a slider's position: a show the next show
    /// of the key follows at once is superseded, only the last runs.
    #[amboss_generator::ordered(by_id = key, superseded)]
    pub fn show(
        &mut self,
        key: u64,
        count: u32,
    ) -> Result<EventOutcome, TallyModelProcessingError> {
        self.tallies.insert(key, Tally { count });
        Ok(EventOutcome::no_further_follow_ups())
    }

    /// Clears `key`'s count – ordered with `set` on the key.
    #[amboss_generator::ordered(tally, by_id = key)]
    pub fn clear(&mut self, key: u64) -> Result<EventOutcome, TallyModelProcessingError> {
        self.tallies.remove(&key);
        Ok(EventOutcome::no_further_follow_ups())
    }

    /// Notes `count` for `key` in `round` – ordered per key and round, a
    /// composite id: one key's rounds never wait for each other.
    #[amboss_generator::ordered(rounds, by_id = (key, round))]
    pub fn note_round(
        &mut self,
        key: u64,
        count: u32,
        round: u64,
    ) -> Result<EventOutcome, TallyModelProcessingError> {
        self.tallies.insert(key * 1000 + round, Tally { count });
        Ok(EventOutcome::no_further_follow_ups())
    }

    /// Adds `by` to `key`'s count, two-phase: the sum is computed from the
    /// count read under the read lock (the millisecond's sleep widens the
    /// window another add may run in), written under the write lock only if
    /// no step wrote the model since (`commit!()`) – else it runs again.
    #[amboss_generator::two_phase]
    pub fn add(&mut self, key: u64, by: u32) -> Result<EventOutcome, TallyModelProcessingError> {
        let sum = self.tallies.get(&key).map_or(0, |tally| tally.count) + by;
        std::thread::sleep(std::time::Duration::from_millis(1));
        commit!();
        self.tallies.insert(key, Tally { count: sum });
        Ok(EventOutcome::no_further_follow_ups())
    }

    /// The same, written whatever changed meanwhile (`commit!(always)`):
    /// concurrent adds may lose one another – the fixture of what the
    /// check prevents.
    #[amboss_generator::two_phase]
    pub fn add_blindly(
        &mut self,
        key: u64,
        by: u32,
    ) -> Result<EventOutcome, TallyModelProcessingError> {
        let sum = self.tallies.get(&key).map_or(0, |tally| tally.count) + by;
        std::thread::sleep(std::time::Duration::from_millis(1));
        commit!(always);
        self.tallies.insert(key, Tally { count: sum });
        Ok(EventOutcome::no_further_follow_ups())
    }

    /// Sets `key` to `count` after a computation of `millis` under the read
    /// lock – a heavy one, as a perceptual hash: the model's queries run
    /// meanwhile. A refused `count` (0) fails before anything is written.
    #[amboss_generator::two_phase]
    pub fn set_slowly(
        &mut self,
        key: u64,
        count: u32,
        millis: u64,
    ) -> Result<EventOutcome, TallyModelProcessingError> {
        std::thread::sleep(std::time::Duration::from_millis(millis));
        if count == 0 {
            return Err(TallyModelProcessingError::Refused(key));
        }
        let tally = Tally { count };
        commit!(always);
        self.tallies.insert(key, tally);
        Ok(EventOutcome::no_further_follow_ups())
    }

    pub fn refuse(&mut self, key: u64) -> Result<EventOutcome, TallyModelProcessingError> {
        Err(TallyModelProcessingError::Refused(key))
    }

    /// Counts `key`, then panics while holding the model — the change must
    /// not survive.
    pub fn count_and_panic(&mut self, key: u64) -> Result<EventOutcome, TallyModelProcessingError> {
        self.bump(key);
        panic!("the fixture's planned panic");
    }

    /// What a start does for the ephemeral state.
    pub fn prime(&mut self) -> Result<EventOutcome, TallyModelProcessingError> {
        self.primed = true;
        Ok(EventOutcome::no_further_follow_ups())
    }

    /// Primes – changes only the ephemeral field it borrows –, and names
    /// each of `then` to arrive once that is saved.
    pub fn prime_once_saved(
        #[field] primed: &mut bool,
        then: Vec<u64>,
    ) -> Result<EventOutcome, TallyModelProcessingError> {
        *primed = true;
        Ok(EventOutcome::follow_up_events_once_saved(
            then.into_iter()
                .map(|key| TallyModelCommand::KeysArrived(vec![key])),
        )
        .no_further_follow_ups())
    }

    /// Primes, then panics while holding the model – a recovery plan whose
    /// command fails the same way.
    pub fn prime_and_panic(&mut self) -> Result<EventOutcome, TallyModelProcessingError> {
        self.primed = true;
        panic!("the fixture's planned panic, while priming");
    }

    /// The keys the platform reported, a burst as one batch: each counted.
    #[amboss_generator::platform_event(crate::platform::keys)]
    pub fn keys_arrived(
        &mut self,
        outside_model: &OutsideModel,
        keys: Vec<u64>,
    ) -> Result<EventOutcome, TallyModelProcessingError> {
        keys.iter().for_each(|key| {
            self.bump(*key);
        });
        self.arrived.push(KeyBatch {
            keys,
            noted: outside_model.ends.clone(),
        });
        Ok(EventOutcome::no_further_follow_ups())
    }

    pub fn arrived(&self) -> Result<Vec<KeyBatch>, TallyModelProcessingError> {
        Ok(self.arrived.clone())
    }

    pub fn primed(&self) -> Result<bool, TallyModelProcessingError> {
        Ok(self.primed)
    }

    pub fn tally(&self, key: u64) -> Result<u32, TallyModelProcessingError> {
        Ok(self.tallies.get(&key).map_or(0, |tally| tally.count))
    }
}
