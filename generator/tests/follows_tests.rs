//! Declared follow-ups: a command marked `#[follows(…)]` returns an
//! outcome of its follow-up type, which names only the commands it
//! declared – and the outcome runs as any other.

mod effect_of_something_file;
pub mod follows_bell_file;
pub mod follows_ledger_file;

pub mod domain {
    pub use super::follows_bell_file as bell_model;
    pub use super::follows_ledger_file as ledger_model;
}

use amboss_generator::generate_core_api;
use futures::executor::block_on;
use serde::*;

#[generate_core_api(
    scan: ["tests/follows_bell_file", "tests/follows_ledger_file"],
    effects: [
        "tests/effect_of_something_file/mod.rs",
    ],
)]
#[derive(Debug, Serialize, Deserialize)]
pub enum FollowsAppApi {}

#[derive(Default)]
struct MockUiEffects;

impl effect_of_something_file::UiEffects for MockUiEffects {
    fn display_alarm(
        &mut self,
        _message: String,
    ) -> Result<(), effect_of_something_file::UiEffectsError> {
        Ok(())
    }

    fn display_choice_dialog(
        &mut self,
        _message: String,
        _deny_button_label: String,
        _accept_button_label: String,
    ) -> Result<bool, effect_of_something_file::UiEffectsError> {
        Ok(true)
    }

    fn some_other_arg_types(
        &mut self,
        number: u8,
    ) -> Result<i32, effect_of_something_file::UiEffectsError> {
        Ok(i32::from(number))
    }

    fn rendezvous(&self) -> Result<bool, effect_of_something_file::UiEffectsError> {
        Ok(false)
    }
}

/// What follows `command`: its calls run, its follow-ups as the runtime
/// gets them.
fn follow_ups_of(command: LedgerModelCommand) -> Vec<FollowUp> {
    let state = AppState::new();
    let capabilities = std::sync::Arc::new(AppCapabilitiesImpl::new(MockUiEffects));
    let mut outcome: EventOutcome =
        Event::process(Events::from(command), &state, &*capabilities).expect("the command runs");
    block_on(outcome.run_calls(&capabilities, &amboss_core::ActionsInFlight::default()))
        .expect("the calls run")
}

/// A follow-up's event, written as the test reads it.
fn named(follow_up: &FollowUp) -> String {
    match follow_up {
        FollowUp::InSequence(event) => format!("sequence {event:?}"),
        FollowUp::InParallel(events) => format!("parallel {events:?}"),
        FollowUp::OnceSaved(events) => format!("once saved {events:?}"),
    }
}

fn names(follow_ups: &[FollowUp]) -> Vec<String> {
    follow_ups.iter().map(named).collect()
}

fn note(value: u32) -> Events {
    Events::from(LedgerModelCommand::Note(value))
}

// Scenario: a declaring command names its own model's `note` twice in
// sequence and the bell's `ring` in parallel, through its follow-up type:
// the runtime gets them as the commands they name, in the order named.
#[test]
fn a_declared_follow_up_runs_as_the_command_it_names() {
    let follow_ups = follow_ups_of(LedgerModelCommand::Tally(4));

    assert_eq!(
        names(&follow_ups),
        [
            format!("sequence {:?}", note(4)),
            format!("sequence {:?}", note(5)),
            format!("parallel {:?}", [Events::from(BellModelCommand::Ring)]),
        ]
    );
}

// Scenario: a declaring command merges the outcome of a helper of its
// follow-up type: the helper's follow-up is the command's.
#[test]
fn a_helper_returns_an_outcome_of_the_follow_up_type() {
    let follow_ups = follow_ups_of(LedgerModelCommand::TallyByHelper(7));

    assert_eq!(names(&follow_ups), [format!("sequence {:?}", note(7))]);
}

// Scenario: a declaring command's call settles in a closure returning its
// follow-up type: once the alarm was shown, `note` follows.
#[test]
fn a_settle_returns_the_follow_up_type() {
    let follow_ups = follow_ups_of(LedgerModelCommand::Ask(2));

    assert_eq!(names(&follow_ups), [format!("sequence {:?}", note(2))]);
}

// Scenario: a command that declares nothing merges the declared helper's
// outcome into its own: a declared follow-up is an event like any.
#[test]
fn a_declared_outcome_merges_into_one_of_any_event() {
    let follow_ups = follow_ups_of(LedgerModelCommand::NoteByHelper(9));

    assert_eq!(names(&follow_ups), [format!("sequence {:?}", note(9))]);
}

// Scenario: the follow-up type turns into the event it names, as the
// command enum does.
#[test]
fn a_follow_up_is_the_event_of_its_command() {
    let event = Events::from(LedgerModelTallyFollowUps::BellModelRing);

    assert_eq!(
        format!("{event:?}"),
        format!("{:?}", Events::from(BellModelCommand::Ring))
    );
}
