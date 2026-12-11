//! The fixture's Kotlin typed layer – written by the app's codegen step,
//! compiled by `kotlinc` against `flatbuffers-java` and run on the JVM –
//! against the fixture's core: the layer reads what the core writes, the
//! core reads what the layer sends, and the layer refuses damaged bytes
//! with an `IllegalArgumentException`, never another throwable. Its
//! `ShellFns` call the fixture's shell functions, over the files in place
//! of a native call. No flatc:
//! the layer reads the bytes itself. The Kotlin side is
//! `tests/kotlin/RoundTrip.kt`, which checks what it reads and writes what
//! it sends into the folder the bytes are in.
//!
//! Skipped, with a message, where a tool is not found: the Kotlin compiler
//! (`KOTLINC`, else `kotlinc` on the path), the Kotlin standard library
//! (`KOTLIN_STDLIB_JAR`, else `lib/kotlin-stdlib.jar` of the compiler's
//! distribution), the runtime's jar (`FLATBUFFERS_JAVA_JAR`) and `java` on
//! the path.

#[allow(
    dead_code,
    clippy::large_enum_variant,
    reason = "the generated layer: all a shell may read and send, as the app holds it"
)]
mod layer {
    include!(concat!(env!("OUT_DIR"), "/fixture_layer.rs"));
}

mod phrasing;
use phrasing::FixturePhrasing;

mod case;

use std::cell::RefCell;
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::process::Command;

use amboss_capabilities::clock::ClockEffects;
use amboss_core::OpenFailed;
use amboss_core::flat::flatbuffers::FlatBufferBuilder;
use amboss_flat_fixture::api::{
    Events, OpenFailure, OpenOutcome, OpenView, OpenedView, ProcessingError, Queries, QueryOutcome,
    ShelfModelCommand, ShelfModelQuery, ShelfModelQueryOutcome, ShellFnKind, ViewKind, ViewsQuery,
    ViewsQueryOutcome, call_shell_fn, open_answer_to_flat, open_views_from_flat,
};
use amboss_flat_fixture::domain::shelf_model::{
    Author, Book, BookId, Cover, Dot, Kind, Pin, ShelfModelProcessingError, ShelfNotice, Sides,
    Spot, Title, TitleRefused, Tool,
};
use amboss_flat_fixture::views::{NoticesView, ShelfView, Told};
use amboss_schema::{
    CrossingType, Field, FlatType, Indirection, KotlinFiles, Mapped, Origin, Schema, Shape,
};
use generate_core_api_macro::codegen::write_kotlin;

/// The fixture app's core crate, beside this one.
fn fixture_crate() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../flat_fixture")
}

/// A folder of its own below the target's temporary directory, empty.
fn fresh_folder(name: &str) -> PathBuf {
    let folder = Path::new(env!("CARGO_TARGET_TMPDIR")).join(name);
    let _ = std::fs::remove_dir_all(&folder);
    std::fs::create_dir_all(&folder).expect("a folder of the test's own");
    folder
}

/// What compiling and running the Kotlin takes.
struct KotlinTools {
    kotlinc: PathBuf,
    stdlib: PathBuf,
    runtime: PathBuf,
    java: PathBuf,
}

impl KotlinTools {
    /// The tools, each where the environment names it or where it is
    /// found; `None`, and why, where one is missing.
    fn found() -> Result<Self, String> {
        let kotlinc = std::env::var_os("KOTLINC")
            .map(PathBuf::from)
            .or_else(|| on_path("kotlinc"))
            .ok_or("no Kotlin compiler: set KOTLINC or put `kotlinc` on the path")?;
        let stdlib = match std::env::var_os("KOTLIN_STDLIB_JAR") {
            Some(jar) => PathBuf::from(jar),
            None => std::fs::canonicalize(&kotlinc)
                .ok()
                .and_then(|compiler| {
                    Some(compiler.parent()?.parent()?.join("lib/kotlin-stdlib.jar"))
                })
                .ok_or("the Kotlin compiler lies in no distribution: set KOTLIN_STDLIB_JAR")?,
        };
        if !stdlib.is_file() {
            return Err(format!(
                "no Kotlin standard library at {}: set KOTLIN_STDLIB_JAR",
                stdlib.display()
            ));
        }
        let runtime = std::env::var_os("FLATBUFFERS_JAVA_JAR")
            .map(PathBuf::from)
            .filter(|jar| jar.is_file())
            .ok_or("no runtime: set FLATBUFFERS_JAVA_JAR to a flatbuffers-java jar")?;
        let java = on_path("java").ok_or("no `java` on the path")?;
        Ok(Self {
            kotlinc,
            stdlib,
            runtime,
            java,
        })
    }
}

