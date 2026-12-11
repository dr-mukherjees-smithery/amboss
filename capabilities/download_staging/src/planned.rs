//! The failures a test plans for a staging – [`crate::FileDownloadStaging`]'s
//! and [`crate::MockDownloadStaging`]'s alike: a block's write or a staged
//! read of one key fails, once or until cleared, a key's blocks also only
//! after some of them landed.

use crate::DownloadStagingError;

/// Which call of the staging a planned failure hits.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Call {
    /// `write_block` of the key.
    Block,
    /// `read_staged` or `read_staged_with` of the key.
    Read,
}

/// A failure a test planned: the call it hits, the key, the error, how
/// many of the calls land before it, and whether it fails once or until
/// cleared.
#[derive(Debug, Clone)]
struct PlannedFailure {
    call: Call,
    key: String,
    error: DownloadStagingError,
    landing: usize,
    once: bool,
}

/// The failures planned, in the order planned.
#[derive(Debug, Clone, Default)]
pub(crate) struct PlannedFailures(Vec<PlannedFailure>);

impl PlannedFailures {
    pub(crate) fn plan(
        &mut self,
        call: Call,
        key: String,
        error: DownloadStagingError,
        once: bool,
    ) {
        self.0.push(PlannedFailure {
            call,
            key,
            error,
            landing: 0,
            once,
        });
    }

    /// As [`Self::plan`] until cleared, but the first `landing` calls land.
    pub(crate) fn plan_after(
        &mut self,
        call: Call,
        key: String,
        landing: usize,
        error: DownloadStagingError,
    ) {
        self.0.push(PlannedFailure {
            call,
            key,
            error,
            landing,
            once: false,
        });
    }

    /// The failure planned for `call` of `key`, if any – the first planned;
    /// one planned once is used up, one planned after some calls lets this
    /// call land while any of them is left.
    pub(crate) fn take(&mut self, call: Call, key: &str) -> Option<DownloadStagingError> {
        let index = self
            .0
            .iter()
            .position(|planned| planned.call == call && planned.key == key)?;
        let planned = self.0.get_mut(index)?;
        if planned.landing > 0 {
            planned.landing -= 1;
            None
        } else if planned.once {
            Some(self.0.remove(index).error)
        } else {
            Some(planned.error.clone())
        }
    }

    pub(crate) fn clear(&mut self) {
        self.0.clear();
    }
}
