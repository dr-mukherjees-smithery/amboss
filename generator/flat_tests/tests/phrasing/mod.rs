//! The fixture's phrasing, as its bridge hands it with the capabilities:
//! the phrases its catalog generates (`flat_fixture/locales`, written by
//! `build.rs`) and the function from its worded type to its phrase – an
//! app's `phrase_of` –, written by the phrases' own writer.

#[allow(
    dead_code,
    unused_imports,
    reason = "the generated phrases: all an app may word"
)]
pub mod phrases {
    include!(concat!(env!("OUT_DIR"), "/phrases.rs"));
}

use amboss_core::flat::UnionOffset;
use amboss_core::flat::flatbuffers::FlatBufferBuilder;
use amboss_flat_fixture::api::{Phrasing, ProcessingError};
use amboss_flat_fixture::domain::shelf_model::{PinRefused, ShelfNotice, TitleRefused};
use amboss_i18n::Phrases;
pub use phrases::Phrase;

/// The fixture's phrase of what the shelf told.
pub fn phrase_of(notice: &ShelfNotice) -> Phrase {
    match notice {
        ShelfNotice::Shelved { title, count } => Phrase::Shelved {
            title: title.clone(),
            count: i64::from(*count),
        },
        ShelfNotice::Emptied => Phrase::ShelfEmptied,
    }
}

/// The fixture's phrase of a refusal the user can answer – an app's
/// `refusal`, which its bridge words an emitted event's error with: a pin on
/// a row the shelf lacks and a title too long for a spine, refused by their
/// type's validating function as the core read the command's bytes, the
/// error read back by its type. None for any other error – a blank title
/// among them –, which crosses as itself (an `ErrorMessage`).
#[allow(
    dead_code,
    reason = "shared by every test crate of the phrasing; only those that emit a refused argument word it"
)]
pub fn refusal(error: &ProcessingError) -> Option<Phrase> {
    let ProcessingError::RefusedArgument { refusal, .. } = error else {
        return None;
    };
    if let Some(refused) = refusal.error::<PinRefused>() {
        return Some(Phrase::WrongRow {
            row: i64::from(refused.row()),
        });
    }
    match refusal.error::<TitleRefused>()? {
        TitleRefused::TooLong { most } => Some(Phrase::TitleTooLong {
            most: i64::try_from(*most).unwrap_or(i64::MAX),
        }),
        TitleRefused::Blank => None,
    }
}

/// The phrasing a bridge of the fixture hands: each worded value written
/// as its phrase.
#[derive(Debug)]
pub struct FixturePhrasing;

impl Phrasing for FixturePhrasing {
    fn shelf_notice(&self, notice: &ShelfNotice, fbb: &mut FlatBufferBuilder<'_>) -> UnionOffset {
        let phrase = phrase_of(notice).write_flat(fbb);
        UnionOffset {
            tag: phrase.tag,
            value: phrase.value,
        }
    }
}
