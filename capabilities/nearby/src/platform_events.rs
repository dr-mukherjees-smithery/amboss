//! What the channel observed — a frame, a link's change, a connector, a
//! sighting, the radio back — handed to the app's sink the moment it lands,
//! or kept until the app installed one. The generic layer's own platform events
//! (the sighting scan's, the state watch's) reach the channel through
//! `crate::DeviceNearby`, which maps them with its configuration.

use amboss_platform_events::{Registry, Sink};

use crate::NearbyEvent;

static PLATFORM_EVENTS: Registry<NearbyEvent> = Registry::new();

/// Installs the app's sink and hands it what arrived before, in order. A
/// later install (a new runtime) replaces it.
pub fn install(sink: Sink<NearbyEvent>) {
    PLATFORM_EVENTS.install(sink);
}

/// Reports a platform event: to the sink, or into the buffer until there is
/// one.
pub(crate) fn report(event: NearbyEvent) {
    PLATFORM_EVENTS.report(event);
}
