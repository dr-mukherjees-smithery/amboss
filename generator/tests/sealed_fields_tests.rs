//! Models whose fields are private: the dispatch, the views and the SQL
//! code are generated outside the models' modules and reach the fields
//! through what `Model` and `validated` hand out – a model's behind the `api`
//! module's key, a stored type's openly. One model of each persistence
//! shape.

pub mod sealed_lease_file;
pub mod sealed_ledger_file;
pub mod sealed_library_file;
pub mod sealed_parts_file;
pub mod sealed_roster_file;
pub mod sealed_views_file;

pub mod domain {
    pub use super::sealed_lease_file as lease_model;
    pub use super::sealed_ledger_file as ledger_model;
    pub use super::sealed_library_file as library_model;
    pub use super::sealed_roster_file as roster_model;
}

use amboss_core::CoreOutcome;
use amboss_generator::generate_core_api;
use serde::*;

#[generate_core_api(
    scan: [
        "tests/sealed_library_file",
        "tests/sealed_lease_file",
        "tests/sealed_roster_file",
        "tests/sealed_ledger_file",
        "tests/sealed_parts_file",
        "tests/sealed_views_file",
    ],
)]
#[derive(Debug, Serialize, Deserialize)]
pub enum SealedAppApi {}

fn changed(state: &AppState, event: impl Event) -> Vec<UpdatedModelsFlag> {
    event
        .process(state, &AppCapabilitiesImpl::new())
        .expect("the command returns Ok")
        .take_updated_models()
}

fn ask(state: &AppState, query: impl Query) -> QueryOutcome {
    query
        .process(state, &AppCapabilitiesImpl::new())
        .expect("answers")
}

fn shelf(state: &AppState, key: u32) -> QueryOutcome {
    ask(state, LibraryModelQuery::Shelf(key))
}

fn stocked() -> AppState {
    let state = AppState::new();
    changed(&state, LibraryModelCommand::PutUp(1, "novels".to_string()));
    changed(&state, LibraryModelCommand::Shelve(1, "Emma".to_string()));
    changed(
        &state,
        LibraryModelCommand::Shelve(1, "Persuasion".to_string()),
    );
    changed(&state, LeaseModelCommand::Sign("Anne".to_string(), 14));
    changed(&state, LeaseModelCommand::Note(2, "late".to_string()));
    changed(&state, LeaseModelCommand::Note(1, "early".to_string()));
    changed(&state, LeaseModelCommand::Check);
    changed(&state, RosterModelCommand::Seat(4, "Fanny".to_string()));
    changed(
        &state,
        LedgerModelCommand::Keep(3, 8, "Mansfield".to_string()),
    );
    state
}

fn terms(state: &AppState) -> String {
    match ask(state, LeaseModelQuery::Terms) {
        QueryOutcome::LeaseModelQueryOutcome(LeaseModelQueryOutcome::Terms(terms)) => terms,
        other => panic!("{other:?}"),
    }
}

// Scenario: a command borrowing a model's private fields `&mut` changes
// them – the fields' flags are named –, a query borrowing one reads it,
// a query on the whole model reads both.
#[test]
fn a_command_and_a_query_reach_the_private_fields() {
    let state = AppState::new();
    changed(&state, LibraryModelCommand::PutUp(1, "novels".to_string()));

    assert_eq!(
        changed(&state, LibraryModelCommand::Shelve(1, "Emma".to_string())),
        vec![
            UpdatedModelsFlag::LibraryModelShelves,
            UpdatedModelsFlag::LibraryModelVisits
        ]
    );
    assert!(
        matches!(
            ask(&state, LibraryModelQuery::Titles(1)),
            QueryOutcome::LibraryModelQueryOutcome(LibraryModelQueryOutcome::Titles(1))
        ),
        "the shelf holds the title"
    );
    assert_eq!(
        format!("{:?}", shelf(&state, 1)),
        format!(
            "{:?}",
            QueryOutcome::LibraryModelQueryOutcome(LibraryModelQueryOutcome::Shelf((
                "novels".to_string(),
                1,
                1
            )))
        )
    );
}

