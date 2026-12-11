//! What the wakes' platform observed – a wake the app armed came – handed
//! to the app's sink the moment it lands, or kept until the app installed
//! one.

use amboss_platform_events::{Registry, Sink};

use crate::BackgroundWakeEvent;

static PLATFORM_EVENTS: Registry<BackgroundWakeEvent> = Registry::new();

/// Installs the app's sink and hands it what arrived before, in order. A
/// later install (a new runtime) replaces it.
pub fn install(sink: Sink<BackgroundWakeEvent>) {
    PLATFORM_EVENTS.install(sink);
}

/// Reports a platform event: to the sink, or into the buffer until there is
/// one.
pub(crate) fn report(event: BackgroundWakeEvent) {
    PLATFORM_EVENTS.report(event);
}
