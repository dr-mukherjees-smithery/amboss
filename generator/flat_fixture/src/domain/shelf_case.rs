//! The shelf's case: types whose values are never printed
//! (`#[amboss::withheld]`), of every shape that crosses – a newtype, one
//! over a table, a table, a struct of fixed-size fields, an enum, a union –
//! and what holds them, marked itself or not.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

/// A newtype: no type of the schema, its name the layers' only.
#[amboss::withheld]
#[derive(Clone, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
pub struct CaseKey(pub Vec<u8>);

/// A newtype over a table, which is not marked itself.
#[amboss::withheld]
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Motto(pub Words);

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Words {
    pub words: Vec<String>,
}

/// A table.
#[amboss::withheld]
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Loan {
    pub borrower: String,
    pub until: Option<u64>,
    pub key: CaseKey,
}

/// A struct of the schema: fixed-size fields only.
#[amboss::withheld]
#[derive(Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct Combination {
    pub left: u16,
    pub right: u16,
}

/// An enum: which one it is, is its value.
#[amboss::withheld]
#[derive(Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
pub enum Shade {
    Dark,
    Light,
}

/// A union: which member it is, is a value too.
#[amboss::withheld]
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum Access {
    Open,
    Key(CaseKey),
    Word { word: String },
}

/// A union that is not marked: its members' values print, the withheld ones
/// among them withheld.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum CaseState {
    Shut,
    Unlocked(CaseKey),
    Lent { loan: Loan, shade: Shade },
}

/// A struct of the schema holding a withheld one, not marked itself.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct Hinge {
    pub combination: Combination,
    pub turns: u32,
}

/// The case: a withheld value in every place one may be held.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Case {
    pub label: String,
    pub state: CaseState,
    pub states: Vec<CaseState>,
    pub key: CaseKey,
    pub keys: Vec<CaseKey>,
    pub spare: Option<CaseKey>,
    pub by_shelf: BTreeMap<u32, CaseKey>,
    pub pair: (u32, CaseKey),
    pub motto: Motto,
    pub loan: Loan,
    pub loans: Vec<Loan>,
    pub last_loan: Option<Loan>,
    pub hinge: Hinge,
    pub combination: Combination,
    pub combinations: Vec<Combination>,
    pub shade: Shade,
    pub shades: Vec<Shade>,
    pub access: Access,
    pub accesses: Vec<Option<Access>>,
}
