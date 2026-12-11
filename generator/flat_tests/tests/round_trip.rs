//! The writers and readers the generator wrote for the fixture, checked on
//! their own: what the writer writes the reader reads back, a message laid
//! out as the schema says is the command it names, and bytes that are no
//! message – cut short, changed, of an unknown tag, refused by a type's
//! constructor – are refused, never a panic; so are a view's arguments.
//! `against_flatc` checks the same against `flatc`'s readers.

use std::collections::{BTreeMap, HashMap, HashSet};

use amboss_core::flat::flatbuffers::FlatBufferBuilder;
use amboss_core::flat::{
    FlatBuffer, ReadFlat, TableOffset, UnionOffset, WriteFlat, empty_table, finish, push_struct,
    struct_vector,
};
use amboss_flat_fixture::api::{
    Events, FieldKey, ProcessingError, Queries, QueryOutcome, ShelfModelCommand, ShelfModelQuery,
    ShelfModelQueryOutcome, ViewKind, ViewsQuery, ViewsQueryOutcome,
};
use amboss_flat_fixture::domain::shelf_model::{
    Author, Book, BookId, Cover, Dot, Kind, Pin, PinRefused, ShelfModelProcessingError,
    ShelfNotice, Sides, Spot, Title, TitleRefused, Tool,
};
use amboss_flat_fixture::views::{NoticesView, ShelfView, Told};

mod phrasing;
use phrasing::FixturePhrasing;

/// A dot of every field's kind: floats, an enum, an array.
fn brush_dot() -> Dot {
    Dot {
        x: 1.5,
        y: -2.0,
        pressure: 0.25,
        tool: Tool::Brush,
        tilt: [0x0102, 0x0304],
    }
}

fn pen_dot() -> Dot {
    Dot {
        x: 3.0,
        y: 4.5,
        pressure: 1.0,
        tool: Tool::Pen,
        tilt: [5, 6],
    }
}

/// `brush_dot()` as flatc lays it out: `x`, `y`, `pressure` at 0, 4, 8,
/// `tool` at 12, a byte of padding, `tilt_0` and `tilt_1` at 14 and 16, the
/// size padded to 20 – a multiple of the floats' 4.
const BRUSH_DOT: [u8; 20] = [
    0x00, 0x00, 0xc0, 0x3f, 0x00, 0x00, 0x00, 0xc0, 0x00, 0x00, 0x80, 0x3e, 0x01, 0x00, 0x02, 0x01,
    0x04, 0x03, 0x00, 0x00,
];

const PEN_DOT: [u8; 20] = [
    0x00, 0x00, 0x40, 0x40, 0x00, 0x00, 0x90, 0x40, 0x00, 0x00, 0x80, 0x3f, 0x00, 0x00, 0x05, 0x00,
    0x06, 0x00, 0x00, 0x00,
];

/// The pin of `emma()`: row 3, half deep.
fn pin() -> Pin {
    Pin::try_new(3, 0.5).expect("a row of the shelf")
}

/// `pin()` as flatc lays it out: `row` at 0, seven bytes of padding,
/// `depth` at 8 – the struct aligned to its `f64`'s 8.
const PIN: [u8; 16] = [3, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0xe0, 0x3f];

/// Unions of names flatc's code of a shell does not compile with, each a
/// cover of its own: one read from another's slot shows.
fn sides() -> Sides {
    Sides {
        left: Cover::Plain,
        right: Cover::Printed("right".to_string()),
        on: Cover::Painted {
            by: "on".to_string(),
            year: 1,
        },
        r#in: Cover::Printed("in".to_string()),
        fb: Cover::Painted {
            by: "fb".to_string(),
            year: 2,
        },
    }
}

/// A book with a value in every field.
fn emma() -> Book {
    Book {
        title: "Emma".to_string(),
        pages: 474,
        id: BookId(7),
        isbn: [9, 7, 8, 0],
        tags: vec!["novel".to_string(), "Austen".to_string()],
        cover: Cover::Painted {
            by: "Hugh Thomson".to_string(),
            year: 1896,
        },
        kind: Kind::Novel,
        rating: Some(5),
        by: Some(Author {
            name: "Jane Austen".to_string(),
            born: Some(1775),
        }),
        shelf_mark: Some("AUS-1".to_string()),
        key: uuid::Uuid::from_u128(0x0123_4567_89ab_cdef_0123_4567_89ab_cdef),
        weight: 0.75,
        position: 3,
        offset: -12,
        flags: vec![true, false, true],
        notes: vec![Some("first".to_string()), None, Some(String::new())],
        chapters: vec![vec![1, 2], vec![], vec![3]],
        covers: vec![Cover::Plain, Cover::Printed("blue".to_string())],
        pair: (2, "two".to_string()),
        boxed: Box::new(Author {
            name: "the editor".to_string(),
            born: None,
        }),
        nothing: (),
        never_seen: Vec::new(),
        stroke: vec![brush_dot(), pen_dot()],
        last_dot: Some(pen_dot()),
        pin: pin(),
        pen_path: vec![Some(brush_dot()), None, Some(pen_dot())],
        sides: sides(),
    }
}

