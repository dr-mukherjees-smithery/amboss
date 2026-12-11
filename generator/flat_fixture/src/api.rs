//! The generated API: nothing is written by hand here but the call.

use amboss::generate_core_api;

#[generate_core_api(
    effects: ["amboss_capabilities::clock", "src/cover_store.rs"],
)]
#[derive(Debug, Serialize, Deserialize)]
pub enum FlatFixtureApi {}
