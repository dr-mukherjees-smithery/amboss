//! A target without a store (macOS, Linux, …): every call answers that the
//! store is unavailable.

use std::collections::BTreeSet;

use crate::{Offer, ProductId, PurchaseOutcome, StoreError};

const REASON: &str = "the store is on iOS, Mac Catalyst and Android only";

fn unavailable<T>() -> Result<T, StoreError> {
    Err(StoreError::Unavailable(REASON.to_string()))
}

pub(crate) fn entitlements() -> Result<BTreeSet<ProductId>, StoreError> {
    unavailable()
}

pub(crate) fn offer(_product: ProductId) -> Result<Offer, StoreError> {
    unavailable()
}

pub(crate) fn purchase(_product: &ProductId) -> Result<PurchaseOutcome, StoreError> {
    unavailable()
}

pub(crate) fn restore() -> Result<BTreeSet<ProductId>, StoreError> {
    unavailable()
}
