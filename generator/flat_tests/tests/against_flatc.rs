//! The writers and readers the generator wrote for the fixture, checked
//! against `flatc`'s Rust readers and builders of the schema the generator
//! emitted (`FLAT_SCHEMA` with the phrases' part of the fixture's catalog,
//! compiled by `build.rs`): what the writer writes
//! `flatc`'s verifier takes and its readers read as it was; what `flatc`'s
//! builders write the generated reader reads as the command it names. Left
//! out without `flatc` 25.9.23 on the path (the dev shell has it).
#![cfg(not(flatc_missing))]

use std::collections::{BTreeMap, HashMap, HashSet};

use flatbuffers::{FlatBufferBuilder, UnionWIPOffset, WIPOffset};

use amboss_flat_fixture::api::{
    Events, ProcessingError, Queries, QueryOutcome, ShelfModelCommand, ShelfModelQuery,
    ViewsQueryOutcome,
};
use amboss_flat_fixture::domain::shelf_model::{
    Author, Book, BookId, Cover, Dot, Kind, Pin, ShelfModelProcessingError, ShelfNotice, Sides,
    Spot, Title, TitleRefused, Tool,
};
use amboss_flat_fixture::views::{NoticesView, ShelfView, Told};

mod phrasing;
use phrasing::FixturePhrasing;

#[allow(
    warnings,
    clippy::all,
    reason = "flatc's generated readers and builders"
)]
mod flatc {
    include!(concat!(env!("OUT_DIR"), "/fixture_generated.rs"));
}

use flatc::amboss as fb;

/// The dots of `emma`'s stroke: floats, an enum, an array each.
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

fn pin(row: u8, depth: f64) -> Pin {
    Pin::try_new(row, depth).expect("a row of the shelf")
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
        kind: Kind::Poem,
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
        stroke: dots().to_vec(),
        last_dot: Some(dots()[1]),
        pin: pin(3, 0.5),
        pen_path: vec![Some(dots()[0]), None, Some(dots()[1])],
        sides: Sides {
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
        },
    }
}

fn kind_of(kind: fb::Kind) -> Kind {
    match kind {
        fb::Kind::Novel => Kind::Novel,
        fb::Kind::Poem => Kind::Poem,
        fb::Kind::Essay => Kind::Essay,
        other => panic!("no kind {other:?}"),
    }
}

fn flatc_kind(kind: Kind) -> fb::Kind {
    match kind {
        Kind::Novel => fb::Kind::Novel,
        Kind::Poem => fb::Kind::Poem,
        Kind::Essay => fb::Kind::Essay,
    }
}

fn cover_of(
    tag: fb::Cover,
    printed: Option<fb::Cover_Printed<'_>>,
    painted: Option<fb::Cover_Painted<'_>>,
) -> Cover {
    match tag {
        fb::Cover::Cover_Plain => Cover::Plain,
        fb::Cover::Cover_Printed => Cover::Printed(
            printed
                .map(|printed| printed.field0())
                .expect("a printed cover")
                .to_string(),
        ),
        fb::Cover::Cover_Painted => {
            let painted = painted.expect("a painted cover");
            Cover::Painted {
                by: painted.by().to_string(),
                year: painted.year(),
            }
        }
        other => panic!("no cover {other:?}"),
    }
}

fn tool_of(tool: fb::Tool) -> Tool {
    match tool {
        fb::Tool::Pen => Tool::Pen,
        fb::Tool::Brush => Tool::Brush,
        other => panic!("no tool {other:?}"),
    }
}

/// The dot `flatc`'s struct reads: the array `tilt` as its fields
/// `tilt_0`, `tilt_1`.
fn dot_of(dot: &fb::Dot) -> Dot {
    Dot {
        x: dot.x(),
        y: dot.y(),
        pressure: dot.pressure(),
        tool: tool_of(dot.tool()),
        tilt: [dot.tilt_0(), dot.tilt_1()],
    }
}

fn flatc_dot(dot: &Dot) -> fb::Dot {
    let tool = match dot.tool {
        Tool::Pen => fb::Tool::Pen,
        Tool::Brush => fb::Tool::Brush,
    };
    fb::Dot::new(dot.x, dot.y, dot.pressure, tool, dot.tilt[0], dot.tilt[1])
}

