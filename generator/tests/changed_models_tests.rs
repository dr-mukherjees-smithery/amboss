//! What a command changed is what it borrowed `&mut`: the dispatch names
//! it once the command returned `Ok`; the command names nothing.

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
pub enum ChangedAppApi {}

fn process(state: &AppState, event: impl Event) -> Result<EventOutcome, ProcessingError> {
    event.process(state, &AppCapabilitiesImpl::new())
}

// Scenario: a command borrowing itself and another model `&mut` returned
// `Ok`: both are named changed, its own model first.
#[test]
fn a_command_changed_the_models_it_borrowed_mut() {
    use amboss_core::CoreOutcome;

    let state = AppState::new();
    let mut outcome = process(&state, KeptModelCommand::KeepArrivals).expect("kept");

    assert_eq!(
        outcome.take_updated_models(),
        vec![
            UpdatedModelsFlag::KeptModel,
            UpdatedModelsFlag::EphemeralModel
        ]
    );
}

// Scenario: a command that failed names no change – there is no outcome.
#[test]
fn a_command_that_failed_names_no_change() {
    let state = AppState::new();

    assert!(process(&state, KeptModelCommand::Forget(3)).is_err());
}