/// A book whose fields hold their defaults, absent and empty.
fn blank() -> Book {
    Book {
        title: String::new(),
        pages: 0,
        id: BookId(0),
        isbn: [0; 4],
        tags: Vec::new(),
        cover: Cover::Plain,
        kind: Kind::Novel,
        rating: None,
        by: None,
        shelf_mark: None,
        key: uuid::Uuid::nil(),
        weight: 0.0,
        position: 0,
        offset: 0,
        flags: Vec::new(),
        notes: Vec::new(),
        chapters: Vec::new(),
        covers: Vec::new(),
        pair: (0, String::new()),
        boxed: Box::new(Author {
            name: String::new(),
            born: None,
        }),
        nothing: (),
        never_seen: Vec::new(),
        stroke: Vec::new(),
        last_dot: None,
        pin: Pin::try_new(0, 0.0).expect("a row of the shelf"),
        pen_path: Vec::new(),
        sides: Sides {
            left: Cover::Plain,
            right: Cover::Plain,
            on: Cover::Plain,
            r#in: Cover::Plain,
            fb: Cover::Plain,
        },
    }
}

/// The book alone, written by its generated writer as a buffer's root.
fn book_bytes(book: &Book) -> Vec<u8> {
    let mut fbb = FlatBufferBuilder::new();
    let root = WriteFlat::<FieldKey>::write_flat(book, &mut fbb);
    finish(fbb, root)
}

fn book_read(bytes: &[u8]) -> Result<Book, amboss_core::flat::FlatError> {
    let buffer = FlatBuffer::new(bytes);
    <Book as ReadFlat<FieldKey>>::read_flat(buffer.root()?)
}

/// A table of one field at slot 0 holding `value`.
fn holding(fbb: &mut FlatBufferBuilder<'_>, value: TableOffset) -> TableOffset {
    let start = fbb.start_table();
    fbb.push_slot_always(4, value);
    fbb.end_table(start)
}

/// A table whose only field, at slots 0 and 1, is the union `value`.
fn holding_union(fbb: &mut FlatBufferBuilder<'_>, value: UnionOffset) -> TableOffset {
    let start = fbb.start_table();
    fbb.push_slot::<u8>(4, value.tag, 0);
    fbb.push_slot_always(6, value.value);
    fbb.end_table(start)
}

/// An `EventMessage` (or a `QueryMessage`) as the schema lays it out: the
/// model's union (`Event_ShelfModel`, tag 1) around the call's union
/// (`ShelfModelCommand_<Call>`, `tag`) around the call's table.
fn message(
    fbb: &mut FlatBufferBuilder<'_>,
    model_tag: u8,
    call_tag: u8,
    call: TableOffset,
) -> TableOffset {
    let model = holding_union(fbb, UnionOffset::new(call_tag, call));
    holding_union(fbb, UnionOffset::new(model_tag, model))
}

/// The tags of `union ShelfModelCommand { AddBook, Clear, Label, Retitle }`.
const ADD_BOOK: u8 = 1;
const CLEAR: u8 = 2;
const LABEL: u8 = 3;
const RETITLE: u8 = 4;

fn add_book_message(book: &Book) -> Vec<u8> {
    let mut fbb = FlatBufferBuilder::new();
    let book = WriteFlat::<FieldKey>::write_flat(book, &mut fbb);
    let call = holding(&mut fbb, book);
    let root = message(&mut fbb, 1, ADD_BOOK, call);
    finish(fbb, root)
}

fn add_book_of(events: Result<Events, ProcessingError>) -> Book {
    match events {
        Ok(Events::ShelfModelCommand(command)) => match *command {
            ShelfModelCommand::AddBook(book) => book,
            other => panic!("not an add_book: {other:?}"),
        },
        other => panic!("not a command: {other:?}"),
    }
}

