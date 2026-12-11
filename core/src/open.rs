//! Why an open failed: the reason a failed open's answer gives a shell
//! ([`OpenFailure`]), and the failure that carries it beside the error
//! that says so ([`OpenFailed`]).

/// Why an open failed, as the open's answer tells a shell
/// (`OpenOutcome_Failed.reason`, a fieldless enum of the schema that every
/// typed layer reads): what its start-failed screen tells the user and
/// offers. The error and its display text cross beside it, for "copy and
/// report". The words are the app's – its catalog –, and so is which
/// actions it offers: opening again, setting the state aside, reporting.
/// Whether opening again may work is the reason's
/// ([`Self::may_open_again`]), not a shell's guess.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum OpenFailure {
    /// The device's storage is full. Opening again works once there is
    /// space.
    StorageFull,
    /// The state may not be reached now: no permission, a read-only store,
    /// the file locked or busy, a path that cannot be opened. Opening again
    /// may work once the device is unlocked, the other user of the file has
    /// let go or the permission is given.
    NoAccess,
    /// The state is there and does not load: a damaged file, a file that is
    /// no database, migrations or values this build cannot read. Opening
    /// again fails the same way; setting the state aside lets the app start
    /// empty.
    Unreadable,
    /// The state was migrated by a newer build of the app. Opening again
    /// fails until the app is updated; setting the state aside loses what
    /// the newer build kept, for this build.
    NewerVersion,
    /// The shell's open was refused – its open message unreadable or a
    /// value in it refused, a view named at the open that cannot be pulled:
    /// a bug of the shell. Opening again with the same bytes fails the same
    /// way.
    ShellMistake,
    /// The open panicked: a bug, the text the panic's.
    Panicked,
    /// A failure Amboss names no cause for: the text says what. Opening
    /// again may work.
    Other,
}

impl OpenFailure {
    /// Whether opening again may work with the state where it lies: the
    /// failure is of what surrounds the state – the storage, the access –
    /// or of a cause not known. Not for a state that does not load, one of
    /// a newer build, a shell's mistake or a panic: those fail the same way
    /// again.
    pub const fn may_open_again(self) -> bool {
        match self {
            Self::StorageFull | Self::NoAccess | Self::Other => true,
            Self::Unreadable | Self::NewerVersion | Self::ShellMistake | Self::Panicked => false,
        }
    }

    /// The reason's name, as the schema and every typed layer spell it:
    /// what a failed open's error text names (`ProcessingError::NotOpened`).
    pub const fn name(self) -> &'static str {
        match self {
            Self::StorageFull => "StorageFull",
            Self::NoAccess => "NoAccess",
            Self::Unreadable => "Unreadable",
            Self::NewerVersion => "NewerVersion",
            Self::ShellMistake => "ShellMistake",
            Self::Panicked => "Panicked",
            Self::Other => "Other",
        }
    }
}

/// An open that failed: why, and the error that says so – the app's
/// `ProcessingError`, whose display text the answer carries.
#[derive(Debug)]
pub struct OpenFailed<E> {
    pub reason: OpenFailure,
    pub error: E,
}

impl<E> OpenFailed<E> {
    /// The shell's open refused with `error` ([`OpenFailure::ShellMistake`]):
    /// an open message the app could not read or refused, a view named at
    /// the open it could not pull.
    pub fn shell_mistake(error: E) -> Self {
        Self {
            reason: OpenFailure::ShellMistake,
            error,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::OpenFailure;

    // Scenario: a start-failed screen asks whether opening again may work.
    // A full storage, no access and an unknown cause may pass; a state
    // that does not load, one of a newer build, a shell's mistake and a
    // panic fail the same way again.
    #[test]
    fn a_reason_says_whether_opening_again_may_work() {
        let again = [
            OpenFailure::StorageFull,
            OpenFailure::NoAccess,
            OpenFailure::Other,
        ];
        let not_again = [
            OpenFailure::Unreadable,
            OpenFailure::NewerVersion,
            OpenFailure::ShellMistake,
            OpenFailure::Panicked,
        ];
        assert!(again.iter().all(|reason| reason.may_open_again()));
        assert!(!not_again.iter().any(|reason| reason.may_open_again()));
    }
}