fn author_of(author: fb::Author<'_>) -> Author {
    Author {
        name: author.name().to_string(),
        born: author.born().map(|born| born.value()),
    }
}

/// The sides `flatc`'s reader reads: each union by the name the `.fbs`
/// gives it, `amboss_<name>`.
fn sides_of(sides: fb::Sides<'_>) -> Sides {
    Sides {
        left: cover_of(
            sides.amboss_left_type(),
            sides.amboss_left_as_cover_printed(),
            sides.amboss_left_as_cover_painted(),
        ),
        right: cover_of(
            sides.amboss_right_type(),
            sides.amboss_right_as_cover_printed(),
            sides.amboss_right_as_cover_painted(),
        ),
        on: cover_of(
            sides.amboss_on_type(),
            sides.amboss_on_as_cover_printed(),
            sides.amboss_on_as_cover_painted(),
        ),
        r#in: cover_of(
            sides.amboss_in_type(),
            sides.amboss_in_as_cover_printed(),
            sides.amboss_in_as_cover_painted(),
        ),
        fb: cover_of(
            sides.amboss_fb_type(),
            sides.amboss_fb_as_cover_printed(),
            sides.amboss_fb_as_cover_painted(),
        ),
    }
}

/// The book `flatc`'s reader reads.
fn book_of(book: fb::Book<'_>) -> Book {
    Book {
        title: book.title().to_string(),
        pages: book.pages(),
        id: BookId(book.id()),
        isbn: <[u8; 4]>::try_from(book.isbn().bytes()).expect("four bytes"),
        tags: book.tags().iter().map(str::to_string).collect(),
        cover: cover_of(
            book.cover_type(),
            book.cover_as_cover_printed(),
            book.cover_as_cover_painted(),
        ),
        kind: kind_of(book.kind()),
        rating: book.rating().map(|rating| rating.value()),
        by: book.by().map(author_of),
        shelf_mark: book.shelf_mark().map(str::to_string),
        key: uuid::Uuid::from_slice(book.key().bytes()).expect("a UUID"),
        weight: book.weight(),
        position: usize::try_from(book.position()).expect("a position"),
        offset: book.offset(),
        flags: book.flags().iter().collect(),
        notes: book
            .notes()
            .iter()
            .map(|note| note.value().map(str::to_string))
            .collect(),
        chapters: book
            .chapters()
            .iter()
            .map(|chapter| chapter.value().iter().collect())
            .collect(),
        covers: book
            .covers()
            .iter()
            .map(|cover| {
                cover_of(
                    cover.value_type(),
                    cover.value_as_cover_printed(),
                    cover.value_as_cover_painted(),
                )
            })
            .collect(),
        pair: {
            let pair = book.pair();
            (pair.field0(), pair.field1().to_string())
        },
        boxed: Box::new(author_of(book.boxed())),
        nothing: (),
        never_seen: Vec::new(),
        stroke: book.stroke().iter().map(dot_of).collect(),
        last_dot: book.last_dot().map(dot_of),
        pin: book
            .pin()
            .map(|read| pin(read.row(), read.depth()))
            .expect("a pin"),
        pen_path: book
            .pen_path()
            .iter()
            .map(|entry| entry.value().map(dot_of))
            .collect(),
        sides: sides_of(book.sides()),
    }
}

fn flatc_cover(
    fbb: &mut FlatBufferBuilder<'_>,
    cover: &Cover,
) -> (fb::Cover, Option<WIPOffset<UnionWIPOffset>>) {
    match cover {
        Cover::Plain => (
            fb::Cover::Cover_Plain,
            Some(fb::Cover_Plain::create(fbb, &fb::Cover_PlainArgs {}).as_union_value()),
        ),
        Cover::Printed(text) => {
            let field0 = Some(fbb.create_string(text));
            (
                fb::Cover::Cover_Printed,
                Some(
                    fb::Cover_Printed::create(fbb, &fb::Cover_PrintedArgs { field0 })
                        .as_union_value(),
                ),
            )
        }
        Cover::Painted { by, year } => {
            let by = Some(fbb.create_string(by));
            let painted =
                fb::Cover_Painted::create(fbb, &fb::Cover_PaintedArgs { by, year: *year });
            (fb::Cover::Cover_Painted, Some(painted.as_union_value()))
        }
        Cover::Lost(never) => match *never {},
    }
}

