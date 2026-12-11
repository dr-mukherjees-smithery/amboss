//! The fixture's shell functions (`#[amboss::shell_fn]`, its model-free
//! sub-crate `shelf_geometry`) through the generated dispatcher: the Rust
//! typed layer's `ShellFns` writes a function's arguments, the core's
//! `call_shell_fn` reads them, calls the function and writes its value,
//! and the layer reads it – a round trip per function, and what the
//! dispatcher refuses. No flatc.

#[allow(
    dead_code,
    clippy::large_enum_variant,
    reason = "the generated layer: all a shell may read and send, as the app holds it"
)]
mod layer {
    include!(concat!(env!("OUT_DIR"), "/fixture_layer.rs"));
}

use std::cell::RefCell;
use std::collections::BTreeSet;

use amboss_capabilities::clock::ClockEffects;
use amboss_flat_fixture::api::{
    FLAT_SCHEMA, ProcessingError, ShellFnKind, call_shell_fn, call_shell_fn_with,
};

use layer::shell_fns::{CallError, ShellFns};
use layer::{Edited, EditorBase, Lift, Point, Scale, Sheet, Size, Stamp, Turn, Wrapping};

/// A clock standing at one instant: the capability the dispatcher is lent.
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

/// The core's dispatcher, as a Rust shell hands it to the layer.
fn core(kind: u16, args: &[u8]) -> Result<Vec<u8>, ProcessingError> {
    call_shell_fn(kind, args, &NOW)
}

/// The call the layer is made over, as a Rust shell names it.
type Core = fn(u16, &[u8]) -> Result<Vec<u8>, ProcessingError>;

fn fns() -> ShellFns<Core> {
    ShellFns(core)
}

fn point(x: f64, y: f64) -> Point {
    Point { x, y }
}

// Scenario: a function of scalars, one without parameters, and one taking
// a capability the shell does not pass. Each answers its value; the
// capability is the one the dispatcher was lent.
#[test]
fn a_scalar_function_answers_its_value() {
    assert_eq!(fns().shelf_width(3, 12.5).expect("called"), 37.5);
    assert_eq!(fns().corner().expect("called"), point(0.0, 0.0));
    assert_eq!(fns().stood_ms(1_250).expect("called"), 3_750);
}

// Scenario: an argument of a type keeping an invariant – a scale above
// zero. A scale its validating function takes is used; one it refuses
// fails the call as a refused argument, named by the function and the
// parameter, with the function's reason.
#[test]
fn a_validated_argument_is_checked_by_its_function() {
    let doubled = fns().scaled(point(2.0, 3.0), Scale { factor: 2.0 });
    assert_eq!(doubled.expect("called"), point(4.0, 6.0));

    match fns().scaled(point(2.0, 3.0), Scale { factor: 0.0 }) {
        Err(CallError::Call(ProcessingError::RefusedArgument { field, reason, .. })) => {
            assert_eq!(field, "ShellFns::scaled.by (Scale)");
            assert_eq!(reason, "a scale is a number above zero");
        }
        other => panic!("not refused: {other:?}"),
    }
}

// Scenario: a function returning a table of scalars, structs and vectors
// of structs – the size of a page curl's frame. Every field comes back as
// the function made it.
#[test]
fn a_table_with_vectors_comes_back_whole() {
    let lifted = fns()
        .lift(
            Size {
                width: 30.0,
                height: 40.0,
            },
            point(30.0, 40.0),
            point(0.0, 0.0),
        )
        .expect("called");
    assert_eq!(
        lifted,
        Lift {
            target: point(0.0, 0.0),
            is_flat: false,
            progress: 1.0,
            fold_point: point(15.0, 20.0),
            fold_normal: point(-0.6, -0.8),
            resting: vec![
                point(0.0, 0.0),
                point(30.0, 0.0),
                point(30.0, 40.0),
                point(0.0, 40.0)
            ],
            lifted: vec![point(30.0, 40.0), point(15.0, 20.0), point(0.0, 0.0)],
            flap: vec![
                point(-30.0, -40.0),
                point(0.0, -40.0),
                point(0.0, 0.0),
                point(-30.0, 0.0)
            ],
            back: Turn {
                a: 0.0,
                b: -0.8,
                c: 0.8,
                d: 0.0,
                tx: -30.0,
                ty: -40.0,
            },
        }
    );
}

