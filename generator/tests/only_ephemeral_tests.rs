//! An app whose models are all `#[ephemeral]`: no model has a table, the
//! state loads, saves, recovers and is asked about poison through the
//! runtime's `CoreState` without calling itself.

pub mod ephemeral_model_file;

pub mod domain {
    pub use super::ephemeral_model_file as ephemeral_model;
}

use amboss_core::CoreState;
use amboss_generator::generate_core_api;
use serde::*;

#[generate_core_api(scan: ["tests/ephemeral_model_file"])]
#[derive(Debug, Serialize, Deserialize)]
pub enum OnlyEphemeralAppApi {}

type State = runtime_api::AppState;
type Core = runtime_api::AppCore;

// Scenario: the runtime loads an app of ephemeral models only from a fresh
// store: the declared schema is empty, the state is `Default` – the load
// does not call itself.
#[test]
fn an_app_of_ephemeral_models_loads_its_default() {
    let schema = runtime_api::declared_schema();
    assert_eq!(schema, "");
    let mut connection = rusqlite::Connection::open_in_memory().expect("an in-memory store");
    let tx = connection.transaction().expect("a transaction");

    let loaded = <State as CoreState<Core>>::sql_load(&tx).expect("loaded");

    assert_eq!(
        *loaded.ephemeral_model.read().expect("unpoisoned"),
        ephemeral_model_file::EphemeralModel::default()
    );
}

// Scenario: the runtime saves, checks and recovers that app's state: the
// save writes nothing, nothing is poisoned, a poisoned model is reset to
// its default – none of them calls itself.
#[test]
fn an_app_of_ephemeral_models_saves_and_recovers() {
    use runtime_api::{ModelKind, UpdatedModelsFlag};

    let mut connection = rusqlite::Connection::open_in_memory().expect("an in-memory store");
    let tx = connection.transaction().expect("a transaction");
    let state = State::new();
    let dirty = [ModelKind::Ephemeral].into_iter().collect();

    let snapshot = <State as CoreState<Core>>::snapshot_dirty(&state, &dirty);
    amboss_core::CoreSnapshot::<Core>::sql_save(&snapshot, &tx).expect("saved");
    assert!(
        amboss_core::CoreSnapshot::<Core>::models_with_files(&snapshot).is_empty(),
        "no value kept in a file"
    );
    assert!(<State as CoreState<Core>>::files_loading(&state).is_empty());
    assert!(!<State as CoreState<Core>>::any_poisoned(&state, &dirty));
    let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        let _model = state.ephemeral_model.write().expect("unpoisoned");
        panic!("a step panics holding the model");
    }));
    let recovered =
        <State as CoreState<Core>>::recover_poisoned_models(&state, &tx).expect("recovered");

    assert_eq!(recovered, vec![UpdatedModelsFlag::EphemeralModel]);
    assert!(!state.ephemeral_model.is_poisoned());
}
