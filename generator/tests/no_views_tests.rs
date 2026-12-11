//! An app with a model but no view yet: it builds, and what a shell is
//! told of stale views exists, empty.

pub mod lone_model_file;

pub mod domain {
    pub use super::lone_model_file as lone_model;
}

use amboss_generator::generate_core_api;
use serde::*;

#[generate_core_api(scan: ["tests/lone_model_file"])]
#[derive(Debug, Serialize, Deserialize)]
pub enum LoneAppApi {}

// Scenario: an app without views names no view kind, and no step makes
// any view stale.
#[test]
fn an_app_without_views_has_no_view_to_refresh() {
    use runtime_api::{UpdatedModelsFlag, ViewKind, dirty_views};

    assert!(ViewKind::ALL.is_empty());
    assert!(dirty_views(&[UpdatedModelsFlag::LoneModel]).is_empty());
}

// Scenario: an app without shell functions has the dispatcher all the
// same, so a bridge calls it whether the app has any: every kind is no
// function's, answered as malformed – the bytes are never read.
#[test]
fn an_app_without_shell_functions_answers_every_kind_as_no_functions() {
    use runtime_api::{ProcessingError, ShellFnKind, call_shell_fn, call_shell_fn_with};

    // A bridge's `call`, as it hands on to the dispatcher.
    fn call<T>(
        kind: u16,
        args: &[u8],
        take: impl FnOnce(&[u8]) -> T,
    ) -> Result<T, ProcessingError> {
        call_shell_fn_with(kind, args, take)
    }

    assert!(ShellFnKind::ALL.is_empty());
    assert_eq!(ShellFnKind::from_u16(0), None);
    for kind in [0, 1, u16::MAX] {
        assert!(matches!(
            call(kind, b"no arguments", <[u8]>::len),
            Err(ProcessingError::Malformed { reason })
                if reason == format!("no shell function is of the kind {kind}")
        ));
        assert!(matches!(
            call_shell_fn(kind, &[]),
            Err(ProcessingError::Malformed { .. })
        ));
    }
}
