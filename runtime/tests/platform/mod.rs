//! The fixture's platforms: three sources of platform events, each with a
//! registry of its own in the shape Amboss's capabilities have
//! (`platform_events::install`, `platform_events::report`) – what a command
//! marked `#[platform_event(crate::platform::keys)]` is wired to.

/// A count the outside changed by itself.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct CountEvent {
    pub key: u64,
    pub count: u32,
}

/// A bell someone else rang.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct BellEvent(pub u64);

/// Keys to count, as they come.
pub mod keys {
    pub mod platform_events {
        use amboss_capabilities::platform_events::{Registry, Sink};

        static PLATFORM_EVENTS: Registry<u64> = Registry::new();

        pub fn install(sink: Sink<u64>) {
            PLATFORM_EVENTS.install(sink);
        }

        pub fn report(event: u64) {
            PLATFORM_EVENTS.report(event);
        }
    }
}

pub mod counts {
    pub mod platform_events {
        use amboss_capabilities::platform_events::{Registry, Sink};

        use crate::platform::CountEvent;

        static PLATFORM_EVENTS: Registry<CountEvent> = Registry::new();

        pub fn install(sink: Sink<CountEvent>) {
            PLATFORM_EVENTS.install(sink);
        }

        pub fn report(event: CountEvent) {
            PLATFORM_EVENTS.report(event);
        }
    }
}

pub mod bells {
    pub mod platform_events {
        use amboss_capabilities::platform_events::{Registry, Sink};

        use crate::platform::BellEvent;

        static PLATFORM_EVENTS: Registry<BellEvent> = Registry::new();

        pub fn install(sink: Sink<BellEvent>) {
            PLATFORM_EVENTS.install(sink);
        }

        pub fn report(event: BellEvent) {
            PLATFORM_EVENTS.report(event);
        }
    }
}
