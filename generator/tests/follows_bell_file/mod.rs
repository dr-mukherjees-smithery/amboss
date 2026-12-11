use serde::{Deserialize, Serialize};

use crate::{DomainModel, EventOutcome};

// The model a ledger's command names a follow-up of: a bell.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize, amboss_generator::Model)]
pub struct BellModel {
    #[ephemeral]
    pub rings: u32,
}

#[derive(thiserror::Error, Debug, Clone, PartialEq, Serialize, Deserialize)]
pub enum BellModelProcessingError {}

impl BellModel {
    pub fn ring(&mut self) -> Result<EventOutcome, BellModelProcessingError> {
        self.rings += 1;
        Ok(EventOutcome::no_further_follow_ups())
    }
}
