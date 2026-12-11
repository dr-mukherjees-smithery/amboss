//! An app that names one trait of an Amboss contract: the media library's
//! effects without its prompts – the capabilities take an implementation
//! of that trait alone.

pub mod lone_model_file;

pub mod domain {
    pub use super::lone_model_file as lone_model;
}

use amboss_generator::generate_core_api;
use serde::*;

#[generate_core_api(
    scan: ["tests/lone_model_file"],
    effects: ["amboss_capabilities::media_library::MediaLibraryEffects"],
)]
#[derive(Debug, Serialize, Deserialize)]
pub enum OneTraitApi {}

// Scenario: the app reads the gallery and asks the user nothing through
// the contract: its capabilities are the media library's implementation
// alone – no `MediaLibraryPrompts` to hand, mocked or not.
#[test]
fn an_app_naming_one_trait_of_a_contract_implements_that_trait_alone() {
    use amboss_capabilities::media_library::MockMediaLibrary;

    let capabilities = AppCapabilitiesImpl::new(MockMediaLibrary::default());
    drop(capabilities);
}
