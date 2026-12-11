//! How the store's answers cross from Swift (`swift/Store.swift`): a set of
//! product ids as UTF-8 text, one per line; a purchase's outcome as one
//! byte.

use std::collections::BTreeSet;

use crate::{ProductId, PurchaseOutcome, StoreError};

const PURCHASED: u8 = 0;
const PENDING: u8 = 1;
const CANCELLED: u8 = 2;

/// The product ids of an answer. A line that is no [`ProductId`] is a
/// product the app cannot name (registered in the store without a dot), so
/// it is left out.
pub(crate) fn products(bytes: &[u8]) -> BTreeSet<ProductId> {
    String::from_utf8_lossy(bytes)
        .lines()
        .filter_map(|line| ProductId::try_new(line).ok())
        .collect()
}

/// The outcome a purchase answered.
pub(crate) fn outcome(bytes: &[u8]) -> Result<PurchaseOutcome, StoreError> {
    match bytes {
        [PURCHASED] => Ok(PurchaseOutcome::Purchased),
        [PENDING] => Ok(PurchaseOutcome::Pending),
        [CANCELLED] => Ok(PurchaseOutcome::Cancelled),
        other => Err(StoreError::Failed(format!(
            "the store answered the unknown purchase outcome {other:?}"
        ))),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn id(text: &str) -> ProductId {
        ProductId::try_new(text).expect("a product id")
    }

    // Scenario: Swift answers the owned products one per line; an empty
    // answer owns nothing, a product id the app cannot name is left out.
    #[test]
    fn the_owned_products_are_read_line_by_line() {
        assert_eq!(products(b""), BTreeSet::new());
        assert_eq!(
            products(b"app.example.unlocked\napp.example.tip\nlegacy"),
            BTreeSet::from([id("app.example.unlocked"), id("app.example.tip")])
        );
    }

    // Scenario: each outcome byte Swift writes reads as its outcome; any
    // other answer is a failure, not a guess.
    #[test]
    fn each_outcome_byte_reads_as_its_outcome() {
        assert_eq!(outcome(&[0]), Ok(PurchaseOutcome::Purchased));
        assert_eq!(outcome(&[1]), Ok(PurchaseOutcome::Pending));
        assert_eq!(outcome(&[2]), Ok(PurchaseOutcome::Cancelled));
        assert!(matches!(outcome(&[3]), Err(StoreError::Failed(_))));
        assert!(matches!(outcome(&[]), Err(StoreError::Failed(_))));
        assert!(matches!(outcome(&[0, 0]), Err(StoreError::Failed(_))));
    }
}
