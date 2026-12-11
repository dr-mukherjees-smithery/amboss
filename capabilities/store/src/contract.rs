use amboss_generator::effect;
use serde::{Deserialize, Serialize};
use thiserror::Error;

/// A product of the platform's store, as the app registered it there:
/// `app.example.unlocked`. Valid: not empty, no whitespace or control
/// character, at least two dot-separated segments, none of them empty.
/// Build one with [`ProductId::try_new`]; a deserialized one is checked the
/// same way.
#[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(try_from = "String", into = "String")]
pub struct ProductId(String);

impl ProductId {
    pub fn try_new(id: &str) -> Result<Self, StoreError> {
        let refused = |reason: &str| Err(StoreError::InvalidProductId(format!("`{id}` {reason}")));
        if id.is_empty() {
            return refused("is empty");
        }
        if id
            .chars()
            .any(|character| character.is_whitespace() || character.is_control())
        {
            return refused("holds whitespace or a control character");
        }
        if !id.contains('.') {
            return refused("needs at least two dot-separated segments");
        }
        if id.split('.').any(str::is_empty) {
            return refused("has an empty segment");
        }
        Ok(Self(id.to_string()))
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl TryFrom<String> for ProductId {
    type Error = StoreError;

    fn try_from(id: String) -> Result<Self, Self::Error> {
        Self::try_new(&id)
    }
}

impl From<ProductId> for String {
    fn from(id: ProductId) -> Self {
        id.0
    }
}

impl std::fmt::Display for ProductId {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str(&self.0)
    }
}

/// A product as the store offers it to this user.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct Offer {
    pub product: ProductId,
    /// The store's price in the user's storefront, localized and
    /// formatted for display: `CHF 4.99`.
    pub display_price: String,
}

/// How a purchase ended once the user decided.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum PurchaseOutcome {
    /// Bought and verified: the user owns the product now.
    Purchased,
    /// Waits on someone else (Ask to Buy, a payment the bank or a shop
    /// confirms later); when it completes, [`StoreEvent::EntitlementsChanged`]
    /// arrives, or the next [`StoreEffects::entitlements`] finds it.
    Pending,
    /// The user declined.
    Cancelled,
}

/// What the store observed outside a call, reported the moment it lands
/// (`platform_events`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum StoreEvent {
    /// What the user owns may have changed — a pending purchase completed,
    /// a purchase on another device, a refund; the app asks
    /// [`StoreEffects::entitlements`] again.
    EntitlementsChanged,
}

#[derive(Debug, Error, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum StoreError {
    /// The text is no product id ([`ProductId::try_new`]).
    #[error("invalid product id: {0}")]
    InvalidProductId(String),
    /// There is no store here (the platform has none, the user may not buy,
    /// the storefront does not offer the product).
    #[error("the store is unavailable: {0}")]
    Unavailable(String),
    /// The store failed (no network, the store's own error, a transaction
    /// that does not verify).
    #[error("the store failed: {0}")]
    Failed(String),
}

/// The platform's store for the app's in-app purchases. Every call can
/// block — on the network, on the store's sign-in, on the user deciding a
/// purchase — so a command triggers these as follow-up effects and a settle
/// command takes the results.
pub trait StoreEffects {
    /// The products the user owns now, each verified (StoreKit's signed
    /// transaction; on Android Play's signature against the app's licence
    /// key); a refunded or revoked one is left out. A purchase that does not
    /// verify on Android fails the whole answer, so it neither grants nor
    /// takes back.
    #[effect(read)]
    fn entitlements(&self) -> Result<std::collections::BTreeSet<ProductId>, StoreError>;

    /// The product as the store offers it to this user, with its price;
    /// `Unavailable` when the store does not offer it.
    #[effect(read)]
    fn offer(&self, product: ProductId) -> Result<Offer, StoreError>;

    /// Buys the product: the store asks the user to confirm, and the call
    /// returns once the user decided.
    #[effect(action, by_id = product)]
    fn purchase(&self, product: ProductId) -> Result<PurchaseOutcome, StoreError>;

    /// Restores the user's purchases from the store's account (it may ask
    /// the user to sign in), then answers what they own; a declined sign-in
    /// answers what they own as this device knows it. Google Play has no
    /// restore: on Android it asks what the account owns, as
    /// [`StoreEffects::entitlements`].
    #[effect(action)]
    fn restore(&self) -> Result<std::collections::BTreeSet<ProductId>, StoreError>;
}

#[cfg(test)]
mod tests {
    use super::*;

    // Scenario: a product id as the stores write it is accepted and reads
    // back as given.
    #[test]
    fn a_reverse_domain_product_id_is_accepted() {
        assert_eq!(
            ProductId::try_new("app.example.unlocked").map(|id| id.to_string()),
            Ok("app.example.unlocked".to_string())
        );
        assert_eq!(
            ProductId::try_new("app.example").map(|id| id.as_str().to_string()),
            Ok("app.example".to_string())
        );
    }

    // Scenario: every spelling that is no reverse-domain product id is
    // refused with what is wrong, naming the text.
    #[test]
    fn what_is_no_product_id_is_refused() {
        for (id, reason) in [
            ("", "is empty"),
            ("unlocked", "needs at least two dot-separated segments"),
            ("app.example unlocked", "holds whitespace"),
            ("app.example.unlocked\n", "holds whitespace"),
            ("app.\u{0}unlocked", "a control character"),
            ("app..unlocked", "has an empty segment"),
            (".app.unlocked", "has an empty segment"),
            ("app.unlocked.", "has an empty segment"),
        ] {
            match ProductId::try_new(id) {
                Err(StoreError::InvalidProductId(message)) => {
                    assert!(message.contains(reason), "{id:?}: {message}");
                    assert!(message.contains(&format!("`{id}`")), "{id:?}: {message}");
                }
                other => panic!("{id:?} was not refused: {other:?}"),
            }
        }
    }

    // Scenario: a product id crosses as its text (an effect's payload, a
    // follow-up command); a text that is no product id does not
    // deserialize into one.
    #[test]
    fn a_product_id_serializes_as_its_text_and_is_checked_on_the_way_back() {
        let id = ProductId::try_new("app.example.unlocked").expect("a product id");
        let json = serde_json::to_string(&id).expect("serializes");
        assert_eq!(json, "\"app.example.unlocked\"");
        assert_eq!(serde_json::from_str::<ProductId>(&json).ok(), Some(id));
        assert!(serde_json::from_str::<ProductId>("\"unlocked\"").is_err());
    }
}
