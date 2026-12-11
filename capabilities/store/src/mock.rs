//! A store in memory for command-line tools and tests: what the user owns,
//! the prices it offers, and the answers a scenario scripts — the next
//! purchases' outcomes, what a restore brings back, a failure. A scenario
//! plays the world outside the app: [`MockStore::grant`] completes a
//! pending purchase (or one on another device) and [`MockStore::revoke`]
//! refunds one, each reported as the store would.

use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::sync::{Arc, Mutex, PoisonError};

use crate::{Offer, ProductId, PurchaseOutcome, StoreEffects, StoreError, StoreEvent};

/// Where a mock reports its platform events: the process registry by default, a
/// closure of the test's own when it must not touch that registry.
pub type EventReporter = Arc<dyn Fn(StoreEvent) + Send + Sync>;

#[derive(Default)]
struct Store {
    owned: BTreeSet<ProductId>,
    prices: BTreeMap<ProductId, String>,
    /// The next purchases' answers, one each; none left buys.
    next_purchases: VecDeque<Result<PurchaseOutcome, StoreError>>,
    /// What the account holds that this device does not know yet: a restore
    /// brings it back.
    restorable: BTreeSet<ProductId>,
    /// Every call fails with it while set.
    failure: Option<StoreError>,
    entitlement_reads: usize,
    offers_asked: Vec<ProductId>,
    purchases: Vec<ProductId>,
    restores: usize,
}

impl Store {
    fn failing(&self) -> Result<(), StoreError> {
        self.failure.clone().map_or(Ok(()), Err)
    }
}

pub struct MockStore {
    store: Mutex<Store>,
    report: EventReporter,
}

impl Default for MockStore {
    fn default() -> Self {
        Self::reporting_to(Arc::new(crate::platform_events::report))
    }
}

impl std::fmt::Debug for MockStore {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str("MockStore")
    }
}

impl MockStore {
    /// A mock whose platform events go to `report` instead of the process
    /// registry.
    pub fn reporting_to(report: EventReporter) -> Self {
        Self {
            store: Mutex::new(Store::default()),
            report,
        }
    }

    fn with_store<T>(&self, use_store: impl FnOnce(&mut Store) -> T) -> T {
        use_store(&mut self.store.lock().unwrap_or_else(PoisonError::into_inner))
    }

    /// The user owns `products` (and nothing else) from the start, unreported.
    pub fn set_owned(&self, products: BTreeSet<ProductId>) {
        self.with_store(|store| store.owned = products);
    }

    /// The store offers `product` at `display_price`; a product without a
    /// price is not offered.
    pub fn set_price(&self, product: ProductId, display_price: impl Into<String>) {
        self.with_store(|store| {
            store.prices.insert(product, display_price.into());
        });
    }

    /// The next purchase answers `outcome` (queued: each purchase takes one;
    /// with none queued a purchase buys). `Purchased` makes the product
    /// owned; `Pending` and `Cancelled` leave it as it is.
    pub fn will_purchase(&self, outcome: Result<PurchaseOutcome, StoreError>) {
        self.with_store(|store| store.next_purchases.push_back(outcome));
    }

    /// The user's account holds `products` that this device does not know
    /// of: a restore makes them owned.
    pub fn set_restorable(&self, products: BTreeSet<ProductId>) {
        self.with_store(|store| store.restorable = products);
    }

    /// Every call fails with `failure` from now on; `None` ends it.
    pub fn set_failure(&self, failure: Option<StoreError>) {
        self.with_store(|store| store.failure = failure);
    }

    /// The store grants `product` outside a call — a pending purchase
    /// completed, a purchase on another device — and reports it.
    pub fn grant(&self, product: ProductId) {
        self.with_store(|store| store.owned.insert(product));
        self.report_entitlements_changed();
    }

    /// The store takes `product` back — a refund — and reports it.
    pub fn revoke(&self, product: &ProductId) {
        self.with_store(|store| store.owned.remove(product));
        self.report_entitlements_changed();
    }

    /// Reports [`StoreEvent::EntitlementsChanged`], as the store's
    /// watcher would.
    pub fn report_entitlements_changed(&self) {
        (self.report)(StoreEvent::EntitlementsChanged);
    }

    /// What the user owns now, for a scenario's assert.
    pub fn owned(&self) -> BTreeSet<ProductId> {
        self.with_store(|store| store.owned.clone())
    }

    /// How often the entitlements were asked.
    pub fn entitlement_reads(&self) -> usize {
        self.with_store(|store| store.entitlement_reads)
    }

    /// The products whose offer was asked, in order.
    pub fn offers_asked(&self) -> Vec<ProductId> {
        self.with_store(|store| store.offers_asked.clone())
    }

    /// The products a purchase was asked for, in order.
    pub fn purchases(&self) -> Vec<ProductId> {
        self.with_store(|store| store.purchases.clone())
    }

    /// How often a restore was asked.
    pub fn restores(&self) -> usize {
        self.with_store(|store| store.restores)
    }
}

impl StoreEffects for MockStore {
    fn entitlements(&self) -> Result<BTreeSet<ProductId>, StoreError> {
        self.with_store(|store| {
            store.entitlement_reads += 1;
            store.failing()?;
            Ok(store.owned.clone())
        })
    }

    fn offer(&self, product: ProductId) -> Result<Offer, StoreError> {
        self.with_store(|store| {
            store.offers_asked.push(product.clone());
            store.failing()?;
            let display_price = store.prices.get(&product).cloned().ok_or_else(|| {
                StoreError::Unavailable(format!("the store does not offer {product}"))
            })?;
            Ok(Offer {
                product,
                display_price,
            })
        })
    }

