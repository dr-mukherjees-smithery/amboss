use std::collections::HashMap;

use serde::{Deserialize, Serialize};

use crate::{DomainModel, EventOutcome};

// hashmap-of-struct persistence shape — every domain model must match a
// SQL classifier (the macro errors otherwise).
#[derive(
    Clone, Debug, Default, PartialEq, serde::Serialize, serde::Deserialize, amboss_generator::Model,
)]
pub struct MyGoodDomainModel {
    #[persist]
    pub items: HashMap<u64, DomainItem>,
}

#[derive(Clone, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct DomainItem {
    pub text: String,
}

#[allow(dead_code)]
struct SomePrivateStructToBeIgnored {
    private_field: u8,
}

#[allow(dead_code)]
struct SomePrivateStructWithPubField {
    pub public_field: u8,
}

#[allow(dead_code)]
impl MyGoodDomainModel {
    pub(crate) fn some_fn_not_for_api(&self) -> Vec<String> {
        self.items.values().map(|item| item.text.clone()).collect()
    }
    pub fn get_items_as_string(&self) -> Result<Vec<String>, MyGoodProcessingError> {
        Ok(self.items.values().map(|item| item.text.clone()).collect())
    }
    pub fn add_item(&mut self, item: String) -> Result<EventOutcome, MyGoodProcessingError> {
        let key = self.items.len() as u64;
        self.items.insert(key, DomainItem { text: item });
        Ok(EventOutcome::no_further_follow_ups())
    }
    pub fn remove_item(&mut self, todo_pos: usize) -> Result<EventOutcome, MyGoodProcessingError> {
        if self.items.remove(&(todo_pos as u64)).is_none() {
            Err(MyGoodProcessingError::ItemDoesNotExist(todo_pos))
        } else {
            Ok(EventOutcome::no_further_follow_ups())
        }
    }
    pub fn clean_list(&mut self) -> Result<EventOutcome, MyGoodProcessingError> {
        self.items.clear();
        Ok(EventOutcome::no_further_follow_ups())
    }
    pub fn get_all_items(&self) -> Result<MyGoodDomainModel, MyGoodProcessingError> {
        Ok(self.clone())
    }

    fn just_a_local_helper(&self) {
        println!("Just a local helper function");
    }

    fn just_a_local_helper_with_param(&self, param: &str) {
        println!("Just a local helper function with param: {}", param);
    }
}

#[derive(thiserror::Error, Debug, PartialEq, Serialize, Deserialize)]
pub enum MyGoodProcessingError {
    #[error("The todo at index {0} does not exist!")]
    ItemDoesNotExist(usize),
}
