//! A worded type (`#[amboss::worded]`) in a view: the pull writes each
//! value as its phrase, worded by the phrasing the capabilities hold – the
//! app's, handed by its bridge –, and a view holding one is no query's
//! result.

pub mod worded_desk_file;

pub mod domain {
    pub use super::worded_desk_file as desk_model;
}

use amboss_core::flat::flatbuffers::FlatBufferBuilder;
use amboss_core::flat::{FlatBuffer, UnionOffset};
use amboss_generator::generate_core_api;
use serde::*;

#[generate_core_api(scan: ["tests/worded_desk_file"])]
#[derive(Debug, Serialize, Deserialize)]
pub enum WordedApi {}

/// The app's phrasing as a bridge hands it, its phrases hand-written: a
/// saved notice is the phrase of tag 2 holding the count (`long`), a lost
/// one the phrase of tag 1, an empty table.
#[derive(Debug)]
struct TestPhrasing;

impl Phrasing for TestPhrasing {
    fn notice(&self, notice: &Notice, fbb: &mut FlatBufferBuilder<'_>) -> UnionOffset {
        match notice {
            Notice::Lost => {
                let start = fbb.start_table();
                UnionOffset::new(1, fbb.end_table(start))
            }
            Notice::Saved { count } => {
                let start = fbb.start_table();
                fbb.push_slot::<i64>(4, i64::from(*count), 0);
                UnionOffset::new(2, fbb.end_table(start))
            }
        }
    }
}

fn telling(notices: Vec<Notice>) -> AppState {
    let state = AppState::new();
    state.desk_model.write().expect("unpoisoned").told = notices;
    state
}

// Scenario: a pull of the view holding the desk's notices: its root is the
// wrapper `View_Told { value: [NoticeEntry] }`, each entry's value the
// union the phrasing wrote – its tag and its table, the count of a saved
// notice in the phrase's first slot.
#[test]
fn a_pull_writes_each_worded_value_as_its_phrase() {
    let capabilities = AppCapabilitiesImpl::new(TestPhrasing);
    let state = telling(vec![Notice::Saved { count: 3 }, Notice::Lost]);
    let kind = ViewKind::Told.to_u16();

    let bytes = view_to_flat(kind, &[], &state, &capabilities).expect("the view is written");

    let buffer = FlatBuffer::new(bytes.as_slice());
    let root = buffer.root().expect("a root table");
    let entries = root
        .vector(4)
        .expect("readable")
        .expect("the notices")
        .tables()
        .expect("entry tables");
    let read: Vec<(u8, i64)> = entries
        .iter()
        .map(|entry| {
            let union = entry.union(4, 6).expect("readable").expect("a phrase");
            let count = union.table.scalar::<i64>(4, 0).expect("readable");
            (union.tag, count)
        })
        .collect();
    assert_eq!(read, vec![(2, 3), (1, 0)]);
    assert!(
        FLAT_SCHEMA.contains("table NoticeEntry {\n  value: TextPhrase;\n}"),
        "{FLAT_SCHEMA}"
    );
}

// Scenario: the view asked as a query: its result holds a worded value,
// which only a pull is written with – it does not cross as bytes.
#[test]
fn a_view_holding_a_worded_value_is_no_querys_result() {
    let outcome = QueryOutcome::ViewsQueryOutcome(ViewsQueryOutcome::Told(vec![Notice::Lost]));
    assert_eq!(outcome.to_flat(), None);
}