fn flatc_author<'b>(fbb: &mut FlatBufferBuilder<'b>, author: &Author) -> WIPOffset<fb::Author<'b>> {
    let name = Some(fbb.create_string(&author.name));
    let born = author
        .born
        .map(|value| fb::OptI16::create(fbb, &fb::OptI16Args { value }));
    fb::Author::create(fbb, &fb::AuthorArgs { name, born })
}

/// The sides written by `flatc`'s builders, under the `.fbs` names.
fn flatc_sides<'b>(fbb: &mut FlatBufferBuilder<'b>, sides: &Sides) -> WIPOffset<fb::Sides<'b>> {
    let (amboss_left_type, amboss_left) = flatc_cover(fbb, &sides.left);
    let (amboss_right_type, amboss_right) = flatc_cover(fbb, &sides.right);
    let (amboss_on_type, amboss_on) = flatc_cover(fbb, &sides.on);
    let (amboss_in_type, amboss_in) = flatc_cover(fbb, &sides.r#in);
    let (amboss_fb_type, amboss_fb) = flatc_cover(fbb, &sides.fb);
    fb::Sides::create(
        fbb,
        &fb::SidesArgs {
            amboss_left_type,
            amboss_left,
            amboss_right_type,
            amboss_right,
            amboss_on_type,
            amboss_on,
            amboss_in_type,
            amboss_in,
            amboss_fb_type,
            amboss_fb,
        },
    )
}

/// The book written by `flatc`'s builders.
fn flatc_book<'b>(fbb: &mut FlatBufferBuilder<'b>, book: &Book) -> WIPOffset<fb::Book<'b>> {
    let title = Some(fbb.create_string(&book.title));
    let isbn = Some(fbb.create_vector(&book.isbn));
    let tags: Vec<_> = book.tags.iter().map(|tag| fbb.create_string(tag)).collect();
    let tags = Some(fbb.create_vector(&tags));
    let (cover_type, cover) = flatc_cover(fbb, &book.cover);
    let rating = book
        .rating
        .map(|value| fb::OptU8::create(fbb, &fb::OptU8Args { value }));
    let by = book.by.as_ref().map(|author| flatc_author(fbb, author));
    let shelf_mark = book
        .shelf_mark
        .as_deref()
        .map(|mark| fbb.create_string(mark));
    let key = Some(fbb.create_vector(book.key.as_bytes()));
    let flags = Some(fbb.create_vector(&book.flags));
    let notes: Vec<_> = book
        .notes
        .iter()
        .map(|note| {
            let value = note.as_deref().map(|note| fbb.create_string(note));
            fb::OptStringEntry::create(fbb, &fb::OptStringEntryArgs { value })
        })
        .collect();
    let notes = Some(fbb.create_vector(&notes));
    let chapters: Vec<_> = book
        .chapters
        .iter()
        .map(|chapter| {
            let value = Some(fbb.create_vector(chapter));
            fb::U16ListEntry::create(fbb, &fb::U16ListEntryArgs { value })
        })
        .collect();
    let chapters = Some(fbb.create_vector(&chapters));
    let covers: Vec<_> = book
        .covers
        .iter()
        .map(|cover| {
            let (value_type, value) = flatc_cover(fbb, cover);
            fb::CoverEntry::create(fbb, &fb::CoverEntryArgs { value_type, value })
        })
        .collect();
    let covers = Some(fbb.create_vector(&covers));
    let field1 = Some(fbb.create_string(&book.pair.1));
    let pair = Some(fb::U16StringTuple::create(
        fbb,
        &fb::U16StringTupleArgs {
            field0: book.pair.0,
            field1,
        },
    ));
    let boxed = Some(flatc_author(fbb, &book.boxed));
    let nothing = Some(fb::Unit::create(fbb, &fb::UnitArgs {}));
    let stroke: Vec<fb::Dot> = book.stroke.iter().map(flatc_dot).collect();
    let stroke = Some(fbb.create_vector(&stroke));
    let last_dot = book.last_dot.as_ref().map(flatc_dot);
    let pin = fb::Pin::new(book.pin.row(), book.pin.depth());
    let pen_path: Vec<_> = book
        .pen_path
        .iter()
        .map(|dot| {
            let value = dot.as_ref().map(flatc_dot);
            fb::OptDotEntry::create(
                fbb,
                &fb::OptDotEntryArgs {
                    value: value.as_ref(),
                },
            )
        })
        .collect();
    let pen_path = Some(fbb.create_vector(&pen_path));
    let sides = Some(flatc_sides(fbb, &book.sides));
    fb::Book::create(
        fbb,
        &fb::BookArgs {
            title,
            pages: book.pages,
            id: book.id.0,
            isbn,
            tags,
            cover_type,
            cover,
            kind: flatc_kind(book.kind),
            rating,
            by,
            shelf_mark,
            key,
            weight: book.weight,
            position: u64::try_from(book.position).expect("a position"),
            offset: book.offset,
            flags,
            notes,
            chapters,
            covers,
            pair,
            boxed,
            nothing,
            stroke,
            last_dot: last_dot.as_ref(),
            pin: Some(&pin),
            pen_path,
            sides,
        },
    )
}

