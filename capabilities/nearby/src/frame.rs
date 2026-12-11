//! The two air formats of the nearby service, the same on every platform
//! (`protocol_reference.md`): outbox chunks a connector reads or gets
//! pushed, and inbox fragments it writes.

/// One outbox read or push: `flag (0 empty · 1 last · 2 more) ‖ offset
/// u16 BE ‖ chunk`. The offset lets a reader notice a message that
/// started over; EMPTY is the flag byte alone.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum OutboxChunk {
    Empty,
    Part {
        last: bool,
        offset: u16,
        bytes: Vec<u8>,
    },
}

const OUTBOX_EMPTY: u8 = 0;
const OUTBOX_LAST: u8 = 1;
const OUTBOX_MORE: u8 = 2;

/// What a chunk's header takes of the room an MTU leaves.
const CHUNK_HEADER: usize = 3;

impl OutboxChunk {
    pub fn encode(&self) -> Vec<u8> {
        match self {
            Self::Empty => vec![OUTBOX_EMPTY],
            Self::Part {
                last,
                offset,
                bytes,
            } => {
                let flag = if *last { OUTBOX_LAST } else { OUTBOX_MORE };
                let [high, low] = offset.to_be_bytes();
                let mut chunk = Vec::with_capacity(CHUNK_HEADER + bytes.len());
                chunk.push(flag);
                chunk.push(high);
                chunk.push(low);
                chunk.extend_from_slice(bytes);
                chunk
            }
        }
    }

    /// `None` for a value no build sends: a part shorter than its header
    /// or an unknown flag. No value at all reads as EMPTY, as before.
    pub fn decode(value: &[u8]) -> Option<Self> {
        match value {
            [] | [OUTBOX_EMPTY, ..] => Some(Self::Empty),
            [flag @ (OUTBOX_LAST | OUTBOX_MORE), high, low, bytes @ ..] => Some(Self::Part {
                last: *flag == OUTBOX_LAST,
                offset: u16::from_be_bytes([*high, *low]),
                bytes: bytes.to_vec(),
            }),
            _ => None,
        }
    }
}

/// The ATT MTU before a link raised it.
pub const DEFAULT_MTU: u16 = 23;

/// The largest attribute value GATT allows (Core spec Vol 3 Part F
/// 3.2.9), whatever the MTU: Android refuses a longer write or
/// notification and cuts a longer read response. A link at MTU 517
/// carries 514-byte ATT values, two more than any value may be.
pub const MAX_ATTRIBUTE_VALUE: usize = 512;

/// How many message bytes one outbox chunk carries on a link of `mtu`:
/// the read / notification value (MTU − 3) less the chunk header, one
/// byte to spare — never below 8, and the chunk never past
/// [`MAX_ATTRIBUTE_VALUE`].
pub fn chunk_room(mtu: u16) -> usize {
    usize::from(mtu)
        .saturating_sub(7)
        .clamp(8, MAX_ATTRIBUTE_VALUE - CHUNK_HEADER)
}

/// Header bits of an inbox fragment.
pub const FRAGMENT_FIRST: u8 = 0x01;
pub const FRAGMENT_LAST: u8 = 0x02;
pub const FRAGMENT_FLUSH: u8 = 0x04;

/// The FLUSH write: header only, sent WITH response — its answer confirms
/// every fragment before it.
pub const FLUSH: [u8; 1] = [FRAGMENT_FLUSH];

/// Payloads between two FLUSHes; a dropped link resumes after the last.
pub const FLUSH_EVERY_PAYLOADS: usize = 16;

/// `payload` as fragments of at most `max_write` bytes each (the header
/// byte included, so MTU − 4 bytes of payload), never past
/// [`MAX_ATTRIBUTE_VALUE`]; an empty payload is one FIRST|LAST fragment.
pub fn fragments(payload: &[u8], max_write: usize) -> Vec<Vec<u8>> {
    let room = max_write.min(MAX_ATTRIBUTE_VALUE).saturating_sub(1).max(1);
    let slices: Vec<&[u8]> = if payload.is_empty() {
        vec![payload]
    } else {
        payload.chunks(room).collect()
    };
    let count = slices.len();
    slices
        .into_iter()
        .enumerate()
        .map(|(index, slice)| {
            let first = if index == 0 { FRAGMENT_FIRST } else { 0 };
            let last = if index + 1 == count { FRAGMENT_LAST } else { 0 };
            let mut fragment = Vec::with_capacity(1 + slice.len());
            fragment.push(first | last);
            fragment.extend_from_slice(slice);
            fragment
        })
        .collect()
}

