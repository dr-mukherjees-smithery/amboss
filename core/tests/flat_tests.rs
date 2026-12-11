//! The checked reader against buffers `flatbuffers`' own builder writes,
//! and against buffers cut short or changed: it reads what is there and
//! refuses the rest, never panicking.

use std::time::Instant;

use amboss_core::flat::flatbuffers::FlatBufferBuilder;
use amboss_core::flat::{
    FlatBuffer, FlatError, FlatTable, MOST_DEPTH, MOST_TABLES, TableOffset, UnionOffset, array_of,
    byte_array, empty_table, finish, narrow, sorted_by_written,
};

/// A book as the test's schema holds it:
/// `table Book { title: string; pages: uint; cover: [ubyte]; tags: [string];
/// shelf: Shelf; notes: [Note]; kind: Kind (union); scores: [short] }`,
/// `table Shelf { label: string }`, `table Note { text: string }`,
/// `union Kind { Shelf, Note }`.
#[derive(Debug, PartialEq)]
struct Book {
    title: String,
    pages: u32,
    cover: Vec<u8>,
    tags: Vec<String>,
    shelf: Option<String>,
    notes: Vec<String>,
    kind: Option<(u8, String)>,
    scores: Vec<i16>,
}

fn emma() -> Book {
    Book {
        title: "Emma".to_string(),
        pages: 474,
        cover: vec![1, 2, 3],
        tags: vec!["novel".to_string(), "Austen".to_string()],
        shelf: Some("classics".to_string()),
        notes: vec!["first".to_string(), "second".to_string()],
        kind: Some((2, "a note".to_string())),
        scores: vec![-3, 7],
    }
}

fn labelled(fbb: &mut FlatBufferBuilder<'_>, text: &str) -> TableOffset {
    let text = fbb.create_string(text);
    let start = fbb.start_table();
    fbb.push_slot_always(4, text);
    fbb.end_table(start)
}

/// The book, written with `flatbuffers`' builder as `flatc`'s writers do.
fn written(book: &Book) -> Vec<u8> {
    let mut fbb = FlatBufferBuilder::new();
    let title = fbb.create_string(&book.title);
    let cover = fbb.create_vector(&book.cover);
    let tags: Vec<_> = book.tags.iter().map(|tag| fbb.create_string(tag)).collect();
    let tags = fbb.create_vector(&tags);
    let shelf = book.shelf.as_deref().map(|label| labelled(&mut fbb, label));
    let notes: Vec<_> = book
        .notes
        .iter()
        .map(|note| labelled(&mut fbb, note))
        .collect();
    let notes = fbb.create_vector(&notes);
    let kind = book
        .kind
        .as_ref()
        .map(|(tag, text)| UnionOffset::new(*tag, labelled(&mut fbb, text)));
    let scores = fbb.create_vector(&book.scores);
    let start = fbb.start_table();
    fbb.push_slot_always(4, title);
    fbb.push_slot::<u32>(6, book.pages, 0);
    fbb.push_slot_always(8, cover);
    fbb.push_slot_always(10, tags);
    if let Some(shelf) = shelf {
        fbb.push_slot_always(12, shelf);
    }
    fbb.push_slot_always(14, notes);
    if let Some(kind) = kind {
        fbb.push_slot::<u8>(16, kind.tag, 0);
        fbb.push_slot_always(18, kind.value);
    }
    fbb.push_slot_always(20, scores);
    let root = fbb.end_table(start);
    finish(fbb, root)
}

fn label(table: FlatTable<'_>) -> Result<String, FlatError> {
    Ok(table
        .string(4)?
        .ok_or_else(|| FlatError::missing("label"))?
        .to_string())
}

