mod effect_crypto_file;
mod effect_of_something_file;
pub mod good_source_file;
pub mod second_model_file;
pub mod third_model_file;
pub mod views_file;

pub mod domain {
    pub use super::good_source_file as my_good_domain_model;
    pub use super::second_model_file as my_second_domain_model;
    pub use super::third_model_file as my_third_domain_model;
}

use amboss_generator::generate_core_api;
use serde::*;

use effect_crypto_file::{ALICE_PK, PublicKey};

#[generate_core_api(
    scan: [
        "tests/good_source_file",
        "tests/second_model_file",
        "tests/third_model_file",
        "tests/views_file",
    ],
    effects: [
        "tests/effect_crypto_file/mod.rs",
        "tests/effect_of_something_file/mod.rs",
    ],
)]
#[derive(Debug, Serialize, Deserialize)]
pub enum TestAppApi {
    NOP,
    AOP,
}

pub fn mock_runtime() {}

#[derive(Default)]
struct MockAccountProvisioningEffects;

impl effect_crypto_file::AccountProvisioningEffects for MockAccountProvisioningEffects {
    fn get_or_create_async_key(
        &mut self,
        _tag: String,
    ) -> Result<PublicKey, effect_crypto_file::CryptoEffectsError> {
        Ok(PublicKey::try_new_from_slice(&ALICE_PK).expect("tag needs to be a valid PublicKey"))
    }

    fn delete_async_keypair(
        &mut self,
        tag: String,
    ) -> Result<bool, effect_crypto_file::CryptoEffectsError> {
        Ok(!tag.is_empty())
    }

    fn encrypt(
        &mut self,
        tag: String,
        text: String,
    ) -> Result<String, effect_crypto_file::CryptoEffectsError> {
        Ok(format!("{tag}:{text}"))
    }
}

#[derive(Default)]
struct MockUiEffects {
    /// How many callers reached the rendezvous, and the wake-up for the
    /// one waiting.
    arrived: std::sync::Mutex<u8>,
    met: std::sync::Condvar,
}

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
        Ok(number as i32)
    }

    fn rendezvous(&self) -> Result<bool, effect_of_something_file::UiEffectsError> {
        let mut arrived = self.arrived.lock().expect("rendezvous lock");
        *arrived += 1;
        self.met.notify_all();
        let (arrived, _) = self
            .met
            .wait_timeout_while(arrived, std::time::Duration::from_millis(500), |count| {
                *count < 2
            })
            .expect("rendezvous lock");
        Ok(*arrived >= 2)
    }
}

struct MockRuntime {
    app_state: AppState,
    capabilities:
        std::sync::Arc<AppCapabilitiesImpl<MockAccountProvisioningEffects, MockUiEffects>>,
    actions: amboss_core::ActionsInFlight,
}

impl MockRuntime {
    fn init() -> Self {
        Self {
            app_state: AppState {
                my_good_domain_model: std::sync::RwLock::new(MyGoodDomainModel::default()),
                my_second_domain_model: std::sync::RwLock::new(MySecondDomainModel::default()),
                my_third_domain_model: std::sync::RwLock::new(MyThirdDomainModel::default()),
                revisions: Default::default(),
                save_standing: Default::default(),
            },
            capabilities: std::sync::Arc::new(AppCapabilitiesImpl::new(
                MockAccountProvisioningEffects,
                MockUiEffects::default(),
            )),
            actions: amboss_core::ActionsInFlight::default(),
        }
    }
    fn process(&self, event: impl Event) -> Result<EventOutcome, ProcessingError> {
        println!("Processing event: {event:?}");
        event.process(&self.app_state, &*self.capabilities)
    }
}

#[cfg(test)]
mod tests {
    use super::{
        Effects, EventOutcome, Events, FollowUp, MockRuntime, MyGoodDomainModelCommand,
        MySecondDomainModelCommand, MyThirdDomainModelCommand, TestAppApi, UpdatedModelsFlag,
    };
    use futures::executor::block_on;

    // Scenario: a command carries a page of text, another an id – the
    // event of either is a box and its tag: no variant is larger than the
    // others, whatever the commands carry, so clippy's large_enum_variant
    // never fires on the generated enum.
    #[test]
    pub fn an_event_is_as_small_as_a_box_whatever_its_command_carries() {
        // A tag beside the box's pointer.
        assert_eq!(
            std::mem::size_of::<Events>(),
            2 * std::mem::size_of::<usize>()
        );
        let event = Events::from(MySecondDomainModelCommand::ReplaceItem(
            42,
            "Answer to?".to_string(),
        ));
        assert!(matches!(
            event,
            Events::MySecondDomainModelCommand(command)
                if matches!(*command, MySecondDomainModelCommand::ReplaceItem(42, _))
        ));
    }

