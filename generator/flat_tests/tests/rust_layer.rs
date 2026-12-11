//! The fixture's Rust typed layer – written by the app's codegen step into
//! `OUT_DIR` at this crate's build (`build.rs`), as a Rust shell's build
//! writes it, and included here as a shell includes it – against the
//! fixture's core: the layer reads what the core writes, the core reads
//! what the layer sends – what a shell opens the app with too –, and the
//! layer reads back what it wrote. No flatc.

#[allow(
    dead_code,
    clippy::large_enum_variant,
    reason = "the generated layer: all a shell may read and send, as the app holds it"
)]
mod layer {
    include!(concat!(env!("OUT_DIR"), "/fixture_layer.rs"));
    include!(concat!(env!("OUT_DIR"), "/text_phrase.rs"));
}

mod phrasing;
use phrasing::FixturePhrasing;

mod case;

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};

use amboss_core::OpenFailed;
use amboss_core::flat::flatbuffers::FlatBufferBuilder;
use amboss_core::flat::{ArgumentRefusal, FlatError};
use amboss_flat_fixture::api::{
    Events, ProcessingError as CoreError, Queries, QueryOutcome, ShelfModelCommand,
    ShelfModelQuery, ShelfModelQueryOutcome, ViewKind as CoreViewKind, ViewsQuery,
    ViewsQueryOutcome, open_answer_to_flat, open_from_flat, open_views_from_flat,
};
use amboss_flat_fixture::api::{
    OpenFailure as CoreOpenFailure, OpenOutcome as CoreOutcome, OpenView as CoreOpenView,
    OpenedView as CoreOpenedView,
};
use amboss_flat_fixture::domain::shelf_model as core;
use amboss_flat_fixture::views::{
    NoticesView as CoreNoticesView, ShelfView as CoreShelfView, Told as CoreTold,
};

use layer::{
    Author, Book, BookId, Cover, Dot, ErrorMessage, Event, EventMessage, Kind, NoticesView,
    OpenAnswer, OpenFailure, OpenMessage, OpenOutcome, OpenView, OpenViews, OpenedView,
    PhraseMessage, Pin, ProcessingError, QueryMessage, ShelfConstants, ShelfModelProcessingError,
    ShelfModelQueryOutcome_Count, ShelfModelQueryOutcome_Find, ShelfView, Sides, Spot, TextPhrase,
    Title, Told, Tool, View_FirstBook, View_FirstStroke, View_Titles, ViewArgs_BooksOf, ViewKind,
    shelf_model_event, shelf_model_queries, shell_open, view_args,
};

/// The dots of `emma`'s stroke, as the layer holds them.
fn dots() -> [Dot; 2] {
    [
        Dot {
            x: 1.5,
            y: -2.0,
            pressure: 0.25,
            tool: Tool::Brush,
            tilt: [0x0102, 0x0304],
        },
        Dot {
            x: 3.0,
            y: 4.5,
            pressure: 1.0,
            tool: Tool::Pen,
            tilt: [5, 6],
        },
    ]
}

/// [`dots`] as the core holds them.
fn core_dots() -> [core::Dot; 2] {
    [
        core::Dot {
            x: 1.5,
            y: -2.0,
            pressure: 0.25,
            tool: core::Tool::Brush,
            tilt: [0x0102, 0x0304],
        },
        core::Dot {
            x: 3.0,
            y: 4.5,
            pressure: 1.0,
            tool: core::Tool::Pen,
            tilt: [5, 6],
        },
    ]
}

/// Unions the `.fbs` names `amboss_<name>`, each a cover of its own, as the
/// layer holds them: under the app's names, `in` raw.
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

/// [`sides`] as the core holds them.
fn core_sides() -> core::Sides {
    core::Sides {
        left: core::Cover::Plain,
        right: core::Cover::Printed("right".to_string()),
        on: core::Cover::Painted {
            by: "on".to_string(),
            year: 1,
        },
        r#in: core::Cover::Printed("in".to_string()),
        fb: core::Cover::Painted {
            by: "fb".to_string(),
            year: 2,
        },
    }
}

/// A book of every shape, as the layer holds it.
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
        kind: Kind::Poem,
        rating: Some(5),
        by: Some(Author {
            name: "Jane Austen".to_string(),
            born: Some(1775),
        }),
        shelf_mark: Some("AUS-1".to_string()),
        key: 0x0123_4567_89ab_cdef_0123_4567_89ab_cdef_u128.to_be_bytes(),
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
        stroke: dots().to_vec(),
        last_dot: Some(dots()[1].clone()),
        pin: Pin { row: 3, depth: 0.5 },
        pen_path: vec![Some(dots()[0].clone()), None, Some(dots()[1].clone())],
        sides: sides(),
    }
}

