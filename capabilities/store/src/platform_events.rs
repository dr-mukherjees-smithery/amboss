//! What the store observed outside a call — a pending purchase completed, a
//! purchase on another device, a refund — handed to the app's sink the
//! moment it lands, or kept until the app installed one.

use amboss_platform_events::{Registry, Sink};

use crate::StoreEvent;

static PLATFORM_EVENTS: Registry<StoreEvent> = Registry::new();

/// Installs the app's sink and hands it what arrived before, in order. A
/// later install (a new runtime) replaces it.
pub fn install(sink: Sink<StoreEvent>) {
    PLATFORM_EVENTS.install(sink);
}

/// Reports a platform event: to the sink, or into the buffer until there is
/// one.
pub fn report(event: StoreEvent) {
    PLATFORM_EVENTS.report(event);
}
