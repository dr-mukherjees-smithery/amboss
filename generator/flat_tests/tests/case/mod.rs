//! The fixture's case (`domain::shelf_case`) – a withheld value in every
//! place one may be held –, and what no layer may print of it.

use std::collections::BTreeMap;

use amboss_flat_fixture::domain::shelf_case::{
    Access, Case, CaseKey, CaseState, Combination, Hinge, Loan, Motto, Shade, Words,
};

/// What none of the case's prints holds, in lower case: the bytes of its
/// keys – as Kotlin's signed bytes too –, its words, its loans' borrowers and
/// years, its combinations, the names of the withheld enums' cases.
pub const SECRETS: [&str; 16] = [
    "171",
    "205",
    "239",
    "-85",
    "-51",
    "-17",
    "sesame",
    "swordfish",
    "ada",
    "1815",
    "4711",
    "8128",
    "dark",
    "light",
    "word",
    "open",
];

/// The print holds none of the case's secrets, whatever its case.
pub fn assert_withheld(printed: &str) {
    let lower = printed.to_lowercase();
    for secret in SECRETS {
        assert!(!lower.contains(secret), "`{secret}` is printed: {printed}");
    }
}

pub fn key() -> CaseKey {
    CaseKey(vec![171, 205, 239])
}

fn loan() -> Loan {
    Loan {
        borrower: "Ada Lovelace".to_string(),
        until: Some(1815),
        key: key(),
    }
}

fn combination() -> Combination {
    Combination {
        left: 4711,
        right: 8128,
    }
}

/// The case, as the core holds it.
pub fn case() -> Case {
    let lent = CaseState::Lent {
        loan: loan(),
        shade: Shade::Dark,
    };
    let word = Access::Word {
        word: "swordfish".to_string(),
    };
    Case {
        label: "east wall".to_string(),
        state: CaseState::Unlocked(key()),
        states: vec![CaseState::Shut, CaseState::Unlocked(key()), lent],
        key: key(),
        keys: vec![key(), key()],
        spare: Some(key()),
        by_shelf: BTreeMap::from([(1, key())]),
        pair: (2, key()),
        motto: Motto(Words {
            words: vec!["sesame".to_string()],
        }),
        loan: loan(),
        loans: vec![loan()],
        last_loan: Some(loan()),
        hinge: Hinge {
            combination: combination(),
            turns: 3,
        },
        combination: combination(),
        combinations: vec![combination()],
        shade: Shade::Dark,
        shades: vec![Shade::Light, Shade::Dark],
        access: word.clone(),
        accesses: vec![
            Some(word),
            None,
            Some(Access::Open),
            Some(Access::Key(key())),
        ],
    }
}
