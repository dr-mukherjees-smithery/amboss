use serde::{Deserialize, Serialize};

use crate::{DomainModel, EventOutcome};

// An app's only model, with no view over it and only the core's own
// command: what an app starts from.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize, amboss_generator::Model)]
pub struct LoneModel {
    #[persist]
    pub items: std::collections::HashMap<i32, LoneItem>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct LoneItem {
    pub item: i32,
}

#[derive(thiserror::Error, Debug, Clone, PartialEq, Serialize, Deserialize)]
pub enum LoneModelProcessingError {}

impl LoneModel {
    #[amboss_generator::internal]
    pub fn started(&mut self) -> Result<EventOutcome, LoneModelProcessingError> {
        Ok(EventOutcome::no_further_follow_ups())
    }
}
