// Deliberately matches NO SQL persistence shape (`Vec<String>` field) —
// consumed only by `errors_on_model_without_persistence_shape`, which pins
// the macro's missing-persistence guardrail. Never registered as a module.
use serde::{Deserialize, Serialize};

use crate::{DomainModel, EventOutcome};

#[derive(
    Clone, Debug, Default, PartialEq, serde::Serialize, serde::Deserialize, amboss_generator::Model,
)]
pub struct UnpersistableModel {
    #[persist]
    pub items: Vec<String>,
}


#[allow(dead_code)]
impl UnpersistableModel {
    pub fn add_item(
        &mut self,
        item: String,
    ) -> Result<EventOutcome, UnpersistableProcessingError> {
        self.items.push(item);
        Ok(
            EventOutcome::no_further_follow_ups(),
        )
    }
}

#[derive(thiserror::Error, Debug, PartialEq, Serialize, Deserialize)]
pub enum UnpersistableProcessingError {
    #[error("unused")]
    Unused,
}
