//! What the wires' platforms observed — a hotspot join's phases, the
//! system stopping the hosted hotspot, a direct wire attached — handed to
//! the app's sink the moment it lands, or kept until the app installed one.

use std::sync::Arc;

use amboss_platform_events::{Registry, Sink};

use crate::WireEvent;

static PLATFORM_EVENTS: Registry<WireEvent> = Registry::new();

/// Installs the app's sink, here and in the hotspot's own registry (its
/// platform events mapped to the wire's), and hands it what arrived before, in
/// order. A later install (a new runtime) replaces it.
pub fn install(sink: Sink<WireEvent>) {
    let hotspot = Arc::clone(&sink);
    amboss_hotspot::platform_events::install(Arc::new(move |event| {
        hotspot(WireEvent::from(event))
    }));
    PLATFORM_EVENTS.install(sink);
}

/// Reports a platform event: to the sink, or into the buffer until there is
/// one.
pub(crate) fn report(event: WireEvent) {
    PLATFORM_EVENTS.report(event);
}
