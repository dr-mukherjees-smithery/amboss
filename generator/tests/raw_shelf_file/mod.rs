use serde::{Deserialize, Serialize};

use crate::{DomainModel, EventOutcome, ShelfModelCommand};

// An app that spells its types and variants raw – here and there, as rustc
// takes both for one name.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize, amboss_generator::Model)]
pub struct r#ShelfModel {
    #[persist]
    pub lent: std::collections::HashMap<i32, r#Loan>,
    #[ephemeral]
    pub last: Option<r#Receipt>,
    #[ephemeral]
    pub r#in: u32,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct r#Loan {
    pub title: String,
    pub state: LoanState,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum r#LoanState {
    r#Open,
    Due,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub enum r#Receipt {
    r#None,
    Signed(r#Name),
    r#Stamped { spot: r#Spot, seal: Seal },
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct r#Spot {
    pub x: f32,
    pub y: f32,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct r#Name(pub String);

#[amboss_generator::withheld]
#[derive(Clone, PartialEq, Serialize, Deserialize)]
pub struct r#Seal(pub Vec<u8>);

#[derive(thiserror::Error, Debug, Clone, PartialEq, Serialize, Deserialize)]
pub enum r#ShelfModelProcessingError {
    #[error("no loan {at}")]
    r#NoLoan { at: i32 },
}

#[amboss_generator::model]
impl r#ShelfModel {
    pub fn lend(
        &mut self,
        at: i32,
        loan: r#Loan,
        receipt: Receipt,
    ) -> Result<EventOutcome, ShelfModelProcessingError> {
        self.lent.insert(at, loan);
        self.last = Some(receipt);
        Ok(EventOutcome::no_further_follow_ups())
    }

    // Calls and parameters named as Rust's keywords, and one spelled raw that
    // need not be.
    pub fn r#move(
        &mut self,
        r#type: i32,
        to: i32,
    ) -> Result<EventOutcome, ShelfModelProcessingError> {
        let loan = self
            .lent
            .remove(&r#type)
            .ok_or(ShelfModelProcessingError::NoLoan { at: r#type })?;
        self.lent.insert(to, loan);
        Ok(
            EventOutcome::follow_up_events_in_sequence([ShelfModelCommand::Yield(to)])
                .no_further_follow_ups(),
        )
    }

    #[amboss_generator::internal]
    pub fn r#yield(
        #[field] r#lent: &mut std::collections::HashMap<i32, Loan>,
        #[field] r#in: &mut u32,
        r#type: i32,
    ) -> Result<EventOutcome, ShelfModelProcessingError> {
        if let Some(loan) = lent.get_mut(&r#type) {
            loan.state = LoanState::Due;
            *r#in += 1;
        }
        Ok(EventOutcome::no_further_follow_ups())
    }

    pub fn r#match(&self, r#in: i32) -> Result<bool, ShelfModelProcessingError> {
        Ok(self.lent.contains_key(&r#in))
    }

    pub fn r#count(&self, r#from: i32) -> Result<u32, ShelfModelProcessingError> {
        let counted = self.lent.keys().filter(|at| **at >= from).count();
        Ok(u32::try_from(counted).unwrap_or(u32::MAX))
    }

    pub fn state_of(&self, at: i32) -> Result<r#LoanState, ShelfModelProcessingError> {
        let loan = self
            .lent
            .get(&at)
            .ok_or(ShelfModelProcessingError::NoLoan { at })?;
        Ok(loan.state)
    }
}

/// What was lent, and what was signed for it last.
#[amboss_generator::view]
pub fn lent(shelf: &r#ShelfModel) -> Vec<Loan> {
    shelf.lent.values().cloned().collect()
}

#[amboss_generator::view]
pub fn r#while(shelf: &ShelfModel, r#where: i32) -> Vec<Loan> {
    shelf.lent.get(&r#where).cloned().into_iter().collect()
}

#[amboss_generator::view]
pub fn last(shelf: &ShelfModel) -> Option<r#Receipt> {
    shelf.last.clone()
}
