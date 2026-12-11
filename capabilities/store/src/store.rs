//! The platform's store behind the contract, chosen by the target: StoreKit
//! 2 on iOS and Mac Catalyst ([`crate::apple`]), Google Play Billing on
//! Android ([`crate::android`]); on macOS and elsewhere none
//! ([`crate::unavailable`]).

use std::collections::BTreeSet;

#[cfg(target_os = "android")]
use crate::android as platform;
#[cfg(target_os = "ios")]
use crate::apple as platform;
#[cfg(not(any(target_os = "ios", target_os = "android")))]
use crate::unavailable as platform;
use crate::{Offer, ProductId, PurchaseOutcome, StoreEffects, StoreError};

/// The platform's store: on iOS and Mac Catalyst StoreKit 2 — the entitlements
/// from `Transaction.currentEntitlements`, a purchase confirmed in the
/// scene the user sees, a restore through `AppStore.sync()`, and the watch
/// over `Transaction.updates` (started by the first call) reported as
/// [`crate::StoreEvent::EntitlementsChanged`]. On Android Google Play
/// Billing — the purchases from `queryPurchasesAsync`, each checked against
/// the app's licence key (the manifest meta-data
/// `<application id>.store.PLAY_LICENCE_KEY`; none set, every call is
/// [`StoreError::Unavailable`]) and acknowledged, a purchase over the
/// activity on screen, a restore that asks Play again, and Play's purchases
/// listener reported as the same platform event. Elsewhere every call is
/// [`StoreError::Unavailable`]. Every call blocks its thread until the store
/// answered; one on the main thread fails at once.
#[derive(Debug, Default, Clone, Copy)]
pub struct StoreCapability;

impl StoreEffects for StoreCapability {
    fn entitlements(&self) -> Result<BTreeSet<ProductId>, StoreError> {
        platform::entitlements()
    }

    fn offer(&self, product: ProductId) -> Result<Offer, StoreError> {
        platform::offer(product)
    }

    fn purchase(&self, product: ProductId) -> Result<PurchaseOutcome, StoreError> {
        platform::purchase(&product)
    }

    fn restore(&self) -> Result<BTreeSet<ProductId>, StoreError> {
        platform::restore()
    }
}

#[cfg(all(test, not(any(target_os = "ios", target_os = "android"))))]
mod tests {
    use super::*;

    // Scenario: on a platform without a store, every call says so — an app
    // shows the purchase as unavailable instead of failing.
    #[test]
    fn without_a_store_every_call_is_unavailable() {
        let product = ProductId::try_new("app.example.unlocked").expect("a product id");
        let unavailable = |result: Result<(), StoreError>| {
            assert!(
                matches!(result, Err(StoreError::Unavailable(_))),
                "{result:?}"
            );
        };
        unavailable(StoreCapability.entitlements().map(|_| ()));
        unavailable(StoreCapability.offer(product.clone()).map(|_| ()));
        unavailable(StoreCapability.purchase(product).map(|_| ()));
        unavailable(StoreCapability.restore().map(|_| ()));
    }
}
