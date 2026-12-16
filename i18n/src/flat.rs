//! A phrase as FlatBuffers, so it crosses to a shell as bytes: the union
//! `CorePhrase` of the app's schema, a table per phrase holding its values
//! (`amboss_i18n_catalog` writes the schema's part, the Rust writer of the
//! generated `Phrase` and the shells' readers from the same catalog).
//!
//! A phrase on its own is rooted in the table `PhraseMessage { phrase:
//! CorePhrase }` ([`to_flat`]); inside a table of the shell's, a field
//! holds it as any union ([`Phrases::write_flat`]).

use flatbuffers::{FlatBufferBuilder, TableFinishedWIPOffset, UnionWIPOffset, WIPOffset};

use crate::Phrases;

/// The voffset of `PhraseMessage.phrase`'s type tag: the union is its only
/// field, in the first two vtable slots.
pub const PHRASE_TYPE_VOFFSET: u16 = 4;
/// The voffset of `PhraseMessage.phrase`'s table.
pub const PHRASE_VOFFSET: u16 = 6;

/// A phrase as its writer returns it: the union's tag (the phrase's
/// position in the English file, from 1) and its table.
#[derive(Clone, Copy)]
pub struct PhraseOffset {
    pub tag: u8,
    pub value: WIPOffset<UnionWIPOffset>,
}

impl PhraseOffset {
    /// The phrase of the tag `tag`, held by `table`.
    pub fn new(tag: u8, table: WIPOffset<TableFinishedWIPOffset>) -> Self {
        Self {
            tag,
            value: table.as_union_value(),
        }
    }
}

/// The phrase's bytes, rooted in `PhraseMessage`.
pub fn to_flat<P: Phrases>(phrase: &P) -> Vec<u8> {
    let mut fbb = FlatBufferBuilder::new();
    let written = phrase.write_flat(&mut fbb);
    let start = fbb.start_table();
    fbb.push_slot::<u8>(PHRASE_TYPE_VOFFSET, written.tag, 0);
    fbb.push_slot_always(PHRASE_VOFFSET, written.value);
    let root = fbb.end_table(start);
    fbb.finish_minimal(root);
    fbb.finished_data().to_vec()
}
