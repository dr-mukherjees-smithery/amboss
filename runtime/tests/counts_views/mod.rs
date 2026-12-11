//! The byte path's fixture views: one without arguments, one a shell pulls
//! with a key.

use std::collections::HashMap;

use crate::counts_model::Count;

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
