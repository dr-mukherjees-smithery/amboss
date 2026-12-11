//! What a shell opens the fixture with (`#[amboss::shell_open]`).

use crate::domain::shelf_model::{Kind, Title};

/// What a shell opens the fixture with: where its state lies, the first
/// shelf's title – which its validating function checks, as a command's –
/// and a kind the shell may leave out.
#[amboss::shell_open]
#[derive(Debug, Clone, PartialEq)]
pub struct Opening {
    pub path: String,
    pub first_title: Title,
    pub kind: Option<Kind>,
}
