use std::collections::{HashMap, HashSet};

use serde::{Deserialize, Serialize};

use crate::sealed_parts_file::{Label, Shelf};
use crate::{DomainModel, EventOutcome};

// A model of the singleton shape whose fields are private; its payload
// and the payload's group private in the model's own module. Its
// commands reach into the library's private fields.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize, amboss_generator::Model)]
pub struct LeaseModel {
    #[persist]
    lease: Lease,
    #[ephemeral]
    checked: bool,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub enum Lease {
    #[default]
    NotSet,
    Set(LeaseTerms),
}

/// The terms: a newtype, a group of two fields, a set and a map.
#[amboss_generator::validated]
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct LeaseTerms {
    holder: Label,
    days: u32,
    rule: Rule,
    extras: HashSet<String>,
    notes: HashMap<u32, String>,
}

#[amboss_generator::validated]
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Rule {
    renewals: u32,
    late_fee: u32,
}

#[derive(thiserror::Error, Debug, Clone, PartialEq, Serialize, Deserialize)]
pub enum LeaseModelProcessingError {
    #[error("no lease signed")]
    NotSigned,
}

#[amboss_generator::model]
impl LeaseModel {
    /// Signs the lease: takes the model whole.
    pub fn sign(
        &mut self,
        holder: String,
        days: u32,
    ) -> Result<EventOutcome, LeaseModelProcessingError> {
        self.lease = Lease::Set(LeaseTerms {
            holder: Label::new(&holder),
            days,
            rule: Rule {
                renewals: 2,
                late_fee: 5,
            },
            extras: HashSet::from(["key".to_string()]),
            notes: HashMap::new(),
        });
        Ok(EventOutcome::no_further_follow_ups())
    }

    /// Notes something on the lease: borrows its own field `&mut`.
    pub fn note(
        #[field] lease: &mut Lease,
        key: u32,
        text: String,
    ) -> Result<EventOutcome, LeaseModelProcessingError> {
        match lease {
            Lease::NotSet => Err(LeaseModelProcessingError::NotSigned),
            Lease::Set(terms) => {
                terms.notes.insert(key, text);
                Ok(EventOutcome::no_further_follow_ups())
            }
        }
    }

    /// Checks the library: reads its visits, puts up a shelf there – one
    /// field of another model `&`, one `&mut`, and its own `&mut`.
    pub fn check(
        #[field] checked: &mut bool,
        #[field(LibraryModel.visits)] visits: &u32,
        #[field(LibraryModel.shelves)] shelves: &mut HashMap<u32, Shelf>,
    ) -> Result<EventOutcome, LeaseModelProcessingError> {
        *checked = *visits > 0;
        shelves.insert(99, Shelf::new(Label::new("checked")));
        Ok(EventOutcome::no_further_follow_ups())
    }

    /// The holder, the days, the rule, the extras, the notes and whether
    /// the library was checked, as text: a query on the whole model.
    pub fn terms(&self) -> Result<String, LeaseModelProcessingError> {
        match &self.lease {
            Lease::NotSet => Err(LeaseModelProcessingError::NotSigned),
            Lease::Set(terms) => {
                let mut notes: Vec<_> = terms.notes.iter().collect();
                notes.sort();
                Ok(format!(
                    "{} {} {}/{} {:?} {:?} {}",
                    terms.holder.text(),
                    terms.days,
                    terms.rule.renewals,
                    terms.rule.late_fee,
                    terms.extras,
                    notes,
                    self.checked
                ))
            }
        }
    }
}
