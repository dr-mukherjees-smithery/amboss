//! What an advertisement carries beside the service: a rank and owe tags,
//! each a 16-bit service UUID in the band the app configured
//! ([`TagRanges`]) — the only shape that fits legacy BLE's 31 bytes and
//! that iOS can emit.

use std::collections::BTreeMap;

use crate::{NearbyEvent, TagRanges};

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Rank(u16);

impl Rank {
    pub fn try_new(value: u16, ranges: &TagRanges) -> Option<Self> {
        (ranges.rank_min..=ranges.rank_max)
            .contains(&value)
            .then_some(Self(value))
    }

    pub fn value(self) -> u16 {
        self.0
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct OweTag(u16);

impl OweTag {
    pub fn try_new(value: u16, ranges: &TagRanges) -> Option<Self> {
        (ranges.owe_min..=ranges.owe_max)
            .contains(&value)
            .then_some(Self(value))
    }

    pub fn value(self) -> u16 {
        self.0
    }
}

/// The 16-bit service UUIDs to advertise: the rank, then at most
/// [`TagRanges::max_owe_tags`] tags in the caller's order (it rotates the
/// rest).
pub fn uuids16(rank: Rank, tags: &[OweTag], ranges: &TagRanges) -> Vec<u16> {
    std::iter::once(rank.value())
        .chain(
            tags.iter()
                .take(usize::from(ranges.max_owe_tags))
                .map(|tag| tag.value()),
        )
        .collect()
}

/// What one advertisement said: the first UUID in the rank band, and the
/// tags, sorted.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Advert {
    pub rank: Option<Rank>,
    pub tags: Vec<OweTag>,
}

impl Advert {
    pub fn decode(uuids16: &[u16], ranges: &TagRanges) -> Self {
        let mut tags: Vec<OweTag> = uuids16
            .iter()
            .filter_map(|uuid| OweTag::try_new(*uuid, ranges))
            .collect();
        tags.sort_unstable();
        Self {
            rank: uuids16.iter().find_map(|uuid| Rank::try_new(*uuid, ranges)),
            tags,
        }
    }
}

/// The sighting scan's memory: what each address was reported with —
/// reported again only when its rank or tags change.
#[derive(Debug, Default)]
pub struct Sightings {
    reported: BTreeMap<String, (Rank, Vec<OweTag>)>,
}

impl Sightings {
    /// The platform event `advert` from `address` is worth; none for an
    /// advertiser without a rank or one that said the same before.
    pub fn seen(&mut self, address: &str, advert: Advert) -> Option<NearbyEvent> {
        let rank = advert.rank?;
        let seen = (rank, advert.tags);
        if self.reported.get(address) == Some(&seen) {
            return None;
        }
        let tags = seen.1.iter().map(|tag| tag.value()).collect();
        self.reported.insert(address.to_owned(), seen);
        Some(NearbyEvent::Sighted {
            address: address.to_owned(),
            rank: rank.value(),
            tags,
        })
    }

    /// A new sighting scan reports every advertiser afresh.
    pub fn clear(&mut self) {
        self.reported.clear();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::nearby_gatt::fixture::ranges;

    const SERVICE_MEMBER: u16 = 0xFC10;

    // Ranks span 0x3000–0xEFFF, owe tags 0xF000–0xFBFF in the fixture's
    // bands; the bounds are in, their neighbours out.
    #[test]
    fn rank_and_tag_ranges() {
        let r = ranges();
        assert_eq!(Rank::try_new(0x3000, &r).map(Rank::value), Some(0x3000));
        assert_eq!(Rank::try_new(0xEFFF, &r).map(Rank::value), Some(0xEFFF));
        assert_eq!(Rank::try_new(0x2FFF, &r), None);
        assert_eq!(Rank::try_new(0xF000, &r), None);
        assert_eq!(OweTag::try_new(0xF000, &r).map(OweTag::value), Some(0xF000));
        assert_eq!(OweTag::try_new(0xFBFF, &r).map(OweTag::value), Some(0xFBFF));
        assert_eq!(OweTag::try_new(0xEFFF, &r), None);
        assert_eq!(OweTag::try_new(0xFC00, &r), None);
    }

    // A decoded advertisement takes the first rank, ignores UUIDs outside
    // both bands and sorts the tags.
    #[test]
    fn decode_takes_the_rank_and_sorted_tags() {
        let r = ranges();
        let advert = Advert::decode(
            &[0x180F, 0xF300, 0x4567, SERVICE_MEMBER, 0xF100, 0x5000],
            &r,
        );
        assert_eq!(advert.rank, Rank::try_new(0x4567, &r));
        assert_eq!(advert.tags, vec![OweTag(0xF100), OweTag(0xF300)]);
        assert_eq!(Advert::decode(&[0xF100], &r).rank, None);
    }

    // At most three tags go on the air (31 B), the rank first.
    #[test]
    fn encode_puts_the_rank_first_and_at_most_three_tags() {
        let r = ranges();
        let rank = Rank::try_new(0x4000, &r).expect("rank");
        let tags: Vec<OweTag> = [0xF004, 0xF001, 0xF003, 0xF002]
            .into_iter()
            .filter_map(|tag| OweTag::try_new(tag, &r))
            .collect();
        assert_eq!(
            uuids16(rank, &tags, &r),
            vec![0x4000, 0xF004, 0xF001, 0xF003]
        );
        assert_eq!(uuids16(rank, &[], &r), vec![0x4000]);
    }

    // A sighting is re-reported only when its rank or tags change; the
    // same tags in another order are no change; no rank, no report.
    #[test]
    fn a_sighting_is_re_reported_only_on_change() {
        let r = ranges();
        let mut sightings = Sightings::default();
        let sighted = |rank: u16, tags: Vec<u16>| NearbyEvent::Sighted {
            address: "A".into(),
            rank,
            tags,
        };
        assert_eq!(
            sightings.seen("A", Advert::decode(&[0x4000, 0xF002, 0xF001], &r)),
            Some(sighted(0x4000, vec![0xF001, 0xF002]))
        );
        assert_eq!(
            sightings.seen("A", Advert::decode(&[0x4000, 0xF001, 0xF002], &r)),
            None
        );
        assert_eq!(
            sightings.seen("A", Advert::decode(&[0x4000, 0xF001], &r)),
            Some(sighted(0x4000, vec![0xF001]))
        );
        assert_eq!(
            sightings.seen("A", Advert::decode(&[0x4001, 0xF001], &r)),
            Some(sighted(0x4001, vec![0xF001]))
        );
        assert_eq!(sightings.seen("B", Advert::decode(&[0xF001], &r)), None);
        sightings.clear();
        assert!(
            sightings
                .seen("A", Advert::decode(&[0x4001, 0xF001], &r))
                .is_some()
        );
    }
}
