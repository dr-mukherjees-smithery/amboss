//! What the shells show of the shelf: a view of every shape that goes out,
//! and one a shell pulls with arguments.

use std::collections::{BTreeMap, HashMap, HashSet};

use serde::{Deserialize, Serialize};

use crate::cover_store::read_cover_store_effects::ReadCoverStoreEffects;
use crate::domain::shelf_case::Case;
use crate::domain::shelf_model::{
    Book, BookId, Cover, Dot, Kind, ShelfModel, ShelfNotice, Spot, Title,
};

/// The shelf as a shell shows it.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ShelfView {
    pub books: Vec<Book>,
    /// Keyed by a type without an order of its own: written sorted by the
    /// keys' written bytes.
    pub labels: HashMap<Spot, String>,
    /// Keyed by a type deriving `Ord`: written sorted by it.
    pub by_id: HashMap<BookId, Book>,
    pub ids: HashSet<BookId>,
    pub spots: HashSet<Spot>,
    pub kinds: BTreeMap<Kind, u32>,
    /// A type keeping an invariant, written through its handout.
    pub title: Option<Title>,
    pub covers_by_shelf: HashMap<String, Vec<Cover>>,
}

/// The whole shelf.
#[amboss::view]
pub fn shelf(shelf: &ShelfModel) -> ShelfView {
    ShelfView {
        books: shelf.books.clone(),
        labels: shelf.labels.clone(),
        by_id: shelf
            .books
            .iter()
            .map(|book| (book.id, book.clone()))
            .collect(),
        ids: shelf.books.iter().map(|book| book.id).collect(),
        spots: shelf.labels.keys().copied().collect(),
        kinds: shelf.books.iter().fold(BTreeMap::new(), |mut kinds, book| {
            *kinds.entry(book.kind).or_insert(0) += 1;
            kinds
        }),
        title: shelf.title.clone(),
        covers_by_shelf: shelf.covers_by_shelf.clone(),
    }
}

/// The books' titles: a view of no table of its own, rooted in a wrapper.
#[amboss::view]
pub fn titles(shelf: &ShelfModel) -> Vec<String> {
    shelf.books.iter().map(|book| book.title.clone()).collect()
}

/// The first book, if any: an optional table, rooted in a wrapper.
#[amboss::view]
pub fn first_book(shelf: &ShelfModel) -> Option<Book> {
    shelf.books.first().cloned()
}

/// The books of one kind from the `from`th on, of one title if `titled`:
/// a view a shell pulls with arguments – a fieldless enum, an optional
/// scalar and a type its validating function makes.
#[amboss::view]
pub fn books_of(
    shelf: &ShelfModel,
    kind: Kind,
    from: Option<u32>,
    titled: Option<Title>,
) -> Vec<Book> {
    let skipped = from.map_or(0, |from| usize::try_from(from).unwrap_or(usize::MAX));
    shelf
        .books
        .iter()
        .filter(|book| book.kind == kind)
        .filter(|book| {
            titled
                .as_ref()
                .is_none_or(|title| title.text() == book.title)
        })
        .skip(skipped)
        .cloned()
        .collect()
}

/// The first book's stroke: a vector of structs, rooted in a wrapper.
#[amboss::view]
pub fn first_stroke(shelf: &ShelfModel) -> Vec<Dot> {
    shelf
        .books
        .first()
        .map(|book| book.stroke.clone())
        .unwrap_or_default()
}

/// What the shelf told, as a shell shows it: worded values in a vector, in
/// an option and nested in a struct, each crossing as its phrase, beside a
/// field that crosses as it is.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct NoticesView {
    pub told: Vec<ShelfNotice>,
    pub latest: Option<ShelfNotice>,
    pub first: Option<Told>,
    pub count: u32,
}

/// A worded value nested in a struct of the view's, beside its position.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Told {
    pub notice: ShelfNotice,
    pub position: u32,
}

/// What the shelf told.
#[amboss::view]
pub fn notices(shelf: &ShelfModel) -> NoticesView {
    NoticesView {
        told: shelf.notices.clone(),
        latest: shelf.notices.last().cloned(),
        first: shelf.notices.first().cloned().map(|notice| Told {
            notice,
            position: 0,
        }),
        count: u32::try_from(shelf.notices.len()).unwrap_or(u32::MAX),
    }
}

/// The case, of withheld values (`#[amboss::withheld]`): a shell reads each
/// whole, and prints none.
#[amboss::view]
pub fn wall_case(shelf: &ShelfModel) -> Option<Case> {
    shelf.case.clone()
}

/// A book's cover, read from the store: a view that borrows no model, so
/// it holds no model lock and may read a capability – by its read view,
/// `&mut` as the store's read needs. No cover: no bytes.
#[amboss::view]
pub fn cover_image(store: &mut impl ReadCoverStoreEffects, book: BookId) -> Vec<u8> {
    if store.holds(book) {
        store.cover(book).unwrap_or_default()
    } else {
        Vec::new()
    }
}