    fn purchase(&self, product: ProductId) -> Result<PurchaseOutcome, StoreError> {
        self.with_store(|store| {
            store.purchases.push(product.clone());
            store.failing()?;
            let outcome = store
                .next_purchases
                .pop_front()
                .unwrap_or(Ok(PurchaseOutcome::Purchased))?;
            if outcome == PurchaseOutcome::Purchased {
                store.owned.insert(product);
            }
            Ok(outcome)
        })
    }

    fn restore(&self) -> Result<BTreeSet<ProductId>, StoreError> {
        self.with_store(|store| {
            store.restores += 1;
            store.failing()?;
            let restored = std::mem::take(&mut store.restorable);
            store.owned.extend(restored);
            Ok(store.owned.clone())
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn unlocked() -> ProductId {
        ProductId::try_new("app.example.unlocked").expect("a product id")
    }

    fn collecting() -> (Arc<Mutex<Vec<StoreEvent>>>, MockStore) {
        let events = Arc::new(Mutex::new(Vec::new()));
        let into = Arc::clone(&events);
        let mock = MockStore::reporting_to(Arc::new(move |event| {
            into.lock().expect("not poisoned").push(event)
        }));
        (events, mock)
    }

    // Scenario: a fresh store owns nothing and offers nothing; a scripted
    // price is offered for its product, and each ask is recorded.
    #[test]
    fn a_product_is_offered_at_its_scripted_price_only() {
        let mock = MockStore::default();
        assert_eq!(mock.entitlements(), Ok(BTreeSet::new()));
        assert!(matches!(
            mock.offer(unlocked()),
            Err(StoreError::Unavailable(_))
        ));
        mock.set_price(unlocked(), "CHF 4.99");
        assert_eq!(
            mock.offer(unlocked()),
            Ok(Offer {
                product: unlocked(),
                display_price: "CHF 4.99".to_string()
            })
        );
        assert_eq!(mock.offers_asked(), vec![unlocked(), unlocked()]);
        assert_eq!(mock.entitlement_reads(), 1);
    }

    // Scenario: the user buys; with nothing scripted the purchase goes
    // through and the product is owned. A scripted pending purchase and a
    // cancelled one leave it unowned; every purchase is recorded.
    #[test]
    fn a_purchase_answers_its_scripted_outcome_and_owns_only_when_bought() {
        let mock = MockStore::default();
        mock.will_purchase(Ok(PurchaseOutcome::Cancelled));
        mock.will_purchase(Ok(PurchaseOutcome::Pending));
        assert_eq!(mock.purchase(unlocked()), Ok(PurchaseOutcome::Cancelled));
        assert_eq!(mock.purchase(unlocked()), Ok(PurchaseOutcome::Pending));
        assert_eq!(mock.entitlements(), Ok(BTreeSet::new()));
        assert_eq!(mock.purchase(unlocked()), Ok(PurchaseOutcome::Purchased));
        assert_eq!(mock.entitlements(), Ok(BTreeSet::from([unlocked()])));
        assert_eq!(mock.purchases(), vec![unlocked(); 3]);
    }

    // Scenario: a pending purchase completes later (Ask to Buy approved):
    // the store grants it and reports the change; a refund takes it back
    // and reports again.
    #[test]
    fn a_grant_and_a_refund_are_reported() {
        let (events, mock) = collecting();
        mock.will_purchase(Ok(PurchaseOutcome::Pending));
        assert_eq!(mock.purchase(unlocked()), Ok(PurchaseOutcome::Pending));
        mock.grant(unlocked());
        assert_eq!(mock.owned(), BTreeSet::from([unlocked()]));
        mock.revoke(&unlocked());
        assert_eq!(mock.owned(), BTreeSet::new());
        assert_eq!(
            *events.lock().expect("not poisoned"),
            vec![
                StoreEvent::EntitlementsChanged,
                StoreEvent::EntitlementsChanged
            ]
        );
    }

    // Scenario: the user reinstalled the app; this device owns nothing until
    // a restore brings back what the account holds.
    #[test]
    fn a_restore_brings_back_what_the_account_holds() {
        let mock = MockStore::default();
        mock.set_restorable(BTreeSet::from([unlocked()]));
        assert_eq!(mock.entitlements(), Ok(BTreeSet::new()));
        assert_eq!(mock.restore(), Ok(BTreeSet::from([unlocked()])));
        assert_eq!(mock.entitlements(), Ok(BTreeSet::from([unlocked()])));
        assert_eq!(mock.restores(), 1);
    }

    // Scenario: the store is down; every call fails with the scripted
    // failure, a purchase too (and buys nothing), until the failure ends.
    #[test]
    fn a_scripted_failure_fails_every_call_until_it_ends() {
        let mock = MockStore::default();
        mock.set_price(unlocked(), "CHF 4.99");
        let down = StoreError::Failed("no network".to_string());
        mock.set_failure(Some(down.clone()));
        assert_eq!(mock.entitlements(), Err(down.clone()));
        assert_eq!(mock.offer(unlocked()), Err(down.clone()));
        assert_eq!(mock.purchase(unlocked()), Err(down.clone()));
        assert_eq!(mock.restore(), Err(down));
        assert_eq!(mock.owned(), BTreeSet::new());
        mock.set_failure(None);
        assert_eq!(mock.purchase(unlocked()), Ok(PurchaseOutcome::Purchased));
    }

    // Scenario: a scripted purchase failure is answered once, then the next
    // purchase goes through.
    #[test]
    fn a_scripted_purchase_failure_is_answered_once() {
        let mock = MockStore::default();
        let refused = StoreError::Unavailable("purchases are not allowed".to_string());
        mock.will_purchase(Err(refused.clone()));
        assert_eq!(mock.purchase(unlocked()), Err(refused));
        assert_eq!(mock.purchase(unlocked()), Ok(PurchaseOutcome::Purchased));
    }
}
