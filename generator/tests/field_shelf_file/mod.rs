use serde::{Deserialize, Serialize};

use crate::{DomainModel, EventOutcome};

// The other model a field-borrowing command reaches into.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize, amboss_generator::Model)]
pub struct ShelfModel {
    #[persist]
    pub books: std::collections::HashMap<i32, Book>,
    #[ephemeral]
    pub lent: u32,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Book {
    pub copies: u32,
}

#[derive(thiserror::Error, Debug, Clone, PartialEq, Serialize, Deserialize)]
pub enum ShelfModelProcessingError {}

impl ShelfModel {
    pub fn lend(&mut self) -> Result<EventOutcome, ShelfModelProcessingError> {
        self.lent += 1;
        Ok(EventOutcome::no_further_follow_ups())
    }
}