/// The file `name` in a folder of the path.
fn on_path(name: &str) -> Option<PathBuf> {
    std::env::split_paths(&std::env::var_os("PATH")?)
        .map(|folder| folder.join(name))
        .find(|file| file.is_file())
}

/// The parts of the app's own: the phrases' of the fixture's catalog
/// (`flat_fixture/locales`) – the union its worded type crosses as – and
/// `Node` ([`node_part`]).
fn parts() -> Schema {
    let catalog = amboss_i18n_catalog::read_locales(&fixture_crate().join("locales"))
        .unwrap_or_else(|error| panic!("the fixture's catalog: {error}"));
    catalog
        .schema_part()
        .unwrap_or_else(|error| panic!("the fixture's phrases' part: {error}"))
        .merged(node_part())
        .expect("the parts agree")
}

/// A part of the app's own, as the phrases' is: a table `Node { next }`
/// holding itself – `Option<Box<Node>>` –, so bytes can nest tables
/// deeper than the reader's limit.
fn node_part() -> Schema {
    let node = syn::parse_str::<syn::Ident>("Node").expect("an identifier");
    Schema {
        types: vec![CrossingType {
            name: "Node".to_string(),
            origin: Origin::Helper,
            shape: Shape::Table(vec![Field {
                name: "next".to_string(),
                member: None,
                mapped: Mapped::Option {
                    inner: Box::new(Mapped::Indirect {
                        via: Indirection::Box,
                        inner: Box::new(Mapped::Table { ident: node }),
                    }),
                    wrapper: None,
                },
                flat: FlatType::Table("Node".to_string()),
                slot: 0,
            }]),
        }],
        views: Vec::new(),
        shell_fns: Vec::new(),
        withheld: BTreeSet::new(),
    }
}

/// The dots of `emma`'s stroke – as `RoundTrip.kt`'s `dots` holds them.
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

/// A book of every shape, as the core holds it – as `RoundTrip.kt`'s
/// `emma` checks it.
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
        pin: Pin::try_new(3, 0.5).expect("a row of the shelf"),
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

/// A book whose fields hold their defaults: each scalar left out of the
/// bytes by the core's writer, each vector empty.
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

