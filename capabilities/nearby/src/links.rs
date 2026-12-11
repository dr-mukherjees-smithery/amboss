//! The connections this phone made and keeps open after a session: the
//! pair's next write or collection needs no connect, and the answerer
//! pushes what it has the moment it has it. What a kept link went
//! through is reported, only on change (decided 2026-10-09 / 2026-10-10).

use std::collections::HashMap;

use crate::NearbyLink;
use amboss_ble::LinkId;

/// How long a link stays after its last session.
pub const SESSION_IDLE_MS: i64 = 20_000;

/// How long a link an identity read opened stays: long enough for the
/// writes the domain decides on right after it, short enough that the
/// peer's advertisements are seen again — while one phone holds a link
/// to the other, the other does not see its advertisements (device
/// round 45: the read held the link 20 s, the QR reach saw nothing).
pub const IDENTITY_READ_IDLE_MS: i64 = 2_000;

/// What the link was last used for — it sets how long it stays.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LinkUse {
    Session,
    IdentityRead,
}

impl LinkUse {
    fn idle_ms(self) -> i64 {
        match self {
            Self::Session => SESSION_IDLE_MS,
            Self::IdentityRead => IDENTITY_READ_IDLE_MS,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct KeptLink {
    pub link: LinkId,
    /// The outbox pushes to us on it.
    pub subscribed: bool,
    /// The identity its last caller write named.
    pub announced: Option<Vec<u8>>,
    last_use_ms: i64,
    idle_ms: i64,
    /// A session runs on it: no idle close meanwhile.
    in_use: bool,
}

#[derive(Debug, Default)]
pub struct Links {
    kept: HashMap<String, KeptLink>,
    /// What each address's link was last reported as.
    reported: HashMap<String, bool>,
}

impl Links {
    /// Keeps `link` to `address` after a session; the report when it
    /// differs from the last one — a report after every session kept the
    /// domain's writes going (device round 44).
    pub fn keep(
        &mut self,
        address: &str,
        link: LinkId,
        last_use: LinkUse,
        subscribed: bool,
        announced: Option<Vec<u8>>,
        now_ms: i64,
    ) -> Option<NearbyLink> {
        self.kept.insert(
            address.to_owned(),
            KeptLink {
                link,
                subscribed,
                announced,
                last_use_ms: now_ms,
                idle_ms: last_use.idle_ms(),
                in_use: false,
            },
        );
        self.note(address, subscribed)
    }

    /// The link kept to `address`, handed to a session: it stays until
    /// the session keeps or releases it.
    pub fn take(&mut self, address: &str) -> Option<KeptLink> {
        let kept = self.kept.get_mut(address)?;
        kept.in_use = true;
        Some(kept.clone())
    }

    /// A session on the kept link ended without keeping it.
    pub fn release(&mut self, address: &str) -> Option<NearbyLink> {
        self.kept.remove(address)?;
        self.note(address, false)
    }

    /// The platform saw `link` drop: reported at once, not at the next
    /// idle check or use (D6).
    pub fn link_down(&mut self, link: LinkId) -> Option<NearbyLink> {
        let address = self
            .kept
            .iter()
            .find_map(|(address, kept)| (kept.link == link).then(|| address.clone()))?;
        self.release(&address)
    }

    /// The kept links idle past their time: each to disconnect, with its
    /// report.
    pub fn idle(&mut self, now_ms: i64) -> Vec<(LinkId, Option<NearbyLink>)> {
        let mut idle: Vec<(String, LinkId)> = self
            .kept
            .iter()
            .filter(|(_, kept)| !kept.in_use && now_ms - kept.last_use_ms >= kept.idle_ms)
            .map(|(address, kept)| (address.clone(), kept.link))
            .collect();
        idle.sort_unstable();
        idle.into_iter()
            .map(|(address, link)| (link, self.release(&address)))
            .collect()
    }

    /// When the next idle close is due.
    pub fn next_idle_ms(&self) -> Option<i64> {
        self.kept
            .values()
            .filter(|kept| !kept.in_use)
            .map(|kept| kept.last_use_ms + kept.idle_ms)
            .min()
    }

    /// Whether the link kept to `address` told the peer we are
    /// `identity` already: a caller write again would hold back the
    /// peer's pushes for a read that never comes (device round 25).
    pub fn announced(&self, address: &str, identity: &[u8]) -> bool {
        self.kept
            .get(address)
            .is_some_and(|kept| kept.announced.as_deref() == Some(identity))
    }

    /// Bluetooth went down: every kept link is gone, each reported.
    #[cfg(test)]
    pub fn reset(&mut self) -> Vec<NearbyLink> {
        let mut addresses: Vec<String> = self.kept.drain().map(|(address, _)| address).collect();
        addresses.sort_unstable();
        let events = addresses
            .iter()
            .filter_map(|address| self.note(address, false))
            .collect();
        self.reported.clear();
        events
    }

    fn note(&mut self, address: &str, subscribed: bool) -> Option<NearbyLink> {
        (self.reported.insert(address.to_owned(), subscribed) != Some(subscribed)).then(|| {
            NearbyLink {
                address: address.to_owned(),
                subscribed,
            }
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const L: LinkId = LinkId(7);
    const ID: &[u8] = &[1, 2];

    fn event(subscribed: bool) -> Option<NearbyLink> {
        Some(NearbyLink {
            address: "P".into(),
            subscribed,
        })
    }

    // Report only on change (round 44): keeping the link after every
    // session reports it once; a change of subscription is reported.
    #[test]
    fn a_link_is_reported_only_on_change() {
        let mut links = Links::default();
        assert_eq!(
            links.keep("P", L, LinkUse::Session, true, None, 0),
            event(true)
        );
        assert_eq!(links.keep("P", L, LinkUse::Session, true, None, 1), None);
        assert_eq!(
            links.keep("P", L, LinkUse::Session, false, None, 2),
            event(false)
        );
        assert_eq!(links.release("P"), None);
        assert_eq!(links.release("P"), None);
    }

    // A link an identity read opened closes 2 s after (round 45); a
    // session's stays 20 s.
    #[test]
    fn an_identity_read_link_closes_after_two_seconds() {
        let mut links = Links::default();
        links.keep("P", L, LinkUse::IdentityRead, true, None, 0);
        assert_eq!(links.next_idle_ms(), Some(IDENTITY_READ_IDLE_MS));
        assert!(links.idle(IDENTITY_READ_IDLE_MS - 1).is_empty());
        assert_eq!(links.idle(IDENTITY_READ_IDLE_MS), vec![(L, event(false))]);
        links.keep("P", L, LinkUse::Session, true, None, 0);
        assert!(links.idle(SESSION_IDLE_MS - 1).is_empty());
        assert_eq!(links.idle(SESSION_IDLE_MS), vec![(L, event(false))]);
        assert_eq!(links.next_idle_ms(), None);
    }

    // A link in a session's hands is not closed for idling; the session
    // keeps it again, or releases it (reported).
    #[test]
    fn a_link_in_use_is_not_closed_for_idling() {
        let mut links = Links::default();
        links.keep("P", L, LinkUse::Session, true, Some(ID.to_vec()), 0);
        let taken = links.take("P").expect("kept");
        assert_eq!((taken.link, taken.subscribed), (L, true));
        assert!(links.idle(SESSION_IDLE_MS * 2).is_empty());
        assert_eq!(links.release("P"), event(false));
        assert_eq!(links.take("P"), None);
    }

    // A dropped kept link is reported at once (D6), and only once.
    #[test]
    fn a_drop_is_reported_at_once() {
        let mut links = Links::default();
        links.keep("P", L, LinkUse::Session, true, None, 0);
        assert_eq!(links.link_down(LinkId(99)), None);
        assert_eq!(links.link_down(L), event(false));
        assert!(links.idle(SESSION_IDLE_MS).is_empty());
        assert_eq!(links.link_down(L), None);
    }

    // The announce is skipped when the kept link announced this identity
    // already (round 25); a dropped link announced nothing.
    #[test]
    fn announce_is_skipped_when_already_announced_on_the_link() {
        let mut links = Links::default();
        assert!(!links.announced("P", ID));
        links.keep("P", L, LinkUse::Session, true, Some(ID.to_vec()), 0);
        assert!(links.announced("P", ID));
        assert!(!links.announced("P", &[9]));
        assert!(!links.announced("Q", ID));
        links.link_down(L);
        assert!(!links.announced("P", ID));
    }

    // Bluetooth down: every kept link goes, reported; afterwards a link
    // is reported afresh.
    #[test]
    fn reset_reports_every_kept_link_gone() {
        let mut links = Links::default();
        links.keep("P", L, LinkUse::Session, true, None, 0);
        assert_eq!(
            links.reset(),
            vec![NearbyLink {
                address: "P".into(),
                subscribed: false,
            }]
        );
        assert_eq!(links.take("P"), None);
        assert_eq!(
            links.keep("P", L, LinkUse::Session, false, None, 1),
            event(false)
        );
    }
}