    #[test]
    #[should_panic(
        expected = "called `Result::unwrap()` on an `Err` value: MySecondDomainProcessingError(ItemDoesNotExist(42))"
    )]
    pub fn test_event_outcome_error_test() {
        let runtime = MockRuntime::init();

        let new_event = TestAppApi::Events(Events::from(MySecondDomainModelCommand::ReplaceItem(
            42,
            "Answer to?".to_string(),
        )));

        runtime.process(new_event).unwrap();
    }

    #[test]
    pub fn test_event_outcome_ok_test() {
        let runtime = MockRuntime::init();

        let event_outcome = runtime
            .process(MyThirdDomainModelCommand::AppendValue(42))
            .unwrap();
        println!("Event Outcome is {event_outcome:?}");

        assert!(
            runtime
                .app_state
                .my_third_domain_model
                .read()
                .expect("Lock is poisioned!")
                .items
                .contains_key(&42)
        );
    }
    #[test]
    pub fn test_event_outcome_with_effect_and_follow_event_test() {
        let runtime = MockRuntime::init();

        let mut event_outcome = runtime
            .process(MyThirdDomainModelCommand::EventWithFollowUp)
            .unwrap();
        println!("Event Outcome is {event_outcome:?}");
        let follow_up_plan = event_outcome.follow_up_plan();
        assert_eq!(1, follow_up_plan.effects().len());

        match follow_up_plan.effects().first().unwrap() {
            Effects::UiEffectsDisplayAlarm(message) => {
                assert_eq!("Alarm!", message);
            }
            unexpected => panic!("Unexpected effect emitted: {unexpected:?}"),
        }

        let follow_ups = block_on(event_outcome.run_calls(&runtime.capabilities, &runtime.actions))
            .expect("dispatch follow ups failed");
        assert_eq!(1, follow_ups.len());

        match follow_ups.first().unwrap() {
            FollowUp::InSequence(Events::MyGoodDomainModelCommand(command))
                if matches!(**command, MyGoodDomainModelCommand::CleanList) => {}
            unexpected => panic!("Unexpected follow-up event: {unexpected:?}"),
        }
    }

    // Scenario: what the runtime reads of a run's command asked again: an
    // outcome with a call names a step, one with a follow-up too – in
    // sequence or in parallel –, one with neither names none. Asked
    // before the calls run.
    #[test]
    pub fn an_outcome_with_a_call_or_a_follow_up_names_a_step() {
        use amboss_core::CoreOutcome;
        let plan = EventOutcome::plan;
        let call = plan()
            .trigger_action__ui_effects__display_alarm("Alarm!".to_string())
            .fire_and_forget()
            .no_further_follow_ups();
        let settled = plan()
            .trigger_action__ui_effects__display_alarm("Alarm!".to_string())
            .on_result(|_| Vec::<Events>::new())
            .no_further_follow_ups();
        let follow_up =
            EventOutcome::follow_up_events_in_sequence([MyGoodDomainModelCommand::CleanList])
                .no_further_follow_ups();
        let in_parallel =
            EventOutcome::follow_up_events_in_parallel([MyGoodDomainModelCommand::CleanList])
                .no_further_follow_ups();
        let once_saved =
            EventOutcome::follow_up_events_once_saved([MyGoodDomainModelCommand::CleanList])
                .no_further_follow_ups();
        for named in [call, settled, follow_up, in_parallel, once_saved] {
            assert!(named.names_a_step(), "{named:?}");
        }
        for none in [
            plan().no_further_follow_ups(),
            EventOutcome::no_further_follow_ups(),
        ] {
            assert!(!none.names_a_step(), "{none:?}");
        }
    }

    // Scenario: a write exists only inside a job run: its trigger takes
    // the run before the method's arguments – the function type says so,
    // so a write triggered without a run does not compile. A read's and
    // an action's trigger take the method's arguments only. Triggered in a
    // run, the write hands its continuation the method's own result.
    #[test]
    pub fn a_write_is_triggered_with_its_job_run_only() {
        type Trigger = crate::OutcomeBuilderEffectsTrigger<()>;
        let _write: fn(Trigger, &amboss_core::JobRun, u8) -> _ =
            Trigger::trigger_write__ui_effects__some_other_arg_types;
        let _read: fn(Trigger) -> _ = Trigger::trigger_read__ui_effects__rendezvous;
        let _action: fn(Trigger, String) -> _ = Trigger::trigger_action__ui_effects__display_alarm;

        let runtime = MockRuntime::init();
        let run = amboss_core::JobRun::begin(amboss_core::JobKey::by_id("fixture", &()));
        let mut event_outcome = EventOutcome::plan()
            .trigger_write__ui_effects__some_other_arg_types(&run, 3)
            .on_result(
                |written: Result<i32, crate::UiEffectsError>| match written {
                    Ok(_) => vec![Events::from(MyGoodDomainModelCommand::CleanList)],
                    Err(_) => Vec::new(),
                },
            )
            .no_further_follow_ups();
        let follow_ups = block_on(event_outcome.run_calls(&runtime.capabilities, &runtime.actions))
            .expect("the write ran");
        assert_eq!(1, follow_ups.len());
    }

    // Scenario: an alarm is being shown – its action in flight – when the
    // domain asks for it again: the second is not run and ends as already
    // running; once the first ended, the next one runs.
    #[test]
    pub fn an_action_in_flight_is_not_run_twice() {
        let runtime = MockRuntime::init();
        let shown = |runtime: &MockRuntime| {
            let mut event_outcome = EventOutcome::plan()
                .trigger_action__ui_effects__display_alarm("Alarm!".to_string())
                .on_result(|shown| match shown {
                    amboss_core::ActionEnd::AlreadyRunning => Vec::new(),
                    _ => vec![Events::from(MyGoodDomainModelCommand::CleanList)],
                })
                .no_further_follow_ups();
            !block_on(event_outcome.run_calls(&runtime.capabilities, &runtime.actions))
                .expect("the action ended")
                .is_empty()
        };
        let in_flight = runtime
            .actions
            .begin("UiEffects::display_alarm", &())
            .expect("no alarm is shown yet");
        assert!(!shown(&runtime), "the second alarm is not run");
        drop(in_flight);
        assert!(shown(&runtime), "the alarm ended: the next runs");
    }

    // Scenario: two capability calls that do not depend on each other are
    // grouped with `in_parallel`: they run at the same time — each waits
    // for the other and both meet. Without the group they run one after
    // the other, and the first waits in vain.
    #[test]
    pub fn effects_in_a_parallel_group_run_at_the_same_time() {
        let met_both = |parallel: bool| {
            let runtime = MockRuntime::init();
            let triggered = EventOutcome::plan()
                .trigger_read__ui_effects__rendezvous()
                .trigger_read__ui_effects__rendezvous();
            let triggered = if parallel {
                triggered.in_parallel()
            } else {
                triggered
            };
            let mut event_outcome = triggered
                .on_result(|(first, second)| match (first, second) {
                    (
                        amboss_core::ReadEnd::Returned(Ok(true)),
                        amboss_core::ReadEnd::Returned(Ok(true)),
                    ) => vec![Events::from(MyGoodDomainModelCommand::CleanList)],
                    _ => Vec::new(),
                })
                .no_further_follow_ups();
            !block_on(event_outcome.run_calls(&runtime.capabilities, &runtime.actions))
                .expect("dispatch follow ups failed")
                .is_empty()
        };
        assert!(met_both(true), "grouped: both calls ran at once");
        assert!(!met_both(false), "ungrouped: one after the other");
    }

    #[test]
    pub fn test_event_outcome_can_follow_up_without_effect() {
        let runtime = MockRuntime::init();

        let mut event_outcome = EventOutcome::plan()
            .follow_up_events_in_sequence([MyGoodDomainModelCommand::CleanList])
            .no_further_follow_ups();

        let follow_up_plan = event_outcome.follow_up_plan();
        assert!(follow_up_plan.effects().is_empty());

        let follow_ups = block_on(event_outcome.run_calls(&runtime.capabilities, &runtime.actions))
            .expect("dispatch follow ups failed");
        assert_eq!(1, follow_ups.len());
        assert!(matches!(
            follow_ups.first().unwrap(),
            FollowUp::InSequence(Events::MyGoodDomainModelCommand(command))
                if matches!(**command, MyGoodDomainModelCommand::CleanList)
        ));
    }

    #[test]
    pub fn test_event_outcome_merge_keeps_follow_up_dependencies_aligned() {
        let runtime = MockRuntime::init();

        let mut event_outcome = runtime
            .process(MyThirdDomainModelCommand::EventWithMergedFollowUps)
            .unwrap();
        let follow_up_plan = event_outcome.follow_up_plan();
        assert_eq!(2, follow_up_plan.effects().len());

        let follow_ups = block_on(event_outcome.run_calls(&runtime.capabilities, &runtime.actions))
            .expect("dispatch follow ups failed");
        assert_eq!(2, follow_ups.len());
        assert!(follow_ups.iter().any(|event| matches!(
            event,
            FollowUp::InSequence(Events::MyGoodDomainModelCommand(command))
                if matches!(**command, MyGoodDomainModelCommand::CleanList)
        )));
        assert!(follow_ups.iter().any(|event| matches!(
            event,
            FollowUp::InSequence(Events::MySecondDomainModelCommand(command))
                if matches!(**command, MySecondDomainModelCommand::CleanList)
        )));
    }

    // Scenario: a command names a follow-up for when its change is saved,
    // in an outcome merged with one that names a follow-up for at once.
    // The outcome hands both back as what they are, in the order named:
    // the runtime runs the one and keeps the other until the write landed.
    // No event named: no follow-up.
    #[test]
    pub fn a_follow_up_once_saved_is_handed_back_as_such() {
        let runtime = MockRuntime::init();
        let mut event_outcome = runtime
            .process(MyThirdDomainModelCommand::EventWithFollowUpsOnceSaved)
            .unwrap();
        let follow_ups = block_on(event_outcome.run_calls(&runtime.capabilities, &runtime.actions))
            .expect("dispatch follow ups failed");
        assert!(
            matches!(
                follow_ups.as_slice(),
                [
                    FollowUp::InSequence(Events::MyGoodDomainModelCommand(at_once)),
                    FollowUp::OnceSaved(once_saved),
                ] if matches!(**at_once, MyGoodDomainModelCommand::CleanList)
                    && matches!(
                        once_saved.as_slice(),
                        [Events::MySecondDomainModelCommand(command)]
                            if matches!(**command, MySecondDomainModelCommand::CleanList)
                    )
            ),
            "{follow_ups:?}"
        );

        let mut none = EventOutcome::plan()
            .follow_up_events_once_saved(Vec::<Events>::new())
            .no_further_follow_ups();
        let follow_ups = block_on(none.run_calls(&runtime.capabilities, &runtime.actions))
            .expect("dispatch follow ups failed");
        assert!(follow_ups.is_empty(), "{follow_ups:?}");
    }

    #[test]
    #[should_panic(
        expected = "called `Result::unwrap()` on an `Err` value: TraitNotImplemented { trait_name: \"Event\" }"
    )]
    pub fn test_processing_error_called_on_wrong_variant() {
        let runtime = MockRuntime::init();

        let _ = runtime.process(TestAppApi::NOP).unwrap();
    }

    // Scenario: one item is added to the second model. The view over both
    // models counts it and carries the clock the shell passed; the view
    // over the second model alone lists its text.
    #[test]
    pub fn a_view_reads_the_models_it_borrows() {
        use super::{ItemCounts, Query, ViewsQuery};

        let runtime = MockRuntime::init();
        runtime
            .process(MySecondDomainModelCommand::AddSecondItem(
                1,
                "one".to_string(),
            ))
            .unwrap();

        let counts = ViewsQuery::ItemCounts(7)
            .process(&runtime.app_state, &*runtime.capabilities)
            .unwrap()
            .expect_views_item_counts()
            .unwrap();
        assert_eq!(
            counts,
            ItemCounts {
                good: 0,
                second: 1,
                at_ms: 7
            }
        );

        let texts = ViewsQuery::SecondTexts
            .process(&runtime.app_state, &*runtime.capabilities)
            .unwrap()
            .expect_views_second_texts()
            .unwrap();
        assert_eq!(texts, ["one".to_string()]);
    }

    // Scenario: a step updated one model. The views made from that model
    // are stale; a view that never reads it is not.
    #[test]
    pub fn a_step_dirties_the_views_of_its_models() {
        use super::{ViewKind, dirty_views};

        assert_eq!(
            dirty_views(&[UpdatedModelsFlag::MySecondDomainModel])
                .into_iter()
                .collect::<Vec<_>>(),
            [ViewKind::ItemCounts, ViewKind::SecondTexts]
        );
        assert_eq!(
            dirty_views(&[UpdatedModelsFlag::MyGoodDomainModel])
                .into_iter()
                .collect::<Vec<_>>(),
            [ViewKind::ItemCounts]
        );
        assert!(dirty_views(&[UpdatedModelsFlag::MyThirdDomainModel]).is_empty());
    }
}
