use std::fmt;
use thiserror::Error;

/// The id an app is published under: Apple's bundle identifier and
/// Android's application id, e.g. `app.example`. Both stores lock it at the
/// first release. Amboss derives the names of the app's stored data and its
/// key-derivation labels from it, so a changed id after a release means a
/// migration of both.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct AppId(&'static str);

#[derive(Debug, Error, Clone, Copy, PartialEq, Eq)]
pub enum AppIdError {
    #[error("the app id is empty")]
    Empty,
    #[error("the app id needs at least two dot-separated segments, e.g. `app.example`")]
    OneSegment,
    #[error("a segment of the app id is empty: two dots in a row, or a dot at either end")]
    EmptySegment,
    #[error("a segment of the app id starts with a digit")]
    StartsWithDigit,
    #[error("the app id holds a character other than `a`-`z`, `0`-`9` and `.`")]
    InvalidCharacter,
}

#[derive(Clone, Copy)]
enum Position {
    SegmentStart,
    InSegment,
}

impl AppId {
    /// Two or more dot-separated segments of `[a-z][a-z0-9]*` — what both
    /// stores accept (Android refuses `-`, Apple refuses `_`), in one
    /// spelling. A `const fn`, so an app's id can be checked while it
    /// compiles.
    pub const fn try_new(id: &'static str) -> Result<Self, AppIdError> {
        match Self::validate(id) {
            Ok(()) => Ok(Self(id)),
            Err(error) => Err(error),
        }
    }

    /// Checks a spelling without making an [`AppId`] — for a value that is
    /// not `'static`, e.g. one read from a file.
    pub const fn validate(id: &str) -> Result<(), AppIdError> {
        if id.is_empty() {
            return Err(AppIdError::Empty);
        }
        check(id.as_bytes(), Position::SegmentStart, 0)
    }

    pub const fn as_str(&self) -> &'static str {
        self.0
    }
}

const fn check(rest: &[u8], position: Position, dots: usize) -> Result<(), AppIdError> {
    match (rest, position) {
        ([], Position::SegmentStart) | ([b'.', ..], Position::SegmentStart) => {
            Err(AppIdError::EmptySegment)
        }
        ([], Position::InSegment) if dots == 0 => Err(AppIdError::OneSegment),
        ([], Position::InSegment) => Ok(()),
        ([b'.', tail @ ..], Position::InSegment) => check(tail, Position::SegmentStart, dots + 1),
        ([b'0'..=b'9', ..], Position::SegmentStart) => Err(AppIdError::StartsWithDigit),
        ([b'a'..=b'z' | b'0'..=b'9', tail @ ..], _) => check(tail, Position::InSegment, dots),
        _ => Err(AppIdError::InvalidCharacter),
    }
}

impl fmt::Display for AppId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.0)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    // Scenario: a store id as both platforms write it is an app id; it
    // reads back as given.
    #[test]
    fn a_reverse_domain_id_is_accepted() {
        assert_eq!(
            AppId::try_new("app.example").map(|id| id.as_str()),
            Ok("app.example")
        );
        assert_eq!(
            AppId::try_new("app.todo").map(|id| id.to_string()),
            Ok("app.todo".to_string())
        );
        assert!(AppId::try_new("ch.smithery.amboss2").is_ok());
    }

    // Scenario: every spelling one of the two stores refuses, or that has
    // a second spelling, is refused with its reason.
    #[test]
    fn what_a_store_refuses_is_refused() {
        assert_eq!(AppId::try_new(""), Err(AppIdError::Empty));
        assert_eq!(AppId::try_new("example"), Err(AppIdError::OneSegment));
        assert_eq!(
            AppId::try_new("app..example"),
            Err(AppIdError::EmptySegment)
        );
        assert_eq!(
            AppId::try_new("app.example."),
            Err(AppIdError::EmptySegment)
        );
        assert_eq!(
            AppId::try_new(".app.example"),
            Err(AppIdError::EmptySegment)
        );
        assert_eq!(
            AppId::try_new("app.1example"),
            Err(AppIdError::StartsWithDigit)
        );
        assert_eq!(
            AppId::try_new("App.Example"),
            Err(AppIdError::InvalidCharacter)
        );
        assert_eq!(
            AppId::try_new("app.exam-ple"),
            Err(AppIdError::InvalidCharacter)
        );
        assert_eq!(
            AppId::try_new("app.exam_ple"),
            Err(AppIdError::InvalidCharacter)
        );
    }

    // Scenario: an app id is checked while the app compiles — a const item
    // can hold it.
    #[test]
    fn an_app_id_is_a_compile_time_constant() {
        const ID: AppId = match AppId::try_new("app.example") {
            Ok(id) => id,
            Err(_) => panic!("app.example is an app id"),
        };
        assert_eq!(ID.as_str(), "app.example");
    }
}
