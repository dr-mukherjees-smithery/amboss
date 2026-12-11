use serde::{Deserialize, Serialize};

use crate::{DomainModel, EventOutcome};

// The persisted model beside it, with one ephemeral field of its own.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize, amboss_generator::Model)]
pub struct KeptModel {
    #[persist]
    pub items: std::collections::HashMap<i32, KeptItem>,
    #[ephemeral]
    pub seen: u32,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct KeptItem {
    pub item: i32,
}

#[derive(thiserror::Error, Debug, Clone, PartialEq, Serialize, Deserialize)]
pub enum KeptModelProcessingError {
    #[error("item {0} is not kept")]
    NotKept(i32),
}

impl KeptModel {
    /// Keeps every arrival of the ephemeral model and empties it: both
    /// change. Reads nothing else.
    #[amboss_generator::internal]
    pub fn keep_arrivals(
        &mut self,
        arrivals: &mut crate::ephemeral_model_file::EphemeralModel,
    ) -> Result<EventOutcome, KeptModelProcessingError> {
        for key in std::mem::take(&mut arrivals.arrivals).into_keys() {
            self.items.insert(key, KeptItem { item: key });
        }
        Ok(EventOutcome::no_further_follow_ups())
    }

    /// Fails when the item is not kept: changes nothing it is told of.
    #[amboss_generator::internal]
    pub fn forget(&mut self, item: i32) -> Result<EventOutcome, KeptModelProcessingError> {
        self.items
            .remove(&item)
            .map(|_| EventOutcome::no_further_follow_ups())
            .ok_or(KeptModelProcessingError::NotKept(item))
    }

    #[amboss_generator::internal]
    pub fn keep(&mut self, item: i32) -> Result<EventOutcome, KeptModelProcessingError> {
        self.items.insert(item, KeptItem { item });
        self.seen += 1;
        Ok(EventOutcome::no_further_follow_ups())
    }
}
