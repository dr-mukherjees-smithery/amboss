use serde::{Deserialize, Serialize};

use crate::{
    DomainModel, EventOutcome, Events, MyGoodDomainModelCommand, MySecondDomainModelCommand,
};

// hashmap-of-struct persistence shape (with a self-key field) — every
// domain model must match a SQL classifier (the macro errors otherwise).
#[derive(
    Clone, Debug, Default, PartialEq, serde::Serialize, serde::Deserialize, amboss_generator::Model,
)]
pub struct MyThirdDomainModel {
    #[persist]
    pub items: std::collections::HashMap<i32, ThirdDomainItem>,
}

#[derive(Clone, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct ThirdDomainItem {
    pub item: i32,
}

#[allow(dead_code)]
impl MyThirdDomainModel {
    pub fn append_value(
        &mut self,
        item: i32,
    ) -> Result<EventOutcome, MyThirdDomainProcessingError> {
        self.items.insert(item, ThirdDomainItem { item });
        Ok(EventOutcome::no_further_follow_ups())
    }
    pub fn reset_values(&mut self) -> Result<EventOutcome, MyThirdDomainProcessingError> {
        self.items.clear();
        Ok(EventOutcome::no_further_follow_ups())
    }
    pub fn is_empty(&self) -> Result<bool, MyThirdDomainProcessingError> {
        Ok(self.items.is_empty())
    }
    pub fn convert_item(&self, item: ThirdDomainItem) -> Result<i32, MyThirdDomainProcessingError> {
        Ok(item.item)
    }
    pub fn event_with_follow_up(&mut self) -> Result<EventOutcome, MyThirdDomainProcessingError> {
        Ok(EventOutcome::plan()
            .trigger_action__ui_effects__display_alarm("Alarm!".to_string())
            .on_result(|shown| match shown {
                amboss_core::ActionEnd::Returned(Ok(_)) => {
                    vec![Events::from(MyGoodDomainModelCommand::CleanList)]
                }
                _ => Vec::new(),
            })
            .no_further_follow_ups())
    }

    pub fn event_with_merged_follow_ups(
        &mut self,
    ) -> Result<EventOutcome, MyThirdDomainProcessingError> {
        let mut first = EventOutcome::plan()
            .trigger_action__ui_effects__display_alarm("First alarm!".to_string())
            .on_result(|shown| match shown {
                amboss_core::ActionEnd::Returned(Ok(_)) => {
                    vec![Events::from(MyGoodDomainModelCommand::CleanList)]
                }
                _ => Vec::new(),
            })
            .no_further_follow_ups();

        let mut second = EventOutcome::plan()
            .trigger_action__ui_effects__display_alarm("Second alarm!".to_string())
            .on_result(|shown| match shown {
                amboss_core::ActionEnd::Returned(Ok(_)) => {
                    vec![Events::from(MySecondDomainModelCommand::CleanList)]
                }
                _ => Vec::new(),
            })
            .no_further_follow_ups();

        first.merge(&mut second);

        Ok(first)
    }

    /// Names a follow-up that runs once this step's change is saved,
    /// merged into an outcome with a follow-up that runs at once.
    pub fn event_with_follow_ups_once_saved(
        &mut self,
    ) -> Result<EventOutcome, MyThirdDomainProcessingError> {
        let mut at_once = EventOutcome::plan()
            .follow_up_events_in_sequence([MyGoodDomainModelCommand::CleanList])
            .no_further_follow_ups();
        let mut once_saved =
            EventOutcome::follow_up_events_once_saved([MySecondDomainModelCommand::CleanList])
                .no_further_follow_ups();
        at_once.merge(&mut once_saved);
        Ok(at_once)
    }
}

#[derive(thiserror::Error, Debug, PartialEq, Serialize, Deserialize)]
pub enum MyThirdDomainProcessingError {
    #[error("The todo at index {0} does not exist!")]
    ItemDoesNotExist(usize),
    #[error("This is a Third Error!")]
    ThirdError,
}
