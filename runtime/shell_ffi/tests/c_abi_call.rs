//! The synchronous call, driven as a shell drives it – through the
//! exported `amboss_shell_call` only – on the shell functions of the flat
//! fixture (`amboss_flat_fixture`, its model-free sub-crate
//! `shelf_geometry`): a result in the shell's own buffer and one handed, a
//! refused argument's error, what is not made, and – ignored, it prints its
//! numbers – what a call costs.

use std::ffi::c_void;
use std::future::Future;
use std::sync::Arc;
use std::time::Instant;

use amboss_capabilities::clock::ClockEffects;
use amboss_core::flat::flatbuffers::FlatBufferBuilder;
use amboss_core::flat::{
    FlatBuffer, FlatStruct, FlatTable, InlineStruct, WriteFlat, finish, push_struct,
};
use amboss_flat_fixture::api::{FieldKey, ShellFnKind, call_shell_fn_with};
use amboss_shell_ffi::c_abi::HandedBytes;
use amboss_shell_ffi::{
    BytesRuntime, CallRefusal, EmitRefusal, Pulled, RuntimeListener, ShellBytes, ShellOpening,
    ViewDigest, amboss_shell_bytes_free, c_abi, status,
};
use shelf_geometry::Point;

/// A clock standing at one instant: the capability the fixture's shell
/// functions take, which the bridge lends the dispatcher.
struct At(i64);

impl ClockEffects for At {
    fn now_ms(&self) -> i64 {
        self.0
    }

    fn utc_offset_seconds(&self, _at_ms: i64) -> i32 {
        0
    }
}

static NOW: At = At(5_000);

/// A bridge's runtime of which only the shell functions are called: what
/// an app writes for them, over the generated dispatcher.
pub struct Functions;

impl BytesRuntime for Functions {
    fn open(_message: &[u8], _views: &[u8]) -> ShellOpening<Self> {
        ShellOpening::Failed { answer: Vec::new() }
    }
    fn panicked_open(_message: &str) -> Vec<u8> {
        Vec::new()
    }
    fn listen(&self, _listener: Arc<dyn RuntimeListener>) {}
    fn start(&self) {}
    fn resume(&self) {}
    fn background(&self) {}
    fn receive_event(
        &self,
        _event_bytes: &[u8],
    ) -> impl Future<Output = Result<(), EmitRefusal>> + Send + 'static {
        std::future::ready(Ok(()))
    }
    fn pull(
        &self,
        _kind: u16,
        _args: &[u8],
        _held: Option<ViewDigest>,
    ) -> Result<Pulled, ShellBytes> {
        Ok(Pulled::Unchanged)
    }
    fn query(&self, _query: &[u8]) -> Result<ShellBytes, ShellBytes> {
        unreachable!("never opened")
    }

    fn call<T>(kind: u16, args: &[u8], take: impl FnOnce(&[u8]) -> T) -> Result<T, CallRefusal> {
        call_shell_fn_with(kind, args, &NOW, take)
            .map_err(|error| CallRefusal::Failed(error.to_flat()))
    }
}

amboss_shell_ffi::export_shell!(Functions);

/// An app without shell functions: the trait's own `call`.
struct NoFunctions;

/// An app whose shell function panics.
struct Panicking;

macro_rules! never_opened {
    ($runtime:ty) => {
        fn open(_message: &[u8], _views: &[u8]) -> ShellOpening<$runtime> {
            ShellOpening::Failed { answer: Vec::new() }
        }
        fn panicked_open(_message: &str) -> Vec<u8> {
            Vec::new()
        }
        fn listen(&self, _listener: Arc<dyn RuntimeListener>) {}
        fn start(&self) {}
        fn resume(&self) {}
        fn background(&self) {}
        fn receive_event(
            &self,
            _event_bytes: &[u8],
        ) -> impl Future<Output = Result<(), EmitRefusal>> + Send + 'static {
            std::future::ready(Ok(()))
        }
        fn pull(
            &self,
            _kind: u16,
            _args: &[u8],
            _held: Option<ViewDigest>,
        ) -> Result<Pulled, ShellBytes> {
            Ok(Pulled::Unchanged)
        }
        fn query(&self, _query: &[u8]) -> Result<ShellBytes, ShellBytes> {
            unreachable!("never opened")
        }
    };
}

impl BytesRuntime for NoFunctions {
    never_opened!(NoFunctions);
}

impl BytesRuntime for Panicking {
    never_opened!(Panicking);

    fn call<T>(_kind: u16, _args: &[u8], _take: impl FnOnce(&[u8]) -> T) -> Result<T, CallRefusal> {
        panic!("the function panicked")
    }
}