/// A `Title` table holding `text`: what a shell sends, unchecked.
fn title_table(fbb: &mut FlatBufferBuilder<'_>, text: &str) -> TableOffset {
    let text = fbb.create_string(text);
    let start = fbb.start_table();
    fbb.push_slot_always(4, text);
    fbb.end_table(start)
}

fn retitle_message(title: &str, kinds: &[(Kind, u8)]) -> Vec<u8> {
    let mut fbb = FlatBufferBuilder::new();
    let title = title_table(&mut fbb, title);
    let entries: Vec<TableOffset> = kinds
        .iter()
        .map(|(kind, count)| {
            let kind = WriteFlat::<FieldKey>::write_flat(kind, &mut fbb);
            let start = fbb.start_table();
            fbb.push_slot::<u8>(4, kind, 0);
            fbb.push_slot::<u8>(6, *count, 0);
            fbb.end_table(start)
        })
        .collect();
    let kinds = fbb.create_vector(&entries);
    let start = fbb.start_table();
    fbb.push_slot_always(4, title);
    fbb.push_slot_always(6, kinds);
    let call = fbb.end_table(start);
    let root = message(&mut fbb, 1, RETITLE, call);
    finish(fbb, root)
}

/// The shelf view holding every shape that goes out, its maps and sets
/// filled in the order `order` gives the spots.
fn shelf_view(order: impl Iterator<Item = u8>) -> ShelfView {
    let mut labels = HashMap::new();
    let mut by_id = HashMap::new();
    let mut ids = HashSet::new();
    let mut spots = HashSet::new();
    let mut covers_by_shelf = HashMap::new();
    for at in order {
        let spot = Spot {
            row: at / 16,
            column: at % 16,
        };
        labels.insert(spot, format!("label {at}"));
        spots.insert(spot);
        let id = BookId(u32::from(at) * 31 % 200);
        ids.insert(id);
        by_id.insert(id, Book { id, ..blank() });
        covers_by_shelf.insert(format!("shelf {at}"), vec![Cover::Printed(at.to_string())]);
    }
    ShelfView {
        books: vec![emma(), blank()],
        labels,
        by_id,
        ids,
        spots,
        kinds: BTreeMap::from([(Kind::Poem, 2), (Kind::Novel, 1)]),
        title: Title::try_new("The shelf".to_string()).ok(),
        covers_by_shelf,
    }
}

fn written_view(view: ShelfView) -> Vec<u8> {
    QueryOutcome::ViewsQueryOutcome(ViewsQueryOutcome::Shelf(view))
        .to_flat()
        .expect("a view crosses to the shells")
}

// Scenario: a book holding a value in every shape – scalars of every width,
// a platform integer, a string, bytes, a fixed array, a UUID, a union with
// data, an enum, options of a scalar, a table and a string, vectors of
// scalars, strings, options, vectors and unions, a tuple, a box, a unit,
// structs inline: a vector of them, an optional one, a validated one,
// options of one in a vector – written by the generated writer, is read
// back by the generated reader as it was.
#[test]
fn a_book_written_reads_back_as_it_was() {
    assert_eq!(book_read(&book_bytes(&emma())), Ok(emma()));
}

// Scenario: a book whose fields hold their defaults – absent options, empty
// vectors, a fieldless variant – reads back as it was too.
#[test]
fn a_book_of_defaults_reads_back_as_it_was() {
    assert_eq!(book_read(&book_bytes(&blank())), Ok(blank()));
}

// Scenario: a shell's `add_book`, laid out as the schema says – the
// message, the model's union, the call's union, the call's table – is the
// command `ShelfModelCommand::AddBook` with the book it holds.
#[test]
fn a_command_message_is_the_command_it_names() {
    assert_eq!(
        add_book_of(Events::from_flat(&add_book_message(&emma()))),
        emma()
    );
}

// Scenario: a call without parameters is a table without fields.
#[test]
fn a_command_without_parameters_reads() {
    let mut fbb = FlatBufferBuilder::new();
    let call = empty_table(&mut fbb);
    let root = message(&mut fbb, 1, CLEAR, call);
    let bytes = finish(fbb, root);
    assert!(matches!(
        Events::from_flat(&bytes),
        Ok(Events::ShelfModelCommand(command)) if matches!(*command, ShelfModelCommand::Clear)
    ));
}

