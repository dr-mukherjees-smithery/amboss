use std::collections::HashMap;

use crate::{DomainModel, EventOutcome};

/// The pull measurement's fixture model: a shelf of items, held in memory
/// only, so a step's time is the change's and no save's. `fills` is
/// persisted – an app without a persisted model is not loaded (its load
/// calls itself) –, the shelf's size per fill.
#[derive(
    Clone, Debug, Default, PartialEq, serde::Serialize, serde::Deserialize, amboss_generator::Model,
)]
pub struct ShelfModel {
    #[persist]
    pub fills: HashMap<u64, Fill>,
    #[ephemeral]
    pub items: Vec<Item>,
}

/// A fill of the shelf: how many items it put there.
#[derive(Clone, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct Fill {
    pub items: u64,
}

/// One item of the shelf: a small table in a view's bytes.
#[derive(Clone, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct Item {
    pub id: u64,
    pub count: u32,
    pub name: String,
}

#[derive(thiserror::Error, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum ShelfModelProcessingError {
    #[error("no item {0}")]
    NoItem(u64),
}

#[amboss_generator::model]
impl ShelfModel {
    /// Puts `count` items on the shelf, in place of what was there.
    pub fn fill(
        #[field] fills: &mut HashMap<u64, Fill>,
        #[field] items: &mut Vec<Item>,
        count: u64,
    ) -> Result<EventOutcome, ShelfModelProcessingError> {
        let fill = u64::try_from(fills.len()).unwrap_or(u64::MAX);
        fills.insert(fill, Fill { items: count });
        *items = (0..count)
            .map(|id| Item {
                id,
                count: 0,
                name: format!("item {id}"),
            })
            .collect();
        Ok(EventOutcome::no_further_follow_ups())
    }

    /// Counts the item `id` once more: a change that waits for the shelf's
    /// write lock.
    pub fn bump(
        #[field] items: &mut [Item],
        id: u64,
    ) -> Result<EventOutcome, ShelfModelProcessingError> {
        let item = usize::try_from(id)
            .ok()
            .and_then(|at| items.get_mut(at))
            .ok_or(ShelfModelProcessingError::NoItem(id))?;
        item.count += 1;
        Ok(EventOutcome::no_further_follow_ups())
    }
}