/// An `EventMessage` of `flatc`'s builders around the shelf's command.
fn flatc_command(
    mut fbb: FlatBufferBuilder<'_>,
    command_type: fb::ShelfModelCommand,
    command: WIPOffset<UnionWIPOffset>,
) -> Vec<u8> {
    let model = fb::Event_ShelfModel::create(
        &mut fbb,
        &fb::Event_ShelfModelArgs {
            command_type,
            command: Some(command),
        },
    );
    let message = fb::EventMessage::create(
        &mut fbb,
        &fb::EventMessageArgs {
            event_type: fb::Event::Event_ShelfModel,
            event: Some(model.as_union_value()),
        },
    );
    fbb.finish_minimal(message);
    fbb.finished_data().to_vec()
}

fn shelf_view() -> ShelfView {
    let other = Book {
        id: BookId(3),
        kind: Kind::Essay,
        cover: Cover::Plain,
        rating: None,
        by: None,
        shelf_mark: None,
        ..emma()
    };
    ShelfView {
        books: vec![emma(), other.clone()],
        labels: HashMap::from([
            (Spot { row: 2, column: 1 }, "low".to_string()),
            (Spot { row: 0, column: 9 }, "high".to_string()),
        ]),
        by_id: HashMap::from([(BookId(7), emma()), (BookId(3), other)]),
        ids: HashSet::from([BookId(7), BookId(3), BookId(11)]),
        spots: HashSet::from([Spot { row: 2, column: 1 }, Spot { row: 0, column: 9 }]),
        kinds: BTreeMap::from([(Kind::Essay, 1), (Kind::Poem, 1)]),
        title: Title::try_new("The shelf".to_string()).ok(),
        covers_by_shelf: HashMap::from([
            (
                "north".to_string(),
                vec![Cover::Plain, Cover::Printed("red".to_string())],
            ),
            ("south".to_string(), Vec::new()),
        ]),
    }
}