// Scenario: a value the shell holds between its calls – an editor's base,
// its fields private in the core – passed in and handed back changed, as
// an app's `EditBase`: two edits on a shelf taken at a stamp. Each call
// answers the next base; the stamps left are kept in it, so the editor's
// own edit coming back is no news and another's change is.
#[test]
fn a_value_passed_in_comes_back_changed() {
    let taken = EditorBase {
        stamp: Some(Stamp::Shelved(4)),
        left: BTreeSet::new(),
    };
    let first = fns().edited(taken, 1).expect("called");
    assert_eq!(
        first,
        Edited {
            base: EditorBase {
                stamp: Some(Stamp::Edited(1)),
                left: BTreeSet::from([Stamp::Shelved(4)]),
            },
            made_on: Stamp::Shelved(4),
        }
    );
    let second = fns().edited(first.base, 2).expect("called");
    assert_eq!(second.made_on, Stamp::Edited(1));
    assert_eq!(
        second.base.left,
        BTreeSet::from([Stamp::Shelved(4), Stamp::Edited(1)])
    );

    let takes = |pulled| fns().takes(second.base.clone(), pulled).expect("called");
    assert!(!takes(Stamp::Edited(2)), "its own edit");
    assert!(!takes(Stamp::Edited(1)), "a stamp it left");
    assert!(takes(Stamp::Shelved(5)), "another's change");
}

// Scenario: a function returning `Result` – a shelf of no parts –, one
// taking a borrowed slice and a borrowed string, and one without a value
// for some arguments. The `Err` fails the call with the function's name
// and its error's text; the lent values are read; no value is `None`.
#[test]
fn a_failing_function_a_lent_argument_and_no_value() {
    assert_eq!(fns().part_width(90.0, 4).expect("called"), 22.5);
    match fns().part_width(90.0, 0) {
        Err(CallError::Call(ProcessingError::ShellFnFailed { function, reason })) => {
            assert_eq!(function, "part_width");
            assert_eq!(reason, "a shelf has at least one part");
        }
        other => panic!("not failed: {other:?}"),
    }

    let titles = vec!["Emma".to_string(), String::new(), "Persuasion".to_string()];
    assert_eq!(
        fns().initials(titles, " · ".to_string()).expect("called"),
        "E · P"
    );

    let spots = vec![point(9.0, 9.0), point(1.0, 2.0), point(-7.0, 0.0)];
    assert_eq!(
        fns().nearest(spots, point(0.0, 0.0)).expect("called"),
        Some(point(1.0, 2.0))
    );
    assert_eq!(
        fns().nearest(Vec::new(), point(0.0, 0.0)).expect("called"),
        None
    );
}

// Scenario: a struct, a table and a function's parameters named as what
// a typed layer names besides – the Dart layer imports its libraries as
// `$core`, `$typed` and `$flat`; Kotlin names its packages from `kotlin`,
// `java` and `com`. Every layer takes them (the Dart, Kotlin and Swift
// layers of the fixture are written by the codegen tests, the Kotlin one
// compiled and run by `kotlin_layer.rs`); through the Rust layer and the
// dispatcher each value comes back as it went.
#[test]
fn fields_named_as_a_layers_own_names_cross() {
    let flat = Sheet {
        flat: true,
        core: 2,
        typed: 300,
        kotlin: -4,
        java: -500,
        com: -80_000,
    };
    let labels = vec!["a".to_string(), "b".to_string()];
    let wrapping = fns()
        .wrapped(
            flat.clone(),
            2,
            "kept".to_string(),
            labels.clone(),
            Some(9),
            u64::MAX,
        )
        .expect("called");
    assert_eq!(
        wrapping,
        Wrapping {
            flat: flat.clone(),
            core: vec![flat.clone(), flat],
            typed: "kept".to_string(),
            kotlin: labels,
            java: Some(9),
            com: u64::MAX,
        }
    );
    for named in ["flat", "core", "typed", "kotlin", "java", "com"] {
        assert!(
            FLAT_SCHEMA.contains(&format!("\n  {named}: ")),
            "the schema names `{named}`"
        );
    }
}

// Scenario: a function whose parameters are unions named `left` and
// `right` – keywords flatc's Swift code escapes, which the `.fbs` names
// `amboss_left` and `amboss_right`. The layer takes them by the app's
// names and the dispatcher reads each from its own slot: the later stamp
// comes back whichever side it is on.
#[test]
fn parameters_the_fbs_renames_cross_by_their_slots() {
    assert_eq!(
        fns()
            .later(Stamp::Shelved(9), Stamp::Edited(1))
            .expect("called"),
        Stamp::Edited(1)
    );
    assert_eq!(
        fns()
            .later(Stamp::Edited(3), Stamp::Edited(2))
            .expect("called"),
        Stamp::Edited(3)
    );
    assert!(
        FLAT_SCHEMA.contains(
            "table ShellFnArgs_Later {\n  amboss_left: Stamp;\n  amboss_right: Stamp;\n}"
        ),
        "{FLAT_SCHEMA}"
    );
}