/// The payloads of one connection, written in groups of
/// [`FLUSH_EVERY_PAYLOADS`]: fragments without response, then a FLUSH.
/// A group is confirmed once its FLUSH is answered; a new connection
/// resumes at the first unconfirmed payload.
#[derive(Debug, Clone)]
pub struct Batch {
    payloads: Vec<Vec<u8>>,
    confirmed: usize,
}

/// One group's writes; [`FLUSH`] follows them.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Group {
    pub fragments: Vec<Vec<u8>>,
    end: usize,
}

impl Batch {
    pub fn new(payloads: Vec<Vec<u8>>) -> Self {
        Self {
            payloads,
            confirmed: 0,
        }
    }

    /// The next unconfirmed group, cut for writes of `max_write` bytes;
    /// `None` once every payload is confirmed.
    pub fn next_group(&self, max_write: usize) -> Option<Group> {
        let rest = self.payloads.get(self.confirmed..)?;
        if rest.is_empty() {
            return None;
        }
        let group: Vec<&Vec<u8>> = rest.iter().take(FLUSH_EVERY_PAYLOADS).collect();
        Some(Group {
            end: self.confirmed + group.len(),
            fragments: group
                .into_iter()
                .flat_map(|payload| fragments(payload, max_write))
                .collect(),
        })
    }

    /// `group`'s FLUSH was answered.
    pub fn flushed(&mut self, group: &Group) {
        self.confirmed = self.confirmed.max(group.end);
    }

    /// Payloads confirmed so far.
    #[cfg(test)]
    pub fn confirmed(&self) -> usize {
        self.confirmed
    }

    #[cfg(test)]
    pub fn is_done(&self) -> bool {
        self.confirmed >= self.payloads.len()
    }
}

/// Joins one central's fragments into payloads. A fragment without its
/// FIRST (the link dropped mid payload) is dropped: the sender resumes
/// at a payload start.
#[derive(Debug, Clone, Default)]
pub struct FragmentJoiner {
    payload: Option<Vec<u8>>,
}

/// What a fragment costs the payload being joined — told before it is
/// taken (device round 54: four frames of eight vanished between the
/// stack and the joiner, unlocated).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Dropped {
    /// No payload is open (its FIRST was lost): the fragment's bytes go.
    NoPayloadOpen(usize),
    /// A FLUSH while a payload is half joined: the rest of it was lost.
    FlushOverHalf(usize),
    /// A new FIRST while a payload is half joined: the half one goes.
    FirstOverHalf(usize),
}

impl FragmentJoiner {
    /// What taking `fragment` drops, if anything (see [`Dropped`]).
    pub fn drops(&self, fragment: &[u8]) -> Option<Dropped> {
        let (&header, bytes) = fragment.split_first()?;
        let flush = header & FRAGMENT_FLUSH != 0;
        let first = header & FRAGMENT_FIRST != 0;
        match self.payload.as_ref().map(Vec::len) {
            Some(half) if flush => Some(Dropped::FlushOverHalf(half)),
            Some(half) if first => Some(Dropped::FirstOverHalf(half)),
            None if !flush && !first => Some(Dropped::NoPayloadOpen(bytes.len())),
            _ => None,
        }
    }

    /// The bytes of the payload half joined — lost if the link goes now.
    pub fn half(&self) -> Option<usize> {
        self.payload.as_ref().map(Vec::len)
    }

