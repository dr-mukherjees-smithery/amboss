use std::collections::HashMap;

use crate::sealed_parts_file::Shelf;

/// A view over a private field of the library: the titles on every shelf.
#[amboss_generator::view]
pub fn shelved(#[field(LibraryModel.shelves)] shelves: &HashMap<u32, Shelf>) -> usize {
    shelves.values().map(Shelf::titles).sum()
}
