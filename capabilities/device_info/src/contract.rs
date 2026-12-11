use amboss_generator::effect;
use thiserror::Error;

#[derive(Debug, Error, Clone, PartialEq, Eq)]
pub enum DeviceInfoError {
    #[error("device info unavailable: {0}")]
    Unavailable(String),
}

/// What the device the app runs on tells about itself. A field the
/// platform does not tell is `"unknown"`, so a log line or a name built from
/// it is always complete.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DeviceInfo {
    /// The name the user gave the device: `UIDevice.name` on iOS (the
    /// model's name from iOS 16 on, without the entitlement), the host's
    /// name on macOS, `Settings.Global.DEVICE_NAME` on Android (API 25+,
    /// else the model).
    pub name: String,
    /// The app's version and build, `version (build)`.
    pub app_version: String,
    /// The OS and its release, e.g. `iOS 26.1`, `Android 16 (SDK 36)`.
    pub os: String,
    /// The model the device claims — no evidence (a clone may claim any).
    pub model: String,
    /// The hardware name.
    pub hardware: String,
    /// The chip's platform string (an Android SoC, an iPhone's machine
    /// identifier).
    pub platform: String,
}

/// Every answer is a fast SDK or system lookup: `inline`, so a command may
/// take this effect as an argument and call it under its lock.
pub trait DeviceInfoEffects {
    /// This device's [`DeviceInfo`].
    #[effect(inline)]
    fn device_info(&self) -> Result<DeviceInfo, DeviceInfoError>;
}
