//! What a vector of structs inline costs: a stroke of 50,000 dots – a
//! struct of 20 bytes each, floats, an enum and an array – written by the
//! generated writer as a book's and read back by the generated reader. A
//! measurement that prints its numbers, no check: ignored, run with
//! `cargo test --release -p amboss_flat_tests --test inline_cost -- --ignored --nocapture`.

use std::hint::black_box;
use std::time::{Duration, Instant};

use amboss_core::flat::flatbuffers::FlatBufferBuilder;
use amboss_core::flat::{FlatBuffer, ReadFlat, WriteFlat, finish};
use amboss_flat_fixture::api::FieldKey;
use amboss_flat_fixture::domain::shelf_model::{
    Author, Book, BookId, Cover, Dot, Kind, Pin, Sides, Tool,
};

/// The dots of the stroke.
const DOTS: usize = 50_000;
/// How often each part is timed; its median is printed.
const ROUNDS: usize = 40;

/// A book of empty fields but its stroke.
fn book(stroke: Vec<Dot>) -> Book {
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
        stroke,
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

/// A stroke of `DOTS` dots, no two alike.
fn stroke() -> Vec<Dot> {
    (0..DOTS)
        .map(|index| Dot {
            x: index as f32 * 0.5,
            y: -(index as f32),
            pressure: (index % 100) as f32 / 100.0,
            tool: if index % 2 == 0 {
                Tool::Pen
            } else {
                Tool::Brush
            },
            tilt: [index as u16, (index >> 16) as u16],
        })
        .collect()
}

fn written(book: &Book) -> Vec<u8> {
    let mut fbb = FlatBufferBuilder::new();
    let root = WriteFlat::<FieldKey>::write_flat(book, &mut fbb);
    finish(fbb, root)
}

fn read(bytes: &[u8]) -> Book {
    let buffer = FlatBuffer::new(bytes);
    <Book as ReadFlat<FieldKey>>::read_flat(buffer.root().expect("a root table"))
        .expect("the book reads back")
}

/// The median of `ROUNDS` timings of `part`.
fn median(mut part: impl FnMut()) -> Duration {
    let mut timings: Vec<Duration> = (0..ROUNDS)
        .map(|_| {
            let started = Instant::now();
            part();
            started.elapsed()
        })
        .collect();
    timings.sort();
    timings[ROUNDS / 2]
}

// Scenario: a drawing's stroke of 50,000 dots crosses to a shell and back.
// Written, the dots are one block of the buffer; read, each is taken from
// it. Prints the median of each part; the stroke reads back as written.
#[test]
#[ignore = "a measurement: run in release mode, with --nocapture"]
fn a_stroke_of_fifty_thousand_dots() {
    let book = book(stroke());
    let bytes = written(&book);
    assert_eq!(read(&bytes), book, "the stroke reads back as written");
    let writing = median(|| {
        black_box(written(black_box(&book)));
    });
    let reading = median(|| {
        black_box(read(black_box(&bytes)));
    });
    println!(
        "{DOTS} dots of 20 bytes, {} bytes in all: write {writing:?}, read {reading:?} (median of {ROUNDS})",
        bytes.len()
    );
}
