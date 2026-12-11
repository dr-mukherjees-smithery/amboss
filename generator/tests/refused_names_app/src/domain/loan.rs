use serde::{Deserialize, Serialize};

/// What a shelf lends.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Loan {
    pub title: String,
    /// flatc's Dart has a `reader` of its own.
    pub reader: String,
    pub state: LoanState,
    /// flatc's Swift does not escape the keyword.
    pub r#as: u32,
    pub copies: Vec<String>,
    /// flatc has one of its own, of the list above.
    pub copies_length: u32,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub enum LoanState {
    Open,
    /// Every enum of Dart has one.
    index,
    /// A modifier of Kotlin.
    data,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct due(pub u32);
