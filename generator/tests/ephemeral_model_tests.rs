//! A model whose fields are all `#[ephemeral]`: it builds, has no table,
//! and is `Default` at the load and after a panic's reload.

pub mod ephemeral_model_file;
pub mod kept_model_file;

pub mod domain {
    pub use super::ephemeral_model_file as ephemeral_model;
    pub use super::kept_model_file as kept_model;
}

use amboss_generator::generate_core_api;
use serde::*;

#[generate_core_api(scan: ["tests/ephemeral_model_file", "tests/kept_model_file"])]
#[derive(Debug, Serialize, Deserialize)]
pub enum EphemeralAppApi {}

fn migrated() -> rusqlite::Connection {
    let connection = rusqlite::Connection::open_in_memory().expect("an in-memory store");
    connection
        .execute_batch(&runtime_api::declared_schema())
        .expect("the declared schema applies");
    connection
}

// Scenario: the declared schema holds the persisted model's table and
// none for the ephemeral model.
#[test]
fn an_ephemeral_model_has_no_table() {
    let schema = runtime_api::declared_schema();

    assert!(schema.contains("kept"), "{schema}");
    assert!(!schema.contains("ephemeral"), "{schema}");
}

// Scenario: the app state saved with both models changed loads the
// persisted model's items back, the ephemeral model and the persisted
// model's ephemeral field at their defaults.
#[test]
fn the_load_gives_an_ephemeral_model_its_default() {
    use runtime_api::{AppState, ModelKind};

    let mut connection = migrated();
    let state = AppState::new();
    state
        .kept_model
        .write()
        .expect("unpoisoned")
        .keep(7)
        .expect("kept");
    state
        .ephemeral_model
        .write()
        .expect("unpoisoned")
        .arrived(1, "a photo".into())
        .expect("arrived");
    let tx = connection.transaction().expect("a transaction");
    amboss_core::CoreSnapshot::sql_save(
        &state.snapshot_dirty(
            &[ModelKind::Kept, ModelKind::Ephemeral]
                .into_iter()
                .collect(),
        ),
        &tx,
    )
    .expect("saved");

    let loaded = AppState::sql_load(&tx).expect("loaded");

    let kept = loaded.kept_model.read().expect("unpoisoned").clone();
    assert_eq!(kept.items.keys().copied().collect::<Vec<_>>(), vec![7]);
    assert_eq!(kept.seen, 0);
    assert_eq!(
        *loaded.ephemeral_model.read().expect("unpoisoned"),
        ephemeral_model_file::EphemeralModel::default()
    );
}

// Scenario: a step that panicked holding the ephemeral model leaves it
// poisoned; the recovery puts it back at its default, unpoisoned, and
// names it among the reloaded models.
#[test]
fn a_poisoned_ephemeral_model_is_reset_to_its_default() {
    use runtime_api::{AppState, UpdatedModelsFlag};

    let mut connection = migrated();
    let state = AppState::new();
    let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        let mut model = state.ephemeral_model.write().expect("unpoisoned");
        model.arrived(1, "half".into()).expect("arrived");
        panic!("a step panics holding the model");
    }));
    assert!(state.ephemeral_model.is_poisoned());
    let tx = connection.transaction().expect("a transaction");

    let recovered = state.recover_poisoned_models(&tx).expect("recovered");

    assert_eq!(recovered, vec![UpdatedModelsFlag::EphemeralModel]);
    assert!(!state.ephemeral_model.is_poisoned());
    assert_eq!(
        *state.ephemeral_model.read().expect("unpoisoned"),
        ephemeral_model_file::EphemeralModel::default()
    );
}

// Scenario: a change of the ephemeral model, or of the persisted model's
// ephemeral field, reaches nothing saved; the persisted model and its
// persisted field reach their model's saved state.
#[test]
fn only_a_persisted_change_reaches_the_saved_state() {
    use runtime_api::{ModelKind, UpdatedModelsFlag};

    assert_eq!(UpdatedModelsFlag::EphemeralModel.persisted_model(), None);
    assert_eq!(
        UpdatedModelsFlag::EphemeralModelArrivals.persisted_model(),
        None
    );
    assert_eq!(UpdatedModelsFlag::KeptModelSeen.persisted_model(), None);
    assert_eq!(
        UpdatedModelsFlag::KeptModel.persisted_model(),
        Some(ModelKind::Kept)
    );
    assert_eq!(
        UpdatedModelsFlag::KeptModelItems.persisted_model(),
        Some(ModelKind::Kept)
    );
}