/// [`emma`] as the core holds her.
fn core_emma() -> core::Book {
    core::Book {
        title: "Emma".to_string(),
        pages: 474,
        id: core::BookId(7),
        isbn: [9, 7, 8, 0],
        tags: vec!["novel".to_string(), "Austen".to_string()],
        cover: core::Cover::Painted {
            by: "Hugh Thomson".to_string(),
            year: 1896,
        },
        kind: core::Kind::Poem,
        rating: Some(5),
        by: Some(core::Author {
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
        covers: vec![core::Cover::Plain, core::Cover::Printed("blue".to_string())],
        pair: (2, "two".to_string()),
        boxed: Box::new(core::Author {
            name: "the editor".to_string(),
            born: None,
        }),
        nothing: (),
        never_seen: Vec::new(),
        stroke: core_dots().to_vec(),
        last_dot: Some(core_dots()[1]),
        pin: core::Pin::try_new(3, 0.5).expect("a row of the shelf"),
        pen_path: vec![Some(core_dots()[0]), None, Some(core_dots()[1])],
        sides: core_sides(),
    }
}

/// The bytes of `find`'s result – [`core_emma`] – as the core writes them.
fn found_by_the_core() -> Vec<u8> {
    QueryOutcome::ShelfModelQueryOutcome(ShelfModelQueryOutcome::Find(core_emma()))
        .to_flat()
        .expect("a book crosses")
}

/// A table holding the union `ProcessingError` at its first slots, its
/// member `tag` an empty table.
fn error_with_tag(tag: u8) -> Vec<u8> {
    let mut fbb = FlatBufferBuilder::new();
    let start = fbb.start_table();
    let member = fbb.end_table(start);
    let start = fbb.start_table();
    fbb.push_slot_always::<u8>(4, tag);
    fbb.push_slot_always(6, member.as_union_value());
    let root = fbb.end_table(start);
    amboss_core::flat::finish(fbb, root)
}

/// An empty table at the root: every field absent.
fn empty_root() -> Vec<u8> {
    let mut fbb = FlatBufferBuilder::new();
    let root = amboss_core::flat::empty_table(&mut fbb);
    amboss_core::flat::finish(fbb, root)
}

// Scenario: the result of `find` – a book of every shape: a newtype, a
// byte array, a UUID, a union, an enum, options of a scalar and of a
// table, a float, a `usize`, vectors of options, of vectors and of unions,
// a tuple, a box, `()` – written by the core's generated writer, read by
// the layer into its own types: as the core held it, every helper table
// folded.
#[test]
fn the_layer_reads_a_book_the_core_wrote() {
    let read = ShelfModelQueryOutcome_Find::from_bytes(&found_by_the_core());
    assert_eq!(read.map(|found| found.value), Ok(emma()));
}

// Scenario: the views as the core writes them – the shelf of maps and sets
// (keyed by a type without an order of its own, written sorted by its
// bytes; by a type deriving `Ord`; by an enum), a view rooted in its
// wrapper, an optional table in its wrapper – and a query's scalar result.
#[test]
fn the_layer_reads_the_views_and_a_query_result() {
    let core_shelf = CoreShelfView {
        books: vec![core_emma()],
        labels: HashMap::from([
            (core::Spot { row: 2, column: 1 }, "poems".to_string()),
            (core::Spot { row: 1, column: 9 }, "novels".to_string()),
        ]),
        by_id: HashMap::from([(core::BookId(7), core_emma())]),
        ids: HashSet::from([core::BookId(7), core::BookId(3)]),
        spots: HashSet::from([core::Spot { row: 1, column: 9 }]),
        kinds: BTreeMap::from([(core::Kind::Poem, 1), (core::Kind::Essay, 0)]),
        title: core::Title::try_new(" Shelf ".to_string()).ok(),
        covers_by_shelf: HashMap::from([(
            "top".to_string(),
            vec![core::Cover::Plain, core::Cover::Printed("red".to_string())],
        )]),
    };
    let bytes = QueryOutcome::ViewsQueryOutcome(ViewsQueryOutcome::Shelf(core_shelf))
        .to_flat()
        .expect("the shelf crosses");
    let shelf = ShelfView {
        books: vec![emma()],
        labels: BTreeMap::from([
            (Spot { row: 2, column: 1 }, "poems".to_string()),
            (Spot { row: 1, column: 9 }, "novels".to_string()),
        ]),
        by_id: BTreeMap::from([(BookId(7), emma())]),
        ids: BTreeSet::from([BookId(3), BookId(7)]),
        spots: BTreeSet::from([Spot { row: 1, column: 9 }]),
        kinds: BTreeMap::from([(Kind::Poem, 1), (Kind::Essay, 0)]),
        title: Some(Title {
            text: "Shelf".to_string(),
        }),
        covers_by_shelf: BTreeMap::from([(
            "top".to_string(),
            vec![Cover::Plain, Cover::Printed("red".to_string())],
        )]),
    };
    assert_eq!(ShelfView::from_bytes(&bytes), Ok(shelf));

    let titles = vec!["Emma".to_string(), "Persuasion".to_string()];
    let bytes = QueryOutcome::ViewsQueryOutcome(ViewsQueryOutcome::Titles(titles.clone()))
        .to_flat()
        .expect("a view crosses");
    assert_eq!(
        View_Titles::from_bytes(&bytes).map(|view| view.value),
        Ok(titles)
    );

    for (core_book, book) in [(Some(core_emma()), Some(emma())), (None, None)] {
        let bytes = QueryOutcome::ViewsQueryOutcome(ViewsQueryOutcome::FirstBook(core_book))
            .to_flat()
            .expect("a view crosses");
        assert_eq!(
            View_FirstBook::from_bytes(&bytes).map(|view| view.value),
            Ok(book)
        );
    }

    let bytes = QueryOutcome::ShelfModelQueryOutcome(ShelfModelQueryOutcome::Count(3))
        .to_flat()
        .expect("a count crosses");
    assert_eq!(
        ShelfModelQueryOutcome_Count::from_bytes(&bytes).map(|count| count.value),
        Ok(3)
    );
}

// Scenario: the errors a refused call hands – a model's, nested two unions
// deep, and a refusal – read as the layer's `ProcessingError`, each with
// the core error's display text as its `message`; a refusal's validating
// error stays in the core, its text crosses as the reason.
#[test]
fn the_layer_reads_the_errors_the_core_wrote() {
    let bytes = CoreError::ShelfModelProcessingError(core::ShelfModelProcessingError::NotFound(
        core::BookId(7),
    ))
    .to_flat();
    assert_eq!(
        ErrorMessage::from_bytes(&bytes).map(|message| (message.error, message.message)),
        Ok((
            ProcessingError::ShelfModelProcessingError(ShelfModelProcessingError::NotFound(
                BookId(7)
            )),
            "Error during processing: there is no book BookId(7)".to_string()
        ))
    );
    let bytes = CoreError::RefusedArgument {
        field: "ShelfModel::retitle.title (Title)".to_string(),
        reason: "a title holds more than blanks".to_string(),
        refusal: ArgumentRefusal::new(core::TitleRefused::Blank),
    }
    .to_flat();
    assert_eq!(
        ErrorMessage::from_bytes(&bytes).map(|message| (message.error, message.message)),
        Ok((
            ProcessingError::RefusedArgument {
                field: "ShelfModel::retitle.title (Title)".to_string(),
                reason: "a title holds more than blanks".to_string(),
            },
            "`ShelfModel::retitle.title (Title)` was refused: a title holds more than blanks"
                .to_string()
        ))
    );
}

// Scenario: bytes of a newer build – a union member or an enum value this
// build does not know – and bytes lacking what the core always writes – a
// table, a vector – are an error as soon as they are read, never a
// default; bytes cut short anywhere are read or refused, never a panic,
// and cut at half refused.
#[test]
fn what_this_build_cannot_take_is_an_error_when_read() {
    assert_eq!(
        ErrorMessage::from_bytes(&error_with_tag(99)),
        Err(FlatError::unknown_variant("ProcessingError", 99))
    );
    assert_eq!(Kind::of(7), Err(FlatError::unknown_variant("Kind", 7)));
    assert_eq!(
        ShelfModelQueryOutcome_Find::from_bytes(&empty_root()),
        Err(FlatError::missing("ShelfModelQueryOutcome_Find.value"))
    );
    assert_eq!(
        View_Titles::from_bytes(&empty_root()),
        Err(FlatError::missing("View_Titles.value"))
    );
    assert_eq!(
        ErrorMessage::from_bytes(&empty_root()),
        Err(FlatError::missing("ErrorMessage.error"))
    );
    let bytes = found_by_the_core();
    for len in 0..bytes.len() {
        let cut = bytes.get(..len).expect("a prefix");
        let read =
            std::panic::catch_unwind(|| ShelfModelQueryOutcome_Find::from_bytes(cut).is_ok());
        assert!(read.is_ok(), "reading the first {len} bytes panicked");
    }
    assert!(matches!(
        ShelfModelQueryOutcome_Find::from_bytes(bytes.get(..bytes.len() / 2).expect("a half")),
        Err(FlatError::Malformed(_))
    ));
}

// Scenario: what the layer sends – commands, queries, a view's arguments,
// written from its values – the core reads as the calls they name: a book
// of every shape, a title its validating function trims, maps keyed by an
// enum, by a type without an order of its own and by a string, a set of a
// newtype, an optional scalar's wrapper; the view's kind is the core's.
#[test]
fn the_core_reads_what_the_layer_sends() {
    assert!(matches!(
        Events::from_flat(&shelf_model_event::clear()),
        Ok(Events::ShelfModelCommand(command)) if matches!(*command, ShelfModelCommand::Clear)
    ));
    match Events::from_flat(&shelf_model_event::add_book(emma())) {
        Ok(Events::ShelfModelCommand(command)) => match *command {
            ShelfModelCommand::AddBook(book) => assert_eq!(book, core_emma()),
            other => panic!("not an add_book: {other:?}"),
        },
        other => panic!("not a command: {other:?}"),
    }
    let bytes = shelf_model_event::retitle(
        Title {
            text: " Persuasion ".to_string(),
        },
        BTreeMap::from([(Kind::Essay, 4), (Kind::Novel, 1)]),
    );
    match Events::from_flat(&bytes) {
        Ok(Events::ShelfModelCommand(command)) => match *command {
            ShelfModelCommand::Retitle(title, kinds) => {
                assert_eq!(title.text(), "Persuasion");
                assert_eq!(
                    kinds,
                    BTreeMap::from([(core::Kind::Essay, 4), (core::Kind::Novel, 1)])
                );
            }
            other => panic!("not a retitle: {other:?}"),
        },
        other => panic!("not a command: {other:?}"),
    }
    let bytes = shelf_model_event::label(
        BTreeMap::from([
            (Spot { row: 2, column: 1 }, "poems".to_string()),
            (Spot { row: 1, column: 9 }, "novels".to_string()),
        ]),
        BTreeSet::from([BookId(3), BookId(7)]),
        BTreeMap::from([("top".to_string(), vec![Cover::Plain])]),
    );
    match Events::from_flat(&bytes) {
        Ok(Events::ShelfModelCommand(command)) => match *command {
            ShelfModelCommand::Label(labels, ids, covers) => {
                assert_eq!(
                    labels,
                    HashMap::from([
                        (core::Spot { row: 2, column: 1 }, "poems".to_string()),
                        (core::Spot { row: 1, column: 9 }, "novels".to_string()),
                    ])
                );
                assert_eq!(ids, HashSet::from([core::BookId(3), core::BookId(7)]));
                assert_eq!(
                    covers,
                    HashMap::from([("top".to_string(), vec![core::Cover::Plain])])
                );
            }
            other => panic!("not a label: {other:?}"),
        },
        other => panic!("not a command: {other:?}"),
    }
    assert!(matches!(
        Queries::from_flat(&shelf_model_queries::count(Kind::Essay)),
        Ok(Queries::ShelfModelQuery(ShelfModelQuery::Count(
            core::Kind::Essay
        )))
    ));
    assert!(matches!(
        Queries::from_flat(&shelf_model_queries::find(BookId(7))),
        Ok(Queries::ShelfModelQuery(ShelfModelQuery::Find(
            core::BookId(7)
        )))
    ));
    let read = ViewsQuery::from_flat(
        ViewKind::BooksOf.value(),
        &view_args::books_of(
            Kind::Poem,
            Some(2),
            Some(Title {
                text: " Emma ".to_string(),
            }),
        ),
    );
    assert!(
        matches!(
            &read,
            Ok(ViewsQuery::BooksOf(core::Kind::Poem, Some(2), Some(title))) if title.text() == "Emma"
        ),
        "{read:?}"
    );
    for (kind, core_kind) in [
        (ViewKind::BooksOf, CoreViewKind::BooksOf),
        (ViewKind::FirstBook, CoreViewKind::FirstBook),
        (ViewKind::FirstStroke, CoreViewKind::FirstStroke),
        (ViewKind::Shelf, CoreViewKind::Shelf),
        (ViewKind::Titles, CoreViewKind::Titles),
    ] {
        assert_eq!(kind.value(), core_kind as u16);
    }
}

// Scenario: what the layer sends, read back by the layer – the message
// around a call, its model's and its call's member –, and a refusal the
// core makes of it: a title of blanks, named by the call's parameter.
#[test]
fn the_layer_reads_what_it_sent_and_the_core_refuses_what_it_must() {
    assert_eq!(
        EventMessage::from_bytes(&shelf_model_event::add_book(emma())),
        Ok(EventMessage {
            event: Event::ShelfModel {
                command: layer::ShelfModelCommand::AddBook { book: emma() }
            }
        })
    );
    assert_eq!(
        QueryMessage::from_bytes(&shelf_model_queries::find(BookId(7))),
        Ok(QueryMessage {
            query: layer::Query::ShelfModel {
                query: layer::ShelfModelQuery::Find { id: BookId(7) }
            }
        })
    );
    let args = ViewArgs_BooksOf {
        kind: Kind::Essay,
        from: None,
        titled: None,
    };
    assert_eq!(
        ViewArgs_BooksOf::from_bytes(&view_args::books_of(Kind::Essay, None, None)),
        Ok(args)
    );
    let blank = shelf_model_event::retitle(
        Title {
            text: "  ".to_string(),
        },
        BTreeMap::new(),
    );
    let refused = Events::from_flat(&blank).map(|_| ());
    let Err(error) = refused else {
        panic!("a title of blanks is read");
    };
    assert_eq!(
        ErrorMessage::from_bytes(&error.to_flat()).map(|message| message.error),
        Ok(ProcessingError::RefusedArgument {
            field: "ShelfModel::retitle.title (Title)".to_string(),
            reason: "a title holds more than blanks".to_string(),
        })
    );
    let off_the_shelf = Book {
        pin: Pin { row: 9, depth: 0.5 },
        ..emma()
    };
    let refused = Events::from_flat(&shelf_model_event::add_book(off_the_shelf)).map(|_| ());
    assert!(
        matches!(
            &refused,
            Err(CoreError::RefusedArgument { field, reason, .. })
                if field == "ShelfModel::add_book.book (Pin)"
                    && reason == "a shelf has the rows 0 to 7, not 9"
        ),
        "{refused:?}"
    );
}

// Scenario: a view of a vector of structs, as the core writes it, read by
// the layer from the one block: the dots as the core held them.
#[test]
fn the_layer_reads_a_vector_of_structs_the_core_wrote() {
    let bytes = ViewsQueryOutcome::FirstStroke(core_dots().to_vec()).to_flat(&FixturePhrasing);
    assert_eq!(
        View_FirstStroke::from_bytes(&bytes).map(|view| view.value),
        Ok(dots().to_vec())
    );
}

// Scenario: a view holding worded values – in a vector, in an option and
// nested in a struct –, written by the core with the phrasing its bridge
// hands, read by the layer: each value is the layer's `TextPhrase` of the
// phrase, the view's other fields as the core held them; the layer's
// phrase words as the app's catalog words it.
#[test]
fn the_layer_reads_a_worded_value_as_its_phrase() {
    let shelved = core::ShelfNotice::Shelved {
        title: "Emma".to_string(),
        count: 3,
    };
    let bytes = ViewsQueryOutcome::Notices(CoreNoticesView {
        told: vec![shelved.clone(), core::ShelfNotice::Emptied],
        latest: Some(core::ShelfNotice::Emptied),
        first: Some(CoreTold {
            notice: shelved,
            position: 1,
        }),
        count: 2,
    })
    .to_flat(&FixturePhrasing);
    let phrase = TextPhrase::Shelved {
        title: "Emma".to_string(),
        count: 3,
    };
    assert_eq!(
        NoticesView::from_bytes(&bytes),
        Ok(NoticesView {
            told: vec![phrase.clone(), TextPhrase::ShelfEmptied],
            latest: Some(TextPhrase::ShelfEmptied),
            first: Some(Told {
                notice: phrase.clone(),
                position: 1,
            }),
            count: 2,
        })
    );
    assert_eq!(
        phrase.text(phrasing::phrases::Language::from_tag("en")),
        "\u{201c}Emma\u{201d} shelved, 3 on the shelf"
    );
}

// Scenario: the layer sends a book pinned on a row the shelf lacks: the
// core's reader refuses the command – `Pin`'s validating function refused
// the pin, with its error –, and the app's wording, as a bridge words an
// emitted event's error, makes the phrase of that error, with its value.
// The layer reads the phrase the shell shows (a `PhraseMessage`) – its key
// and the row – and words it as the app's catalog does.
#[test]
fn a_refused_argument_crosses_as_its_phrase_with_its_values() {
    let off_the_shelf = Book {
        pin: Pin { row: 9, depth: 0.5 },
        ..emma()
    };
    let Err(error) = Events::from_flat(&shelf_model_event::add_book(off_the_shelf)) else {
        panic!("a pin on row 9 is read");
    };
    let phrase = phrasing::refusal(&error).expect("a refusal the user can answer");
    assert_eq!(phrase, phrasing::Phrase::WrongRow { row: 9 });

    let read = PhraseMessage::from_bytes(&amboss_i18n::to_flat(&phrase)).map(|read| read.phrase);
    assert_eq!(read, Ok(TextPhrase::WrongRow { row: 9 }));
    assert_eq!(
        TextPhrase::WrongRow { row: 9 }.text(phrasing::phrases::Language::from_tag("en")),
        "A shelf has the rows 0 to 7, not 9"
    );
    let blank = shelf_model_event::retitle(
        Title {
            text: "  ".to_string(),
        },
        BTreeMap::new(),
    );
    let Err(blank) = Events::from_flat(&blank) else {
        panic!("a title of blanks is read");
    };
    let other = CoreError::ShelfModelProcessingError(core::ShelfModelProcessingError::NotFound(
        core::BookId(7),
    ));
    assert_eq!(
        phrasing::refusal(&blank),
        None,
        "no phrase: it crosses as itself"
    );
    assert_eq!(phrasing::refusal(&other), None);
}

/// What a shell opens the fixture with, as the layer holds it.
fn opening(title: &str, kind: Option<Kind>) -> layer::Opening {
    layer::Opening {
        path: "/data/shelf.db".to_string(),
        first_title: Title {
            text: title.to_string(),
        },
        kind,
    }
}

// Scenario: what a shell opens the fixture with, written by the layer's
// `shell_open::message`, the core reads with `open_from_flat` – the title
// trimmed by its validating function, as a command's – and the layer reads
// back as the `OpenMessage` it wrote; a title of blanks is refused, named
// at `OpenMessage.open`; bytes that are no `OpenMessage` – none at all,
// cut at half – are malformed, never a panic.
#[test]
fn the_core_reads_the_open_message_the_layer_wrote() {
    let bytes = shell_open::message(opening(" Emma ", Some(Kind::Poem)));
    let opened = open_from_flat(&bytes).unwrap_or_else(|error| panic!("{error}"));
    assert_eq!(opened.path, "/data/shelf.db");
    assert_eq!(opened.first_title.text(), "Emma");
    assert_eq!(opened.kind, Some(core::Kind::Poem));
    assert_eq!(
        OpenMessage::from_bytes(&bytes),
        Ok(OpenMessage {
            open: opening(" Emma ", Some(Kind::Poem))
        })
    );
    let without_kind = open_from_flat(&shell_open::message(opening("Emma", None)));
    assert!(
        matches!(&without_kind, Ok(opened) if opened.kind.is_none()),
        "{without_kind:?}"
    );

    let refused = open_from_flat(&shell_open::message(opening("  ", None)));
    assert!(
        matches!(
            &refused,
            Err(CoreError::RefusedArgument { field, reason, refusal })
                if field == "OpenMessage.open (Title)"
                    && reason == "a title holds more than blanks"
                    && refusal.error::<core::TitleRefused>().is_some()
        ),
        "{refused:?}"
    );
    for malformed in [&[][..], &bytes[..bytes.len() / 2]] {
        let read = open_from_flat(malformed);
        assert!(
            matches!(&read, Err(CoreError::Malformed { .. })),
            "{} bytes: {read:?}",
            malformed.len()
        );
    }
}

// Scenario: the open's answer the core writes, the layer reads: the
// fixture's constants (`#[amboss::shell_start]`'s value – a palette of
// inline structs, a number, a string) beside the views pulled at the open,
// each with its kind, its arguments' digest where it was named with any,
// its bytes and their digest; a failed open's answer holds the constants
// too, beside the error, its text and why – a reason of the value 0
// (`StorageFull`), which the writer leaves out, among them.
#[test]
fn the_layer_reads_the_open_answer_the_core_wrote() {
    let swatch = |red, green, blue| layer::Swatch { red, green, blue };
    let constants = || ShelfConstants {
        palette: vec![
            swatch(200, 40, 40),
            swatch(40, 160, 60),
            swatch(30, 60, 220),
        ],
        margin: 12,
        format: "A5".to_string(),
    };
    let views = vec![
        CoreOpenedView {
            kind: CoreViewKind::Titles as u16,
            args_digest: None,
            bytes: vec![1, 2, 3],
            digest: [7; 16],
        },
        CoreOpenedView {
            kind: CoreViewKind::BooksOf as u16,
            args_digest: Some([9; 16]),
            bytes: vec![4, 5],
            digest: [8; 16],
        },
    ];
    let opened = open_answer_to_flat(&CoreOutcome::Opened { views });
    assert_eq!(
        OpenAnswer::from_bytes(&opened),
        Ok(OpenAnswer {
            constants: constants(),
            outcome: OpenOutcome::Opened {
                views: vec![
                    OpenedView {
                        kind: ViewKind::Titles.value(),
                        args_digest: None,
                        bytes: vec![1, 2, 3],
                        digest: [7; 16],
                    },
                    OpenedView {
                        kind: ViewKind::BooksOf.value(),
                        args_digest: Some([9; 16]),
                        bytes: vec![4, 5],
                        digest: [8; 16],
                    },
                ],
            },
        })
    );

    for (reason, read_reason, may_open_again) in [
        (
            CoreOpenFailure::ShellMistake,
            OpenFailure::ShellMistake,
            false,
        ),
        (CoreOpenFailure::StorageFull, OpenFailure::StorageFull, true),
        (CoreOpenFailure::Other, OpenFailure::Other, true),
    ] {
        let error = CoreError::Malformed {
            reason: "no OpenMessage".to_string(),
        };
        let failed = open_answer_to_flat(&CoreOutcome::from(Err(OpenFailed { reason, error })));
        let read = OpenAnswer::from_bytes(&failed).unwrap_or_else(|error| panic!("{error}"));
        assert_eq!(read.constants, constants());
        assert_eq!(
            read.outcome,
            OpenOutcome::Failed {
                error: ProcessingError::Malformed {
                    reason: "no OpenMessage".to_string()
                },
                message: "A shell's bytes are no message of the schema: no OpenMessage".to_string(),
                reason: read_reason,
                may_open_again,
            }
        );
    }
}

// Scenario: the views a shell names at its open, written by the layer's
// `shell_open::views`, the core reads with `open_views_from_flat` in the
// order named – a view with its arguments' bytes, one without –, and the
// layer reads back as the `OpenViews` it wrote; no bytes name no view,
// bytes that are no `OpenViews` are malformed.
#[test]
fn the_core_reads_the_views_the_layer_names_at_the_open() {
    let args = view_args::books_of(Kind::Poem, Some(3), None);
    let named = vec![
        OpenView {
            kind: ViewKind::Titles.value(),
            args: Vec::new(),
        },
        OpenView {
            kind: ViewKind::BooksOf.value(),
            args: args.clone(),
        },
    ];
    let bytes = shell_open::views(named.clone());
    assert_eq!(
        open_views_from_flat(&bytes).unwrap_or_else(|error| panic!("{error}")),
        [
            CoreOpenView {
                kind: CoreViewKind::Titles as u16,
                args: Vec::new(),
            },
            CoreOpenView {
                kind: CoreViewKind::BooksOf as u16,
                args,
            },
        ]
    );
    assert_eq!(
        OpenViews::from_bytes(&bytes),
        Ok(OpenViews { views: named })
    );
    assert_eq!(open_views_from_flat(&[]).ok(), Some(Vec::new()));
    let cut = open_views_from_flat(&bytes[..bytes.len() / 2]);
    assert!(matches!(&cut, Err(CoreError::Malformed { .. })), "{cut:?}");
}

/// The fixture's case ([`case::case`]), as the layer holds it.
fn layer_case() -> layer::Case {
    use layer::{Access, Case, CaseKey, CaseState, Combination, Hinge, Loan, Motto, Shade, Words};
    let key = || CaseKey(vec![171, 205, 239]);
    let loan = || Loan {
        borrower: "Ada Lovelace".to_string(),
        until: Some(1815),
        key: key(),
    };
    let combination = || Combination {
        left: 4711,
        right: 8128,
    };
    let word = || Access::Word {
        word: "swordfish".to_string(),
    };
    Case {
        label: "east wall".to_string(),
        state: CaseState::Unlocked(key()),
        states: vec![
            CaseState::Shut,
            CaseState::Unlocked(key()),
            CaseState::Lent {
                loan: loan(),
                shade: Shade::Dark,
            },
        ],
        key: key(),
        keys: vec![key(), key()],
        spare: Some(key()),
        by_shelf: BTreeMap::from([(1, key())]),
        pair: (2, key()),
        motto: Motto(Words {
            words: vec!["sesame".to_string()],
        }),
        loan: loan(),
        loans: vec![loan()],
        last_loan: Some(loan()),
        hinge: Hinge {
            combination: combination(),
            turns: 3,
        },
        combination: combination(),
        combinations: vec![combination()],
        shade: Shade::Dark,
        shades: vec![Shade::Light, Shade::Dark],
        access: word(),
        accesses: vec![
            Some(word()),
            None,
            Some(Access::Open),
            Some(Access::Key(key())),
        ],
    }
}

/// How the case prints, in the core and in the layer.
const PRINTED_CASE: &str = "Case { label: \"east wall\", state: Unlocked(CaseKey(withheld)), \
     states: [Shut, Unlocked(CaseKey(withheld)), \
     Lent { loan: Loan(withheld), shade: Shade(withheld) }], \
     key: CaseKey(withheld), keys: [CaseKey(withheld), CaseKey(withheld)], \
     spare: Some(CaseKey(withheld)), by_shelf: {1: CaseKey(withheld)}, \
     pair: (2, CaseKey(withheld)), motto: Motto(withheld), loan: Loan(withheld), \
     loans: [Loan(withheld)], last_loan: Some(Loan(withheld)), \
     hinge: Hinge { combination: Combination(withheld), turns: 3 }, \
     combination: Combination(withheld), combinations: [Combination(withheld)], \
     shade: Shade(withheld), shades: [Shade(withheld), Shade(withheld)], \
     access: Access(withheld), accesses: [Some(Access(withheld)), None, \
     Some(Access(withheld)), Some(Access(withheld))] }";

// Scenario: the case – withheld types of every shape, in a field, a list,
// an option, a map, a tuple, a struct, an unmarked union's payload, over an
// unmarked table – as the core writes it, read by the layer: every value
// whole, equal to one a shell makes itself, another key not equal. Printed,
// in the core and in the layer alike, each withheld value is its type's
// name and "withheld" – an enum's case and a union's member not named
// either –, the values that are not withheld as ever; in a result, an
// `Ok`'s and an `Err`'s, too.
#[test]
fn the_layer_reads_a_withheld_value_whole_and_prints_none() {
    let core_case = case::case();
    let bytes = ViewsQueryOutcome::WallCase(Some(core_case.clone())).to_flat(&FixturePhrasing);
    let read = layer::View_WallCase::from_bytes(&bytes)
        .expect("the case reads")
        .value
        .expect("a case");
    assert!(read == layer_case(), "the case is read as another");
    assert!(read.key.0 == case::key().0, "the key is read as another");
    assert!(read.key != layer::CaseKey(vec![171, 205, 238]));
    assert!(read.shades.contains(&layer::Shade::Dark));
    assert!(
        read.combination
            < layer::Combination {
                left: 4711,
                right: 8129
            }
    );

    assert_eq!(format!("{core_case:?}"), PRINTED_CASE);
    assert_eq!(format!("{read:?}"), PRINTED_CASE);
    case::assert_withheld(&format!("{core_case:#?}"));
    case::assert_withheld(&format!("{read:#?}"));
    let opened: Result<layer::CaseKey, layer::Access> = Ok(read.key.clone());
    let refused: Result<layer::CaseKey, layer::Access> = Err(read.access.clone());
    assert_eq!(
        format!("{opened:?} {refused:?}"),
        "Ok(CaseKey(withheld)) Err(Access(withheld))"
    );

    let core_access =
        QueryOutcome::ShelfModelQueryOutcome(ShelfModelQueryOutcome::WayIn(Some(core_case.access)));
    case::assert_withheld(&format!("{core_access:?}"));
    let bytes = core_access.to_flat().expect("an access crosses");
    let way_in = layer::ShelfModelQueryOutcome_WayIn::from_bytes(&bytes).expect("it reads");
    assert!(way_in.value == Some(read.access));
    assert_eq!(
        format!("{way_in:?}"),
        "ShelfModelQueryOutcome_WayIn { value: Some(Access(withheld)) }"
    );
}

// Scenario: an event that carries withheld values, sent by the layer: the
// core reads each as the shell held it. The event prints none of them – as
// the core holds it, which the runtime logs, and as the layer reads back
// what it sent.
#[test]
fn an_event_of_withheld_values_crosses_whole_and_prints_none() {
    let sent = layer_case();
    let key = sent.key.clone();
    let bytes = shelf_model_event::seal_case(
        sent,
        key.clone(),
        vec![key],
        Some(layer::Access::Word {
            word: "swordfish".to_string(),
        }),
    );

    let received = Events::from_flat(&bytes).expect("the event reads");
    let printed = format!("{received:?}");
    case::assert_withheld(&printed);
    assert!(
        printed.ends_with(", CaseKey(withheld), [CaseKey(withheld)], Some(Access(withheld))))"),
        "{printed}"
    );
    case::assert_withheld(&format!("{received:#?}"));
    let Events::ShelfModelCommand(command) = received;
    match *command {
        ShelfModelCommand::SealCase(case, key, spares, access) => {
            assert!(case == case::case(), "the case is read as another");
            assert!(key == case::key() && spares == [case::key()]);
            assert!(access == Some(case.access));
        }
        other => panic!("not a seal_case: {other:?}"),
    }

    let message = EventMessage::from_bytes(&bytes).expect("the layer reads what it sent");
    case::assert_withheld(&format!("{message:?}"));
}
