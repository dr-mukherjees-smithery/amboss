//! The fixture's one model: a shelf of books, and every shape a command's
//! argument takes.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::fmt;

use serde::{Deserialize, Serialize};

use crate::api::{DomainModel, EventOutcome};
use crate::domain::shelf_case::{Access, Case, CaseKey};

/// A book: a field of every shape.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Book {
    pub title: String,
    pub pages: u32,
    pub id: BookId,
    pub isbn: [u8; 4],
    pub tags: Vec<String>,
    pub cover: Cover,
    pub kind: Kind,
    pub rating: Option<u8>,
    pub by: Option<Author>,
    pub shelf_mark: Option<String>,
    pub key: uuid::Uuid,
    pub weight: f64,
    pub position: usize,
    pub offset: i64,
    pub flags: Vec<bool>,
    /// Options in a vector: each in an entry.
    pub notes: Vec<Option<String>>,
    /// Vectors in a vector: each in an entry.
    pub chapters: Vec<Vec<u16>>,
    /// Unions in a vector: each in an entry.
    pub covers: Vec<Cover>,
    pub pair: (u16, String),
    pub boxed: Box<Author>,
    pub nothing: (),
    /// A vector of a type without values: always empty, in no table.
    pub never_seen: Vec<Never>,
    /// A vector of structs: one block of their bytes.
    pub stroke: Vec<Dot>,
    /// An optional struct: an absent field is `None`.
    pub last_dot: Option<Dot>,
    /// A struct keeping an invariant, made by its validating function.
    pub pin: Pin,
    /// Options of a struct in a vector: each in an entry, `None` where the
    /// pen was lifted.
    pub pen_path: Vec<Option<Dot>>,
    /// Unions of names flatc's code of a shell does not compile with.
    pub sides: Sides,
}

/// Unions named as keywords flatc's Swift or Dart code escapes (`left`,
/// `right`, `on`, `in`) and as flatc's Dart readers' prefix of
/// `flat_buffers` (`fb`): the `.fbs` names them `amboss_<name>`, every
/// typed layer as they are named here.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Sides {
    pub left: Cover,
    pub right: Cover,
    pub on: Cover,
    pub r#in: Cover,
    pub fb: Cover,
}

/// A book's id: a newtype, transparent in the schema.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
pub struct BookId(pub u32);

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Author {
    pub name: String,
    pub born: Option<i16>,
}

/// An enum with data: a union; the variant holding a type without values
/// is in no union.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub enum Cover {
    Plain,
    Printed(String),
    Painted { by: String, year: u16 },
    Lost(Never),
}

/// A type without values.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum Never {}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
pub enum Kind {
    Novel,
    Poem,
    Essay,
}

/// A place on the shelf: a key without an order of its own.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct Spot {
    pub row: u8,
    pub column: u8,
}

/// A point of a stroke: fixed-size fields only – floats, an enum, an
/// array –, so a struct of the schema, written inline where it is held.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct Dot {
    pub x: f32,
    pub y: f32,
    pub pressure: f32,
    pub tool: Tool,
    pub tilt: [u16; 2],
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum Tool {
    Pen,
    Brush,
}

/// Where a book is pinned: a struct of fixed-size fields that keeps an
/// invariant – its row is one of the shelf's eight –, made by its
/// validating function, so a shell's pin is checked by it.
#[amboss::validated(by = try_new)]
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct Pin {
    row: u8,
    depth: f64,
}

impl Pin {
    pub fn try_new(row: u8, depth: f64) -> Result<Self, PinRefused> {
        if row >= 8 {
            return Err(PinRefused { row });
        }
        Ok(Self { row, depth })
    }

    pub fn row(&self) -> u8 {
        self.row
    }

    pub fn depth(&self) -> f64 {
        self.depth
    }
}

/// A pin on a row the shelf does not have.
#[derive(Debug, Clone, PartialEq)]
pub struct PinRefused {
    row: u8,
}

impl PinRefused {
    /// The row the shelf does not have: what the app's wording names.
    pub fn row(&self) -> u8 {
        self.row
    }
}

impl fmt::Display for PinRefused {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "a shelf has the rows 0 to 7, not {}", self.row)
    }
}

/// The most characters a title holds: what a spine shows.
pub const TITLE_MOST: usize = 60;

/// A title, trimmed, not empty and at most [`TITLE_MOST`] characters: made
/// by its constructor only, so a shell's title is checked by it.
#[amboss::validated(by = try_new)]
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Title {
    text: String,
}

impl Title {
    pub fn try_new(text: String) -> Result<Self, TitleRefused> {
        let trimmed = text.trim();
        if trimmed.is_empty() {
            return Err(TitleRefused::Blank);
        }
        if trimmed.chars().count() > TITLE_MOST {
            return Err(TitleRefused::TooLong { most: TITLE_MOST });
        }
        Ok(Self {
            text: trimmed.to_string(),
        })
    }

