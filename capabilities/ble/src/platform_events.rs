//! What the radio observed ([`BleEvent`]), reported the moment it lands:
//! a phone the sighting scan saw, Bluetooth back on, a deaf scan. Swift and
//! Kotlin report into this registry; it hands each platform event to the app's
//! sink, or keeps it until the app installed one ([`install`]).

use amboss_platform_events::{Registry, Sink};

use crate::BleEvent;

static PLATFORM_EVENTS: Registry<BleEvent> = Registry::new();

/// Installs the app's sink and hands it what arrived before, in order. A
/// later install (a new runtime) replaces it.
pub fn install(sink: Sink<BleEvent>) {
    PLATFORM_EVENTS.install(sink);
}

pub(crate) fn report(event: BleEvent) {
    PLATFORM_EVENTS.report(event);
}

#[cfg(test)]
mod tests {
    use std::sync::{Arc, Mutex};

    use super::*;
    use crate::ScanDeafness;

    // Scenario: the sighting scan saw a phone and the scan went deaf before
    // the app installed its sink: both reach it at install, in order, and
    // what lands later follows.
    #[test]
    fn the_radios_reports_reach_the_sink_in_order() {
        report(BleEvent::Seen {
            address: "AA:BB".into(),
            uuids16: vec![0x3001, 0xf001],
        });
        report(BleEvent::ScanDeaf(ScanDeafness::Filter));
        let taken = Arc::new(Mutex::new(Vec::new()));
        let into = Arc::clone(&taken);
        install(Arc::new(move |event| into.lock().unwrap().push(event)));
        report(BleEvent::BluetoothBack);
        assert_eq!(
            *taken.lock().unwrap(),
            vec![
                BleEvent::Seen {
                    address: "AA:BB".into(),
                    uuids16: vec![0x3001, 0xf001],
                },
                BleEvent::ScanDeaf(ScanDeafness::Filter),
                BleEvent::BluetoothBack,
            ]
        );
    }
}
