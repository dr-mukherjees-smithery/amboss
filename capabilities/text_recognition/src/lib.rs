//! The text-recognition capability: handwriting read as text from its
//! strokes. The contract ([`TextRecognitionEffects`], [`HandwrittenStroke`],
//! [`RecognizedLine`], [`TextRecognitionError`]) and, with feature `impl`,
//! `TextRecognitionCapability` — the platform's recognizer, chosen by the
//! target: Vision on Apple platforms (the strokes drawn dark on white),
//! ML Kit Digital Ink on Android (the strokes themselves) — and
//! `MockTextRecognition`.

mod contract;
pub use contract::*;

#[cfg(all(feature = "impl", target_os = "android"))]
mod android;
#[cfg(all(feature = "impl", any(target_os = "ios", target_os = "macos")))]
mod apple;
#[cfg(feature = "impl")]
mod mock;
#[cfg(feature = "impl")]
mod text_recognition;
#[cfg(all(feature = "impl", target_os = "android"))]
pub use android::init;
#[cfg(feature = "impl")]
pub use mock::MockTextRecognition;
#[cfg(feature = "impl")]
pub use text_recognition::TextRecognitionCapability;