/// The book, read back with the checked reader.
fn read(bytes: &[u8]) -> Result<Book, FlatError> {
    let buffer = FlatBuffer::new(bytes);
    let root = buffer.root()?;
    Ok(Book {
        title: root
            .string(4)?
            .ok_or_else(|| FlatError::missing("Book.title"))?
            .to_string(),
        pages: root.scalar(6, 0)?,
        cover: root
            .bytes(8)?
            .ok_or_else(|| FlatError::missing("Book.cover"))?
            .to_vec(),
        tags: root
            .vector(10)?
            .ok_or_else(|| FlatError::missing("Book.tags"))?
            .strings()?
            .into_iter()
            .map(str::to_string)
            .collect(),
        shelf: root.table(12)?.map(label).transpose()?,
        notes: root
            .vector(14)?
            .ok_or_else(|| FlatError::missing("Book.notes"))?
            .tables()?
            .into_iter()
            .map(label)
            .collect::<Result<_, _>>()?,
        kind: root
            .union(16, 18)?
            .map(|union| label(union.table).map(|text| (union.tag, text)))
            .transpose()?,
        scores: root
            .vector(20)?
            .ok_or_else(|| FlatError::missing("Book.scores"))?
            .scalars()?,
    })
}

// Scenario: a buffer `flatbuffers`' builder wrote – scalars, a string,
// bytes, vectors of strings, tables and scalars, a table, a union – reads
// back as it was written.
#[test]
fn the_reader_reads_what_the_builder_wrote() {
    assert_eq!(read(&written(&emma())), Ok(emma()));
}

// Scenario: a field left out reads as absent – a scalar as its default,
// an optional table and a union as `None`.
#[test]
fn an_absent_field_reads_as_its_default_or_none() {
    let book = Book {
        pages: 0,
        shelf: None,
        kind: None,
        ..emma()
    };
    assert_eq!(read(&written(&book)), Ok(book));
}

// Scenario: a required field the buffer does not hold is malformed,
// named.
#[test]
fn a_missing_required_field_is_malformed() {
    let mut fbb = FlatBufferBuilder::new();
    let root = empty_table(&mut fbb);
    let bytes = finish(fbb, root);
    assert_eq!(
        read(&bytes),
        Err(FlatError::Malformed("`Book.title` is missing".to_string()))
    );
}

// Scenario: a buffer cut short anywhere is refused or read, never a
// panic; cut before its end, it is refused.
#[test]
fn a_buffer_cut_short_is_refused_without_a_panic() {
    let bytes = written(&emma());
    for len in 0..bytes.len() {
        let cut = &bytes[..len];
        assert!(
            std::panic::catch_unwind(|| read(cut)).is_ok(),
            "reading the first {len} bytes panicked"
        );
    }
    assert!(read(&bytes[..bytes.len() / 2]).is_err());
    assert!(read(&[]).is_err());
}

// Scenario: any byte of a buffer changed to any value is read or refused,
// never a panic.
#[test]
fn a_changed_byte_never_panics() {
    let bytes = written(&emma());
    for at in 0..bytes.len() {
        for value in [0x00, 0x01, 0x7f, 0x80, 0xfe, 0xff] {
            let mut changed = bytes.clone();
            changed[at] = value;
            assert!(
                std::panic::catch_unwind(|| read(&changed)).is_ok(),
                "byte {at} as {value:#x} panicked"
            );
        }
    }
}

/// A table holding itself `depth` times.
fn nested(depth: u32) -> Vec<u8> {
    let mut fbb = FlatBufferBuilder::new();
    let mut inner = empty_table(&mut fbb);
    for _ in 0..depth {
        let start = fbb.start_table();
        fbb.push_slot_always(4, inner);
        inner = fbb.end_table(start);
    }
    finish(fbb, inner)
}

fn depth_of(table: FlatTable<'_>) -> Result<u32, FlatError> {
    match table.table(4)? {
        Some(inner) => depth_of(inner).map(|depth| depth + 1),
        None => Ok(0),
    }
}

// Scenario: tables nested within the verifier's depth read; one level
// deeper is refused, not a stack overflow.
#[test]
fn tables_nest_at_most_the_limit_deep() {
    let deep = nested(MOST_DEPTH - 1);
    let buffer = FlatBuffer::new(&deep);
    assert_eq!(buffer.root().and_then(depth_of), Ok(MOST_DEPTH - 1));
    let deeper = nested(MOST_DEPTH);
    let buffer = FlatBuffer::new(&deeper);
    assert_eq!(
        buffer.root().and_then(depth_of),
        Err(FlatError::Malformed(
            "tables nest deeper than the limit".to_string()
        ))
    );
}

