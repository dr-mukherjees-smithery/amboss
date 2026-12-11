//! A command, a query or a view borrows the fields it needs (`#[field]`
//! parameters): the dispatch hands them in out of their models' guards,
//! what a command changed is the fields it borrowed `&mut`, and a view is
//! stale when what it borrowed changed.

pub mod field_shelf_file;
pub mod field_tally_file;
pub mod field_views_file;

pub mod domain {
    pub use super::field_shelf_file as shelf_model;
    pub use super::field_tally_file as tally_model;
}

use amboss_core::CoreOutcome;
use amboss_generator::generate_core_api;
use serde::*;

#[generate_core_api(
    scan: [
        "tests/field_shelf_file",
        "tests/field_tally_file",
        "tests/field_views_file",
    ],
)]
#[derive(Debug, Serialize, Deserialize)]
pub enum FieldAppApi {}

fn process(state: &AppState, event: impl Event) -> Result<EventOutcome, ProcessingError> {
    event.process(state, &AppCapabilitiesImpl::new())
}

fn changed(state: &AppState, event: impl Event) -> Vec<UpdatedModelsFlag> {
    process(state, event)
        .expect("the command returns Ok")
        .take_updated_models()
}

// Scenario: a command borrowing its own model's field `&mut` changes it –
// the field's flag is named, not the model's – and the event carries only
// what the shell hands in, the key.
#[test]
fn a_command_changed_the_field_it_borrowed_mut() {
    let state = AppState::new();

    assert_eq!(
        changed(&state, TallyModelCommand::Count(7)),
        vec![UpdatedModelsFlag::TallyModelTallies]
    );
    assert_eq!(
        state.tally_model.read().expect("unpoisoned").tallies[&7].count,
        1
    );
}

// Scenario: a command reading one field and changing another of its own
// model names the changed one only.
#[test]
fn a_field_borrowed_to_read_is_not_changed() {
    let state = AppState::new();
    changed(&state, TallyModelCommand::Count(1));

    assert_eq!(
        changed(&state, TallyModelCommand::Prime),
        vec![UpdatedModelsFlag::TallyModelPrimed]
    );
    assert!(state.tally_model.read().expect("unpoisoned").primed);
}

// Scenario: a command reaching into another model's fields – one `&mut`,
// one `&` – beside its own read field changes that one field of the other
// model; its own model is not named.
#[test]
fn another_model_s_field_borrowed_mut_is_changed() {
    let state = AppState::new();
    changed(&state, TallyModelCommand::Count(3));
    changed(&state, ShelfModelCommand::Lend);

    assert_eq!(
        changed(&state, TallyModelCommand::Shelve(3)),
        vec![UpdatedModelsFlag::ShelfModelBooks]
    );
    assert_eq!(
        state.shelf_model.read().expect("unpoisoned").books[&3].copies,
        2
    );
}

// Scenario: a command borrowing nothing of any model changes nothing.
#[test]
fn a_command_borrowing_nothing_changed_nothing() {
    let state = AppState::new();

    assert_eq!(changed(&state, TallyModelCommand::Ping(1)), vec![]);
}

// Scenario: a command taking its model whole `&mut self` still names the
// model – the apps' commands stay as they are.
#[test]
fn a_command_taking_its_model_whole_changed_the_model() {
    let state = AppState::new();

    assert_eq!(
        changed(&state, TallyModelCommand::Reset),
        vec![UpdatedModelsFlag::TallyModel]
    );
}

// Scenario: a command that failed names no change – there is no outcome.
#[test]
fn a_command_that_failed_names_no_change() {
    let state = AppState::new();

    assert!(process(&state, TallyModelCommand::Forget(9)).is_err());
}

// Scenario: a field's flag belongs to its model.
#[test]
fn a_field_s_flag_is_its_model_s() {
    assert_eq!(
        UpdatedModelsFlag::TallyModelPrimed.containing_model(),
        Some(ModelKind::Tally)
    );
    assert_eq!(
        UpdatedModelsFlag::ShelfModelBooks.containing_model(),
        Some(ModelKind::Shelf)
    );
}