    /// Takes one fragment; the payload its LAST completed.
    pub fn take(&mut self, fragment: &[u8]) -> Option<Vec<u8>> {
        let (&header, bytes) = fragment.split_first()?;
        if header & FRAGMENT_FLUSH != 0 {
            return None;
        }
        if header & FRAGMENT_FIRST != 0 {
            self.payload = Some(Vec::new());
        }
        let payload = self.payload.as_mut()?;
        payload.extend_from_slice(bytes);
        if header & FRAGMENT_LAST != 0 {
            self.payload.take()
        } else {
            None
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn part(last: bool, offset: u16, bytes: &[u8]) -> OutboxChunk {
        OutboxChunk::Part {
            last,
            offset,
            bytes: bytes.to_vec(),
        }
    }

    // An outbox chunk is `flag ‖ offset u16 BE ‖ chunk`; EMPTY is the flag
    // alone — the format both platforms serve today.
    #[test]
    fn outbox_chunk_round_trips_the_air_format() {
        assert_eq!(OutboxChunk::Empty.encode(), vec![0]);
        assert_eq!(
            part(false, 0x0102, b"ab").encode(),
            vec![2, 1, 2, b'a', b'b']
        );
        assert_eq!(part(true, 7, b"").encode(), vec![1, 0, 7]);
        for chunk in [
            OutboxChunk::Empty,
            part(true, 300, b"xyz"),
            part(false, 0, b"q"),
        ] {
            assert_eq!(OutboxChunk::decode(&chunk.encode()), Some(chunk));
        }
    }

    // A reader stops at no value or a zero flag (an older EMPTY may carry
    // an offset); a part cut short or an unknown flag is no chunk.
    #[test]
    fn outbox_chunk_decode_ends_on_empty_and_refuses_garbage() {
        assert_eq!(OutboxChunk::decode(&[]), Some(OutboxChunk::Empty));
        assert_eq!(OutboxChunk::decode(&[0, 0, 0]), Some(OutboxChunk::Empty));
        assert_eq!(OutboxChunk::decode(&[1, 0]), None);
        assert_eq!(OutboxChunk::decode(&[9, 0, 0, 1]), None);
    }

    // Room = MTU − 7, never below 8 and never past the attribute limit
    // less the header (Android's formula; iOS's
    // `maximumUpdateValueLength − 4` is the same number).
    #[test]
    fn chunk_room_is_mtu_less_seven_at_least_eight() {
        assert_eq!(chunk_room(517), 509);
        assert_eq!(chunk_room(516), 509);
        assert_eq!(chunk_room(185), 178);
        assert_eq!(chunk_room(DEFAULT_MTU), 16);
        assert_eq!(chunk_room(10), 8);
    }

    // Fragmenter: a fragment carries max_write − 1 = MTU − 4 payload
    // bytes behind its header; FIRST on the first, LAST on the last.
    #[test]
    fn fragments_carry_mtu_less_four_bytes() {
        let mtu = 23;
        let max_write = mtu - 3;
        let payload: Vec<u8> = (0..40).collect();
        let cut = fragments(&payload, max_write);
        assert_eq!(cut.len(), 3);
        assert!(cut.iter().all(|f| f.len() <= max_write));
        assert_eq!(cut[0].len() - 1, mtu - 4);
        assert_eq!(cut[0][0], FRAGMENT_FIRST);
        assert_eq!(cut[1][0], 0);
        assert_eq!(cut[2][0], FRAGMENT_LAST);
        let joined: Vec<u8> = cut.iter().flat_map(|f| f[1..].to_vec()).collect();
        assert_eq!(joined, payload);
    }

    // An Android peer grants MTU 517, an iPhone 185. At 517 a link's ATT
    // value would be 514 bytes — over GATT's 512 — so an outbox chunk is
    // 3 + 509 bytes and a fragment 1 + 511. The largest sealed frame
    // frame, 511 bytes (`app_core`: the sealed wire length of
    // `SEALED_CREDENTIAL_PLAINTEXT_MAX_BYTES` within
    // `CREDENTIALS_MAX_BYTES` = 512), is then one fragment; at 185
    // (181 bytes a fragment) it is three.
    #[test]
    fn a_link_at_mtu_517_keeps_every_value_within_512_bytes() {
        const LARGEST_SEALED_FRAME: usize = 511;
        let message: Vec<u8> = (0..1_000u16).map(|i| i.to_le_bytes()[0]).collect();
        let room = chunk_room(517);
        let chunk = part(false, 0, message.get(..room).expect("room")).encode();
        assert_eq!(chunk.len(), MAX_ATTRIBUTE_VALUE);

        let max_write = 517 - 3;
        let cut = fragments(&message, max_write);
        assert!(cut.iter().all(|f| f.len() <= MAX_ATTRIBUTE_VALUE));
        assert_eq!(cut.first().map(Vec::len), Some(MAX_ATTRIBUTE_VALUE));
        assert_eq!(cut.len(), 2);

        let frame = vec![0x5a; LARGEST_SEALED_FRAME];
        assert_eq!(fragments(&frame, max_write).len(), 1);
        assert_eq!(fragments(&frame, 185 - 3).len(), 3);
        assert_eq!(fragments(&vec![0x5a; 512], max_write).len(), 2);
    }

    // Fragmenter: an empty payload is still one FIRST|LAST fragment, so
    // the receiver hands on an empty frame.
    #[test]
    fn an_empty_payload_is_one_first_last_fragment() {
        assert_eq!(
            fragments(&[], 20),
            vec![vec![FRAGMENT_FIRST | FRAGMENT_LAST]]
        );
        assert_eq!(
            fragments(b"ab", 20),
            vec![vec![FRAGMENT_FIRST | FRAGMENT_LAST, b'a', b'b']]
        );
    }

    // Fragmenter: a FLUSH every 16 payloads — 40 payloads are three groups
    // of 16, 16 and 8.
    #[test]
    fn a_flush_follows_every_sixteen_payloads() {
        let mut batch = Batch::new((0..40u8).map(|i| vec![i]).collect());
        let sizes: Vec<usize> = std::iter::from_fn(|| {
            let group = batch.next_group(20)?;
            batch.flushed(&group);
            Some(group.fragments.len())
        })
        .collect();
        assert_eq!(sizes, vec![16, 16, 8]);
        assert!(batch.is_done());
        assert_eq!(FLUSH, [FRAGMENT_FLUSH]);
    }

    // Fragmenter: the link drops after group 2 was flushed, mid group 3 —
    // the next connection starts at payload 32, after the last FLUSH,
    // and an unflushed group is cut again whole.
    #[test]
    fn a_resume_starts_after_the_last_flush() {
        let mut batch = Batch::new((0..40u8).map(|i| vec![i]).collect());
        for _ in 0..2 {
            let group = batch.next_group(20).expect("a group");
            batch.flushed(&group);
        }
        let interrupted = batch.next_group(20).expect("group 3");
        assert_eq!(batch.confirmed(), 32);
        let resumed = batch.next_group(185).expect("group 3 again");
        assert_eq!(resumed, interrupted);
        assert_eq!(
            resumed.fragments.first(),
            Some(&vec![FRAGMENT_FIRST | FRAGMENT_LAST, 32])
        );
        assert_eq!(Batch::new(Vec::new()).next_group(20), None);
    }

    // Reassembly: FIRST…LAST is one frame, a FLUSH between is ignored.
    #[test]
    fn first_to_last_is_one_frame_and_flush_is_ignored() {
        let mut joiner = FragmentJoiner::default();
        let payload: Vec<u8> = (0..50).collect();
        let cut = fragments(&payload, 20);
        let (last, rest) = cut.split_last().expect("fragments");
        for fragment in rest {
            assert_eq!(joiner.take(fragment), None);
            assert_eq!(joiner.take(&FLUSH), None);
        }
        assert_eq!(joiner.take(last), Some(payload));
    }

    // Reassembly: a fragment without its FIRST (the link dropped mid
    // payload) is dropped, its LAST included.
    #[test]
    fn a_fragment_without_first_is_dropped() {
        let mut joiner = FragmentJoiner::default();
        assert_eq!(joiner.take(&[0, 1, 2]), None);
        assert_eq!(joiner.take(&[FRAGMENT_LAST, 3]), None);
        assert_eq!(joiner.take(&[]), None);
    }

    // Scenario (device round 54): what the joiner drops is told before it
    // takes the fragment — one without a payload open, a FLUSH or a new
    // FIRST over a half payload — and a half payload is known while it
    // stands; a fragment that continues or ends a payload drops nothing.
    #[test]
    fn a_dropped_fragment_is_logged() {
        let mut joiner = FragmentJoiner::default();
        assert_eq!(joiner.drops(&[0, 1, 2]), Some(Dropped::NoPayloadOpen(2)));
        assert_eq!(joiner.drops(&FLUSH), None);
        assert_eq!(joiner.drops(&[FRAGMENT_FIRST, 1]), None);
        joiner.take(&[FRAGMENT_FIRST, 1, 2, 3]);
        assert_eq!(joiner.half(), Some(3));
        assert_eq!(joiner.drops(&[0, 4]), None);
        assert_eq!(joiner.drops(&FLUSH), Some(Dropped::FlushOverHalf(3)));
        assert_eq!(
            joiner.drops(&[FRAGMENT_FIRST, 9]),
            Some(Dropped::FirstOverHalf(3))
        );
        joiner.take(&[FRAGMENT_LAST, 4]);
        assert_eq!(joiner.half(), None);
    }

    // Reassembly: a new FIRST discards a half payload — the sender
    // resumed at a payload start.
    #[test]
    fn a_new_first_discards_a_half_payload() {
        let mut joiner = FragmentJoiner::default();
        assert_eq!(joiner.take(&[FRAGMENT_FIRST, 9, 9]), None);
        assert_eq!(joiner.take(&[FRAGMENT_FIRST, 1]), None);
        assert_eq!(joiner.take(&[FRAGMENT_LAST, 2]), Some(vec![1, 2]));
    }
}