// Scenario: a command reaches into another model's private fields – one
// `&`, one `&mut` – beside its own private field.
#[test]
fn a_command_reaches_another_model_s_private_fields() {
    let state = AppState::new();
    changed(&state, LibraryModelCommand::PutUp(1, "novels".to_string()));
    changed(&state, LibraryModelCommand::Shelve(1, "Emma".to_string()));
    changed(&state, LeaseModelCommand::Sign("Anne".to_string(), 14));

    assert_eq!(
        changed(&state, LeaseModelCommand::Check),
        vec![
            UpdatedModelsFlag::LeaseModelChecked,
            UpdatedModelsFlag::LibraryModelShelves
        ]
    );
    assert!(terms(&state).ends_with(" true"), "{}", terms(&state));
    assert!(
        matches!(
            ask(&state, LibraryModelQuery::Titles(99)),
            QueryOutcome::LibraryModelQueryOutcome(LibraryModelQueryOutcome::Titles(0))
        ),
        "the shelf put up by the other model is there"
    );
}

// Scenario: a view borrowing a private field reads it.
#[test]
fn a_view_reads_a_private_field() {
    let state = stocked();

    let shelved = ViewsQuery::Shelved
        .process(&state, &AppCapabilitiesImpl::new())
        .and_then(QueryOutcome::expect_views_shelved)
        .expect("answers");

    assert_eq!(shelved, 2);
}

// Scenario: the app state saved with every model changed – one of each
// shape, every field private, what they store private too – loads back
// what was persisted, the ephemeral fields at their defaults.
#[test]
fn the_save_and_the_load_reach_the_private_fields() {
    use runtime_api::{AppState, ModelKind};

    let mut connection = rusqlite::Connection::open_in_memory().expect("an in-memory store");
    connection
        .execute_batch(&runtime_api::declared_schema())
        .expect("the declared schema applies");
    let state = stocked();
    let tx = connection.transaction().expect("a transaction");
    amboss_core::CoreSnapshot::sql_save(
        &state.snapshot_dirty(
            &[
                ModelKind::Library,
                ModelKind::Lease,
                ModelKind::Roster,
                ModelKind::Ledger,
            ]
            .into_iter()
            .collect(),
        ),
        &tx,
    )
    .expect("saved");

    let loaded = AppState::sql_load(&tx).expect("loaded");

    assert_eq!(
        format!("{:?}", shelf(&loaded, 1)),
        format!(
            "{:?}",
            QueryOutcome::LibraryModelQueryOutcome(LibraryModelQueryOutcome::Shelf((
                "novels".to_string(),
                2,
                0
            )))
        )
    );
    assert!(matches!(
        ask(&loaded, LibraryModelQuery::Titles(1)),
        QueryOutcome::LibraryModelQueryOutcome(LibraryModelQueryOutcome::Titles(2))
    ));
    assert_eq!(
        terms(&loaded),
        r#"Anne 14 2/5 {"key"} [(1, "early"), (2, "late")] false"#
    );
    assert_eq!(
        format!("{:?}", ask(&loaded, RosterModelQuery::Seated)),
        format!(
            "{:?}",
            QueryOutcome::RosterModelQueryOutcome(RosterModelQueryOutcome::Seated(vec![
                "4: Fanny since 7".to_string(),
                "5: reserved".to_string()
            ]))
        )
    );
    assert_eq!(
        format!("{:?}", ask(&loaded, LedgerModelQuery::Kept)),
        format!(
            "{:?}",
            QueryOutcome::LedgerModelQueryOutcome(LedgerModelQueryOutcome::Kept(
                r#"["3/8: Mansfield x3", "3/9: lost, torn"] Closed 0"#.to_string()
            ))
        )
    );
}
