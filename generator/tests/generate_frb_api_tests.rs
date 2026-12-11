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

mod cqrs {
    use amboss_generator::generate_frb_api;
    use serde::{Deserialize, Serialize};
    use std::collections::HashMap;
    use thiserror::Error;

    #[generate_frb_api(
        types: [
            "tests/good_source_file/mod.rs",
            "tests/second_model_file/mod.rs" : crate::shell_api::domain::my_second_domain_model,
            "tests/third_model_file/mod.rs" : crate::shell_api::domain::my_third_domain_model,
            "tests/views_file/mod.rs",
            amboss_capabilities::secure_hardware,
        ],
        cqrs_module: crate::shell_api::cqrs,
        views: ["tests/views_file/mod.rs"],
    )]
    pub struct GeneratedCqrsRuntime(pub TestQueryRuntime);

    /// The runtime the generated queries are answered on: the fixture's
    /// models and capabilities.
    pub struct TestQueryRuntime(pub crate::MockRuntime);

    impl crate::runtime_api::ProcessQueryRuntime for TestQueryRuntime {
        type Capabilities =
            crate::AppCapabilitiesImpl<crate::MockAccountProvisioningEffects, crate::MockUiEffects>;

        fn app_state(&self) -> &crate::runtime_api::AppState {
            &self.0.app_state
        }

        fn capabilities(&self) -> &Self::Capabilities {
            &self.0.capabilities
        }
    }

    impl QueryBridge for GeneratedCqrsRuntime {
        type Runtime = TestQueryRuntime;

        fn process_query<R>(
            &self,
            _meta: QueryMeta,
            f: impl FnOnce(&Self::Runtime) -> Result<R, crate::runtime_api::ProcessingError>,
        ) -> Result<R, crate::runtime_api::ProcessingError> {
            f(&self.0)
        }
        fn on_query(&self, _meta: QueryMeta) {}
    }
}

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
pub struct MockAccountProvisioningEffects;

impl effect_crypto_file::AccountProvisioningEffects for MockAccountProvisioningEffects {
    fn get_or_create_async_key(
        &mut self,
        _tag: String,
    ) -> Result<PublicKey, effect_crypto_file::CryptoEffectsError> {
        Ok(PublicKey::try_new_from_slice(&ALICE_PK).expect("tag should be a valid PublicKey"))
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
pub struct MockUiEffects;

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
        Ok(false)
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
                MockUiEffects,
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
    use super::cqrs::{GeneratedCqrsRuntime, TestQueryRuntime};
    use super::{
        Effects, EventOutcome, Events, FollowUp, MockRuntime, MyGoodDomainModelCommand,
        MySecondDomainModelCommand, MyThirdDomainModelCommand, TestAppApi,
    };
    use futures::executor::block_on;

    #[test]
    #[should_panic(
        expected = "called `Result::unwrap()` on an `Err` value: MySecondDomainProcessingError(ItemDoesNotExist(42))"
    )]
    pub fn test_event_outcome_error_test() {
        let runtime = MockRuntime::init();

        let new_event = TestAppApi::Events(Events::MySecondDomainModelCommand(Box::new(
            MySecondDomainModelCommand::ReplaceItem(42, "Answer to?".to_string()),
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

    // Scenario: the shell asks through the generated bridge – the
    // function FRB exports for a model's query. It is answered on the
    // bridge's runtime, from the model as it stands: empty first, not
    // after a command appended a value.
    #[test]
    pub fn a_generated_query_is_answered_through_the_bridge() {
        let bridge = GeneratedCqrsRuntime(TestQueryRuntime(MockRuntime::init()));
        assert!(block_on(bridge.my_third_domain_model__is_empty()).unwrap());
        (bridge.0.0)
            .process(MyThirdDomainModelCommand::AppendValue(42))
            .unwrap();
        assert!(!block_on(bridge.my_third_domain_model__is_empty()).unwrap());
    }

    #[test]
    #[should_panic(
        expected = "called `Result::unwrap()` on an `Err` value: TraitNotImplemented { trait_name: \"Event\" }"
    )]
    pub fn test_processing_error_called_on_wrong_variant() {
        let runtime = MockRuntime::init();

        let _ = runtime.process(TestAppApi::NOP).unwrap();
    }
}
