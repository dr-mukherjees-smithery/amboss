//! The pull measurement's fixture view: the whole shelf.

use crate::shelf_model::{Item, ShelfModel};

/// Every item on the shelf, in order.
#[amboss_generator::view]
pub fn shelf(shelf: &ShelfModel) -> Vec<Item> {
    shelf.items.clone()
}