/// A root holding a vector of `count` tables of one `uint` field each.
fn many_tables(count: u32) -> Vec<u8> {
    let mut fbb = FlatBufferBuilder::new();
    let tables: Vec<_> = (0..count)
        .map(|at| {
            let start = fbb.start_table();
            fbb.push_slot_always(4, at);
            fbb.end_table(start)
        })
        .collect();
    let tables = fbb.create_vector(&tables);
    let start = fbb.start_table();
    fbb.push_slot_always(4, tables);
    let root = fbb.end_table(start);
    finish(fbb, root)
}

// Scenario: a buffer of more tables than the verifier's default – a
// drawing of many points, a table each – is read whole: the cap grows
// with the buffer.
#[test]
fn a_buffer_of_more_tables_than_the_default_is_read() {
    let count = MOST_TABLES + 100_000;
    let bytes = many_tables(count);
    let buffer = FlatBuffer::new(&bytes);
    let read = buffer
        .root()
        .and_then(|root| root.vector(4)?.ok_or_else(|| FlatError::missing("tables")))
        .and_then(|tables| tables.tables())
        .and_then(|tables| {
            tables
                .iter()
                .map(|table| table.scalar::<u32>(4, 0))
                .collect::<Result<Vec<_>, _>>()
        });
    assert_eq!(read.map(|values| values.len()), Ok(count as usize));
}

/// A table holding the table below it twice, `depth` times: a few bytes
/// that read as `2^depth` tables.
fn doubled(depth: u32) -> Vec<u8> {
    let mut fbb = FlatBufferBuilder::new();
    let mut inner = empty_table(&mut fbb);
    for _ in 0..depth {
        let start = fbb.start_table();
        fbb.push_slot_always(4, inner);
        fbb.push_slot_always(6, inner);
        inner = fbb.end_table(start);
    }
    finish(fbb, inner)
}

fn tables_in(table: FlatTable<'_>) -> Result<u64, FlatError> {
    [table.table(4)?, table.table(6)?]
        .into_iter()
        .flatten()
        .try_fold(1, |count, inner| Ok(count + tables_in(inner)?))
}

// Scenario: a small buffer pointing many times at the same tables is
// refused once it has read the default count – the cap stays linear in
// the buffer's bytes.
#[test]
fn a_small_buffer_read_as_many_tables_is_refused() {
    let bytes = doubled(24);
    let buffer = FlatBuffer::new(&bytes);
    assert_eq!(
        buffer.root().and_then(tables_in),
        Err(FlatError::Malformed(
            "the buffer holds more tables than the limit".to_string()
        ))
    );
}

// Scenario: the cap is the default for a small buffer and one table per
// four bytes for a large one.
#[test]
fn the_table_cap_grows_with_the_buffer() {
    assert_eq!(FlatBuffer::most_tables(0), MOST_TABLES);
    assert_eq!(FlatBuffer::most_tables(4_000_000), MOST_TABLES);
    assert_eq!(FlatBuffer::most_tables(8_000_000), 2_000_000);
}

// Scenario: a fixed array is read from a vector of its length only; a
// platform integer narrows when it fits.
#[test]
fn arrays_and_platform_integers_are_checked() {
    assert_eq!(byte_array::<3>(&[1, 2, 3], "cover"), Ok([1, 2, 3]));
    assert_eq!(
        byte_array::<4>(&[1, 2, 3], "cover"),
        Err(FlatError::Malformed(
            "`cover` holds 3 values, not 4".to_string()
        ))
    );
    assert_eq!(array_of::<f32, 2>(vec![0.5, 1.5], "rgba"), Ok([0.5, 1.5]));
    assert!(array_of::<f32, 4>(vec![0.5], "rgba").is_err());
    assert_eq!(narrow::<usize, u64>(7, "count"), Ok(7));
    assert!(narrow::<i8, i64>(300, "small").is_err());
}