// Scenario: the shelf view – books of every shape, maps keyed by a struct,
// a newtype, an enum and a string, sets of a newtype and a struct, a type
// keeping an invariant – written by the generated writer, passes `flatc`'s
// verifier and reads with `flatc`'s readers as it was; the map keyed by a
// type with an `Ord` goes out in that order.
#[test]
fn flatc_reads_the_view_the_writer_wrote() {
    let view = shelf_view();
    let bytes = QueryOutcome::ViewsQueryOutcome(ViewsQueryOutcome::Shelf(view.clone()))
        .to_flat()
        .expect("a view crosses to the shells");
    let read =
        flatbuffers::root::<fb::ShelfView>(&bytes).expect("flatc's verifier takes the bytes");
    let by_id: Vec<(u32, Book)> = read
        .by_id()
        .iter()
        .map(|entry| (entry.key(), book_of(entry.value())))
        .collect();
    let ids: Vec<u32> = by_id.iter().map(|(id, _)| *id).collect();
    assert_eq!(
        ids,
        vec![3, 7],
        "entries keyed by an `Ord` go out in its order"
    );
    let kinds: Vec<(Kind, u32)> = read
        .kinds()
        .iter()
        .map(|entry| (kind_of(entry.key()), entry.value()))
        .collect();
    assert_eq!(kinds, vec![(Kind::Poem, 1), (Kind::Essay, 1)]);
    let spot = |spot: &fb::Spot| Spot {
        row: spot.row(),
        column: spot.column(),
    };
    let read = ShelfView {
        books: read.books().iter().map(book_of).collect(),
        labels: read
            .labels()
            .iter()
            .map(|entry| (spot(entry.key().expect("a key")), entry.value().to_string()))
            .collect(),
        by_id: by_id
            .into_iter()
            .map(|(id, book)| (BookId(id), book))
            .collect(),
        ids: read.ids().iter().map(BookId).collect(),
        spots: read.spots().iter().map(spot).collect(),
        kinds: kinds.into_iter().collect(),
        title: read
            .title()
            .map(|title| Title::try_new(title.text().to_string()).expect("a title")),
        covers_by_shelf: read
            .covers_by_shelf()
            .iter()
            .map(|entry| {
                let covers = entry
                    .value()
                    .iter()
                    .map(|cover| {
                        cover_of(
                            cover.value_type(),
                            cover.value_as_cover_printed(),
                            cover.value_as_cover_painted(),
                        )
                    })
                    .collect();
                (entry.key().to_string(), covers)
            })
            .collect(),
    };
    assert_eq!(read, view);
}

// Scenario: a view of no table of its own goes out in its wrapper
// (`View_Titles`, `View_FirstBook`), which `flatc` reads; an absent book
// is an absent field.
#[test]
fn flatc_reads_a_view_in_its_wrapper() {
    let titles = vec!["Emma".to_string(), "Persuasion".to_string()];
    let bytes = QueryOutcome::ViewsQueryOutcome(ViewsQueryOutcome::Titles(titles.clone()))
        .to_flat()
        .expect("a view crosses");
    let read = flatbuffers::root::<fb::View_Titles>(&bytes).expect("verified");
    let read: Vec<String> = read.value().iter().map(str::to_string).collect();
    assert_eq!(read, titles);
    let bytes = QueryOutcome::ViewsQueryOutcome(ViewsQueryOutcome::FirstBook(Some(emma())))
        .to_flat()
        .expect("a view crosses");
    let read = flatbuffers::root::<fb::View_FirstBook>(&bytes).expect("verified");
    assert_eq!(read.value().map(book_of), Some(emma()));
    let bytes = QueryOutcome::ViewsQueryOutcome(ViewsQueryOutcome::FirstBook(None))
        .to_flat()
        .expect("a view crosses");
    let read = flatbuffers::root::<fb::View_FirstBook>(&bytes).expect("verified");
    assert!(read.value().is_none());
}

/// A phrase as `flatc` reads it: its tag, and a shelved notice's title and
/// count.
fn flatc_phrase(
    tag: fb::CorePhrase,
    shelved: Option<fb::CorePhrase_Shelved<'_>>,
) -> (u8, Option<String>, i64) {
    (
        tag.0,
        shelved.map(|phrase| phrase.title().to_string()),
        shelved.map_or(0, |phrase| phrase.count()),
    )
}

