//! The transport's fixture views, the runtime's byte tests' own: one
//! without arguments, one a shell pulls with a key, one holding a worded
//! value.

use std::collections::HashMap;

use crate::counts_model::{Count, CountNotice};

/// The keys counted, in order.
#[amboss_generator::view]
pub fn counted(#[field(CountsModel.counts)] counts: &HashMap<u64, Count>) -> Vec<u64> {
    let mut keys: Vec<u64> = counts.keys().copied().collect();
    keys.sort_unstable();
    keys
}

/// How often `key` was counted.
#[amboss_generator::view]
pub fn count_of(#[field(CountsModel.counts)] counts: &HashMap<u64, Count>, key: u64) -> u32 {
    counts.get(&key).map_or(0, |count| count.count)
}

/// What was told last: a worded value, pulled as its phrase.
#[amboss_generator::view]
pub fn last_told(#[field(CountsModel.told)] told: &Option<CountNotice>) -> Option<CountNotice> {
    told.clone()
}
