//! A fixture app over every contract the generator carries, built with the
//! implementations on, as an app's shell builds it.

pub mod good_source_file;

pub mod domain {
    pub use super::good_source_file as my_good_domain_model;
}

use amboss_generator::generate_core_api;
use serde::*;

#[generate_core_api(
    scan: [
        "tests/good_source_file",
        "amboss_capabilities::secret_store",
    ],
    effects: [
        "amboss_capabilities::clock",
        "amboss_capabilities::crypto",
        "amboss_capabilities::device_info",
        "amboss_capabilities::download_staging",
        "amboss_capabilities::persistence",
        "amboss_capabilities::private_files",
        "amboss_capabilities::random",
        "amboss_capabilities::secure_hardware",
        "amboss_capabilities::media_library",
        "amboss_capabilities::hotspot",
        "amboss_capabilities::wifi_aware",
        "amboss_capabilities::apple_peer_wifi",
        "amboss_capabilities::store",
        "amboss_capabilities::background_wake",
    ],
)]
#[derive(Debug, Serialize, Deserialize)]
pub enum BundledContractsApi {}

// Scenario: an app names every contract Amboss carries — the effects and
// the contracts whose types they speak — and its shell turns the
// implementations on: the generated glob imports
// (`use amboss_capabilities::<capability>::*`) do not clash, so the API
// compiles.
#[test]
fn every_bundled_contract_generates_with_the_implementations_on() {
    assert_eq!(APP_ID.as_str(), "ch.smithery.amboss.fixture");
}