    pub fn text(&self) -> &str {
        &self.text
    }
}

/// A title the shelf cannot show.
#[derive(Debug, Clone, PartialEq)]
pub enum TitleRefused {
    /// Nothing but blanks.
    Blank,
    /// Longer than a spine shows.
    TooLong { most: usize },
}

impl fmt::Display for TitleRefused {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            TitleRefused::Blank => f.write_str("a title holds more than blanks"),
            TitleRefused::TooLong { most } => write!(f, "a title holds at most {most} characters"),
        }
    }
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize, amboss::Model)]
pub struct ShelfModel {
    #[ephemeral]
    pub books: Vec<Book>,
    #[ephemeral]
    pub labels: HashMap<Spot, String>,
    #[ephemeral]
    pub title: Option<Title>,
    #[ephemeral]
    pub covers_by_shelf: HashMap<String, Vec<Cover>>,
    #[ephemeral]
    pub kinds_seen: BTreeMap<Kind, u8>,
    #[ephemeral]
    pub ids_seen: HashSet<BookId>,
    #[ephemeral]
    pub notices: Vec<ShelfNotice>,
    #[ephemeral]
    pub case: Option<Case>,
    #[ephemeral]
    pub case_access: Option<Access>,
}

/// What the shelf tells the user, as values (`#[amboss::worded]`): a shell
/// is handed each as its phrase, worded by the app's catalog – a phrase
/// with a text and a number, and one without values.
#[amboss::worded]
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub enum ShelfNotice {
    Shelved { title: String, count: u32 },
    Emptied,
}

#[derive(thiserror::Error, Debug, Clone, PartialEq, Serialize, Deserialize)]
pub enum ShelfModelProcessingError {
    #[error("there is no book {0:?}")]
    NotFound(BookId),
    #[error("the shelf {shelf} is full at {books} books")]
    Full { shelf: String, books: u32 },
}

impl ShelfModel {
    pub fn add_book(&mut self, book: Book) -> Result<EventOutcome, ShelfModelProcessingError> {
        self.books.push(book);
        Ok(EventOutcome::no_further_follow_ups())
    }

    pub fn label(
        &mut self,
        labels: HashMap<Spot, String>,
        ids: HashSet<BookId>,
        covers: HashMap<String, Vec<Cover>>,
    ) -> Result<EventOutcome, ShelfModelProcessingError> {
        self.labels = labels;
        self.ids_seen = ids;
        self.covers_by_shelf = covers;
        Ok(EventOutcome::no_further_follow_ups())
    }

    pub fn retitle(
        &mut self,
        title: Title,
        kinds: BTreeMap<Kind, u8>,
    ) -> Result<EventOutcome, ShelfModelProcessingError> {
        self.title = Some(title);
        self.kinds_seen = kinds;
        Ok(EventOutcome::no_further_follow_ups())
    }

    pub fn clear(&mut self) -> Result<EventOutcome, ShelfModelProcessingError> {
        self.books.clear();
        Ok(EventOutcome::no_further_follow_ups())
    }

    /// Seals `case`: an event that carries withheld values, in its fields,
    /// in a list, in an option and nested in what it holds.
    pub fn seal_case(
        &mut self,
        case: Case,
        key: CaseKey,
        spares: Vec<CaseKey>,
        access: Option<Access>,
    ) -> Result<EventOutcome, ShelfModelProcessingError> {
        self.case = Some(Case {
            key,
            keys: spares,
            ..case
        });
        self.case_access = access;
        Ok(EventOutcome::no_further_follow_ups())
    }

    /// Fired by the core only: in no message of a shell.
    #[amboss::internal]
    pub fn tidied(&mut self, at: u64) -> Result<EventOutcome, ShelfModelProcessingError> {
        let _ = at;
        Ok(EventOutcome::no_further_follow_ups())
    }

    pub fn count(&self, kind: Kind) -> Result<u32, ShelfModelProcessingError> {
        Ok(self.books.iter().filter(|book| book.kind == kind).count() as u32)
    }

    pub fn find(&self, id: BookId) -> Result<Book, ShelfModelProcessingError> {
        self.books
            .iter()
            .find(|book| book.id == id)
            .cloned()
            .ok_or(ShelfModelProcessingError::NotFound(id))
    }

    /// How a shell may open the case: a withheld value, or none, as a
    /// query's result.
    pub fn way_in(&self) -> Result<Option<Access>, ShelfModelProcessingError> {
        Ok(self.case_access.clone())
    }

    /// The whole model: no shell reads it as bytes.
    pub fn snapshot(&self) -> Result<ShelfModel, ShelfModelProcessingError> {
        Ok(self.clone())
    }
}