// Scenario: a command's maps and sets – keyed by a struct, by a newtype, by
// a string with vectors of unions as values – read into the collections
// the parameters name.
#[test]
fn a_command_of_maps_and_sets_reads_them() {
    let mut fbb = FlatBufferBuilder::new();
    let spot = Spot { row: 1, column: 2 };
    let key = WriteFlat::<FieldKey>::write_flat(&spot, &mut fbb);
    let label = fbb.create_string("top left");
    let start = fbb.start_table();
    push_struct(&mut fbb, 4, key);
    fbb.push_slot_always(6, label);
    let label_entry = fbb.end_table(start);
    let labels = fbb.create_vector(&[label_entry]);
    let ids = fbb.create_vector(&[3u32, 5]);
    let shelf = fbb.create_string("north");
    let printed = WriteFlat::<FieldKey>::write_flat(&Cover::Printed("red".to_string()), &mut fbb);
    let cover_entry = holding_union(&mut fbb, printed);
    let covers = fbb.create_vector(&[cover_entry]);
    let start = fbb.start_table();
    fbb.push_slot_always(4, shelf);
    fbb.push_slot_always(6, covers);
    let shelf_entry = fbb.end_table(start);
    let covers = fbb.create_vector(&[shelf_entry]);
    let start = fbb.start_table();
    fbb.push_slot_always(4, labels);
    fbb.push_slot_always(6, ids);
    fbb.push_slot_always(8, covers);
    let call = fbb.end_table(start);
    let root = message(&mut fbb, 1, LABEL, call);
    let bytes = finish(fbb, root);
    match Events::from_flat(&bytes) {
        Ok(Events::ShelfModelCommand(command)) => match *command {
            ShelfModelCommand::Label(labels, ids, covers) => {
                assert_eq!(labels, HashMap::from([(spot, "top left".to_string())]));
                assert_eq!(ids, HashSet::from([BookId(3), BookId(5)]));
                assert_eq!(
                    covers,
                    HashMap::from([("north".to_string(), vec![Cover::Printed("red".to_string())])])
                );
            }
            other => panic!("not a label: {other:?}"),
        },
        other => panic!("not a command: {other:?}"),
    }
}

// Scenario: a type keeping an invariant is made by the constructor it
// names (`#[amboss::validated(by = try_new)]`): a title the constructor takes
// arrives as it made it, trimmed, beside a map keyed by an enum.
#[test]
fn a_type_keeping_an_invariant_is_made_by_its_constructor() {
    match Events::from_flat(&retitle_message(
        "  Persuasion ",
        &[(Kind::Poem, 2), (Kind::Essay, 1)],
    )) {
        Ok(Events::ShelfModelCommand(command)) => match *command {
            ShelfModelCommand::Retitle(title, kinds) => {
                assert_eq!(title.text(), "Persuasion");
                assert_eq!(kinds, BTreeMap::from([(Kind::Poem, 2), (Kind::Essay, 1)]));
            }
            other => panic!("not a retitle: {other:?}"),
        },
        other => panic!("not a command: {other:?}"),
    }
}

// Scenario: a title its constructor refuses makes the whole command
// refused, naming the parameter and the type, with the constructor's
// reason and its error, kept for the app's wording.
#[test]
fn a_value_its_constructor_refuses_refuses_the_command() {
    match Events::from_flat(&retitle_message("   ", &[])) {
        Err(ProcessingError::RefusedArgument {
            field,
            reason,
            refusal,
        }) => {
            assert_eq!(field, "ShelfModel::retitle.title (Title)");
            assert_eq!(reason, "a title holds more than blanks");
            assert_eq!(refusal.error::<TitleRefused>(), Some(&TitleRefused::Blank));
        }
        other => panic!("not refused: {other:?}"),
    }
}

// Scenario: a command message cut short anywhere is read or refused,
// never a panic; cut before its end it is refused as malformed.
#[test]
fn a_command_cut_short_is_refused_without_a_panic() {
    let bytes = add_book_message(&emma());
    for len in 0..bytes.len() {
        let cut = &bytes[..len];
        let read = std::panic::catch_unwind(|| Events::from_flat(cut).is_ok());
        assert!(read.is_ok(), "reading the first {len} bytes panicked");
    }
    assert!(matches!(
        Events::from_flat(&bytes[..bytes.len() / 2]),
        Err(ProcessingError::Malformed { .. })
    ));
}