// ---------------------------------------------------------------------------
// The shell's side: the arguments as a typed layer's `ShellFns` writes
// them, the call, and the answer read.

/// The bytes of a `Point` – a struct, written inline –, as the app's Rust
/// writer writes them.
fn point(x: f64, y: f64) -> InlineStruct<16, 8> {
    WriteFlat::<FieldKey>::write_flat(&Point { x, y }, &mut FlatBufferBuilder::new())
}

/// The bytes of a `Size`, put field by field – `width` at 0, `height` at 8
/// – as a shell's writer puts them: the core writes no `Size`, it only
/// reads one.
fn size(width: f64, height: f64) -> InlineStruct<16, 8> {
    let mut size = InlineStruct::zeroed();
    size.put(0, width);
    size.put(8, height);
    size
}

/// `ShellFnArgs_ShelfWidth { books, spine }`.
fn shelf_width_args(books: u32, spine: f64) -> Vec<u8> {
    let mut fbb = FlatBufferBuilder::new();
    let start = fbb.start_table();
    fbb.push_slot::<u32>(4, books, 0);
    fbb.push_slot::<f64>(6, spine, 0.0);
    let root = fbb.end_table(start);
    finish(fbb, root)
}

/// `ShellFnArgs_Scaled { point, by: Scale { factor } }`. The `Scale` is put
/// byte by byte: its validating function makes none of a factor it
/// refuses, and a shell's bytes may hold one.
fn scaled_args(x: f64, y: f64, factor: f64) -> Vec<u8> {
    let mut fbb = FlatBufferBuilder::new();
    let mut by = InlineStruct::<8, 8>::zeroed();
    by.put(0, factor);
    let start = fbb.start_table();
    push_struct(&mut fbb, 4, point(x, y));
    push_struct(&mut fbb, 6, by);
    let root = fbb.end_table(start);
    finish(fbb, root)
}

/// `ShellFnArgs_Lift { size, corner, target }`.
fn lift_args(size: (f64, f64), corner: (f64, f64), target: (f64, f64)) -> Vec<u8> {
    let mut fbb = FlatBufferBuilder::new();
    let start = fbb.start_table();
    push_struct(&mut fbb, 4, self::size(size.0, size.1));
    push_struct(&mut fbb, 6, point(corner.0, corner.1));
    push_struct(&mut fbb, 8, point(target.0, target.1));
    let root = fbb.end_table(start);
    finish(fbb, root)
}

/// How a call ended, as the shell has it: the status, the answer's bytes,
/// and whether they lay in the shell's buffer.
struct Answer {
    status: i32,
    bytes: Vec<u8>,
    in_buffer: bool,
}

/// Calls through the C ABI with a buffer of `capacity` bytes (none for 0)
/// and gives back what was handed.
fn call(kind: u16, args: &[u8], capacity: usize) -> Answer {
    let mut buffer = vec![0_u8; capacity];
    let buffer_ptr = if capacity == 0 {
        std::ptr::null_mut()
    } else {
        buffer.as_mut_ptr()
    };
    let mut out = HandedBytes {
        ptr: std::ptr::null(),
        len: 0,
        token: std::ptr::null_mut(),
    };
    // SAFETY: `args` and `buffer` are live for the call and apart, `out`
    // is writable.
    let status = unsafe {
        amboss_shell_call(
            kind,
            args.as_ptr(),
            args.len(),
            buffer_ptr,
            capacity,
            &mut out,
        )
    };
    let in_buffer = out.token.is_null() && !out.ptr.is_null() && out.ptr == buffer_ptr.cast_const();
    let bytes = if out.ptr.is_null() {
        Vec::new()
    } else {
        // SAFETY: the transport wrote `len` bytes at `ptr` – in `buffer`,
        // or its own until the token is given back below.
        unsafe { std::slice::from_raw_parts(out.ptr, out.len) }.to_vec()
    };
    // SAFETY: the token the call handed, given back once; null frees
    // nothing.
    unsafe { amboss_shell_bytes_free(out.token) };
    Answer {
        status,
        bytes,
        in_buffer,
    }
}