// Scenario: a query borrowing a field reads it; the shell asks with the
// key only.
#[test]
fn a_query_reads_the_field_it_borrowed() {
    let state = AppState::new();
    changed(&state, TallyModelCommand::Count(5));
    changed(&state, TallyModelCommand::Count(5));

    let outcome = TallyModelQuery::Counted(5)
        .process(&state, &AppCapabilitiesImpl::new())
        .expect("answers");
    assert!(
        matches!(
            outcome,
            QueryOutcome::TallyModelQueryOutcome(TallyModelQueryOutcome::Counted(2))
        ),
        "{outcome:?}"
    );
}

// Scenario: a view borrowing a field watches that field's flag, one
// borrowing a model whole the model's; each is made from its model.
#[test]
fn a_view_watches_what_it_borrowed() {
    assert_eq!(
        ViewKind::Tallied.watches(),
        &[UpdatedModelsFlag::TallyModelTallies]
    );
    assert_eq!(
        ViewKind::Primed.watches(),
        &[UpdatedModelsFlag::TallyModelPrimed]
    );
    assert_eq!(
        ViewKind::Shelved.watches(),
        &[UpdatedModelsFlag::ShelfModel]
    );
    assert_eq!(ViewKind::Tallied.depends_on(), &[ModelKind::Tally]);
}

// Scenario: a flag reaches the same flag, a field of the model it names
// whole, and the whole model of the field it names – never a field beside
// it, nor another model.
#[test]
fn a_flag_covers_its_model_and_its_fields() {
    use UpdatedModelsFlag::*;

    assert!(TallyModelTallies.covers(&TallyModelTallies));
    assert!(TallyModelTallies.covers(&TallyModel));
    assert!(TallyModel.covers(&TallyModelPrimed));
    assert!(!TallyModelTallies.covers(&TallyModelPrimed));
    assert!(!TallyModel.covers(&ShelfModel));
    assert!(!ShelfModel.covers(&TallyModelTallies));
}

// Scenario: a change of one field makes stale the views of that field and
// of its whole model – not a view of the model's other field; a change of
// the whole model makes every view of it stale.
#[test]
fn a_field_s_change_makes_its_views_stale_only() {
    use std::collections::BTreeSet;

    assert_eq!(
        dirty_views(&[UpdatedModelsFlag::TallyModelTallies]),
        BTreeSet::from([ViewKind::Tallied])
    );
    assert_eq!(
        dirty_views(&[UpdatedModelsFlag::TallyModelPrimed]),
        BTreeSet::from([ViewKind::Primed])
    );
    assert_eq!(
        dirty_views(&[UpdatedModelsFlag::TallyModel]),
        BTreeSet::from([ViewKind::Tallied, ViewKind::Primed])
    );
    assert_eq!(
        dirty_views(&[UpdatedModelsFlag::ShelfModelLent]),
        BTreeSet::from([ViewKind::Shelved])
    );
    let state = AppState::new();
    assert_eq!(
        dirty_views(&changed(&state, TallyModelCommand::Count(1))),
        BTreeSet::from([ViewKind::Tallied])
    );
}

// Scenario: a view borrowing fields reads them out of their model; the
// shell asks with what only it knows.
#[test]
fn a_view_reads_the_fields_it_borrowed() {
    let state = AppState::new();
    changed(&state, TallyModelCommand::Count(1));
    changed(&state, TallyModelCommand::Count(2));
    changed(&state, TallyModelCommand::Prime);
    let capabilities = AppCapabilitiesImpl::new();

    let tallied = ViewsQuery::Tallied
        .process(&state, &capabilities)
        .and_then(QueryOutcome::expect_views_tallied)
        .expect("answers");
    let primed = ViewsQuery::Primed("tally".to_string())
        .process(&state, &capabilities)
        .and_then(QueryOutcome::expect_views_primed)
        .expect("answers");
    assert_eq!((tallied, primed.as_str()), (2, "tally: true"));
}