// Scenario: a view holding worded values – in a vector, in an option and
// nested in a struct –, written with the phrasing the bridge hands, is read
// by `flatc`'s readers of the schema with the phrases' part: each value the
// phrase of the fixture's catalog, the union `CorePhrase`; the view's other
// fields as they were.
#[test]
fn flatc_reads_a_worded_value_as_its_phrase() {
    let shelved = ShelfNotice::Shelved {
        title: "Emma".to_string(),
        count: 3,
    };
    let bytes = ViewsQueryOutcome::Notices(NoticesView {
        told: vec![shelved.clone(), ShelfNotice::Emptied],
        latest: Some(ShelfNotice::Emptied),
        first: Some(Told {
            notice: shelved,
            position: 1,
        }),
        count: 2,
    })
    .to_flat(&FixturePhrasing);
    let read = flatbuffers::root::<fb::NoticesView>(&bytes).expect("verified");
    let told: Vec<_> = read
        .told()
        .iter()
        .map(|entry| flatc_phrase(entry.value_type(), entry.value_as_core_phrase_shelved()))
        .collect();
    let first = read.first().expect("the first notice");
    let shelved = (
        fb::CorePhrase::CorePhrase_Shelved.0,
        Some("Emma".to_string()),
        3,
    );
    let emptied = (fb::CorePhrase::CorePhrase_ShelfEmptied.0, None, 0);
    assert_eq!(told, vec![shelved.clone(), emptied.clone()]);
    assert_eq!(
        flatc_phrase(read.latest_type(), read.latest_as_core_phrase_shelved()),
        emptied
    );
    assert_eq!(
        flatc_phrase(first.notice_type(), first.notice_as_core_phrase_shelved()),
        shelved
    );
    assert_eq!((first.position(), read.count()), (1, 2));
}

// Scenario: an `add_book` written by `flatc`'s builders is read by the
// generated reader as the command with the book it holds.
#[test]
fn the_reader_reads_a_command_flatc_wrote() {
    let mut fbb = FlatBufferBuilder::new();
    let book = flatc_book(&mut fbb, &emma());
    let call = fb::ShelfModelCommand_AddBook::create(
        &mut fbb,
        &fb::ShelfModelCommand_AddBookArgs { book: Some(book) },
    );
    let bytes = flatc_command(
        fbb,
        fb::ShelfModelCommand::ShelfModelCommand_AddBook,
        call.as_union_value(),
    );
    match Events::from_flat(&bytes) {
        Ok(Events::ShelfModelCommand(command)) => match *command {
            ShelfModelCommand::AddBook(book) => assert_eq!(book, emma()),
            other => panic!("not an add_book: {other:?}"),
        },
        other => panic!("not a command: {other:?}"),
    }
}

// Scenario: a `retitle` written by `flatc`'s builders: a title its
// constructor takes arrives trimmed, with the map keyed by an enum; a title
// of blanks refuses the command, naming the parameter.
#[test]
fn the_reader_checks_a_title_flatc_wrote() {
    let retitle = |text: &str| {
        let mut fbb = FlatBufferBuilder::new();
        let text = Some(fbb.create_string(text));
        let title = Some(fb::Title::create(&mut fbb, &fb::TitleArgs { text }));
        let entry = fb::KindU8Entry::create(
            &mut fbb,
            &fb::KindU8EntryArgs {
                key: fb::Kind::Essay,
                value: 4,
            },
        );
        let kinds = Some(fbb.create_vector(&[entry]));
        let call = fb::ShelfModelCommand_Retitle::create(
            &mut fbb,
            &fb::ShelfModelCommand_RetitleArgs { title, kinds },
        );
        flatc_command(
            fbb,
            fb::ShelfModelCommand::ShelfModelCommand_Retitle,
            call.as_union_value(),
        )
    };
    match Events::from_flat(&retitle(" Persuasion ")) {
        Ok(Events::ShelfModelCommand(command)) => match *command {
            ShelfModelCommand::Retitle(title, kinds) => {
                assert_eq!(title.text(), "Persuasion");
                assert_eq!(kinds, BTreeMap::from([(Kind::Essay, 4)]));
            }
            other => panic!("not a retitle: {other:?}"),
        },
        other => panic!("not a command: {other:?}"),
    }
    assert!(matches!(
        Events::from_flat(&retitle("  ")),
        Err(ProcessingError::RefusedArgument { field, .. }) if field == "ShelfModel::retitle.title (Title)"
    ));
}

