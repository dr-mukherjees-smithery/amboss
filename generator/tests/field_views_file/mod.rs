use std::collections::HashMap;

use crate::field_shelf_file::ShelfModel;
use crate::field_tally_file::Tally;

/// A view over one field of a model: only a change of it makes it stale.
#[amboss_generator::view]
pub fn tallied(#[field(TallyModel.tallies)] tallies: &HashMap<i32, Tally>) -> usize {
    tallies.len()
}

/// A view over the model's other field, with a value only the shell knows.
#[amboss_generator::view]
pub fn primed(#[field(TallyModel.primed)] primed: &bool, label: String) -> String {
    format!("{label}: {primed}")
}

/// A view over a whole model: a change of any of its fields makes it stale.
#[amboss_generator::view]
pub fn shelved(shelf: &ShelfModel) -> usize {
    shelf.books.len()
}
