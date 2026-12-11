//! What the hotspot's platform observed — a join's phases, the system
//! stopping the hosted hotspot — handed to the app's sink the moment it
//! lands, or kept until the app installed one.

use amboss_platform_events::{Registry, Sink};

use crate::HotspotEvent;

static PLATFORM_EVENTS: Registry<HotspotEvent> = Registry::new();

/// Installs the app's sink and hands it what arrived before, in order. A
/// later install (a new runtime) replaces it.
pub fn install(sink: Sink<HotspotEvent>) {
    PLATFORM_EVENTS.install(sink);
}

/// Reports a platform event: to the sink, or into the buffer until there is
/// one.
pub(crate) fn report(event: HotspotEvent) {
    PLATFORM_EVENTS.report(event);
}
