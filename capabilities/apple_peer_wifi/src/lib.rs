//! The Apple peer-to-peer Wi-Fi capability (AWDL): the contract
//! ([`ApplePeerWifiEffects`], [`ApplePeerWifiConfig`],
//! [`ApplePeerWifiReceivedFile`], [`ApplePeerWifiError`]) and, with feature
//! `impl`, files sent from one iPhone to another without pairing
//! (`ApplePeerWifiCapability`) and a mock of one phone's radio
//! (`MockApplePeerWifi`).

mod contract;
pub use contract::*;

/// An [`ApplePeerWifiConfig`] checked while the app compiles: a type
/// Bonjour would refuse is a build error naming the rule it breaks, so an
/// app holds its configuration as a constant without an error path.
///
/// ```
/// const NEARBY: amboss_apple_peer_wifi::ApplePeerWifiConfig =
///     amboss_apple_peer_wifi::apple_peer_wifi_config!("_example._tcp");
/// ```
///
/// ```compile_fail
/// const NEARBY: amboss_apple_peer_wifi::ApplePeerWifiConfig =
///     amboss_apple_peer_wifi::apple_peer_wifi_config!("_example._udp");
/// ```
#[macro_export]
macro_rules! apple_peer_wifi_config {
    ($service_type:expr $(,)?) => {
        // Evaluated while compiling: the panic is the build error that
        // names the broken rule; nothing of it remains at run time.
        const {
            match $crate::ApplePeerWifiConfig::try_new($service_type) {
                Ok(config) => config,
                Err(error) => panic!("{}", error.reason()),
            }
        }
    };
}

#[cfg(all(feature = "impl", target_os = "ios"))]
mod apple;
#[cfg(feature = "impl")]
mod apple_peer_wifi;
#[cfg(feature = "impl")]
mod mock;
#[cfg(feature = "impl")]
pub use apple_peer_wifi::ApplePeerWifiCapability;
#[cfg(feature = "impl")]
pub use mock::{AddressedApplePeerWifiFile, MockApplePeerWifi};
