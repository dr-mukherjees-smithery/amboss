use std::collections::HashMap;

use serde::{Deserialize, Serialize};

use crate::sealed_parts_file::{Label, Shelf};
use crate::{DomainModel, EventOutcome};

// A model of the hashmap-of-struct shape whose fields are private: the
// dispatch, the views and the SQL code reach them through the handout,
// behind the `api` module's key. What it stores lies in another module,
// its fields private too.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize, amboss_generator::Model)]
pub struct LibraryModel {
    #[persist]
    shelves: HashMap<u32, Shelf>,
    #[ephemeral]
    visits: u32,
}

#[derive(thiserror::Error, Debug, Clone, PartialEq, Serialize, Deserialize)]
pub enum LibraryModelProcessingError {
    #[error("no shelf {0}")]
    NoShelf(u32),
}

#[amboss_generator::model]
impl LibraryModel {
    /// Puts up a shelf: takes the model whole.
    pub fn put_up(
        &mut self,
        key: u32,
        label: String,
    ) -> Result<EventOutcome, LibraryModelProcessingError> {
        self.shelves.insert(key, Shelf::new(Label::new(&label)));
        Ok(EventOutcome::no_further_follow_ups())
    }

    /// Shelves a title, lends one and counts the visit: borrows both
    /// fields `&mut`.
    pub fn shelve(
        #[field] shelves: &mut HashMap<u32, Shelf>,
        #[field] visits: &mut u32,
        key: u32,
        title: String,
    ) -> Result<EventOutcome, LibraryModelProcessingError> {
        let shelf = shelves
            .get_mut(&key)
            .ok_or(LibraryModelProcessingError::NoShelf(key))?;
        shelf.shelve(&title);
        shelf.lend();
        *visits += 1;
        Ok(EventOutcome::no_further_follow_ups())
    }

    /// How many titles a shelf holds: a query reading one field.
    pub fn titles(
        #[field] shelves: &HashMap<u32, Shelf>,
        key: u32,
    ) -> Result<usize, LibraryModelProcessingError> {
        shelves
            .get(&key)
            .map(Shelf::titles)
            .ok_or(LibraryModelProcessingError::NoShelf(key))
    }

    /// A shelf's label, how many of its titles are lent, the visits: a
    /// query on the whole model.
    pub fn shelf(&self, key: u32) -> Result<(String, u16, u32), LibraryModelProcessingError> {
        self.shelves
            .get(&key)
            .map(|shelf| (shelf.label().text().to_string(), shelf.lent(), self.visits))
            .ok_or(LibraryModelProcessingError::NoShelf(key))
    }
}
