//! Google Play Billing on Android (`androidlib/`,
//! `ch.smithery.amboss.store.Store`), and the entry its purchases listener
//! reports through.

use std::collections::BTreeSet;
use std::sync::OnceLock;

use amboss_ffi_android::jni::{
    JniError, cache_class, call_static_java_method, jvalue_to_string, jvalue_to_vec_u8, with_class,
};
use jni::JNIEnv;
use jni::objects::{GlobalRef, JClass, JString, JValue};

use crate::{Offer, ProductId, PurchaseOutcome, StoreError, StoreEvent};

static STORE_CLASS: OnceLock<GlobalRef> = OnceLock::new();

/// The typed failure `Store.kt` throws (`AmbossFailure(UNAVAILABLE, …)`).
const UNAVAILABLE: i32 = 0;

pub fn init(env: &mut JNIEnv) {
    cache_class(env, &STORE_CLASS, "ch/smithery/amboss/store/Store");
}

fn failure(error: JniError) -> StoreError {
    match error {
        JniError::Failure {
            code: UNAVAILABLE,
            msg,
        } => StoreError::Unavailable(msg),
        other => StoreError::Failed(other.to_string()),
    }
}

fn new_string<'a>(env: &mut JNIEnv<'a>, text: &str) -> Result<JString<'a>, JniError> {
    env.new_string(text)
        .map_err(|error| JniError::JniCall(error.to_string()))
}

/// An entry without arguments that answers the owned products, one per line.
fn products_of(method: &str) -> Result<BTreeSet<ProductId>, StoreError> {
    with_class(&STORE_CLASS, |env, class| {
        call_static_java_method(
            env,
            class,
            method,
            "()Ljava/lang/String;",
            &[],
            jvalue_to_string,
        )
    })
    .map(|owned| crate::wire::products(owned.as_bytes()))
    .map_err(failure)
}

pub(crate) fn entitlements() -> Result<BTreeSet<ProductId>, StoreError> {
    products_of("entitlements")
}

pub(crate) fn offer(product: ProductId) -> Result<Offer, StoreError> {
    let price = with_class(&STORE_CLASS, |env, class| {
        let id = new_string(env, product.as_str())?;
        call_static_java_method(
            env,
            class,
            "offer",
            "(Ljava/lang/String;)Ljava/lang/String;",
            &[JValue::Object(&id)],
            jvalue_to_string,
        )
    })
    .map_err(failure)?;
    Ok(Offer {
        product,
        display_price: price,
    })
}

pub(crate) fn purchase(product: &ProductId) -> Result<PurchaseOutcome, StoreError> {
    with_class(&STORE_CLASS, |env, class| {
        let id = new_string(env, product.as_str())?;
        call_static_java_method(
            env,
            class,
            "purchase",
            "(Ljava/lang/String;)[B",
            &[JValue::Object(&id)],
            jvalue_to_vec_u8,
        )
    })
    .map_err(failure)
    .and_then(|bytes| crate::wire::outcome(&bytes))
}

pub(crate) fn restore() -> Result<BTreeSet<ProductId>, StoreError> {
    products_of("restore")
}

/// What the account owns may have changed (Play's purchases listener heard
/// a purchase outside a purchase call): reported as
/// [`StoreEvent::EntitlementsChanged`].
#[unsafe(no_mangle)]
pub extern "system" fn Java_ch_smithery_amboss_store_Store_nativeEntitlementsChanged(
    _env: JNIEnv<'_>,
    _class: JClass<'_>,
) {
    crate::platform_events::report(StoreEvent::EntitlementsChanged);
}
