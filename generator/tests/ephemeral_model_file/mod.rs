use serde::{Deserialize, Serialize};

use crate::{DomainModel, EventOutcome};

// A model whose fields are all ephemeral, beside a persisted one: no
// table, `Default` at every load.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize, amboss_generator::Model)]
pub struct EphemeralModel {
    #[ephemeral]
    pub arrivals: std::collections::HashMap<i32, String>,
}

#[derive(thiserror::Error, Debug, Clone, PartialEq, Serialize, Deserialize)]
pub enum EphemeralModelProcessingError {}

impl EphemeralModel {
    #[amboss_generator::internal]
    pub fn arrived(
        &mut self,
        key: i32,
        text: String,
    ) -> Result<EventOutcome, EphemeralModelProcessingError> {
        self.arrivals.insert(key, text);
        Ok(EventOutcome::no_further_follow_ups())
    }
}