/// The shelf view as the core holds it – as `RoundTrip.kt`'s `shelf`
/// checks it.
fn shelf() -> ShelfView {
    ShelfView {
        books: vec![emma()],
        labels: HashMap::from([
            (Spot { row: 2, column: 1 }, "poems".to_string()),
            (Spot { row: 1, column: 9 }, "novels".to_string()),
        ]),
        by_id: HashMap::from([(BookId(7), emma())]),
        ids: HashSet::from([BookId(7), BookId(3)]),
        spots: HashSet::from([Spot { row: 1, column: 9 }]),
        kinds: BTreeMap::from([(Kind::Poem, 1), (Kind::Essay, 0)]),
        title: Title::try_new(" Shelf ".to_string()).ok(),
        covers_by_shelf: HashMap::from([(
            "top".to_string(),
            vec![Cover::Plain, Cover::Printed("red".to_string())],
        )]),
    }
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

fn view_bytes(outcome: ViewsQueryOutcome) -> Vec<u8> {
    QueryOutcome::ViewsQueryOutcome(outcome)
        .to_flat()
        .expect("a view crosses")
}

fn query_bytes(outcome: ShelfModelQueryOutcome) -> Vec<u8> {
    QueryOutcome::ShelfModelQueryOutcome(outcome)
        .to_flat()
        .expect("a query's result crosses")
}

/// What the shelf told – as `RoundTrip.kt` reads it, each notice its
/// phrase: a phrase with values and one without, in a vector, in an option
/// and nested in a struct.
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

/// What the core writes for the Kotlin side to read, by file name.
fn written_by_the_core() -> Vec<(&'static str, Vec<u8>)> {
    vec![
        (
            "find.bin",
            query_bytes(ShelfModelQueryOutcome::Find(emma())),
        ),
        (
            "find_blank.bin",
            query_bytes(ShelfModelQueryOutcome::Find(blank())),
        ),
        ("count.bin", query_bytes(ShelfModelQueryOutcome::Count(3))),
        ("shelf.bin", view_bytes(ViewsQueryOutcome::Shelf(shelf()))),
        (
            "titles.bin",
            view_bytes(ViewsQueryOutcome::Titles(vec![
                "Emma".to_string(),
                "Persuasion".to_string(),
            ])),
        ),
        (
            "first_book.bin",
            view_bytes(ViewsQueryOutcome::FirstBook(Some(emma()))),
        ),
        (
            "no_first_book.bin",
            view_bytes(ViewsQueryOutcome::FirstBook(None)),
        ),
        (
            "first_stroke.bin",
            view_bytes(ViewsQueryOutcome::FirstStroke(dots().to_vec())),
        ),
        (
            "notices.bin",
            ViewsQueryOutcome::Notices(notices()).to_flat(&FixturePhrasing),
        ),
        (
            "not_found.bin",
            ProcessingError::ShelfModelProcessingError(ShelfModelProcessingError::NotFound(
                BookId(7),
            ))
            .to_flat(),
        ),
        (
            "refused.bin",
            ProcessingError::RefusedArgument {
                field: "ShelfModel::retitle.title (Title)".to_string(),
                reason: "a title holds more than blanks".to_string(),
                refusal: amboss_core::flat::ArgumentRefusal::new(TitleRefused::Blank),
            }
            .to_flat(),
        ),
        (
            "wall_case.bin",
            ViewsQueryOutcome::WallCase(Some(case::case())).to_flat(&FixturePhrasing),
        ),
        ("tag_99.bin", error_with_tag(99)),
        ("empty.bin", empty_root()),
        (
            "open_answer.bin",
            open_answer_to_flat(&OpenOutcome::Opened {
                views: vec![
                    OpenedView {
                        kind: ViewKind::Titles as u16,
                        args_digest: None,
                        bytes: vec![1, 2, 3],
                        digest: [7; 16],
                    },
                    OpenedView {
                        kind: ViewKind::BooksOf as u16,
                        args_digest: Some([9; 16]),
                        bytes: vec![4, 5],
                        digest: [8; 16],
                    },
                ],
            }),
        ),
        (
            "failed_answer.bin",
            open_answer_to_flat(&OpenOutcome::from(Err(OpenFailed {
                reason: OpenFailure::NewerVersion,
                error: ProcessingError::Malformed {
                    reason: "no OpenMessage".to_string(),
                },
            }))),
        ),
    ]
}

/// A clock standing at one instant: the capability the shell functions'
/// dispatcher is lent.
struct At(i64);

impl ClockEffects for At {
    fn now_ms(&self) -> i64 {
        self.0
    }

    fn utc_offset_seconds(&self, _at_ms: i64) -> i32 {
        0
    }
}

const NOW: At = At(5_000);

/// The calls of the fixture's shell functions `RoundTrip.kt` makes, made
/// here through the Rust layer: each call's result is written for the
/// Kotlin side to read (`shell_fn_<kind>_result.bin`). The kinds called.
fn shell_fn_results(folder: &Path) -> Vec<u16> {
    use layer::{EditorBase, Point, Scale, Sheet, Size, Stamp};

    let kinds = RefCell::new(Vec::new());
    let fns = layer::shell_fns::ShellFns(|kind: u16, args: &[u8]| {
        let result = call_shell_fn(kind, args, &NOW)?;
        std::fs::write(folder.join(format!("shell_fn_{kind}_result.bin")), &result)
            .expect("the result's bytes are written");
        kinds.borrow_mut().push(kind);
        Ok::<_, ProcessingError>(result)
    });
    let point = |x, y| Point { x, y };
    fns.shelf_width(3, 12.5).expect("called");
    fns.corner().expect("called");
    fns.stood_ms(1_250).expect("called");
    fns.scaled(point(2.0, 3.0), Scale { factor: 2.0 })
        .expect("called");
    fns.part_width(90.0, 4).expect("called");
    let titles = vec!["Emma".to_string(), String::new(), "Persuasion".to_string()];
    fns.initials(titles, " · ".to_string()).expect("called");
    let spots = vec![point(9.0, 9.0), point(1.0, 2.0), point(-7.0, 0.0)];
    fns.nearest(spots, point(0.0, 0.0)).expect("called");
    let size = Size {
        width: 30.0,
        height: 40.0,
    };
    fns.lift(size, point(30.0, 40.0), point(0.0, 0.0))
        .expect("called");
    let taken = EditorBase {
        stamp: Some(Stamp::Shelved(4)),
        left: BTreeSet::new(),
    };
    let edited = fns.edited(taken, 1).expect("called");
    fns.takes(edited.base, Stamp::Shelved(5)).expect("called");
    fns.later(Stamp::Shelved(9), Stamp::Edited(1))
        .expect("called");
    let sheet = Sheet {
        flat: true,
        core: 2,
        typed: 300,
        kotlin: -4,
        java: -500,
        com: -80_000,
    };
    let labels = vec!["a".to_string(), "b".to_string()];
    fns.wrapped(sheet, 2, "kept".to_string(), labels, Some(9), u64::MAX)
        .expect("called");
    kinds.into_inner()
}

/// The command the Kotlin side wrote into `file`, as the core reads it.
fn command_in(folder: &Path, file: &str) -> ShelfModelCommand {
    let bytes = std::fs::read(folder.join(file))
        .unwrap_or_else(|error| panic!("the Kotlin side wrote no {file}: {error}"));
    match Events::from_flat(&bytes) {
        Ok(Events::ShelfModelCommand(command)) => *command,
        other => panic!("{file} holds no command of the shelf: {other:?}"),
    }
}

/// The query the Kotlin side wrote into `file`, as the core reads it.
fn query_in(folder: &Path, file: &str) -> ShelfModelQuery {
    let bytes = std::fs::read(folder.join(file))
        .unwrap_or_else(|error| panic!("the Kotlin side wrote no {file}: {error}"));
    match Queries::from_flat(&bytes) {
        Ok(Queries::ShelfModelQuery(query)) => query,
        other => panic!("{file} holds no query of the shelf: {other:?}"),
    }
}

// Scenario: the core writes a book of every shape, a book of defaults
// (each scalar left out of the bytes), a query's result, the views (maps
// and sets keyed by a type without an order of its own – a struct –, by a
// type deriving `Ord`, by an enum; a view rooted in its wrapper; an
// optional table; a vector of structs; worded values, each written as its
// phrase with the bridge's phrasing) and the errors – the book's structs
// inline: a vector of them, an optional one, a validated one, options of
// one in a vector –; the Kotlin layer, compiled by kotlinc against
// flatbuffers-java and run, reads each as the core held it – an absent
// scalar its zero, a worded value the layer's `TextPhrase` –, and the
// calls the Swift layer sent, its tables without fields of a vtable of 2
// bytes (`tests/swift/`), and sends back: the book it read, the shelf's
// maps and
// set, a map and a set in an order of their own (unsorted), a title the
// core's validating function trims and one it refuses, a
// pin it refuses, an enum-keyed map, the queries, a view's arguments; the core reads each as
// the call it names. On the Kotlin side, bytes of a newer build (a union
// member this build does not know), bytes lacking what the core always
// writes, every prefix of the book's bytes, the book's bytes with any one
// byte changed, a string not UTF-8 or without its terminator, and tables
// nested deeper than the limit are refused with an
// `IllegalArgumentException` – or read, where the change leaves a valid
// buffer –, never another throwable. The layer's `ShellFns` call each of
// the fixture's shell functions: the Kotlin side reads the result the core
// wrote for the call, and the arguments it wrote give the core that very
// result – a scale of zero the refusal of its validating function. The case
// of withheld values is read whole and sent back, and the core reads it as
// it was; printed – in a template, a list, a map, a pair, an array, a
// result, an event, a query's result –, each withheld value is its type's
// name and "withheld".
#[test]
fn the_kotlin_layer_reads_what_the_core_writes_and_the_core_what_it_sends() {
    let tools = match KotlinTools::found() {
        Ok(tools) => tools,
        Err(why) => {
            eprintln!("skipped: {why}");
            return;
        }
    };
    let folder = fresh_folder("kotlin_layer");
    let bytes = folder.join("bytes");
    std::fs::create_dir_all(&bytes).expect("the bytes' folder");
    for (file, written) in written_by_the_core() {
        std::fs::write(bytes.join(file), written).expect("the core's bytes are written");
    }
    for file in ["clear.bin", "label.bin"] {
        std::fs::copy(
            Path::new(env!("CARGO_MANIFEST_DIR"))
                .join("tests/swift")
                .join(file),
            bytes.join(format!("swift_{file}")),
        )
        .expect("the Swift layer's kept bytes are copied");
    }
    let called = shell_fn_results(&bytes);
    let source = folder.join("src");
    let layer = write_kotlin(
        &fixture_crate(),
        Some(parts()),
        &KotlinFiles {
            fbs: &folder.join("fixture.fbs"),
            kotlin: &source,
            package: "fixture.amboss",
        },
    )
    .unwrap_or_else(|error| panic!("the fixture's Kotlin layer: {error}"));
    let main = source.join("fixture/amboss/RoundTrip.kt");
    std::fs::copy(
        Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/kotlin/RoundTrip.kt"),
        &main,
    )
    .expect("the Kotlin side is copied beside the layer");
    let classes = folder.join("classes");
    let compiled = Command::new(&tools.kotlinc)
        .arg("-classpath")
        .arg(&tools.runtime)
        .arg("-d")
        .arg(&classes)
        .arg(&layer)
        .arg(&main)
        .output()
        .expect("kotlinc runs");
    assert!(
        compiled.status.success(),
        "kotlinc refused the layer:\n{}{}",
        String::from_utf8_lossy(&compiled.stdout),
        String::from_utf8_lossy(&compiled.stderr)
    );
    let class_path =
        std::env::join_paths([&classes, &tools.runtime, &tools.stdlib]).expect("a class path");
    let ran = Command::new(&tools.java)
        .arg("-cp")
        .arg(class_path)
        .arg("fixture.amboss.RoundTripKt")
        .arg(&bytes)
        .output()
        .expect("java runs");
    let said = String::from_utf8_lossy(&ran.stdout);
    assert!(
        ran.status.success(),
        "the Kotlin side failed:\n{said}{}",
        String::from_utf8_lossy(&ran.stderr)
    );
    eprintln!(
        "the Kotlin layer ran against {}:\n{said}",
        tools.runtime.display()
    );

    for (file, book) in [("add_book.bin", emma()), ("add_blank.bin", blank())] {
        match command_in(&bytes, file) {
            ShelfModelCommand::AddBook(sent) => assert_eq!(sent, book, "{file}"),
            other => panic!("{file} holds no add_book: {other:?}"),
        }
    }
    assert!(matches!(
        command_in(&bytes, "clear.bin"),
        ShelfModelCommand::Clear
    ));
    match command_in(&bytes, "label.bin") {
        ShelfModelCommand::Label(labels, ids, covers) => {
            let shelf = shelf();
            assert_eq!(labels, shelf.labels);
            assert_eq!(ids, shelf.ids);
            assert_eq!(covers, shelf.covers_by_shelf);
        }
        other => panic!("not a label: {other:?}"),
    }
    match command_in(&bytes, "unordered.bin") {
        ShelfModelCommand::Label(labels, ids, covers) => {
            assert_eq!(
                labels,
                HashMap::from([
                    (Spot { row: 9, column: 1 }, "c".to_string()),
                    (Spot { row: 1, column: 2 }, "a".to_string()),
                    (Spot { row: 5, column: 5 }, "b".to_string()),
                ])
            );
            assert_eq!(
                ids,
                HashSet::from([BookId(500), BookId(3), BookId(70_000), BookId(7)])
            );
            assert_eq!(covers, HashMap::new());
        }
        other => panic!("unordered.bin holds no label: {other:?}"),
    }
    match command_in(&bytes, "retitle.bin") {
        ShelfModelCommand::Retitle(title, kinds) => {
            assert_eq!(title.text(), "Persuasion");
            assert_eq!(kinds, BTreeMap::from([(Kind::Essay, 4), (Kind::Novel, 1)]));
        }
        other => panic!("not a retitle: {other:?}"),
    }
    let off_the_shelf = std::fs::read(bytes.join("off_the_shelf.bin")).expect("off_the_shelf.bin");
    let refused = Events::from_flat(&off_the_shelf).map(|_| ());
    assert!(
        matches!(
            &refused,
            Err(ProcessingError::RefusedArgument { field, reason, .. })
                if field == "ShelfModel::add_book.book (Pin)"
                    && reason == "a shelf has the rows 0 to 7, not 9"
        ),
        "{refused:?}"
    );
    let blank_title = std::fs::read(bytes.join("blank_title.bin")).expect("blank_title.bin");
    let Err(refused) = Events::from_flat(&blank_title).map(|_| ()) else {
        panic!("a title of blanks is read");
    };
    assert!(
        refused
            .to_string()
            .contains("a title holds more than blanks"),
        "{refused}"
    );
    match command_in(&bytes, "seal_case.bin") {
        ShelfModelCommand::SealCase(case, key, spares, access) => {
            assert!(case == case::case(), "the case is sent as another");
            assert!(key == case::key() && spares == [case::key()]);
            assert!(access == Some(case.access));
        }
        other => panic!("seal_case.bin holds no seal_case: {other:?}"),
    }
    assert!(matches!(
        query_in(&bytes, "seal_case_query.bin"),
        ShelfModelQuery::WayIn
    ));
    let printed = std::fs::read_to_string(bytes.join("printed.txt")).expect("what Kotlin printed");
    case::assert_withheld(&printed);
    assert!(matches!(
        query_in(&bytes, "count_query.bin"),
        ShelfModelQuery::Count(Kind::Essay)
    ));
    assert!(matches!(
        query_in(&bytes, "find_query.bin"),
        ShelfModelQuery::Find(BookId(7))
    ));
    assert_eq!(called.len(), ShellFnKind::ALL.len(), "each function once");
    for kind in called {
        let name = ShellFnKind::from_u16(kind).map_or("?", ShellFnKind::name);
        let args = std::fs::read(bytes.join(format!("shell_fn_{kind}_args.bin")))
            .unwrap_or_else(|error| panic!("the Kotlin side called no {name}: {error}"));
        let result = std::fs::read(bytes.join(format!("shell_fn_{kind}_result.bin")))
            .expect("the result written above");
        let answered = call_shell_fn(kind, &args, &NOW);
        assert_eq!(
            answered.ok(),
            Some(result),
            "{name}, its arguments Kotlin's"
        );
    }
    let refused = std::fs::read(bytes.join("shell_fn_refused_args.bin")).expect("refused args");
    let refused = call_shell_fn(ShellFnKind::Scaled.to_u16(), &refused, &NOW);
    assert!(
        matches!(
            &refused,
            Err(ProcessingError::RefusedArgument { field, .. }) if field == "ShellFns::scaled.by (Scale)"
        ),
        "{refused:?}"
    );
    let named = std::fs::read(bytes.join("open_views.bin")).expect("open_views.bin");
    let named = open_views_from_flat(&named).unwrap_or_else(|error| panic!("{error}"));
    let kinds: Vec<u16> = named.iter().map(|view| view.kind).collect();
    assert_eq!(kinds, [ViewKind::Titles as u16, ViewKind::BooksOf as u16]);
    assert!(matches!(&named[0], OpenView { args, .. } if args.is_empty()));
    let read = ViewsQuery::from_flat(ViewKind::BooksOf as u16, &named[1].args);
    assert!(
        matches!(&read, Ok(ViewsQuery::BooksOf(Kind::Poem, Some(2), None))),
        "{read:?}"
    );
    let args = std::fs::read(bytes.join("books_of.bin")).expect("books_of.bin");
    let read = ViewsQuery::from_flat(ViewKind::BooksOf as u16, &args);
    assert!(
        matches!(
            &read,
            Ok(ViewsQuery::BooksOf(Kind::Poem, Some(2), Some(title))) if title.text() == "Emma"
        ),
        "{read:?}"
    );
}
