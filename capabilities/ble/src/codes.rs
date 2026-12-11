//! The numbers Swift and Kotlin hand Rust in place of the contract's enums:
//! a typed failure's code (`ambossFailWith` in `swift/Ble.swift`,
//! `AmbossFailure` from `BleFailures.kt`), a CCCD's mode, a deafness kind
//! and a link's id (`BleJni.kt`). An unknown number is the harmless value:
//! a refusal, no subscription, no deafness, no link.

use crate::{BleFailure, LinkId, PushResult, ScanDeafness, Subscription};

const NOT_SUPPORTED: i64 = 0;
const POWERED_OFF: i64 = 1;
const PERMISSION_DENIED: i64 = 2;
const TIMEOUT: i64 = 3;
const LINK_DROPPED: i64 = 4;
const NOT_FOUND: i64 = 5;
const REFUSED: i64 = 6;
/// A peer's ATT / GATT status `n` arrives as this plus `n`.
const STATUS_BASE: i64 = 256;

const SUBSCRIBE_NOTIFY: i32 = 1;
const SUBSCRIBE_INDICATE: i32 = 2;

const SCAN_DEAF_FILTER: i32 = 0;
const SCAN_DEAF_SCANNER: i32 = 1;

/// The failure a platform's typed code names.
pub(crate) fn failure(code: i64) -> BleFailure {
    match code {
        NOT_SUPPORTED => BleFailure::NotSupported,
        POWERED_OFF => BleFailure::PoweredOff,
        PERMISSION_DENIED => BleFailure::PermissionDenied,
        TIMEOUT => BleFailure::Timeout,
        LINK_DROPPED => BleFailure::LinkDropped,
        NOT_FOUND => BleFailure::NotFound,
        REFUSED => BleFailure::Refused,
        other => other
            .checked_sub(STATUS_BASE)
            .and_then(|status| u8::try_from(status).ok())
            .map_or(BleFailure::Refused, BleFailure::Status),
    }
}

/// What a central wrote to a CCCD: off (0), notifications (1) or
/// indications (2).
pub(crate) fn subscription(mode: i32) -> Subscription {
    match mode {
        SUBSCRIBE_NOTIFY => Subscription::Notify,
        SUBSCRIBE_INDICATE => Subscription::Indicate,
        _ => Subscription::Off,
    }
}

/// How a pushed chunk ended on a platform that confirms each one.
pub(crate) fn push_result(confirmed: bool) -> PushResult {
    if confirmed {
        PushResult::Confirmed
    } else {
        PushResult::Unconfirmed
    }
}

pub(crate) fn scan_deafness(what: i32) -> Option<ScanDeafness> {
    match what {
        SCAN_DEAF_FILTER => Some(ScanDeafness::Filter),
        SCAN_DEAF_SCANNER => Some(ScanDeafness::Scanner),
        _ => None,
    }
}

/// A platform's link id; a negative one names no link.
pub(crate) fn link_id(link: i32) -> Option<LinkId> {
    u32::try_from(link).ok().map(LinkId)
}

#[cfg(test)]
mod tests {
    use super::*;

    // Scenario: the platforms' numbers become the contract's values; an
    // unknown number is the harmless one — a refusal, no subscription, no
    // deafness — and a negative link id names no link.
    #[test]
    fn the_platforms_numbers_become_the_contracts_values() {
        assert_eq!(
            [0, 1, 2, 3, 4, 5, 6, 7, -1].map(failure),
            [
                BleFailure::NotSupported,
                BleFailure::PoweredOff,
                BleFailure::PermissionDenied,
                BleFailure::Timeout,
                BleFailure::LinkDropped,
                BleFailure::NotFound,
                BleFailure::Refused,
                BleFailure::Refused,
                BleFailure::Refused,
            ]
        );
        assert_eq!(
            [256, 256 + 0x0e, 256 + 255, 256 + 256].map(failure),
            [
                BleFailure::Status(0),
                BleFailure::Status(0x0e),
                BleFailure::Status(255),
                BleFailure::Refused,
            ]
        );
        assert_eq!(failure(i64::MIN), BleFailure::Refused);
        assert_eq!(
            [0, 1, 2, 9].map(subscription),
            [
                Subscription::Off,
                Subscription::Notify,
                Subscription::Indicate,
                Subscription::Off
            ]
        );
        assert_eq!(
            [true, false].map(push_result),
            [PushResult::Confirmed, PushResult::Unconfirmed]
        );
        assert_eq!(
            [0, 1, 2].map(scan_deafness),
            [
                Some(ScanDeafness::Filter),
                Some(ScanDeafness::Scanner),
                None
            ]
        );
        assert_eq!(link_id(7), Some(LinkId(7)));
        assert_eq!(link_id(-1), None);
    }
}
