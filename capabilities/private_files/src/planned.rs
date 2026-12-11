//! The failures a test plans for the private files – [`crate::FolderPrivateFiles`]'s
//! and [`crate::MockPrivateFiles`]'s alike: a replace or a read of one key
//! fails, once or until cleared.

use crate::PrivateFilesError;

/// Which call a planned failure hits.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Call {
    /// `replace` of the key.
    Replace,
    /// `read` of the key.
    Read,
}

/// A failure a test planned: the call it hits, the key, the error, and
/// whether it fails once or until cleared.
#[derive(Debug, Clone)]
struct PlannedFailure {
    call: Call,
    key: String,
    error: PrivateFilesError,
    once: bool,
}

/// The failures planned, in the order planned.
#[derive(Debug, Clone, Default)]
pub(crate) struct PlannedFailures(Vec<PlannedFailure>);

impl PlannedFailures {
    pub(crate) fn plan(&mut self, call: Call, key: String, error: PrivateFilesError, once: bool) {
        self.0.push(PlannedFailure {
            call,
            key,
            error,
            once,
        });
    }

    /// The failure planned for `call` of `key`, if any – the first planned;
    /// one planned once is used up.
    pub(crate) fn take(&mut self, call: Call, key: &str) -> Option<PrivateFilesError> {
        let index = self
            .0
            .iter()
            .position(|planned| planned.call == call && planned.key == key)?;
        let planned = self.0.get(index)?;
        if planned.once {
            Some(self.0.remove(index).error)
        } else {
            Some(planned.error.clone())
        }
    }

    pub(crate) fn clear(&mut self) {
        self.0.clear();
    }
}