/// The table the bytes are rooted in, read by `read`.
fn root<T>(bytes: &[u8], read: impl FnOnce(FlatTable<'_>) -> T) -> T {
    let buffer = FlatBuffer::new(bytes);
    read(buffer.root().expect("a table"))
}

/// The `x` and `y` of a `Point`: a struct of two doubles.
fn xy(point: &FlatStruct<'_>) -> (f64, f64) {
    (point.scalar(0).expect("x"), point.scalar(8).expect("y"))
}

/// The `x` and `y` of the `Point` at `voffset` of `table`, inline.
fn point_at(table: &FlatTable<'_>, voffset: u16) -> (f64, f64) {
    xy(&table
        .structure(voffset, 16)
        .expect("read")
        .expect("a point"))
}

/// An `ErrorMessage`'s text.
fn error_text(bytes: &[u8]) -> String {
    root(bytes, |message| {
        message
            .string(8)
            .expect("read")
            .expect("a message")
            .to_string()
    })
}

// Scenario: a shell calls a function of scalars with a buffer of its own.
// The result lies in the buffer – no token, nothing to give back – and is
// the function's value; the same call with a buffer too small, and with
// none, is handed the same bytes with a token.
#[test]
fn a_result_lies_in_the_shells_buffer_or_is_handed() {
    let kind = ShellFnKind::ShelfWidth.to_u16();
    let args = shelf_width_args(3, 12.5);

    let fitted = call(kind, &args, 256);
    assert_eq!(fitted.status, status::ANSWERED);
    assert!(fitted.in_buffer);
    let width: f64 = root(&fitted.bytes, |result| {
        result.scalar(4, 0.0).expect("a value")
    });
    assert_eq!(width, 37.5);

    for capacity in [fitted.bytes.len() - 1, 0] {
        let handed = call(kind, &args, capacity);
        assert_eq!(handed.status, status::ANSWERED);
        assert!(!handed.in_buffer, "a buffer of {capacity} bytes");
        assert_eq!(handed.bytes, fitted.bytes);
    }
    let exact = call(kind, &args, fitted.bytes.len());
    assert!(exact.in_buffer, "a buffer of exactly the result's size");
}

// Scenario: a function returning a table with vectors of structs – the
// size of a page curl's frame. The shell reads the whole of it from its
// buffer.
#[test]
fn a_table_with_vectors_is_answered_whole() {
    let args = lift_args((30.0, 40.0), (30.0, 40.0), (0.0, 0.0));
    let answer = call(ShellFnKind::Lift.to_u16(), &args, 1024);
    assert_eq!(answer.status, status::ANSWERED);
    assert!(answer.in_buffer);
    root(&answer.bytes, |result| {
        let lift = result.table(4).expect("read").expect("a lift");
        assert_eq!(point_at(&lift, 4), (0.0, 0.0), "the target");
        assert!(!lift.scalar::<bool>(6, false).expect("is_flat"));
        assert_eq!(lift.scalar::<f64>(8, 0.0).expect("progress"), 1.0);
        assert_eq!(point_at(&lift, 10), (15.0, 20.0), "the fold point");
        let resting = lift.vector(14).expect("read").expect("resting");
        let lifted = lift.vector(16).expect("read").expect("lifted");
        let flap = lift.vector(18).expect("read").expect("flap");
        assert_eq!((resting.len(), lifted.len(), flap.len()), (4, 3, 4));
        let back = lift.structure(20, 48).expect("read").expect("the turn");
        assert_eq!(back.scalar::<f64>(32).expect("tx"), -30.0);
    });
}

// Scenario: an argument its type's validating function refuses, and bytes
// that are no arguments. The call fails with the `ErrorMessage`, its text
// naming the function and the parameter – in the shell's buffer when it
// fits, handed when not.
#[test]
fn a_refused_argument_fails_with_the_errors_text() {
    let kind = ShellFnKind::Scaled.to_u16();
    let taken = call(kind, &scaled_args(2.0, 3.0, 2.0), 256);
    assert_eq!(taken.status, status::ANSWERED);
    root(&taken.bytes, |result| {
        assert_eq!(point_at(&result, 4), (4.0, 6.0));
    });

    let refused = call(kind, &scaled_args(2.0, 3.0, 0.0), 256);
    assert_eq!(refused.status, status::FAILED);
    assert!(refused.in_buffer);
    assert_eq!(
        error_text(&refused.bytes),
        "`ShellFns::scaled.by (Scale)` was refused: a scale is a number above zero"
    );
    let handed = call(kind, &scaled_args(2.0, 3.0, 0.0), 0);
    assert_eq!(handed.status, status::FAILED);
    assert_eq!(handed.bytes, refused.bytes);

    let malformed = call(kind, &[1, 2, 3], 256);
    assert_eq!(malformed.status, status::FAILED);
    assert!(error_text(&malformed.bytes).starts_with("A shell's bytes are no message"));

    let failed = call(
        ShellFnKind::PartWidth.to_u16(),
        &shelf_width_args_as_part_width(90.0, 0),
        256,
    );
    assert_eq!(failed.status, status::FAILED);
    assert_eq!(
        error_text(&failed.bytes),
        "The shell function `part_width` failed: a shelf has at least one part"
    );
}

/// `ShellFnArgs_PartWidth { width, parts }`.
fn shelf_width_args_as_part_width(width: f64, parts: u32) -> Vec<u8> {
    let mut fbb = FlatBufferBuilder::new();
    let start = fbb.start_table();
    fbb.push_slot::<f64>(4, width, 0.0);
    fbb.push_slot::<u32>(6, parts, 0);
    let root = fbb.end_table(start);
    finish(fbb, root)
}

// Scenario: what is no call – a kind beyond the functions, arguments at a
// null pointer, an app without shell functions, a function that panics.
// The first fails with the core's error; the others are not made, each
// with its reason, and no panic crosses.
#[test]
fn what_is_no_call_is_refused_with_its_reason() {
    let beyond = u16::try_from(ShellFnKind::ALL.len()).expect("a few functions");
    let unknown = call(beyond, &[], 256);
    assert_eq!(unknown.status, status::FAILED);
    assert!(
        error_text(&unknown.bytes).ends_with(&format!("no shell function is of the kind {beyond}"))
    );

    let mut out = HandedBytes {
        ptr: std::ptr::null(),
        len: 0,
        token: std::ptr::null_mut(),
    };
    let mut buffer = [0_u8; 128];
    // SAFETY: a null pointer with a length is refused before it is read.
    let status = unsafe {
        amboss_shell_call(
            ShellFnKind::Corner.to_u16(),
            std::ptr::null(),
            8,
            buffer.as_mut_ptr(),
            buffer.len(),
            &mut out,
        )
    };
    assert_eq!(status, status::NOT_MADE);
    assert!(out.token.is_null(), "the reason fits the buffer");
    assert_eq!(
        std::str::from_utf8(&buffer[..out.len]).expect("text"),
        "the function's arguments: no bytes at a null pointer"
    );

    // SAFETY: no arguments, no buffer, no place for the answer: the
    // status alone, and nothing left to give back.
    let status = unsafe {
        amboss_shell_call(
            ShellFnKind::Corner.to_u16(),
            std::ptr::null(),
            0,
            std::ptr::null_mut(),
            0,
            std::ptr::null_mut(),
        )
    };
    assert_eq!(status, status::ANSWERED);

    let reason = |status: i32, out: &HandedBytes, buffer: &[u8]| {
        assert_eq!(status, status::NOT_MADE);
        assert!(out.token.is_null());
        String::from_utf8_lossy(&buffer[..out.len]).into_owned()
    };
    // SAFETY: no arguments; `buffer` and `out` are writable.
    let status = unsafe {
        c_abi::call::<NoFunctions>(7, std::ptr::null(), 0, buffer.as_mut_ptr(), 128, &mut out)
    };
    assert_eq!(
        reason(status, &out, &buffer),
        "the app has no shell functions: none is of the kind 7"
    );
    // SAFETY: as above.
    let status = unsafe {
        c_abi::call::<Panicking>(0, std::ptr::null(), 0, buffer.as_mut_ptr(), 128, &mut out)
    };
    assert_eq!(
        reason(status, &out, &buffer),
        "panicked: the function panicked"
    );
}

// ---------------------------------------------------------------------------
// What a call costs.

/// The nanoseconds one run of `work` takes, the least of `rounds` rounds of
/// `runs` runs each: what the work costs without what else the machine
/// did.
fn nanos_per_run(rounds: usize, runs: u32, mut work: impl FnMut()) -> f64 {
    (0..rounds)
        .map(|_| {
            let started = Instant::now();
            for _ in 0..runs {
                work();
            }
            started.elapsed().as_secs_f64() * 1e9 / f64::from(runs)
        })
        .fold(f64::INFINITY, f64::min)
}

// Scenario: a shell calls a function of scalars and one the size of a page
// curl's frame, again and again as it does once per frame – with a buffer
// of its own, and without. Each cost is printed beside the function called
// directly and the shell's own writing and reading (in Rust: a Swift or a
// Kotlin layer's is its own). Run it optimised:
// `cargo test --release -p amboss_shell_ffi --test c_abi_call -- --ignored --nocapture`.
#[test]
#[ignore = "a measurement: prints what a synchronous call costs"]
fn what_a_synchronous_call_costs() {
    const ROUNDS: usize = 20;
    const RUNS: u32 = 20_000;
    let mut buffer = vec![0_u8; 1024];
    let mut out = HandedBytes {
        ptr: std::ptr::null(),
        len: 0,
        token: std::ptr::null_mut(),
    };
    let width_args = shelf_width_args(3, 12.5);
    let lift_bytes = lift_args((210.0, 297.0), (210.0, 297.0), (60.0, 120.0));
    let calls: [(&str, u16, &[u8]); 2] = [
        (
            "shelf_width (two scalars in, one out)",
            ShellFnKind::ShelfWidth.to_u16(),
            &width_args,
        ),
        (
            "lift (3 structs in; 3 points, 11 points in 3 vectors, a transform out)",
            ShellFnKind::Lift.to_u16(),
            &lift_bytes,
        ),
    ];
    for (name, kind, args) in calls {
        let in_buffer = nanos_per_run(ROUNDS, RUNS, || {
            // SAFETY: `args` and `buffer` are live and apart, `out` is
            // writable; the result fits the buffer, so no token is handed.
            let status = unsafe {
                amboss_shell_call(
                    kind,
                    args.as_ptr(),
                    args.len(),
                    buffer.as_mut_ptr(),
                    buffer.len(),
                    &mut out,
                )
            };
            assert_eq!(status, status::ANSWERED);
            std::hint::black_box(&buffer);
        });
        let result_len = out.len;
        assert!(out.token.is_null(), "the result fits the buffer");
        let handed = nanos_per_run(ROUNDS, RUNS, || {
            // SAFETY: no buffer: the result is handed, its token given
            // back at once.
            unsafe {
                let status = amboss_shell_call(
                    kind,
                    args.as_ptr(),
                    args.len(),
                    std::ptr::null_mut(),
                    0,
                    &mut out,
                );
                assert_eq!(status, status::ANSWERED);
                std::hint::black_box(out.ptr);
                amboss_shell_bytes_free(out.token);
            }
        });
        println!(
            "{name}: {} bytes of arguments, {result_len} bytes of result\n  \
             the call into the shell's buffer   {in_buffer:>8.0} ns\n  \
             the call with the result handed    {handed:>8.0} ns",
            args.len()
        );
    }

    let direct_width = nanos_per_run(ROUNDS, RUNS, || {
        std::hint::black_box(shelf_geometry::shelf_width(
            std::hint::black_box(3),
            std::hint::black_box(12.5),
        ));
    });
    let size = shelf_geometry::Size {
        width: 210.0,
        height: 297.0,
    };
    let corner = shelf_geometry::Point { x: 210.0, y: 297.0 };
    let target = shelf_geometry::Point { x: 60.0, y: 120.0 };
    let direct_lift = nanos_per_run(ROUNDS, RUNS, || {
        std::hint::black_box(shelf_geometry::lift(
            std::hint::black_box(size),
            std::hint::black_box(corner),
            std::hint::black_box(target),
        ));
    });
    let write_width = nanos_per_run(ROUNDS, RUNS, || {
        std::hint::black_box(shelf_width_args(std::hint::black_box(3), 12.5));
    });
    let write_lift = nanos_per_run(ROUNDS, RUNS, || {
        std::hint::black_box(lift_args(
            (210.0, 297.0),
            (210.0, 297.0),
            std::hint::black_box((60.0, 120.0)),
        ));
    });
    // SAFETY: as in the loop above.
    unsafe {
        amboss_shell_call(
            ShellFnKind::Lift.to_u16(),
            lift_bytes.as_ptr(),
            lift_bytes.len(),
            buffer.as_mut_ptr(),
            buffer.len(),
            &mut out,
        );
    }
    let lift_result = buffer[..out.len].to_vec();
    let read_lift = nanos_per_run(ROUNDS, RUNS, || {
        let points = root(std::hint::black_box(&lift_result), |result| {
            let lift = result.table(4).expect("read").expect("a lift");
            let mut sum = point_at(&lift, 4).0 + point_at(&lift, 10).0 + point_at(&lift, 12).0;
            for voffset in [14, 16, 18] {
                let points = lift.vector(voffset).expect("read").expect("points");
                for point in points.structs(16).expect("structs") {
                    let (x, y) = xy(&point);
                    sum += x + y;
                }
            }
            sum
        });
        std::hint::black_box(points);
    });
    println!(
        "beside them:\n  \
         shelf_width called directly        {direct_width:>8.1} ns\n  \
         lift called directly               {direct_lift:>8.1} ns\n  \
         shelf_width's arguments written    {write_width:>8.0} ns (a builder of its own each time)\n  \
         lift's arguments written           {write_lift:>8.0} ns (a builder of its own each time)\n  \
         lift's result read (every point)   {read_lift:>8.0} ns"
    );
    let _: *mut c_void = out.token;
}