/// A key without an order of its own, written as a table of one string.
fn written_key(key: &str, fbb: &mut FlatBufferBuilder<'_>) -> TableOffset {
    labelled(fbb, key)
}

// Scenario: the entries of a map in any order come out in one order, so
// equal maps write equal bytes.
#[test]
fn entries_sorted_by_their_written_keys_have_one_order() {
    let keys = ["pear", "apple", "fig", "banana"];
    let forwards = sorted_by_written(keys.iter().map(|key| (*key, 1)), written_key);
    let backwards = sorted_by_written(keys.iter().rev().map(|key| (*key, 1)), written_key);
    assert_eq!(forwards, backwards);
    assert_eq!(forwards.len(), keys.len());
}

/// A key struct of two fields, as a crossing struct writes it.
fn written_pair(key: &(String, u32), fbb: &mut FlatBufferBuilder<'_>) -> TableOffset {
    let name = fbb.create_string(&key.0);
    let start = fbb.start_table();
    fbb.push_slot_always(4, name);
    fbb.push_slot::<u32>(6, key.1, 0);
    fbb.end_table(start)
}

// Measurement (`cargo test -p amboss_core --release --test flat_tests --
// --ignored --nocapture`): sorting a map of 10 000 entries by the keys'
// `Ord` against sorting it by each key written to a scratch buffer – a
// string key and a struct key. Decides which the writers use where a key
// has an `Ord`.
#[test]
#[ignore = "a measurement, run by hand"]
fn sorting_by_ord_against_sorting_by_written_bytes() {
    const ENTRIES: u32 = 10_000;
    const ROUNDS: u32 = 20;
    let strings: Vec<String> = (0..ENTRIES)
        .map(|i| format!("key-{}", i * 7919 % ENTRIES))
        .collect();
    let pairs: Vec<(String, u32)> = strings.iter().cloned().zip(0..ENTRIES).collect();
    let time = |label: &str, run: &dyn Fn() -> usize| {
        let started = Instant::now();
        let mut kept = 0;
        for _ in 0..ROUNDS {
            kept += run();
        }
        let per_sort = started.elapsed() / ROUNDS;
        println!("{label}: {per_sort:?} per sort of {ENTRIES} ({kept})");
    };
    time("string keys by Ord", &|| {
        let mut keys: Vec<&String> = strings.iter().collect();
        keys.sort();
        keys.len()
    });
    time("string keys by written bytes", &|| {
        sorted_by_written(strings.iter().map(|key| (key.as_str(), ())), written_key).len()
    });
    time("struct keys by Ord", &|| {
        let mut keys: Vec<&(String, u32)> = pairs.iter().collect();
        keys.sort();
        keys.len()
    });
    time("struct keys by written bytes", &|| {
        sorted_by_written(pairs.iter().map(|key| (key, ())), written_pair).len()
    });
}

// Scenario: a shell constructor that refuses nothing returns the value
// itself; one that refuses returns a `Result`, its refusal naming the type.
#[test]
fn a_shell_constructor_returns_the_value_or_a_result() {
    use amboss_core::flat::{FlatError, ShellBuilt};

    let built: Result<u8, FlatError> = ShellBuilt::<u8>::shell_built(7u8, "Small");
    assert_eq!(built, Ok(7));

    let refused: Result<u8, FlatError> =
        ShellBuilt::<u8>::shell_built(Err::<u8, _>("too big"), "Small");
    assert_eq!(refused, Err(FlatError::refused("Small", "too big")));
}

/// A validating function's error, as an app's: a value with its own text.
#[derive(Debug, PartialEq)]
struct TooBig {
    most: u8,
}

impl std::fmt::Display for TooBig {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "at most {}", self.most)
    }
}

