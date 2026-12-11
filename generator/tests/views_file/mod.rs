use serde::{Deserialize, Serialize};

use crate::good_source_file::MyGoodDomainModel;
use crate::second_model_file::MySecondDomainModel;

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ItemCounts {
    pub good: usize,
    pub second: usize,
    pub at_ms: i64,
}

/// A view over two models, with a value only the shell knows.
#[amboss_generator::view]
pub fn item_counts(
    good: &MyGoodDomainModel,
    second: &MySecondDomainModel,
    now_ms: i64,
) -> ItemCounts {
    ItemCounts {
        good: good.items.len(),
        second: second.items.len(),
        at_ms: now_ms,
    }
}

/// A view over one model.
#[amboss_generator::view]
pub fn second_texts(second: &MySecondDomainModel) -> Vec<String> {
    sorted(
        second
            .items
            .values()
            .map(|item| item.text.clone())
            .collect(),
    )
}

fn sorted(mut texts: Vec<String>) -> Vec<String> {
    texts.sort();
    texts
}
