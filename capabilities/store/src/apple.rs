//! StoreKit 2 on iOS and Mac Catalyst (`swift/Store.swift`), and the entry its
//! watch over `Transaction.updates` reports through.

use std::collections::BTreeSet;
use std::ffi::c_char;

use amboss_ffi_apple::{SwiftFailure, c_text, call, required};

use crate::{Offer, ProductId, PurchaseOutcome, StoreError, StoreEvent};

type Out = *mut *mut u8;
type OutLen = *mut usize;
type Err = *mut *mut c_char;

unsafe extern "C" {
    fn amboss_store_entitlements(out: Out, out_len: OutLen, err: Err) -> i32;
    fn amboss_store_offer(product: *const c_char, out: Out, out_len: OutLen, err: Err) -> i32;
    fn amboss_store_purchase(product: *const c_char, out: Out, out_len: OutLen, err: Err) -> i32;
    fn amboss_store_restore(out: Out, out_len: OutLen, err: Err) -> i32;
}

/// The typed failure `Store.swift` answers (`ambossFailWith`).
const UNAVAILABLE: u32 = 0;

fn failure(failure: SwiftFailure) -> StoreError {
    match failure {
        SwiftFailure::Typed {
            code: UNAVAILABLE,
            message,
        } => StoreError::Unavailable(message),
        other => StoreError::Failed(other.to_string()),
    }
}

fn product_text(product: &ProductId) -> Result<std::ffi::CString, StoreError> {
    c_text(product.as_str()).map_err(|error| StoreError::InvalidProductId(error.to_string()))
}

pub(crate) fn entitlements() -> Result<BTreeSet<ProductId>, StoreError> {
    // SAFETY: Swift writes only through the out-pointers `call` hands it.
    required(call(|out, out_len, err| unsafe {
        amboss_store_entitlements(out, out_len, err)
    }))
    .map(|bytes| crate::wire::products(&bytes))
    .map_err(failure)
}

pub(crate) fn offer(product: ProductId) -> Result<Offer, StoreError> {
    let id = product_text(&product)?;
    // SAFETY: `id` outlives the call; Swift writes only through the
    // out-pointers `call` hands it.
    let price = required(call(|out, out_len, err| unsafe {
        amboss_store_offer(id.as_ptr(), out, out_len, err)
    }))
    .map_err(failure)?;
    Ok(Offer {
        product,
        display_price: String::from_utf8_lossy(&price).into_owned(),
    })
}

pub(crate) fn purchase(product: &ProductId) -> Result<PurchaseOutcome, StoreError> {
    let id = product_text(product)?;
    // SAFETY: `id` outlives the call; Swift writes only through the
    // out-pointers `call` hands it.
    required(call(|out, out_len, err| unsafe {
        amboss_store_purchase(id.as_ptr(), out, out_len, err)
    }))
    .map_err(failure)
    .and_then(|bytes| crate::wire::outcome(&bytes))
}

pub(crate) fn restore() -> Result<BTreeSet<ProductId>, StoreError> {
    // SAFETY: Swift writes only through the out-pointers `call` hands it.
    required(call(|out, out_len, err| unsafe {
        amboss_store_restore(out, out_len, err)
    }))
    .map(|bytes| crate::wire::products(&bytes))
    .map_err(failure)
}

/// What the user owns may have changed (`Transaction.updates` delivered a
/// transaction): reported as [`StoreEvent::EntitlementsChanged`].
#[unsafe(no_mangle)]
pub extern "C" fn amboss_store_report_entitlements_changed() {
    crate::platform_events::report(StoreEvent::EntitlementsChanged);
}