// Scenario: a validating function refuses a value with its own error: the
// refusal holds that error as it returned it – read back by its type, and
// by no other –, its text the reason, and both stay when the refusal is
// named by the parameter it sits at.
#[test]
fn a_refusal_keeps_the_validating_function_s_error() {
    use amboss_core::flat::{FlatError, ShellBuilt, read_at};

    let refused = read_at("ShelfModel::resize.size", || {
        ShellBuilt::<u8>::shell_built(Err::<u8, _>(TooBig { most: 7 }), "Small")
    });
    let Err(FlatError::Refused {
        field,
        reason,
        refusal,
    }) = refused
    else {
        panic!("refused: {refused:?}");
    };
    assert_eq!(field, "ShelfModel::resize.size (Small)");
    assert_eq!(reason, "at most 7");
    assert_eq!(refusal.error::<TooBig>(), Some(&TooBig { most: 7 }));
    assert_eq!(refusal.error::<String>(), None);
    assert!(refusal.type_name().ends_with("TooBig"), "{refusal:?}");
}

/// Tables without fields as FlatBuffers-Swift 25.9.23 writes them – its
/// builder's vtable of such a table is 2 bytes, its length alone, no table
/// size (flatc's other builders write 4) –, captured from this program,
/// compiled against the library's sources:
///
/// ```swift
/// import FlatBuffers
/// var empty = FlatBufferBuilder(initialSize: 64)
/// let start = empty.startTable(with: 0)
/// empty.finish(offset: Offset(offset: empty.endTable(at: start)))
/// print(empty.sizedByteArray)   // SWIFT_EMPTY_TABLE
/// var holding = FlatBufferBuilder(initialSize: 64)
/// let memberStart = holding.startTable(with: 0)
/// let member = Offset(offset: holding.endTable(at: memberStart))
/// let outerStart = holding.startTable(with: 2)
/// holding.add(element: UInt8(1), def: 0, at: 4)
/// holding.add(offset: member, at: 6)
/// holding.finish(offset: Offset(offset: holding.endTable(at: outerStart)))
/// print(holding.sizedByteArray) // SWIFT_EMPTY_MEMBER
/// ```
///
/// The root offset, two bytes of padding, the vtable `02 00`, the table's
/// offset back to it.
const SWIFT_EMPTY_TABLE: [u8; 12] = [8, 0, 0, 0, 0, 0, 2, 0, 2, 0, 0, 0];

/// A table holding a union – its tag at voffset 4, its member at 6 – whose
/// member is a table without fields, its vtable of 2 bytes at 22.
const SWIFT_EMPTY_MEMBER: [u8; 28] = [
    12, 0, 0, 0, 8, 0, 10, 0, 9, 0, 4, 0, 8, 0, 0, 0, 8, 0, 0, 0, 0, 1, 2, 0, 2, 0, 0, 0,
];

// Scenario: a table without fields as FlatBuffers-Swift writes it – a
// vtable of its length alone, which flatc's verifiers take (an even length
// in the buffer) – reads with every field absent: a scalar its default, a
// reference none; as a union's member, the union holds its tag and that
// table. A vtable of an odd length is still refused.
#[test]
fn a_table_without_fields_as_swift_writes_it_reads_every_field_absent() {
    let buffer = FlatBuffer::new(&SWIFT_EMPTY_TABLE);
    let read = buffer.root().and_then(|root| {
        Ok((
            root.scalar::<u32>(4, 7)?,
            root.string(6)?,
            root.table(8)?.is_some(),
            root.vector(10)?.is_some(),
            root.union(12, 14)?.is_some(),
        ))
    });
    assert_eq!(read, Ok((7, None, false, false, false)));

    let buffer = FlatBuffer::new(&SWIFT_EMPTY_MEMBER);
    let read = buffer.root().and_then(|root| {
        let member = root.union(4, 6)?.expect("the member");
        Ok((
            member.tag,
            member.table.scalar::<u16>(4, 3)?,
            member.table.string(6)?,
        ))
    });
    assert_eq!(read, Ok((1, 3, None)));

    let mut odd = SWIFT_EMPTY_TABLE;
    odd[6] = 3;
    assert!(FlatBuffer::new(&odd).root().is_err());
}
