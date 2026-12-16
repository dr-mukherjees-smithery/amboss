//! `amboss_shell.h` against the C ABI the macro and the crate export: the
//! header is written by hand – Swift and Dart read it, no generator stands
//! between –, so this test holds the two together. Each exported function
//! is bound to the function type the header's line spells (a compile error
//! when the Rust signature moves), the header declares exactly those
//! functions with as many parameters, and its statuses are the crate's.
//! The header is compiled as C when a compiler is there.

use std::collections::BTreeMap;
use std::ffi::c_void;
use std::future::Future;
use std::path::Path;
use std::sync::Arc;

use amboss_shell_ffi::c_abi::{
    AmbossShell, Done, HandedBytes, Opened, PulledAnswer, Release, Stale, Unhandled,
    amboss_shell_delete_at_next_open, amboss_shell_set_aside,
};
use amboss_shell_ffi::{
    BytesRuntime, EmitRefusal, Pulled, RuntimeListener, ShellBytes, ShellOpening, ViewDigest,
    amboss_shell_bytes_free, status,
};

/// A runtime that is never opened: only its exports are read.
pub struct Unopened;

impl BytesRuntime for Unopened {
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
}

amboss_shell_ffi::export_shell!(Unopened);

fn header() -> String {
    let path = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("swift/Sources/AmbossShellFFI/include/amboss_shell.h");
    std::fs::read_to_string(&path).unwrap_or_else(|error| panic!("{}: {error}", path.display()))
}

/// The header's declarations, without comments: `name` → its parameters.
fn declared_functions(header: &str) -> BTreeMap<String, usize> {
    let code: String = header
        .lines()
        .map(|line| line.split("//").next().unwrap_or(""))
        .collect::<Vec<_>>()
        .join(" ");
    let mut declared = BTreeMap::new();
    for statement in code.split(';') {
        let statement = statement.trim();
        if statement.starts_with("typedef") || statement.starts_with('#') {
            continue;
        }
        let Some(open) = statement.find('(') else {
            continue;
        };
        let Some(name) = statement[..open].split_whitespace().last() else {
            continue;
        };
        let name = name.trim_start_matches('*');
        if !name.starts_with("amboss_") {
            continue;
        }
        let parameters = &statement[open + 1..statement.rfind(')').unwrap_or(statement.len())];
        declared.insert(name.to_string(), parameters.split(',').count());
    }
    declared
}

// Scenario: each function the macro and the crate export has the type
// the header spells – bound here, so a changed Rust signature does not
// compile – and the header declares exactly these functions, each with as
// many parameters.
#[test]
fn the_header_declares_every_export_with_its_parameters() {
    let _: unsafe extern "C" fn(*mut c_void) = amboss_shell_bytes_free;
    let _: unsafe extern "C" fn(*const u8, usize, *const u8, usize, *mut c_void, Option<Opened>) =
        amboss_shell_open;
    let _: unsafe extern "C" fn(*mut AmbossShell) = amboss_shell_free;
    let _: unsafe extern "C" fn(
        *const AmbossShell,
        *mut c_void,
        Option<Stale>,
        Option<Unhandled>,
        Option<Release>,
        *mut HandedBytes,
    ) -> i32 = amboss_shell_listen;
    let _: unsafe extern "C" fn(*const AmbossShell, *mut HandedBytes) -> i32 = amboss_shell_start;
    let _: unsafe extern "C" fn(*const AmbossShell, *mut HandedBytes) -> i32 = amboss_shell_resume;
    let _: unsafe extern "C" fn(*const AmbossShell, *mut HandedBytes) -> i32 = amboss_shell_leave;
    let _: unsafe extern "C" fn(*const AmbossShell, *mut c_void, Option<Done>) = amboss_shell_save;
    let _: unsafe extern "C" fn(*const AmbossShell, *mut c_void, Option<Done>) =
        amboss_shell_background;
    let _: unsafe extern "C" fn(*const AmbossShell, *const u8, usize, *mut c_void, Option<Done>) =
        amboss_shell_emit;
    let _: unsafe extern "C" fn(
        *const AmbossShell,
        u16,
        *const u8,
        usize,
        bool,
        u64,
        u64,
        *mut c_void,
        Option<PulledAnswer>,
    ) = amboss_shell_pull;
    let _: unsafe extern "C" fn(*const AmbossShell, *const u8, usize, *mut c_void, Option<Done>) =
        amboss_shell_query;
    let _: unsafe extern "C" fn(u16, *const u8, usize, *mut u8, usize, *mut HandedBytes) -> i32 =
        amboss_shell_call;
    let _: unsafe extern "C" fn(*const u8, usize, i64, *mut HandedBytes) -> i32 =
        amboss_shell_set_aside;
    let _: unsafe extern "C" fn(*const u8, usize, *mut HandedBytes) -> i32 =
        amboss_shell_delete_at_next_open;

    let exported: BTreeMap<String, usize> = [
        ("amboss_shell_bytes_free", 1),
        ("amboss_shell_open", 6),
        ("amboss_shell_free", 1),
        ("amboss_shell_listen", 6),
        ("amboss_shell_start", 2),
        ("amboss_shell_resume", 2),
        ("amboss_shell_leave", 2),
        ("amboss_shell_save", 3),
        ("amboss_shell_background", 3),
        ("amboss_shell_emit", 5),
        ("amboss_shell_pull", 9),
        ("amboss_shell_query", 5),
        ("amboss_shell_call", 6),
        ("amboss_shell_set_aside", 4),
        ("amboss_shell_delete_at_next_open", 3),
    ]
    .into_iter()
    .map(|(name, parameters)| (name.to_string(), parameters))
    .collect();
    assert_eq!(declared_functions(&header()), exported);
}