// Scenario: a query written by `flatc`'s builders is read as the query
// with its parameter.
#[test]
fn the_reader_reads_a_query_flatc_wrote() {
    let mut fbb = FlatBufferBuilder::new();
    let find = fb::ShelfModelQuery_Find::create(&mut fbb, &fb::ShelfModelQuery_FindArgs { id: 7 });
    let model = fb::Query_ShelfModel::create(
        &mut fbb,
        &fb::Query_ShelfModelArgs {
            query_type: fb::ShelfModelQuery::ShelfModelQuery_Find,
            query: Some(find.as_union_value()),
        },
    );
    let message = fb::QueryMessage::create(
        &mut fbb,
        &fb::QueryMessageArgs {
            query_type: fb::Query::Query_ShelfModel,
            query: Some(model.as_union_value()),
        },
    );
    fbb.finish_minimal(message);
    assert!(matches!(
        Queries::from_flat(fbb.finished_data()),
        Ok(Queries::ShelfModelQuery(ShelfModelQuery::Find(BookId(7))))
    ));
}

// Scenario: a model's error and a refusal, written by the generated
// writer, read with `flatc`'s readers: the union of the app's errors, the
// model's union, the fields.
#[test]
fn flatc_reads_the_errors_the_writer_wrote() {
    let bytes = ProcessingError::ShelfModelProcessingError(ShelfModelProcessingError::Full {
        shelf: "north".to_string(),
        books: 40,
    })
    .to_flat();
    let read = flatbuffers::root::<fb::ErrorMessage>(&bytes).expect("verified");
    let full = read
        .error_as_processing_error_shelf_model_processing_error()
        .and_then(|model| model.field0_as_shelf_model_processing_error_full())
        .expect("the shelf is full");
    assert_eq!((full.shelf(), full.books()), ("north", 40));
    let bytes = ProcessingError::RefusedArgument {
        field: "ShelfModel::retitle.title (Title)".to_string(),
        reason: "a title holds more than blanks".to_string(),
        refusal: amboss_core::flat::ArgumentRefusal::new(TitleRefused::Blank),
    }
    .to_flat();
    let read = flatbuffers::root::<fb::ErrorMessage>(&bytes).expect("verified");
    let refused = read
        .error_as_processing_error_refused_argument()
        .expect("a refusal");
    assert_eq!(
        (refused.field(), refused.reason()),
        (
            "ShelfModel::retitle.title (Title)",
            "a title holds more than blanks"
        )
    );
}

// Scenario: structs inline, against `flatc`'s Rust builders and readers:
// the view `first_stroke` – a vector of two dots in its wrapper – the
// generated writer wrote is the very bytes `flatc`'s builder writes for it
// (`create_vector` of its structs), its verifier takes them and its reader
// reads the dots from the block; a dot held in a table's field – an entry
// of an `Option<Dot>` – is written inline as `flatc`'s builder writes it,
// byte for byte.
#[test]
fn a_vector_of_structs_is_written_as_flatc_writes_it() {
    let bytes = QueryOutcome::ViewsQueryOutcome(ViewsQueryOutcome::FirstStroke(dots().to_vec()))
        .to_flat()
        .expect("a view crosses");
    let mut fbb = FlatBufferBuilder::new();
    let flatc_dots: Vec<fb::Dot> = dots().iter().map(flatc_dot).collect();
    let value = Some(fbb.create_vector(&flatc_dots));
    let root = fb::View_FirstStroke::create(&mut fbb, &fb::View_FirstStrokeArgs { value });
    fbb.finish_minimal(root);
    assert_eq!(bytes, fbb.finished_data());
    let read = flatbuffers::root::<fb::View_FirstStroke>(&bytes).expect("verified");
    let read: Vec<Dot> = read.value().iter().map(dot_of).collect();
    assert_eq!(read, dots().to_vec());

    let mut fbb = FlatBufferBuilder::new();
    let dot = amboss_core::flat::WriteFlat::<amboss_flat_fixture::api::FieldKey>::write_flat(
        &dots()[0],
        &mut fbb,
    );
    let start = fbb.start_table();
    amboss_core::flat::push_struct(&mut fbb, 4, dot);
    let root = fbb.end_table(start);
    let written = amboss_core::flat::finish(fbb, root);
    let mut fbb = FlatBufferBuilder::new();
    let value = flatc_dot(&dots()[0]);
    let root = fb::OptDotEntry::create(
        &mut fbb,
        &fb::OptDotEntryArgs {
            value: Some(&value),
        },
    );
    fbb.finish_minimal(root);
    assert_eq!(written, fbb.finished_data());
}