// Scenario: any byte of a command message changed to any value is read or
// refused, never a panic.
#[test]
fn a_changed_command_byte_never_panics() {
    let bytes = add_book_message(&emma());
    for at in 0..bytes.len() {
        for value in [0x00, 0x01, 0x7f, 0x80, 0xfe, 0xff] {
            let mut changed = bytes.clone();
            changed[at] = value;
            let read = std::panic::catch_unwind(|| Events::from_flat(&changed).is_ok());
            assert!(read.is_ok(), "byte {at} as {value:#x} panicked");
        }
    }
}

// Scenario: a model tag or a call tag the schema does not hold – the
// internal command `tidied` is in no message, so its tag 5 is unknown – is
// refused as malformed, named.
#[test]
fn an_unknown_tag_is_refused() {
    let mut fbb = FlatBufferBuilder::new();
    let call = empty_table(&mut fbb);
    let root = message(&mut fbb, 1, 6, call);
    let bytes = finish(fbb, root);
    match Events::from_flat(&bytes) {
        Err(ProcessingError::Malformed { reason }) => {
            assert!(reason.contains("ShelfModelCommand"), "{reason}");
        }
        other => panic!("not refused: {other:?}"),
    }
    let mut fbb = FlatBufferBuilder::new();
    let call = empty_table(&mut fbb);
    let root = message(&mut fbb, 2, CLEAR, call);
    let bytes = finish(fbb, root);
    assert!(matches!(
        Events::from_flat(&bytes),
        Err(ProcessingError::Malformed { .. })
    ));
}

// Scenario: bytes of no message at all, and a message without its
// command, are refused as malformed.
#[test]
fn bytes_of_no_message_are_refused() {
    assert!(matches!(
        Events::from_flat(&[]),
        Err(ProcessingError::Malformed { .. })
    ));
    assert!(matches!(
        Events::from_flat(b"not a flatbuffer"),
        Err(ProcessingError::Malformed { .. })
    ));
    let mut fbb = FlatBufferBuilder::new();
    let root = empty_table(&mut fbb);
    let bytes = finish(fbb, root);
    match Events::from_flat(&bytes) {
        Err(ProcessingError::Malformed { reason }) => {
            assert_eq!(reason, "`EventMessage.event` is missing");
        }
        other => panic!("not refused: {other:?}"),
    }
}

// Scenario: a shell's query names the query and its parameter.
#[test]
fn a_query_message_is_the_query_it_names() {
    let mut fbb = FlatBufferBuilder::new();
    let kind = WriteFlat::<FieldKey>::write_flat(&Kind::Essay, &mut fbb);
    let start = fbb.start_table();
    fbb.push_slot::<u8>(4, kind, 0);
    let call = fbb.end_table(start);
    // `union ShelfModelQuery { Count, Find }`: `count` is tag 1.
    let root = message(&mut fbb, 1, 1, call);
    let bytes = finish(fbb, root);
    assert!(matches!(
        Queries::from_flat(&bytes),
        Ok(Queries::ShelfModelQuery(ShelfModelQuery::Count(
            Kind::Essay
        )))
    ));
}

// Scenario: two views of one content whose maps and sets were filled in
// opposite orders – each `HashMap` with its own random iteration order –
// write equal bytes: entries go out sorted, by the key's `Ord` where it has
// one, else by the key's written bytes.
#[test]
fn equal_maps_write_equal_bytes() {
    let forwards = written_view(shelf_view(0..=255));
    let backwards = written_view(shelf_view((0..=255).rev()));
    assert_eq!(forwards, backwards);
}

// Scenario: a query's result goes out as its outcome's table; a query
// returning the whole model (`snapshot`) does not cross to the shells.
#[test]
fn a_query_result_crosses_and_a_snapshot_does_not() {
    let bytes = QueryOutcome::ShelfModelQueryOutcome(ShelfModelQueryOutcome::Count(3))
        .to_flat()
        .expect("a count crosses");
    let buffer = FlatBuffer::new(&bytes);
    assert_eq!(
        buffer.root().and_then(|root| root.scalar::<u32>(4, 0)),
        Ok(3)
    );
    let snapshot =
        QueryOutcome::ShelfModelQueryOutcome(ShelfModelQueryOutcome::Snapshot(Default::default()));
    assert_eq!(snapshot.to_flat(), None);
}