// Scenario: the callbacks' types have as many parameters in the header as
// in Rust.
#[test]
fn the_header_spells_every_callback_with_its_parameters() {
    let header = header();
    let callback = |name: &str| {
        let at = header
            .find(&format!("(*{name})("))
            .unwrap_or_else(|| panic!("no callback {name}"));
        let rest = &header[at + name.len() + 4..];
        rest[..rest.find(')').unwrap_or(rest.len())]
            .split(',')
            .count()
    };
    assert_eq!(callback("AmbossShellOpened"), 6);
    assert_eq!(callback("AmbossShellDone"), 5);
    assert_eq!(callback("AmbossShellPulled"), 7);
    assert_eq!(callback("AmbossShellStale"), 2);
    assert_eq!(callback("AmbossShellUnhandled"), 4);
    assert_eq!(callback("AmbossShellRelease"), 1);
}

// Scenario: the header's statuses are the crate's, by name and number.
#[test]
fn the_header_s_statuses_are_the_crate_s() {
    let defined: BTreeMap<String, i32> = header()
        .lines()
        .filter_map(|line| line.strip_prefix("#define AMBOSS_SHELL_"))
        .filter_map(|rest| {
            let mut parts = rest.split_whitespace();
            Some((parts.next()?.to_string(), parts.next()?.parse().ok()?))
        })
        .collect();
    let crate_s: BTreeMap<String, i32> = [
        ("ANSWERED", status::ANSWERED),
        ("FAILED", status::FAILED),
        ("UNCHANGED", status::UNCHANGED),
        ("REFUSED", status::REFUSED),
        ("NOT_MADE", status::NOT_MADE),
        ("NO_STATE", status::NO_STATE),
        ("NO_FREE_NAME", status::NO_FREE_NAME),
        ("NOT_RENAMED", status::NOT_RENAMED),
    ]
    .into_iter()
    .map(|(name, value)| (name.to_string(), value))
    .collect();
    assert_eq!(defined, crate_s);
}

// Scenario: the header is C a compiler takes, with every warning an error;
// skipped with a message where no `cc` is there.
#[test]
fn the_header_compiles_as_c() {
    let include =
        Path::new(env!("CARGO_MANIFEST_DIR")).join("swift/Sources/AmbossShellFFI/include");
    let source = std::env::temp_dir().join(format!("amboss_shell_header_{}.c", std::process::id()));
    std::fs::write(&source, "#include \"amboss_shell.h\"\n").expect("the test's C file");
    let compiled = std::process::Command::new("cc")
        .args([
            "-std=c11",
            "-Wall",
            "-Wextra",
            "-Werror",
            "-fsyntax-only",
            "-I",
        ])
        .arg(&include)
        .arg(&source)
        // The host's C: a shell's deployment target would aim it elsewhere.
        .env_remove("IPHONEOS_DEPLOYMENT_TARGET")
        .env_remove("MACOSX_DEPLOYMENT_TARGET")
        .output();
    let _ = std::fs::remove_file(&source);
    match compiled {
        Err(error) => eprintln!("skipped: no C compiler ({error})"),
        Ok(output) => assert!(
            output.status.success(),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        ),
    }
}
