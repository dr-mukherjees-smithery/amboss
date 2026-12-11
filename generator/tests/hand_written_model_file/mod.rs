// A model that implements `DomainModel` by hand — the generated `api`
// module writes that impl for every model, so the hand-written one is
// refused. Consumed only by `refuses_a_hand_written_domain_model`. Never
// registered as a module.
use std::collections::HashMap;

use serde::{Deserialize, Serialize};

use crate::{DomainModel, EventOutcome};

#[derive(
    Clone, Debug, Default, PartialEq, serde::Serialize, serde::Deserialize, amboss_generator::Model,
)]
pub struct HandWrittenModel {
    #[persist]
    pub items: HashMap<u64, HandWrittenItem>,
}

#[derive(Clone, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct HandWrittenItem {
    pub text: String,
}

impl DomainModel for HandWrittenModel {}

#[allow(dead_code)]
impl HandWrittenModel {
    pub fn add_item(&mut self, key: u64, text: String) -> Result<EventOutcome, HandWrittenProcessingError> {
        self.items.insert(key, HandWrittenItem { text });
        Ok(EventOutcome::no_further_follow_ups())
    }
}

#[derive(thiserror::Error, Debug, PartialEq, Serialize, Deserialize)]
pub enum HandWrittenProcessingError {
    #[error("unused")]
    Unused,
}
