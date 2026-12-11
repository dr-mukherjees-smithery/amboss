//! A connector's side of the outbox: chunks it read and chunks the
//! answerer pushed land in ONE reassembler per link — the answerer serves
//! one queue, and a message may start in a push and end in a read.

use std::collections::HashMap;

use amboss_ble::LinkId;

use crate::frame::OutboxChunk;

/// Reads one collection takes at most.
pub const MAX_READS: usize = 1_024;

/// What one chunk did.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Collected {
    /// EMPTY (or no chunk at all): nothing more waits — a collection's
    /// reads stop, a push ended.
    End,
    /// Taken, or dropped as no continuation: read on.
    More,
    /// It completed a message; read on.
    Frame(Vec<u8>),
}

#[derive(Debug, Default)]
pub struct Collector {
    messages: HashMap<LinkId, Vec<u8>>,
}

impl Collector {
    /// A chunk not continuing the message held drops it and waits for a
    /// message start (offset 0).
    pub fn take(&mut self, link: LinkId, value: &[u8]) -> Collected {
        let Some(OutboxChunk::Part {
            last,
            offset,
            bytes,
        }) = OutboxChunk::decode(value)
        else {
            return Collected::End;
        };
        let message = self.messages.entry(link).or_default();
        if offset == 0 {
            message.clear();
        }
        if usize::from(offset) != message.len() {
            message.clear();
            return Collected::More;
        }
        message.extend_from_slice(&bytes);
        if last {
            Collected::Frame(std::mem::take(message))
        } else {
            Collected::More
        }
    }

    /// The link went: what it held half is lost with it.
    pub fn forget(&mut self, link: LinkId) {
        self.messages.remove(&link);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const A: LinkId = LinkId(1);
    const B: LinkId = LinkId(2);

    fn chunk(last: bool, offset: u16, bytes: &[u8]) -> Vec<u8> {
        OutboxChunk::Part {
            last,
            offset,
            bytes: bytes.to_vec(),
        }
        .encode()
    }

    // A message read in chunks comes out whole at its LAST; EMPTY ends.
    #[test]
    fn chunks_join_into_a_frame_and_empty_ends() {
        let mut collector = Collector::default();
        assert_eq!(collector.take(A, &chunk(false, 0, b"abc")), Collected::More);
        assert_eq!(
            collector.take(A, &chunk(true, 3, b"de")),
            Collected::Frame(b"abcde".to_vec())
        );
        assert_eq!(
            collector.take(A, &OutboxChunk::Empty.encode()),
            Collected::End
        );
        assert_eq!(collector.take(A, &[]), Collected::End);
        assert_eq!(collector.take(A, &[7, 0, 0]), Collected::End);
    }

    // A non-continuation resets: the half message is dropped, and the
    // message read again from its start comes out whole.
    #[test]
    fn a_non_continuation_resets() {
        let mut collector = Collector::default();
        collector.take(A, &chunk(false, 0, b"abc"));
        assert_eq!(collector.take(A, &chunk(true, 9, b"zz")), Collected::More);
        assert_eq!(collector.take(A, &chunk(true, 3, b"de")), Collected::More);
        collector.take(A, &chunk(false, 0, b"abc"));
        collector.take(A, &chunk(false, 0, b"xyz"));
        assert_eq!(
            collector.take(A, &chunk(true, 3, b"!")),
            Collected::Frame(b"xyz!".to_vec())
        );
    }

    // Pushes and reads interleave in one buffer: a message started by a
    // push and finished by a read is one frame; links stay apart.
    #[test]
    fn pushes_and_reads_interleave_in_one_buffer_per_link() {
        let mut collector = Collector::default();
        let pushed = chunk(false, 0, b"ab");
        let read = chunk(true, 2, b"cd");
        assert_eq!(collector.take(A, &pushed), Collected::More);
        assert_eq!(collector.take(B, &chunk(false, 0, b"xx")), Collected::More);
        assert_eq!(collector.take(A, &read), Collected::Frame(b"abcd".to_vec()));
        collector.forget(B);
        assert_eq!(collector.take(B, &chunk(true, 2, b"yy")), Collected::More);
    }
}
