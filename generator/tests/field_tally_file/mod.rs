use serde::{Deserialize, Serialize};

use crate::{DomainModel, EventOutcome};

// A model whose commands borrow the fields they need: one persisted
// field, one ephemeral.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize, amboss_generator::Model)]
pub struct TallyModel {
    #[persist]
    pub tallies: std::collections::HashMap<i32, Tally>,
    #[ephemeral]
    pub primed: bool,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Tally {
    pub count: u32,
}

#[derive(thiserror::Error, Debug, Clone, PartialEq, Serialize, Deserialize)]
pub enum TallyModelProcessingError {
    #[error("key {0} has no tally")]
    NoTally(i32),
}

#[amboss_generator::model]
impl TallyModel {
    /// Counts `key` once more: changes the tallies only.
    pub fn count(
        #[field] tallies: &mut std::collections::HashMap<i32, Tally>,
        key: i32,
    ) -> Result<EventOutcome, TallyModelProcessingError> {
        tallies.entry(key).or_insert(Tally { count: 0 }).count += 1;
        Ok(EventOutcome::no_further_follow_ups())
    }

    /// Primes the tally when it holds anything: reads the tallies,
    /// changes only the ephemeral field.
    pub fn prime(
        #[field] tallies: &std::collections::HashMap<i32, Tally>,
        #[field] primed: &mut bool,
    ) -> Result<EventOutcome, TallyModelProcessingError> {
        *primed = !tallies.is_empty();
        Ok(EventOutcome::no_further_follow_ups())
    }

    /// Shelves a book per tally of `key`: reads the tallies, changes the
    /// other model's books, reads its lent count.
    pub fn shelve(
        #[field] tallies: &std::collections::HashMap<i32, Tally>,
        #[field(ShelfModel.books)] books: &mut std::collections::HashMap<
            i32,
            crate::field_shelf_file::Book,
        >,
        #[field(ShelfModel.lent)] lent: &u32,
        key: i32,
    ) -> Result<EventOutcome, TallyModelProcessingError> {
        let count = tallies
            .get(&key)
            .ok_or(TallyModelProcessingError::NoTally(key))?
            .count;
        books.insert(
            key,
            crate::field_shelf_file::Book {
                copies: count + lent,
            },
        );
        Ok(EventOutcome::no_further_follow_ups())
    }

    /// Forgets `key`'s tally – fails when there is none, and then
    /// changes nothing it is told of.
    pub fn forget(
        #[field] tallies: &mut std::collections::HashMap<i32, Tally>,
        key: i32,
    ) -> Result<EventOutcome, TallyModelProcessingError> {
        tallies
            .remove(&key)
            .map(|_| EventOutcome::no_further_follow_ups())
            .ok_or(TallyModelProcessingError::NoTally(key))
    }

    /// Borrows nothing of any model: changes nothing.
    pub fn ping(key: i32) -> Result<EventOutcome, TallyModelProcessingError> {
        let _ = key;
        Ok(EventOutcome::no_further_follow_ups())
    }

    /// Takes its model whole, as every command did: the model changed.
    pub fn reset(&mut self) -> Result<EventOutcome, TallyModelProcessingError> {
        self.tallies.clear();
        self.primed = false;
        Ok(EventOutcome::no_further_follow_ups())
    }

    /// How often `key` was counted: a query reading one field.
    pub fn counted(
        #[field] tallies: &std::collections::HashMap<i32, Tally>,
        key: i32,
    ) -> Result<u32, TallyModelProcessingError> {
        Ok(tallies.get(&key).map_or(0, |tally| tally.count))
    }
}
