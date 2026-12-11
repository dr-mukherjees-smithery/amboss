//! The Wi-Fi Aware capability: one file from one phone to another over the
//! Wi-Fi Aware standard (NAN), across iOS 26 and Android. The contract
//! ([`WifiAwareEffects`], [`WifiAwareReceivedFile`], [`WifiAwareError`])
//! and what peers must agree on ([`WifiAwareConfig`]); with feature
//! `impl`, the device's wire (`WifiAwareCapability`) and a mock radio
//! with directional queues (`MockWifiAware`).

mod contract;
pub use contract::*;

/// A [`WifiAwareConfig`] checked while the app compiles: values a platform
/// would refuse are a build error naming the rule they break, so an app
/// holds its configuration as a constant without an error path.
///
/// ```
/// const NEARBY: amboss_wifi_aware::WifiAwareConfig =
///     amboss_wifi_aware::wifi_aware_config!("_example-aware._tcp", "example-ndp-v1");
/// ```
///
/// ```compile_fail
/// const NEARBY: amboss_wifi_aware::WifiAwareConfig =
///     amboss_wifi_aware::wifi_aware_config!("_example-aware._tcp", "short");
/// ```
#[macro_export]
macro_rules! wifi_aware_config {
    ($service_name:expr, $passphrase:expr $(,)?) => {
        // Evaluated while compiling: the panic is the build error that
        // names the broken rule; nothing of it remains at run time.
        const {
            match $crate::WifiAwareConfig::try_new($service_name, $passphrase) {
                Ok(config) => config,
                Err(error) => panic!("{}", error.reason()),
            }
        }
    };
}

#[cfg(all(feature = "impl", target_os = "android"))]
mod android;
#[cfg(all(feature = "impl", target_os = "ios", not(target_abi = "macabi")))]
mod apple;
#[cfg(feature = "impl")]
mod mock;
#[cfg(feature = "impl")]
mod wifi_aware;
#[cfg(all(feature = "impl", target_os = "android"))]
pub use android::init;
#[cfg(feature = "impl")]
pub use mock::{AddressedWifiAwareFile, MockWifiAware};
#[cfg(feature = "impl")]
pub use wifi_aware::WifiAwareCapability;
