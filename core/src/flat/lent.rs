//! A message written with the thread's kept builder and lent, for what is
//! called often and answers at once: a shell function's result
//! (`#[amboss::shell_fn]`), once per frame.

use std::cell::RefCell;

use flatbuffers::FlatBufferBuilder;

use super::TableOffset;

thread_local! {
    /// This thread's kept builder: what [`write_lent`] writes with.
    static KEPT_BUILDER: RefCell<Option<FlatBufferBuilder<'static>>> = const { RefCell::new(None) };
}

/// The most bytes of a message whose builder [`write_lent`] keeps for the
/// thread's next message: a larger one's memory is given back.
pub const MOST_KEPT: usize = 64 * 1024;

/// The bytes a builder starts with where [`write_lent`] makes one: room for
/// a small message without growing.
const KEPT_START: usize = 256;

/// Writes one message with this thread's kept builder and lends its bytes
/// to `take`: no builder is allocated and grown per message, and no `Vec`
/// is made of the bytes unless `take` makes one. The builder is kept for
/// the thread's next message while this one is no larger than
/// [`MOST_KEPT`]. A message written inside `write` or `take` – a call from
/// within a call – gets a builder of its own, and so does one written
/// while the thread ends.
pub fn write_lent<R>(
    write: impl FnOnce(&mut FlatBufferBuilder<'static>) -> TableOffset,
    take: impl FnOnce(&[u8]) -> R,
) -> R {
    let kept = KEPT_BUILDER
        .try_with(|kept| kept.try_borrow_mut().ok().and_then(|mut kept| kept.take()))
        .ok()
        .flatten();
    let mut fbb = kept.unwrap_or_else(|| FlatBufferBuilder::with_capacity(KEPT_START));
    let root = write(&mut fbb);
    fbb.finish_minimal(root);
    let taken = take(fbb.finished_data());
    if fbb.finished_data().len() <= MOST_KEPT {
        fbb.reset();
        let _ = KEPT_BUILDER.try_with(|kept| {
            if let Ok(mut kept) = kept.try_borrow_mut() {
                *kept = Some(fbb);
            }
        });
    }
    taken
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::flat::{FlatBuffer, finish};

    /// A table of one `u32` at the first slot.
    fn counted(fbb: &mut FlatBufferBuilder<'_>, count: u32) -> TableOffset {
        let start = fbb.start_table();
        fbb.push_slot::<u32>(4, count, 0);
        fbb.end_table(start)
    }

    fn count_of(bytes: &[u8]) -> u32 {
        FlatBuffer::new(bytes)
            .root()
            .and_then(|table| table.scalar(4, 0))
            .expect("a table of a count")
    }

    // Scenario: messages written one after the other on a thread, and one
    // written while another is lent. Each is the message a builder of its
    // own writes, the earlier one's bytes gone from the later.
    #[test]
    fn a_lent_message_is_the_message_a_builder_of_its_own_writes() {
        for count in [7, 1_000_000, 3] {
            let lent = write_lent(|fbb| counted(fbb, count), <[u8]>::to_vec);
            let mut own = FlatBufferBuilder::new();
            let root = counted(&mut own, count);
            assert_eq!(lent, finish(own, root));
        }
        let (outer, inner) = write_lent(
            |fbb| counted(fbb, 1),
            |outer| {
                let inner = write_lent(|fbb| counted(fbb, 2), count_of);
                (count_of(outer), inner)
            },
        );
        assert_eq!((outer, inner), (1, 2));
    }

    // Scenario: a message larger than the kept size, then a small one. The
    // small one is written whole – the large one's builder was not kept.
    #[test]
    fn a_large_message_is_written_and_its_builder_given_back() {
        let large = write_lent(
            |fbb| {
                let bytes = fbb.create_vector(&vec![7_u8; MOST_KEPT + 1]);
                let start = fbb.start_table();
                fbb.push_slot_always(4, bytes);
                fbb.end_table(start)
            },
            <[u8]>::len,
        );
        assert!(large > MOST_KEPT);
        assert_eq!(write_lent(|fbb| counted(fbb, 9), count_of), 9);
    }
}