// Scenario: the kinds a shell calls by. They are the functions' places by
// name, each named; a kind beyond them, arguments for a function without
// parameters and no arguments for one with are refused as malformed.
#[test]
fn a_function_is_called_by_its_kind() {
    let names: Vec<&str> = ShellFnKind::ALL.iter().map(|kind| kind.name()).collect();
    assert_eq!(
        names,
        [
            "corner",
            "edited",
            "initials",
            "later",
            "lift",
            "nearest",
            "part_width",
            "scaled",
            "shelf_width",
            "stood_ms",
            "takes",
            "wrapped"
        ]
    );
    for (place, kind) in ShellFnKind::ALL.into_iter().enumerate() {
        let place = u16::try_from(place).expect("a few functions");
        assert_eq!(kind.to_u16(), place);
        assert_eq!(ShellFnKind::from_u16(place), Some(kind));
    }
    let beyond = u16::try_from(ShellFnKind::ALL.len()).expect("a few functions");
    assert_eq!(ShellFnKind::from_u16(beyond), None);

    let malformed = |kind: u16, args: &[u8]| match core(kind, args) {
        Err(ProcessingError::Malformed { reason }) => reason,
        other => panic!("not malformed: {other:?}"),
    };
    assert_eq!(
        malformed(beyond, &[]),
        format!("no shell function is of the kind {beyond}")
    );
    assert_eq!(
        malformed(ShellFnKind::Corner.to_u16(), &[1, 2, 3]),
        "the shell function `corner` takes no arguments, 3 bytes came"
    );
    assert!(!malformed(ShellFnKind::ShelfWidth.to_u16(), &[]).is_empty());
}

// Scenario: the arguments of a call cut short at every length, and with
// every byte changed in turn. The dispatcher answers a value or an error,
// and never panics.
#[test]
fn damaged_arguments_never_panic() {
    let lift = written(|fns| {
        let _ = fns.lift(
            Size {
                width: 30.0,
                height: 40.0,
            },
            point(30.0, 40.0),
            point(3.0, 4.0),
        );
    });
    let edited = written(|fns| {
        let base = EditorBase {
            stamp: Some(Stamp::Edited(3)),
            left: BTreeSet::from([Stamp::Shelved(1), Stamp::Edited(2)]),
        };
        let _ = fns.edited(base, 4);
    });
    for (kind, args) in [lift, edited] {
        assert!(core(kind, &args).is_ok(), "the whole arguments are taken");
        for cut in 0..args.len() {
            let _ = core(kind, &args[..cut]);
        }
        for at in 0..args.len() {
            for bit in 0..8 {
                let mut changed = args.clone();
                changed[at] ^= 1 << bit;
                let _ = core(kind, &changed);
            }
        }
    }
}

thread_local! {
    /// The call the layer made last on this thread: its kind and arguments.
    static WRITTEN: RefCell<Option<(u16, Vec<u8>)>> = const { RefCell::new(None) };
}

/// The kind and the arguments' bytes the layer writes for the call `call`
/// makes.
fn written(call: impl FnOnce(&ShellFns<fn(u16, &[u8]) -> Result<Vec<u8>, ()>>)) -> (u16, Vec<u8>) {
    fn keep(kind: u16, args: &[u8]) -> Result<Vec<u8>, ()> {
        WRITTEN.with(|written| *written.borrow_mut() = Some((kind, args.to_vec())));
        Err(())
    }
    call(&ShellFns(keep));
    WRITTEN
        .with(|written| written.borrow_mut().take())
        .expect("the layer called")
}

// Scenario: one call through `call_shell_fn_with` and through
// `call_shell_fn`. The bytes lent are the bytes handed – the same result
// either way –, a second call on the thread lends its own.
#[test]
fn the_lent_bytes_are_the_result() {
    let (kind, args) = written(|fns| {
        let _ = fns.shelf_width(4, 2.5);
    });
    let handed = core(kind, &args).expect("called");
    let lent = call_shell_fn_with(kind, &args, &NOW, <[u8]>::to_vec).expect("called");
    assert_eq!(lent, handed);
    let length = call_shell_fn_with(kind, &args, &NOW, <[u8]>::len).expect("called");
    assert_eq!(length, handed.len());
    let value = layer::ShellFnResult_ShelfWidth::from_bytes(&handed).expect("a result");
    assert_eq!(value.value, 10.0);
}

// Scenario: the fixture's schema. Each function has a table of its
// arguments – but one without parameters – and a table of its result; a
// capability a function takes is no field of its arguments.
#[test]
fn the_schema_holds_each_functions_tables() {
    for table in [
        "table ShellFnArgs_Lift {\n  size: Size;\n  corner: Point;\n  target: Point;\n}",
        "table ShellFnResult_Lift {\n  value: Lift (required);\n}",
        "table ShellFnArgs_StoodMs {\n  born_ms: long;\n}",
        "table ShellFnResult_Corner {\n  value: Point;\n}",
        "table ShellFnResult_Nearest {\n  value: Point;\n}",
        "table ShellFnArgs_Initials {\n  titles: [string] (required);\n  separator: string (required);\n}",
    ] {
        assert!(FLAT_SCHEMA.contains(table), "{table}\n\n{FLAT_SCHEMA}");
    }
    assert!(!FLAT_SCHEMA.contains("ShellFnArgs_Corner"));
}