// Scenario: a model's error goes out as an `ErrorMessage`: the union of the
// app's errors (the model's error first, tag 1) around the model's union
// (`Full`, tag 2) around its fields, and beside it the error's display
// text – what a shell shows of an error that is no refusal.
#[test]
fn an_error_crosses_with_its_fields() {
    let error = ProcessingError::ShelfModelProcessingError(ShelfModelProcessingError::Full {
        shelf: "north".to_string(),
        books: 40,
    });
    let bytes = error.to_flat();
    let buffer = FlatBuffer::new(&bytes);
    let read = buffer.root().and_then(|message| {
        let app = message.union(4, 6)?.expect("the error");
        let model = app.table.union(4, 6)?.expect("the model's error");
        let shelf = model.table.string(4)?.map(str::to_string);
        let books = model.table.scalar::<u32>(6, 0)?;
        let text = message.string(8)?.map(str::to_string);
        Ok((app.tag, model.tag, shelf, books, text))
    });
    assert_eq!(
        read,
        Ok((1, 2, Some("north".to_string()), 40, Some(error.to_string())))
    );
    assert_eq!(
        error.to_string(),
        "Error during processing: the shelf north is full at 40 books"
    );
}

/// The arguments of `books_of` as the schema lays them out:
/// `ViewArgs_BooksOf { kind: Kind; from: OptU32; titled: Title; }`.
fn books_of_args(kind: Kind, from: Option<u32>, titled: Option<&str>) -> Vec<u8> {
    let mut fbb = FlatBufferBuilder::new();
    let from = from.map(|from| {
        let start = fbb.start_table();
        fbb.push_slot::<u32>(4, from, 0);
        fbb.end_table(start)
    });
    let titled = titled.map(|text| title_table(&mut fbb, text));
    let kind = WriteFlat::<FieldKey>::write_flat(&kind, &mut fbb);
    let start = fbb.start_table();
    fbb.push_slot::<u8>(4, kind, 0);
    if let Some(from) = from {
        fbb.push_slot_always(6, from);
    }
    if let Some(titled) = titled {
        fbb.push_slot_always(8, titled);
    }
    let root = fbb.end_table(start);
    finish(fbb, root)
}

// Scenario: a shell pulls `books_of` by its kind (`ViewKind as u16`) with
// its arguments – a kind, an optional position, an optional title made by
// its constructor –; they read as the view query they name, an absent
// option as `None`.
#[test]
fn a_views_arguments_read_as_the_view_they_name() {
    let kind = ViewKind::BooksOf as u16;
    let read = ViewsQuery::from_flat(kind, &books_of_args(Kind::Essay, Some(2), Some(" Emma ")));
    assert!(
        matches!(
            &read,
            Ok(ViewsQuery::BooksOf(Kind::Essay, Some(2), Some(title))) if title.text() == "Emma"
        ),
        "{read:?}"
    );
    let read = ViewsQuery::from_flat(kind, &books_of_args(Kind::Poem, None, None));
    assert!(
        matches!(read, Ok(ViewsQuery::BooksOf(Kind::Poem, None, None))),
        "{read:?}"
    );
}

// Scenario: the kinds are the views' places in `ViewKind::ALL`, both ways;
// a view without parameters takes no argument bytes – any are refused –,
// and a kind no view has is refused.
#[test]
fn a_view_is_named_by_its_kind_and_takes_only_its_arguments() {
    for view in ViewKind::ALL {
        assert_eq!(ViewKind::from_u16(view as u16), Some(view));
    }
    assert_eq!(ViewKind::from_u16(ViewKind::ALL.len() as u16), None);
    assert!(matches!(
        ViewsQuery::from_flat(ViewKind::Shelf as u16, &[]),
        Ok(ViewsQuery::Shelf)
    ));
    let read = ViewsQuery::from_flat(ViewKind::Shelf as u16, &[4, 0, 0, 0]);
    assert!(
        matches!(&read, Err(ProcessingError::Malformed { reason }) if reason.contains("`shelf` takes no arguments")),
        "{read:?}"
    );
    let read = ViewsQuery::from_flat(999, &[]);
    assert!(
        matches!(&read, Err(ProcessingError::Malformed { reason }) if reason.contains("999")),
        "{read:?}"
    );
}

