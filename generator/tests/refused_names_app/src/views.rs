use crate::domain::loan::due;
use crate::domain::shelf_model::ShelfModel;

/// Until when what is lent is lent.
#[amboss::view]
pub fn until(shelf: &ShelfModel, reader: String) -> Vec<due> {
    log::debug!("{reader} asks");
    shelf.until.clone()
}
