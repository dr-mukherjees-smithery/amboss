//! What the folder's watcher observed — an item changed, appeared, moved,
//! gained a conflict version — handed to the app's sink the moment it
//! lands, or kept until the app installed one.

use amboss_platform_events::{Registry, Sink};

use crate::DocumentFolderEvent;

static PLATFORM_EVENTS: Registry<DocumentFolderEvent> = Registry::new();

/// Installs the app's sink and hands it what arrived before, in order. A
/// later install (a new runtime) replaces it.
pub fn install(sink: Sink<DocumentFolderEvent>) {
    PLATFORM_EVENTS.install(sink);
}

/// Reports a platform event: to the sink, or into the buffer until there is
/// one.
pub fn report(event: DocumentFolderEvent) {
    PLATFORM_EVENTS.report(event);
}
