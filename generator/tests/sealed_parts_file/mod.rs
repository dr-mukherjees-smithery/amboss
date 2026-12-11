use std::collections::HashSet;

use serde::{Deserialize, Serialize};

// The types the sealed library stores, in a module of their own: their
// fields are private, the generated SQL code reads and builds them
// through what `validated` hands out for a type a model stores.

/// A label, a newtype whose text is its own.
#[amboss_generator::validated]
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Label(String);

impl Label {
    pub fn new(text: &str) -> Self {
        Self(text.to_string())
    }

    pub fn text(&self) -> &str {
        &self.0
    }
}

/// A shelf: its label, the titles on it, how many of them are lent (not
/// of the key's type, which the shape takes for the key).
#[amboss_generator::validated]
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Shelf {
    label: Label,
    titles: HashSet<String>,
    lent: u16,
}

impl Shelf {
    pub fn new(label: Label) -> Self {
        Self {
            label,
            titles: HashSet::new(),
            lent: 0,
        }
    }

    pub fn shelve(&mut self, title: &str) {
        self.titles.insert(title.to_string());
    }

    pub fn lend(&mut self) {
        self.lent += 1;
    }

    pub fn label(&self) -> &Label {
        &self.label
    }

    pub fn titles(&self) -> usize {
        self.titles.len()
    }

    pub fn lent(&self) -> u16 {
        self.lent
    }
}