// Scenario: a title its constructor refuses refuses the pull, naming the
// view's parameter; arguments cut short anywhere are read or refused,
// never a panic.
#[test]
fn a_views_arguments_refused_or_cut_short_never_panic() {
    let kind = ViewKind::BooksOf as u16;
    let read = ViewsQuery::from_flat(kind, &books_of_args(Kind::Novel, None, Some("  ")));
    assert!(
        matches!(&read, Err(ProcessingError::RefusedArgument { field, .. }) if field == "Views::books_of.titled (Title)"),
        "{read:?}"
    );
    let bytes = books_of_args(Kind::Novel, Some(1), Some("Emma"));
    for len in 0..bytes.len() {
        let _ = ViewsQuery::from_flat(kind, bytes.get(..len).expect("a prefix"));
    }
}

// Scenario: a view's outcome writes the bytes the umbrella `QueryOutcome`
// writes for it.
#[test]
fn a_views_outcome_writes_what_the_query_outcome_writes() {
    let titles = ViewsQueryOutcome::Titles(vec!["Emma".to_string()]);
    let bytes = titles.to_flat(&FixturePhrasing);
    assert_eq!(
        QueryOutcome::ViewsQueryOutcome(titles).to_flat(),
        Some(bytes)
    );
}

// Scenario: a struct of fixed-size fields is its bytes at flatc's offsets –
// each field at the next offset of its own alignment, the padding zero, the
// size a multiple of the largest field's –: a dot of floats, an enum and an
// array, a validated pin whose `f64` aligns it to 8.
#[test]
fn a_struct_is_its_bytes_at_flatcs_offsets() {
    let mut fbb = FlatBufferBuilder::new();
    let brush = WriteFlat::<FieldKey>::write_flat(&brush_dot(), &mut fbb);
    let pen = WriteFlat::<FieldKey>::write_flat(&pen_dot(), &mut fbb);
    let pin = WriteFlat::<FieldKey>::write_flat(&pin(), &mut fbb);
    assert_eq!(brush.bytes(), &BRUSH_DOT);
    assert_eq!(pen.bytes(), &PEN_DOT);
    assert_eq!(pin.bytes(), &PIN);
}

// Scenario: the view `first_stroke` – two dots in a vector, rooted in the
// wrapper `View_FirstStroke { value: [Dot] }` – is laid out as flatc lays it
// out, byte for byte: the root offset, two bytes of padding, the vtable,
// the table, its offset to the vector, the length, then the two dots as
// one block of their bytes, the first at a multiple of their alignment 4.
// The generated reader reads the dots back from the block.
#[test]
fn a_vector_of_structs_is_one_block_laid_out_as_flatc_lays_it_out() {
    let bytes =
        ViewsQueryOutcome::FirstStroke(vec![brush_dot(), pen_dot()]).to_flat(&FixturePhrasing);
    let mut expected = vec![
        12, 0, 0, 0, // the root table at 12
        0, 0, // padding: the root aligned to 4
        6, 0, 8, 0, 4, 0, // the vtable: 6 bytes, a table of 8, `value` at 4
        6, 0, 0, 0, // the table: its vtable 6 bytes before it
        4, 0, 0, 0, // `value`: the vector 4 bytes on
        2, 0, 0, 0, // the vector's length
    ];
    expected.extend_from_slice(&BRUSH_DOT);
    expected.extend_from_slice(&PEN_DOT);
    assert_eq!(bytes, expected);
    let buffer = FlatBuffer::new(&bytes);
    let read: Result<Vec<Dot>, _> = buffer.root().and_then(|root| {
        root.vector(4)?
            .expect("the dots")
            .structs(20)?
            .map(<Dot as ReadFlat<FieldKey>>::read_flat)
            .collect()
    });
    assert_eq!(read, Ok(vec![brush_dot(), pen_dot()]));
}

// Scenario: a vector of two structs aligned to 8 – pins, an `f64` each –,
// held by a table: the block starts at a multiple of 8, the length right
// before it; the root offset is padded so the buffer's end keeps the 8.
#[test]
fn a_vector_of_structs_aligned_to_8_starts_at_a_multiple_of_8() {
    let mut fbb = FlatBufferBuilder::new();
    let deep = Pin::try_new(7, -1.25).expect("a row of the shelf");
    let pins = [pin(), deep].map(|pin| WriteFlat::<FieldKey>::write_flat(&pin, &mut fbb));
    let vector = struct_vector(&mut fbb, &pins);
    let start = fbb.start_table();
    fbb.push_slot_always(4, vector);
    let root = fbb.end_table(start);
    let bytes = finish(fbb, root);
    let mut expected = vec![
        12, 0, 0, 0, // the root table at 12
        0, 0, // padding: the root aligned to the buffer's 8
        6, 0, 8, 0, 4, 0, // the vtable
        6, 0, 0, 0, // the table
        4, 0, 0, 0, // the vector 4 bytes on
        2, 0, 0, 0, // its length, at 20: the block at 24
    ];
    expected.extend_from_slice(&PIN);
    expected.extend_from_slice(&[7, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0xf4, 0xbf]);
    assert_eq!(bytes, expected);
}

