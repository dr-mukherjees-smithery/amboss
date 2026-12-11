use amboss::generate_core_api;
use serde::*;

#[generate_core_api()]
#[derive(Debug, Serialize, Deserialize)]
pub enum RefusedNamesApi {}
