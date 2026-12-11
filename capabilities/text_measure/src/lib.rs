//! The text-measure capability: where a styled text's lines break at a
//! width, measured with the platform's own fonts and line breaking — what
//! an app's core needs to know how much text fits on a page the shell
//! draws. The contract ([`TextMeasureEffects`], [`MeasureRequest`],
//! [`FontSpec`], …) and, with feature `impl`, `TextMeasureCapability`
//! (TextKit on Apple platforms, `StaticLayout` on Android) and
//! `MockTextMeasure` (a fixed advance).

mod contract;
pub use contract::*;

#[cfg(all(feature = "impl", target_os = "android"))]
mod android;
#[cfg(all(feature = "impl", any(target_os = "ios", target_os = "macos")))]
mod apple;
#[cfg(feature = "impl")]
mod mock;
#[cfg(feature = "impl")]
mod text_measure;
#[cfg(all(feature = "impl", target_os = "android"))]
pub use android::init;
#[cfg(feature = "impl")]
pub use mock::{MOCK_ADVANCE_PT, MockTextMeasure};
#[cfg(feature = "impl")]
pub use text_measure::TextMeasureCapability;