/// Where `part` first begins in `bytes`.
fn place_of(bytes: &[u8], part: &[u8]) -> usize {
    bytes
        .windows(part.len())
        .position(|window| window == part)
        .expect("the part is in the bytes")
}

// Scenario: a shell's struct is checked as a table is: a pin on a row the
// shelf lacks – its byte changed in the message – refuses the command with
// its validating function's reason and error, naming the type; a dot whose tool is a
// value this build does not know refuses it as malformed, naming the enum.
#[test]
fn a_struct_a_shell_sends_is_checked() {
    let bytes = add_book_message(&emma());
    let mut changed = bytes.clone();
    changed[place_of(&bytes, &PIN)] = 9;
    match Events::from_flat(&changed) {
        Err(ProcessingError::RefusedArgument {
            field,
            reason,
            refusal,
        }) => {
            assert!(field.contains("(Pin)"), "{field}");
            assert_eq!(reason, "a shelf has the rows 0 to 7, not 9");
            assert_eq!(refusal.error::<PinRefused>().map(PinRefused::row), Some(9));
        }
        other => panic!("not refused: {other:?}"),
    }
    let mut changed = bytes.clone();
    let tool = place_of(&bytes, &BRUSH_DOT[..14]) + 12;
    changed[tool] = 7;
    match Events::from_flat(&changed) {
        Err(ProcessingError::Malformed { reason }) => {
            assert!(reason.contains("Tool"), "{reason}");
        }
        other => panic!("not refused: {other:?}"),
    }
}

/// What the shelf told: a phrase with values and one without.
fn notices() -> NoticesView {
    let shelved = ShelfNotice::Shelved {
        title: "Emma".to_string(),
        count: 3,
    };
    NoticesView {
        told: vec![shelved.clone(), ShelfNotice::Emptied],
        latest: Some(ShelfNotice::Emptied),
        first: Some(Told {
            notice: shelved,
            position: 1,
        }),
        count: 2,
    }
}

/// A phrase as the writer laid it out: its tag, and a shelved notice's
/// title and count – `TextPhrase_Shelved { title, count }`, the catalog's
/// slots.
fn phrase_read(
    union: Option<amboss_core::flat::FlatUnion<'_>>,
) -> Result<(u8, Option<String>, i64), amboss_core::flat::FlatError> {
    let union = union.expect("a phrase");
    Ok((
        union.tag,
        union.table.string(4)?.map(str::to_string),
        union.table.scalar::<i64>(6, 0)?,
    ))
}

// Scenario: a view holding worded values – in a vector, in an option and
// nested in a struct – is written with the phrasing the bridge hands:
// each value is the phrase of the fixture's catalog (`flat_fixture/locales`,
// `shelf-emptied` the first, `shelved` the second), its values in the
// phrase's table; the view's other fields as they are. Asked as a query,
// the view does not cross: only a pull is written with the phrasing.
#[test]
fn a_worded_value_crosses_as_its_phrase() {
    let outcome = ViewsQueryOutcome::Notices(notices());
    let bytes = outcome.to_flat(&FixturePhrasing);

    let buffer = FlatBuffer::new(&bytes);
    let read = buffer.root().and_then(|root| {
        let told = root
            .vector(4)?
            .expect("the notices told")
            .tables()?
            .into_iter()
            .map(|entry| phrase_read(entry.union(4, 6)?))
            .collect::<Result<Vec<_>, _>>()?;
        let latest = phrase_read(root.union(6, 8)?)?;
        let first = root.table(10)?.expect("the first notice");
        let first = (phrase_read(first.union(4, 6)?)?, first.scalar::<u32>(8, 9)?);
        Ok((told, latest, first, root.scalar::<u32>(12, 0)?))
    });
    let shelved = (2, Some("Emma".to_string()), 3);
    let emptied = (1, None, 0);
    assert_eq!(
        read,
        Ok((
            vec![shelved.clone(), emptied.clone()],
            emptied,
            (shelved, 1),
            2
        ))
    );
    assert_eq!(QueryOutcome::ViewsQueryOutcome(outcome).to_flat(), None);
}
