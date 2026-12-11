use serde::{Deserialize, Serialize};

use crate::{DomainModel, EventOutcome};

// What the desk tells the user, as values: a shell is handed each as its
// phrase, worded by the app's catalog.
#[amboss_generator::worded]
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub enum Notice {
    Saved { count: u32 },
    Lost,
}

// A model whose notices a view shows.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize, amboss_generator::Model)]
pub struct DeskModel {
    #[ephemeral]
    pub told: Vec<Notice>,
}

#[derive(thiserror::Error, Debug, Clone, PartialEq, Serialize, Deserialize)]
pub enum DeskModelProcessingError {}

impl DeskModel {
    #[amboss_generator::internal]
    pub fn started(&mut self) -> Result<EventOutcome, DeskModelProcessingError> {
        Ok(EventOutcome::no_further_follow_ups())
    }
}

/// The notices told, as their phrases.
#[amboss_generator::view]
pub fn told(desk: &DeskModel) -> Vec<Notice> {
    desk.told.clone()
}
