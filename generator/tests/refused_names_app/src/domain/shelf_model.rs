use serde::{Deserialize, Serialize};

use crate::EventOutcome;
use crate::domain::loan::{Loan, due};

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize, amboss::Model)]
pub struct ShelfModel {
    #[ephemeral]
    pub lent: Vec<Loan>,
    #[ephemeral]
    pub until: Vec<due>,
}

#[derive(thiserror::Error, Debug, Clone, PartialEq, Serialize, Deserialize)]
pub enum ShelfModelProcessingError {}

impl ShelfModel {
    pub fn lend(
        &mut self,
        loan: Loan,
        message: String,
    ) -> Result<EventOutcome, ShelfModelProcessingError> {
        self.lent.push(loan);
        log::debug!("lent: {message}");
        Ok(EventOutcome::no_further_follow_ups())
    }
}
