//! What a shell opens the transport's fixture with
//! (`#[amboss::shell_open]`): an app's open message.

use std::fmt;

/// What a shell opens the fixture with: where its state lies – the fixture
/// keeps it in memory and refuses the path `refused` – and the name it is
/// opened under, which its validating function checks.
#[amboss_generator::shell_open]
#[derive(Debug, Clone, PartialEq)]
pub struct Opening {
    pub db_path: String,
    pub name: Name,
}

/// A name of more than blanks: made by its constructor only.
#[amboss_generator::validated(by = try_new)]
#[derive(Debug, Clone, PartialEq)]
pub struct Name {
    text: String,
}

impl Name {
    pub fn try_new(text: String) -> Result<Self, BlankName> {
        if text.trim().is_empty() {
            Err(BlankName)
        } else {
            Ok(Self { text })
        }
    }
}

/// A name of nothing but blanks.
#[derive(Debug, Clone, PartialEq)]
pub struct BlankName;

impl fmt::Display for BlankName {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("a name holds more than blanks")
    }
}
