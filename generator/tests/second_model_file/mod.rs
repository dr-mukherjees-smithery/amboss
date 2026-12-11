use std::collections::HashMap;

use serde::{Deserialize, Serialize};

use crate::{DomainModel, EventOutcome};

// hashmap-of-struct persistence shape — every domain model must match a
// SQL classifier (the macro errors otherwise).
#[derive(
    Clone, Debug, Default, PartialEq, serde::Serialize, serde::Deserialize, amboss_generator::Model,
)]
pub struct MySecondDomainModel {
    #[persist]
    pub items: HashMap<u8, SecondItem>,
}

#[derive(Clone, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct SecondItem {
    pub text: String,
}

#[allow(dead_code)]
pub enum MySecondDomainModelEffect {
    Alert,
}

#[allow(dead_code)]
impl MySecondDomainModel {
    pub fn add_second_item(
        &mut self,
        key: u8,
        item: String,
    ) -> Result<EventOutcome, MySecondDomainProcessingError> {
        self.items.insert(key, SecondItem { text: item });
        Ok(EventOutcome::no_further_follow_ups())
    }
    pub fn replace_item(
        &mut self,
        key: u8,
        item: String,
    ) -> Result<EventOutcome, MySecondDomainProcessingError> {
        if let std::collections::hash_map::Entry::Occupied(mut e) = self.items.entry(key) {
            e.insert(SecondItem { text: item });
            Ok(EventOutcome::no_further_follow_ups())
        } else {
            Err(MySecondDomainProcessingError::ItemDoesNotExist(key))
        }
    }
    pub fn clean_list(&mut self) -> Result<EventOutcome, MySecondDomainProcessingError> {
        self.items.clear();
        Ok(EventOutcome::no_further_follow_ups())
    }
}

#[derive(thiserror::Error, Debug, PartialEq, Serialize, Deserialize)]
pub enum MySecondDomainProcessingError {
    #[error("The todo at index {0} does not exist!")]
    ItemDoesNotExist(u8),
    #[error("This is a second Error!")]
    SecondError,
}
