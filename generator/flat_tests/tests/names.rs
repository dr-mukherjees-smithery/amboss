//! The names refused when the schema is built (`amboss_schema`'s
//! `refused_names`), held against what compiles – flatc 25.9.23's Dart and
//! Swift code and the four typed layers –, both ways: a schema with a name
//! refused does not compile, and one with none does. A type in lower case,
//! and what begins as a layer's own names do, is refused whether it compiles
//! or not.
//!
//! The schemas with a refused name are made by mapping a placeholder and
//! renaming it in the mapped schema, which the check then sees
//! ([`Schema::merged`]) and the emitters write all the same.
//!
//! The list recognises names for the sake of a clear message; it is not
//! complete (user, 2026-12-01). A name it misses is told by the shell's
//! compiler, and is added then, here too.
//!
//! Skipped where a tool is not found, saying so past the test harness's
//! capture: those of `tests/dart_layer.rs` and `tests/swift_layer.rs`
//! (flatc, `dart` with `flat_buffers` in the pub cache, the Swift compiler
//! with FlatBuffers-Swift's checkout) and, of `tests/kotlin_layer.rs`,
//! `kotlinc`, its standard library and the runtime's jar.

use std::collections::{BTreeMap, BTreeSet};
use std::ffi::{OsStr, OsString};
use std::io::Write as _;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};

use amboss_schema::{
    AnswerRoot, CallRoot, FlatType, Mapped, ModelRoots, Origin, Roots, Schema, SchemaError, Shape,
    ShellFnRoot, TypeRegistry, ViewRoot, emit_dart, emit_fbs, emit_kotlin, emit_rust, emit_swift,
    open_items, reachable,
};
use parse_rust_file_macro::parsing::read_rust_files::{ParsedFile, SourceCodeString};
use syn::ext::IdentExt as _;
use syn::parse_quote;

/// The types the fixtures hold a value of.
const HELD: &str = "
    pub struct Book { pub title: String }
    pub struct Dot { pub x: f32, pub y: f32 }
    #[derive(PartialEq, Eq, PartialOrd, Ord, Hash, Clone, Copy)]
    pub enum Kind { Novel, Poem }
    pub enum Cover { Plain, Printed(String), Painted { by: String, year: u16 } }
    pub struct Opening { pub path: String, pub scale: f64 }
    pub struct Constants { pub margin: u32, pub kind: Kind }
";

/// The shapes a table's field is tried in, and a struct's.
const SHAPES: [&str; 19] = [
    "u32",
    "bool",
    "f64",
    "Kind",
    "String",
    "Option<String>",
    "Option<u32>",
    "Cover",
    "Option<Cover>",
    "Book",
    "Vec<u32>",
    "Vec<bool>",
    "Vec<u8>",
    "Vec<Book>",
    "Vec<f32>",
    "Dot",
    "Option<Dot>",
    "[u8; 4]",
    "HashMap<u32, String>",
];
const INLINE_SHAPES: [&str; 6] = ["u16", "bool", "f32", "Kind", "Dot", "[u8; 2]"];
/// The shapes of the field beside it.
const BESIDE: [&str; 8] = [
    "u32", "bool", "f64", "String", "Vec<u8>", "Vec<f32>", "Dot", "Cover",
];
const INLINE_BESIDE: [&str; 4] = ["u16", "bool", "f32", "Dot"];

/// What a field is named in a fixture, and the field beside it, until the
/// name tried takes its place.
const FIELD: &str = "zz_field";
const FIELD_BESIDE: &str = "zz_beside";

/// The fields tried in every shape, beside a field of every shape: what is
/// refused of them – in each shape, in some, beside some – and neighbours
/// that are not.
const FIELDS: [(&str, &str); 30] = [
    ("reader", "beside"),
    ("readers", "reading"),
    ("override", "beside"),
    ("int", "beside"),
    ("int_", "ints"),
    ("bool", "beside"),
    ("double", "beside"),
    ("fb_builder", "beside"),
    ("fb", "builder"),
    ("fbb", "beside"),
    ("as", "beside"),
    ("await", "beside"),
    ("precedencegroup", "beside"),
    ("unsafe", "beside"),
    ("read", "beside"),
    ("modify", "beside"),
    ("runtime", "beside"),
    ("kept_", "beside"),
    ("kept__", "beside"),
    ("kept", "kept_length"),
    ("kept", "keptLength"),
    ("kept", "kept_byte_vector"),
    ("kept", "keptByteVector"),
    ("kept", "keptType"),
    ("kept", "kept_offset"),
    ("kept", "kept_segment_array"),
    ("kept", "has_kept"),
    ("kept", "kept_count"),
    ("kept", "mutable_kept"),
    ("kept", "with_unsafe_pointer_to_kept"),
];

/// A schema to compile: its `.fbs`, and the layers written of it – none
/// where only flatc's code is asked, or where a layer refuses the schema
/// itself.
#[derive(Default)]
struct Sample {
    fbs: String,
    dart: Option<String>,
    swift: Option<String>,
    kotlin: Option<String>,
    rust: Option<String>,
}

impl Sample {
    /// flatc's code alone.
    fn flat(schema: &Schema) -> Self {
        Self {
            fbs: emit_fbs(&schema.types),
            ..Self::default()
        }
    }

    /// flatc's code and the typed layers, the `index`th sample's.
    fn whole(schema: &Schema, index: usize) -> Self {
        Self {
            dart: emit_dart(schema, "files_amboss_generated.dart").ok(),
            swift: emit_swift(schema, "files_generated.swift").ok(),
            kotlin: emit_kotlin(schema, &format!("names.s{index}")).ok(),
            rust: emit_rust(schema, "amboss_core::flat").ok(),
            ..Self::flat(schema)
        }
    }
}

/// What does not compile of a sample: in which code, in which case's type
/// ([`case_in`]), and why.
#[derive(Debug, Clone)]
struct Broken {
    code: &'static str,
    case: Option<usize>,
    why: String,
}

/// What compiling takes.
struct Tools {
    dart: PathBuf,
    /// The Swift compiler, and the arguments before its own.
    swiftc: (PathBuf, Vec<String>),
    swift_sources: PathBuf,
    kotlinc: PathBuf,
    kotlin_stdlib: PathBuf,
    kotlin_runtime: PathBuf,
    folder: PathBuf,
}

/// Says the test is skipped, and why, on the process's standard error
/// itself: the harness captures `eprintln!` of a test that passes.
fn skipped(why: &str) {
    let _ = writeln!(
        std::io::stderr(),
        "names: the names are NOT compiled – {why}"
    );
}

/// The file `name` in a folder of the path.
fn on_path(name: &str) -> Option<PathBuf> {
    std::env::split_paths(&std::env::var_os("PATH")?)
        .map(|folder| folder.join(name))
        .find(|file| file.is_file())
}

/// What `output` printed, both streams.
fn printed(output: &Output) -> String {
    format!(
        "{}{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    )
}

/// The files of `folder` with the extension, in their order.
fn files(folder: &Path, extension: &str) -> Vec<PathBuf> {
    let mut found: Vec<PathBuf> = std::fs::read_dir(folder)
        .unwrap_or_else(|error| panic!("{}: {error}", folder.display()))
        .map(|entry| entry.expect("an entry").path())
        .filter(|path| path.extension().is_some_and(|held| held == extension))
        .collect();
    found.sort();
    found
}

fn write(file: &Path, content: &str) {
    std::fs::create_dir_all(file.parent().expect("a folder")).expect("a folder of the test's own");
    std::fs::write(file, content).unwrap_or_else(|error| panic!("{}: {error}", file.display()));
}

/// `work` done of each item, as many at a time as the machine has cores.
fn each<T: Sync, R: Send>(items: &[T], work: impl Fn(usize, &T) -> R + Sync) -> Vec<R> {
    let cores = std::thread::available_parallelism().map_or(4, usize::from);
    let next = std::sync::atomic::AtomicUsize::new(0);
    let done = std::sync::Mutex::new(Vec::new());
    std::thread::scope(|scope| {
        for _ in 0..cores {
            scope.spawn(|| {
                loop {
                    let index = next.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                    let Some(item) = items.get(index) else { break };
                    let result = work(index, item);
                    done.lock()
                        .expect("no worker panicked")
                        .push((index, result));
                }
            });
        }
    });
    let mut done = done.into_inner().expect("no worker panicked");
    done.sort_by_key(|(index, _)| *index);
    done.into_iter().map(|(_, result)| result).collect()
}

impl Tools {
    /// The tools, with a folder of the test's own.
    fn found(test: &str) -> Result<Self, String> {
        if cfg!(flatc_missing) {
            return Err("no flatc 25.9.23 on the path".to_string());
        }
        let dart = std::env::var_os("DART")
            .map(PathBuf::from)
            .or_else(|| on_path("dart"))
            .ok_or("no Dart SDK: set DART or put `dart` on the path")?;
        let swiftc = match std::env::var_os("SWIFTC") {
            Some(swiftc) => (PathBuf::from(swiftc), Vec::new()),
            None => on_path("xcrun")
                .map(|xcrun| (xcrun, vec!["swiftc".to_string()]))
                .or_else(|| on_path("swiftc").map(|swiftc| (swiftc, Vec::new())))
                .ok_or("no Swift compiler: set SWIFTC or put `xcrun` or `swiftc` on the path")?,
        };
        let swift_sources = [Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("tests/swift/.build/checkouts/flatbuffers/swift/Sources")]
        .into_iter()
        .chain(std::env::var_os("FLATBUFFERS_SWIFT_SOURCES").map(PathBuf::from))
        .find(|sources| sources.join("FlatBuffers").is_dir())
        .ok_or("no FlatBuffers-Swift 25.9.23: `tests/swift_layer.rs` says what fetches it")?;
        let kotlinc = std::env::var_os("KOTLINC")
            .map(PathBuf::from)
            .or_else(|| on_path("kotlinc"))
            .ok_or("no Kotlin compiler: set KOTLINC or put `kotlinc` on the path")?;
        let kotlin_stdlib = std::env::var_os("KOTLIN_STDLIB_JAR")
            .map(PathBuf::from)
            .or_else(|| {
                let compiler = std::fs::canonicalize(&kotlinc).ok()?;
                Some(compiler.parent()?.parent()?.join("lib/kotlin-stdlib.jar"))
            })
            .filter(|jar| jar.is_file())
            .ok_or("no Kotlin standard library: set KOTLIN_STDLIB_JAR")?;
        let kotlin_runtime = std::env::var_os("FLATBUFFERS_JAVA_JAR")
            .map(PathBuf::from)
            .filter(|jar| jar.is_file())
            .ok_or("no runtime: set FLATBUFFERS_JAVA_JAR to a flatbuffers-java jar")?;
        let folder = Path::new(env!("CARGO_TARGET_TMPDIR")).join(test);
        let _ = std::fs::remove_dir_all(&folder);
        std::fs::create_dir_all(&folder).expect("a folder of the test's own");
        let tools = Self {
            dart,
            swiftc,
            swift_sources,
            kotlinc,
            kotlin_stdlib,
            kotlin_runtime,
            folder,
        };
        for module in ["Common", "FlatBuffers"] {
            tools.swift_module(module);
        }
        Ok(tools)
    }

    fn swift(&self, arguments: &[OsString]) -> Output {
        Command::new(&self.swiftc.0)
            .args(&self.swiftc.1)
            .args(arguments)
            .output()
            .expect("the Swift compiler runs")
    }

    /// FlatBuffers-Swift's module, as far as type-checking against it takes.
    fn swift_module(&self, name: &str) {
        let module = self.folder.join(format!("{name}.swiftmodule"));
        let mut arguments: Vec<OsString> = [
            "-emit-module",
            "-parse-as-library",
            "-suppress-warnings",
            "-module-name",
            name,
            "-emit-module-path",
        ]
        .iter()
        .map(Into::into)
        .collect();
        arguments.extend([
            module.into_os_string(),
            "-I".into(),
            self.folder.clone().into(),
        ]);
        arguments.extend(
            files(&self.swift_sources.join(name), "swift")
                .into_iter()
                .map(PathBuf::into_os_string),
        );
        let compiled = self.swift(&arguments);
        assert!(
            compiled.status.success(),
            "swiftc refused {name}:\n{}",
            printed(&compiled)
        );
    }

    /// What does not compile of each sample.
    fn compile(&self, run: &str, samples: &[Sample]) -> Vec<Vec<Broken>> {
        let folder = self.folder.join(run);
        let mut broken: Vec<Vec<Broken>> = each(samples, |index, sample| {
            self.flatc(&folder, index, sample)
                .err()
                .into_iter()
                .collect()
        });
        let taken: Vec<bool> = broken.iter().map(Vec::is_empty).collect();
        let dart = self.dart_errors(&folder);
        let swift = each(samples, |index, sample| match taken[index] {
            true => self.swift_errors(&folder, index, sample),
            false => Vec::new(),
        });
        let kotlin = self.kotlin_errors(&folder, samples);
        let rust = self.rust_errors(&folder, samples);
        for (index, errors) in swift.into_iter().enumerate() {
            broken[index].extend(errors);
        }
        for (index, error) in dart.into_iter().chain(kotlin).chain(rust) {
            broken[index].push(error);
        }
        broken
    }

    /// Writes the sample's code: flatc's Dart and Swift, the layers.
    fn flatc(&self, folder: &Path, index: usize, sample: &Sample) -> Result<(), Broken> {
        let dart = folder.join(format!("dart/lib/s{index}"));
        let swift = folder.join(format!("swift/s{index}"));
        let fbs = swift.join("files.fbs");
        write(&fbs, &sample.fbs);
        std::fs::create_dir_all(&dart).expect("a folder of the test's own");
        for (language, into) in [("--dart", &dart), ("--swift", &swift)] {
            let ran = Command::new("flatc")
                .arg(language)
                .arg("-o")
                .arg(into)
                .arg(&fbs)
                .output()
                .expect("flatc runs");
            if !ran.status.success() {
                return Err(Broken {
                    code: "flatc",
                    case: None,
                    why: printed(&ran).trim().to_string(),
                });
            }
        }
        if let Some(layer) = &sample.dart {
            write(&dart.join("files.dart"), layer);
        }
        if let Some(layer) = &sample.swift {
            write(&swift.join("files.swift"), layer);
        }
        if let Some(layer) = &sample.kotlin {
            write(&folder.join(format!("kotlin/s{index}.kt")), layer);
        }
        if let Some(layer) = &sample.rust {
            write(&folder.join(format!("rust/src/s{index}.rs")), layer);
        }
        Ok(())
    }

    /// The errors `dart analyze` finds, each with its sample.
    fn dart_errors(&self, folder: &Path) -> Vec<(usize, Broken)> {
        let package = folder.join("dart");
        write(
            &package.join("pubspec.yaml"),
            "name: names\npublish_to: none\nenvironment:\n  sdk: ^3.5.0\n\
             dependencies:\n  flat_buffers: 25.9.23\n",
        );
        let dart = |arguments: &[&str]| {
            Command::new(&self.dart)
                .args(arguments)
                .current_dir(&package)
                .output()
                .expect("dart runs")
        };
        let got = dart(&["pub", "get", "--offline"]);
        assert!(
            got.status.success(),
            "no flat_buffers 25.9.23 in the pub cache – `tests/dart_layer.rs` says what fetches \
             it:\n{}",
            printed(&got)
        );
        let analysed = printed(&dart(&["analyze", "--format=machine", "lib"]));
        let mut held: BTreeMap<String, Vec<String>> = BTreeMap::new();
        let mut errors = Vec::new();
        for line in analysed.lines() {
            // SEVERITY|TYPE|CODE|FILE|LINE|COLUMN|LENGTH|MESSAGE
            let parts: Vec<&str> = line.split('|').collect();
            let ["ERROR", _, code, file, at, _, _, message] = parts[..] else {
                continue;
            };
            let Some(index) = sample_of(file, "/lib/s") else {
                continue;
            };
            let code_of = if file.ends_with("files.dart") {
                "the Dart layer"
            } else {
                "flatc's Dart"
            };
            let lines = held
                .entry(file.to_string())
                .or_insert_with(|| lines_of(file));
            errors.push((
                index,
                Broken {
                    code: code_of,
                    case: case_at(lines, at, &["class ", "abstract class ", "enum "]),
                    why: format!("{code}: {message}"),
                },
            ));
        }
        errors
    }

    /// The errors of type-checking flatc's Swift code and the layer.
    fn swift_errors(&self, folder: &Path, index: usize, sample: &Sample) -> Vec<Broken> {
        let sources = folder.join(format!("swift/s{index}"));
        let generated = sources.join("files_generated.swift");
        let layer = sources.join("files.swift");
        let mut arguments: Vec<OsString> = [
            "-typecheck",
            "-suppress-warnings",
            "-module-name",
            "Names",
            "-I",
        ]
        .iter()
        .map(Into::into)
        .collect();
        arguments.push(self.folder.clone().into());
        arguments.push(generated.clone().into());
        if sample.swift.is_some() {
            arguments.push(layer.clone().into());
        }
        let checked = self.swift(&arguments);
        if checked.status.success() {
            return Vec::new();
        }
        let told = printed(&checked);
        let mut errors = Vec::new();
        for (file, code) in [(&generated, "flatc's Swift"), (&layer, "the Swift layer")] {
            let lines = lines_of(file);
            for (at, why) in errors_of(&told, file) {
                errors.push(Broken {
                    code,
                    case: case_at(
                        &lines,
                        &at,
                        &["public struct ", "public enum ", "extension "],
                    ),
                    why,
                });
            }
        }
        assert!(!errors.is_empty(), "swiftc failed:\n{told}");
        errors
    }

    /// The errors of compiling the Kotlin layers, each with its sample: the
    /// compiler runs until what is left of them compiles.
    fn kotlin_errors(&self, folder: &Path, samples: &[Sample]) -> Vec<(usize, Broken)> {
        let sources: Vec<(usize, PathBuf)> = samples
            .iter()
            .enumerate()
            .filter(|(_, sample)| sample.kotlin.is_some())
            .map(|(index, _)| (index, folder.join(format!("kotlin/s{index}.kt"))))
            .filter(|(_, file)| file.is_file())
            .collect();
        let chunks: Vec<&[(usize, PathBuf)]> = sources.chunks(20).collect();
        let found = each(&chunks, |chunk_index, chunk| {
            until_compiled(chunk, "the Kotlin layer", |left| {
                let out = folder.join(format!("kotlin/out{chunk_index}"));
                let ran = Command::new(&self.kotlinc)
                    .args(left.iter().map(|(_, file)| file))
                    .arg("-cp")
                    .arg(format!(
                        "{}:{}",
                        self.kotlin_runtime.display(),
                        self.kotlin_stdlib.display()
                    ))
                    .arg("-nowarn")
                    .arg("-d")
                    .arg(&out)
                    .output()
                    .expect("kotlinc runs");
                (ran.status.success(), printed(&ran))
            })
        });
        found.into_iter().flatten().collect()
    }

    /// The errors of checking the Rust layers, each with its sample, in a
    /// crate of its own over this workspace's `amboss_core`.
    fn rust_errors(&self, folder: &Path, samples: &[Sample]) -> Vec<(usize, Broken)> {
        let package = folder.join("rust");
        let sources: Vec<(usize, PathBuf)> = samples
            .iter()
            .enumerate()
            .filter(|(_, sample)| sample.rust.is_some())
            .map(|(index, _)| (index, package.join(format!("src/s{index}.rs"))))
            .filter(|(_, file)| file.is_file())
            .collect();
        if sources.is_empty() {
            return Vec::new();
        }
        let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
        write(
            &package.join("Cargo.toml"),
            &format!(
                "[package]\nname = \"names\"\nversion = \"0.1.0\"\nedition = \"2024\"\n\
                 [workspace]\n[dependencies]\namboss_core = {{ path = {:?} }}\n",
                root.join("core")
            ),
        );
        std::fs::copy(root.join("Cargo.lock"), package.join("Cargo.lock"))
            .expect("the workspace's lock file is copied");
        until_compiled(&sources, "the Rust layer", |left| {
            let modules: String = left
                .iter()
                .map(|(index, _)| format!("pub mod s{index};\n"))
                .collect();
            write(
                &package.join("src/lib.rs"),
                &format!("#![allow(warnings)]\n{modules}"),
            );
            let ran = Command::new(env!("CARGO"))
                .args(["check", "--offline", "--quiet"])
                .current_dir(&package)
                .env("CARGO_TARGET_DIR", self.folder.join("../names_rust"))
                .output()
                .expect("cargo runs");
            (ran.status.success(), printed(&ran))
        })
    }
}

/// Compiles what is left of the sources until it compiles, each time
/// without those an error was told of.
fn until_compiled(
    sources: &[(usize, PathBuf)],
    code: &'static str,
    compile: impl Fn(&[(usize, PathBuf)]) -> (bool, String),
) -> Vec<(usize, Broken)> {
    let mut left = sources.to_vec();
    let mut errors = Vec::new();
    while !left.is_empty() {
        let (compiled, told) = compile(&left);
        if compiled {
            break;
        }
        let before = errors.len();
        left.retain(|(index, file)| {
            let why = match code {
                "the Rust layer" => rust_error(&told, file),
                _ => errors_of(&told, file)
                    .into_iter()
                    .next()
                    .map(|(_, why)| why),
            };
            match why {
                Some(why) => {
                    errors.push((
                        *index,
                        Broken {
                            code,
                            case: None,
                            why,
                        },
                    ));
                    false
                }
                None => true,
            }
        });
        assert!(errors.len() > before, "{code}: {told}");
    }
    errors
}

/// The first error cargo told in `file`: the message before its place
/// (`--> src/s3.rs:…`).
fn rust_error(told: &str, file: &Path) -> Option<String> {
    let place = format!(
        "--> src/{}:",
        file.file_name().and_then(OsStr::to_str).unwrap_or_default()
    );
    let mut error = String::new();
    for line in told.lines() {
        if line.starts_with("error") {
            error = line.to_string();
        } else if line.starts_with("warning") {
            error.clear();
        } else if line.contains(&place) && !error.is_empty() {
            return Some(error);
        }
    }
    None
}

/// The errors a compiler told in `file` (`<file>:<line>:<column>: error:
/// <why>`), each its line and why. A compiler may tell the file relative to
/// where it runs: its folder and name are looked for.
fn errors_of(told: &str, file: &Path) -> Vec<(String, String)> {
    let part = |of: Option<&OsStr>| of.and_then(OsStr::to_str).unwrap_or_default().to_string();
    let folder = part(file.parent().and_then(Path::file_name));
    let before = format!("/{folder}/{}:", part(file.file_name()));
    told.lines()
        .filter_map(|line| {
            let place = line.split_once(before.as_str())?.1;
            let (place, why) = place.split_once(": error: ")?;
            let at = place.split(':').next()?;
            Some((at.to_string(), why.to_string()))
        })
        .collect()
}

fn lines_of(file: impl AsRef<Path>) -> Vec<String> {
    std::fs::read_to_string(file)
        .unwrap_or_default()
        .lines()
        .map(str::to_string)
        .collect()
}

/// The number that follows `marker` in the text.
fn number_after(text: &str, marker: &str) -> Option<usize> {
    let rest = text.split_once(marker)?.1;
    let end = rest
        .find(|c: char| !c.is_ascii_digit())
        .unwrap_or(rest.len());
    rest[..end].parse().ok()
}

fn sample_of(file: &str, marker: &str) -> Option<usize> {
    number_after(file, marker)
}

/// The case whose type `text` names: the types tried are named `Case<n>z`.
fn case_in(text: &str) -> Option<usize> {
    number_after(text, "Case")
}

/// The case whose type's declaration the line lies in.
fn case_at(lines: &[String], at: &str, declared: &[&str]) -> Option<usize> {
    let at: usize = at.parse().ok()?;
    lines[..at.min(lines.len())]
        .iter()
        .rev()
        .find(|line| declared.iter().any(|start| line.starts_with(start)))
        .and_then(|line| case_in(line))
}

/// The schema of `source`, beside [`HELD`], reached from the roots and from
/// what every app has: an error, the views' kinds, an open with its views
/// and its answer, a shell function.
fn mapped(source: &str, roots: &Roots) -> Result<Schema, SchemaError> {
    let file = ParsedFile {
        base_path: parse_quote!(crate::fixture),
        source_code: SourceCodeString(format!("{HELD}{source}")),
    };
    let registry = TypeRegistry::build([&file]).expect("the fixture parses");
    let kinds = roots
        .views
        .iter()
        .map(|view| ident(&capitalised(&view.name.unraw().to_string())));
    let mut generated: Vec<syn::Item> = vec![
        parse_quote! { pub enum ProcessingError { NotPersisted { error: String }, OutsideJobRun } },
        parse_quote! {
            #[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
            #[repr(u16)]
            pub enum ViewKind { #(#kinds,)* }
        },
    ];
    generated.extend(open_items());
    let mut roots = roots.clone();
    roots.error = Some(parse_quote!(ProcessingError));
    roots.types.push(parse_quote!(ViewKind));
    roots.open = Some(parse_quote!(Opening));
    roots.open_views = true;
    roots.answer = Some(AnswerRoot {
        constants: Some(parse_quote!(Constants)),
    });
    roots.shell_fns.push(ShellFnRoot {
        name: parse_quote!(scaled),
        params: Some(vec![
            (parse_quote!(dot), parse_quote!(Dot)),
            (parse_quote!(by), parse_quote!(f64)),
        ]),
        returns: Some(parse_quote!(Dot)),
    });
    reachable(&registry, &generated, &roots)
}

/// The word with its first letter upper case.
fn capitalised(word: &str) -> String {
    let mut letters = word.chars();
    letters.next().map_or_else(String::new, |first| {
        first.to_uppercase().chain(letters).collect()
    })
}

/// Why the schema is refused: what the check says of it as it is.
fn refused(schema: &Schema) -> Vec<String> {
    let nothing = Schema {
        types: Vec::new(),
        views: Vec::new(),
        shell_fns: Vec::new(),
        withheld: BTreeSet::new(),
    };
    match schema.clone().merged(nothing) {
        Ok(_) => Vec::new(),
        Err(error) => error.messages(),
    }
}

/// An identifier of the name, raw where it is a keyword.
fn ident(name: &str) -> syn::Ident {
    syn::parse_str(name)
        .unwrap_or_else(|_| syn::Ident::new_raw(name, proc_macro2::Span::call_site()))
}

/// The schema with the fields of one name named another.
fn with_field(mut schema: Schema, from: &str, to: &str) -> Schema {
    for crossing in &mut schema.types {
        match &mut crossing.shape {
            Shape::Table(fields) => {
                for field in fields.iter_mut().filter(|field| field.name == from) {
                    field.name = to.to_string();
                }
            }
            Shape::Struct(layout) => {
                for field in layout.fields.iter_mut().filter(|field| field.name == from) {
                    field.name = to.to_string();
                }
            }
            Shape::Enum { .. } | Shape::Union(_) => {}
        }
    }
    schema
}

/// The schema with the type of one name named another, its variants' tables
/// with it, where a field holds it directly; a newtype's name too.
fn with_type(mut schema: Schema, from: &str, to: &str) -> Schema {
    let swap = |name: &str| match name.strip_prefix(from) {
        Some("") => to.to_string(),
        Some(rest) if rest.starts_with('_') => format!("{to}{rest}"),
        _ => name.to_string(),
    };
    for crossing in &mut schema.types {
        crossing.name = swap(&crossing.name);
        if let Origin::Variant { owner, .. } = &mut crossing.origin {
            *owner = ident(&swap(&owner.to_string()));
        }
        match &mut crossing.shape {
            Shape::Table(fields) => {
                for field in fields {
                    match &mut field.flat {
                        FlatType::Enum(name, _)
                        | FlatType::Table(name)
                        | FlatType::Struct(name)
                        | FlatType::Union(name) => *name = swap(name),
                        _ => {}
                    }
                    match &mut field.mapped {
                        Mapped::Enum { ident: name, .. }
                        | Mapped::Table { ident: name }
                        | Mapped::Struct { ident: name }
                        | Mapped::Union { ident: name }
                        | Mapped::Newtype { ident: name, .. } => {
                            *name = ident(&swap(&name.to_string()));
                        }
                        _ => {}
                    }
                }
            }
            Shape::Union(members) => {
                for member in members {
                    member.table = swap(&member.table);
                }
            }
            Shape::Struct(_) | Shape::Enum { .. } => {}
        }
    }
    schema
}

/// The schema with the variants of one name named another, a data enum's
/// with its table.
fn with_variant(mut schema: Schema, from: &str, to: &str) -> Schema {
    let table = |name: &str| match name.strip_suffix(&format!("_{from}")) {
        Some(owner) => format!("{owner}_{to}"),
        None => name.to_string(),
    };
    for crossing in &mut schema.types {
        crossing.name = table(&crossing.name);
        match &mut crossing.shape {
            Shape::Enum { variants, .. } => {
                for variant in variants.iter_mut().filter(|variant| *variant == from) {
                    *variant = to.to_string();
                }
            }
            Shape::Union(members) => {
                for member in members.iter_mut().filter(|member| member.variant == from) {
                    member.variant = syn::Ident::new(to, proc_macro2::Span::call_site());
                    member.table = table(&member.table);
                }
            }
            Shape::Table(_) | Shape::Struct(_) => {}
        }
    }
    schema
}

/// The schema's types the cases chosen are of, with those that are no
/// case's.
fn with_cases(schema: &Schema, chosen: impl Fn(usize) -> bool) -> Schema {
    let mut schema = schema.clone();
    schema
        .types
        .retain(|crossing| case_in(&crossing.name).is_none_or(&chosen));
    schema
}

/// The cases the check refuses.
fn refused_cases(schema: &Schema) -> BTreeSet<usize> {
    refused(schema)
        .iter()
        .map(|problem| {
            case_in(problem).unwrap_or_else(|| panic!("a problem of no case: {problem}"))
        })
        .collect()
}

/// Holds the check of each schema's cases against what flatc's code of them
/// compiles: whole without the refused ones, and each refused one broken.
fn hold(tools: &Tools, run: &str, schemas: &[(String, Schema, Vec<String>)]) {
    let refused: Vec<BTreeSet<usize>> = schemas
        .iter()
        .map(|(_, schema, _)| refused_cases(schema))
        .collect();
    let samples: Vec<Sample> = schemas
        .iter()
        .zip(&refused)
        .flat_map(|((_, schema, _), refused)| {
            [
                Sample::flat(&with_cases(schema, |case| !refused.contains(&case))),
                Sample::flat(&with_cases(schema, |case| refused.contains(&case))),
            ]
        })
        .collect();
    let broken = tools.compile(run, &samples);
    let mut wrong = Vec::new();
    for (index, (name, schema, cases)) in schemas.iter().enumerate() {
        for error in &broken[2 * index] {
            let of = error.case.map_or("no case", |case| cases[case].as_str());
            wrong.push(format!(
                "{name}: {of} is not refused, and {} does not compile: {}",
                error.code, error.why
            ));
        }
        let found = &broken[2 * index + 1];
        // flatc tells the first error alone: asked of each case apart.
        let apart = found.iter().any(|error| error.code == "flatc");
        for case in &refused[index] {
            let does_not = match apart {
                true => {
                    let alone = Sample::flat(&with_cases(schema, |other| other == *case));
                    tools
                        .flatc(&tools.folder.join(format!("{run}_apart")), *case, &alone)
                        .is_err()
                }
                false => found.iter().any(|error| error.case == Some(*case)),
            };
            if !does_not {
                wrong.push(format!(
                    "{name}: {} is refused, and it compiles",
                    cases[*case]
                ));
            }
        }
    }
    wrong.dedup();
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
}

// Scenario: each name of [`FIELDS`] is a field of every shape beside a field
// of every shape, in a table and in a struct. What is refused of them does
// not compile in flatc's Dart or Swift code – or flatc refuses it –, and
// what is not refused does.
#[test]
fn a_field_is_refused_where_flatcs_code_of_it_does_not_compile() {
    let tools = match Tools::found("names_fields") {
        Ok(tools) => tools,
        Err(why) => return skipped(&why),
    };
    let mut source = String::new();
    let mut roots = Roots::default();
    let mut shapes = Vec::new();
    let tables = SHAPES
        .iter()
        .flat_map(|of| BESIDE.iter().map(move |beside| (*of, *beside, true)));
    let structs = INLINE_SHAPES.iter().flat_map(|of| {
        INLINE_BESIDE
            .iter()
            .map(move |beside| (*of, *beside, false))
    });
    for (case, (of, beside, table)) in tables.chain(structs).enumerate() {
        let name = ident(&format!("Case{case}z"));
        let last = if table { ", pub last: String" } else { "" };
        source.push_str(&format!(
            "pub struct {name} {{ pub {FIELD}: {of}, pub {FIELD_BESIDE}: {beside}{last} }}\n"
        ));
        roots.types.push(parse_quote!(#name));
        shapes.push((of, beside, if table { "a table" } else { "a struct" }));
    }
    let placeholder = mapped(&source, &roots).unwrap_or_else(|error| panic!("{error}"));
    let schemas: Vec<(String, Schema, Vec<String>)> = FIELDS
        .iter()
        .map(|(name, beside)| {
            let schema = with_field(
                with_field(placeholder.clone(), FIELD, name),
                FIELD_BESIDE,
                beside,
            );
            let cases = shapes
                .iter()
                .map(|(of, other, owner)| format!("{of} beside {other} in {owner}"))
                .collect();
            (format!("`{name}` beside `{beside}`"), schema, cases)
        })
        .collect();
    hold(&tools, "fields", &schemas);
}

// Scenario: an enum of a variant of each name – those flatc's Dart or Swift
// enum has itself or cannot take, the enum's own, and neighbours. What is
// refused of them does not compile, and what is not refused does.
#[test]
fn a_variant_is_refused_where_flatcs_code_of_it_does_not_compile() {
    let tools = match Tools::found("names_variants") {
        Ok(tools) => tools,
        Err(why) => return skipped(&why),
    };
    let variants: Vec<String> = [
        "Min",
        "Max",
        "As",
        "Precedencegroup",
        "StateError",
        "Await",
        "Unsafe",
        "Minimum",
        "List",
        "None",
        "Default",
        "Value",
        "Case12z",
        "fb",
        "int",
        "index",
        "value",
        "values",
        "fromValue",
        "minValue",
        "maxValue",
        "reader",
        "_createOrNull",
        "hashCode",
        "runtimeType",
        "toString",
        "noSuchMethod",
        "byteSize",
        "size",
        "double",
    ]
    .iter()
    .map(ToString::to_string)
    .collect();
    let mut source = String::new();
    let mut roots = Roots::default();
    for case in 0..variants.len() {
        let name = ident(&format!("Case{case}z"));
        source.push_str(&format!("pub enum {name} {{ First, Tried, Last }}\n"));
        roots.types.push(parse_quote!(#name));
    }
    let mut schema = mapped(&source, &roots).unwrap_or_else(|error| panic!("{error}"));
    for crossing in &mut schema.types {
        let case = case_in(&crossing.name);
        if let (Some(case), Shape::Enum { variants: held, .. }) = (case, &mut crossing.shape) {
            held[1].clone_from(&variants[case]);
        }
    }
    assert_eq!(refused_cases(&schema).len(), 21);
    hold(
        &tools,
        "variants",
        &[("a variant".to_string(), schema, variants)],
    );
}

/// A model with a command sending a `Shown` and a view of one.
fn sent_and_shown(params: Vec<(syn::Ident, syn::Type)>) -> Roots {
    Roots {
        views: vec![ViewRoot {
            name: parse_quote!(shown),
            params: Vec::new(),
            returns: Some(parse_quote!(Shown)),
        }],
        models: vec![ModelRoots {
            model: parse_quote!(Shelf),
            commands: vec![CallRoot {
                name: parse_quote!(send),
                params,
                returns: None,
            }],
            queries: Vec::new(),
        }],
        ..Roots::default()
    }
}

/// What is told of a name that begins as a layer's own names do.
const OWN_NAMES: &str = "typed layer's own names begin with";

/// A type `Tried` of each kind.
const KINDS: [(&str, &str); 5] = [
    ("a struct", "pub struct Tried { pub title: String }"),
    (
        "a struct inline",
        "pub struct Tried { pub first: u32, pub second: bool }",
    ),
    (
        "an enum",
        "#[derive(PartialEq, Eq)] pub enum Tried { First, Second }",
    ),
    ("a data enum", "pub enum Tried { First, Second(String) }"),
    ("a newtype", "pub struct Tried(pub String);"),
];

/// The schema of a `Shown` that holds the `Tried` of the source beside a
/// value of every other shape, shown and sent.
fn one_of(tried: &str) -> Schema {
    mapped(
        &format!(
            "pub struct Shown {{ pub one: Tried, pub books: Vec<Book>, pub kind: Kind, \
             pub cover: Cover, pub tags: Vec<String>, pub maybe: Option<u32> }} {tried}"
        ),
        &sent_and_shown(vec![(parse_quote!(shown), parse_quote!(Shown))]),
    )
    .unwrap_or_else(|error| panic!("{error}"))
}

// Scenario: a struct, a struct inline, a data enum, a fieldless enum and a
// newtype, shown and sent, with each name that hides what flatc's Dart code
// or the Kotlin layer names, that is private in Dart, or – a newtype's –
// that the layers declare; and with neighbours. Further an enum of each kind
// with a variant the Rust or the Kotlin layer does not take; a sent table's
// scalar `hash_value`, a command and its parameter named `message`, and
// their neighbours. What is refused of them does not compile – flatc's code or a
// layer –, but a name that begins as a layer's own names do, and what is not
// refused does.
#[test]
fn a_type_is_refused_where_something_a_shell_compiles_does_not_compile() {
    let tools = match Tools::found("names_types") {
        Ok(tools) => tools,
        Err(why) => return skipped(&why),
    };
    let names = [
        "List",
        "Uint8List",
        "StateError",
        "Companion",
        "Suppress",
        "_Note",
        "_KindReader",
        "Event",
        "EventMessage",
        "Fn",
        "Lists",
        "Error",
        "Data",
        "Notes",
    ];
    let mut tried: Vec<(String, Schema)> = Vec::new();
    for (kind, source) in KINDS {
        let placeholder = one_of(source);
        for name in names {
            // The schema's own `Event` beside a type of the name is another
            // refusal: two types of one name.
            if kind != "a newtype" && name.starts_with("Event") {
                continue;
            }
            let schema = with_type(placeholder.clone(), "Tried", name);
            tried.push((format!("{kind} `{name}`"), schema));
        }
    }
    let fields = mapped(
        "pub struct Shown { pub zz_number: u64, pub zz_text: String, pub kind: Kind }",
        &sent_and_shown(vec![
            (parse_quote!(zz_param), parse_quote!(String)),
            (parse_quote!(shown), parse_quote!(Shown)),
        ]),
    )
    .unwrap_or_else(|error| panic!("{error}"));
    let mut called = fields.clone();
    for crossing in &mut called.types {
        if let Origin::Call { function, .. } = &mut crossing.origin {
            *function = parse_quote!(message);
        }
    }
    tried.push(("a command named `message`".to_string(), called));
    for (from, to) in [
        ("zz_number", "hash_value"),
        ("zz_number", "message"),
        ("zz_text", "hash_value"),
        ("zz_param", "hash_value"),
        ("zz_param", "message"),
    ] {
        tried.push((
            format!("`{from}` named `{to}`"),
            with_field(fields.clone(), from, to),
        ));
    }
    for (kind, source) in [
        ("a fieldless enum", "pub enum Tried { First, Placed, Last }"),
        (
            "a data enum, a tuple",
            "pub enum Tried { First, Placed(String), Last { by: u32 } }",
        ),
        (
            "a data enum, with a field",
            "pub enum Tried { First, Placed { by: u32 }, Last(String) }",
        ),
        (
            "a data enum, alone",
            "pub enum Tried { First(String), Placed, Last { by: u32 } }",
        ),
    ] {
        let placeholder = one_of(source);
        for name in [
            "data",
            "ordinal",
            "entries",
            "of",
            "val",
            "type",
            "read_flat",
            "default",
            "size",
        ] {
            let schema = with_variant(placeholder.clone(), "Placed", name);
            tried.push((format!("{kind}: a variant `{name}`"), schema));
        }
    }
    let samples: Vec<Sample> = tried
        .iter()
        .enumerate()
        .map(|(index, (_, schema))| Sample::whole(schema, index))
        .collect();
    let broken = tools.compile("types", &samples);
    let mut wrong = Vec::new();
    for ((what, schema), broken) in tried.iter().zip(&broken) {
        let problems = refused(schema);
        match (problems.is_empty(), broken.first()) {
            (true, Some(error)) => wrong.push(format!(
                "{what} is not refused, and {} does not compile: {}",
                error.code, error.why
            )),
            // What a layer keeps for its own names it does not write.
            (false, None) if problems.iter().all(|problem| problem.contains(OWN_NAMES)) => {}
            (false, None) => {
                wrong.push(format!("{what} is refused, and it compiles: {problems:?}"));
            }
            (true, None) | (false, Some(_)) => {}
        }
    }
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
    let number_refused = tried
        .iter()
        .filter(|(_, schema)| !refused(schema).is_empty())
        .count();
    assert_eq!(number_refused, 51);
}

/// Rust's keywords that are a raw identifier.
const RUST_KEYWORDS: &[&str] = &[
    "abstract", "as", "async", "await", "become", "box", "break", "const", "continue", "do", "dyn",
    "else", "enum", "extern", "false", "final", "fn", "for", "gen", "if", "impl", "in", "let",
    "loop", "macro", "match", "mod", "move", "mut", "override", "priv", "pub", "ref", "return",
    "static", "struct", "trait", "true", "try", "type", "typeof", "unsafe", "unsized", "use",
    "virtual", "where", "while", "yield",
];

/// What no entry of a Kotlin enum is named, but what Rust has too.
const KOTLIN_WORDS: &[&str] = &[
    "actual",
    "annotation",
    "companion",
    "constructor",
    "crossinline",
    "data",
    "entries",
    "expect",
    "external",
    "infix",
    "init",
    "inline",
    "inner",
    "internal",
    "lateinit",
    "name",
    "noinline",
    "open",
    "operator",
    "ordinal",
    "out",
    "private",
    "protected",
    "public",
    "reified",
    "sealed",
    "suspend",
    "tailrec",
    "vararg",
];

// Scenario: a fieldless enum with a variant of each keyword of Rust, and one
// of each word Kotlin has in an enum. Each is refused, and the layer of that
// language does not compile.
#[test]
fn a_word_is_refused_of_a_variant_where_its_languages_layer_does_not_compile() {
    let tools = match Tools::found("names_words") {
        Ok(tools) => tools,
        Err(why) => return skipped(&why),
    };
    let mut roots = Roots::default();
    roots.types.push(parse_quote!(Tried));
    let placeholder = mapped("pub enum Tried { First, Placed, Last }", &roots)
        .unwrap_or_else(|error| panic!("{error}"));
    let words = |words: &[&str], of: fn(&Schema, usize) -> Sample| {
        let schemas = words
            .iter()
            .map(|word| with_variant(placeholder.clone(), "Placed", word));
        let schemas: Vec<Schema> = schemas.collect();
        for (word, schema) in words.iter().zip(&schemas) {
            assert!(!refused(schema).is_empty(), "`{word}` is not refused");
        }
        let samples = schemas.iter().enumerate();
        let samples = samples.map(|(index, schema)| of(schema, index));
        samples.collect::<Vec<Sample>>()
    };
    let rust = words(RUST_KEYWORDS, |schema, _| Sample {
        rust: emit_rust(schema, "amboss_core::flat").ok(),
        ..Sample::default()
    });
    let kotlin = words(KOTLIN_WORDS, |schema, index| Sample {
        kotlin: emit_kotlin(schema, &format!("names.s{index}")).ok(),
        ..Sample::default()
    });
    let folder = tools.folder.join("words");
    for (index, sample) in rust.iter().enumerate() {
        if let Some(layer) = &sample.rust {
            write(&folder.join(format!("rust/src/s{index}.rs")), layer);
        }
    }
    for (index, sample) in kotlin.iter().enumerate() {
        if let Some(layer) = &sample.kotlin {
            write(&folder.join(format!("kotlin/s{index}.kt")), layer);
        }
    }
    for (words, broken) in [
        (RUST_KEYWORDS, tools.rust_errors(&folder, &rust)),
        (KOTLIN_WORDS, tools.kotlin_errors(&folder, &kotlin)),
    ] {
        let broken: BTreeSet<usize> = broken.into_iter().map(|(index, _)| index).collect();
        for (index, word) in words.iter().enumerate() {
            assert!(
                broken.contains(&index),
                "`{word}` is refused, and it compiles"
            );
        }
    }
}

// Scenario: a type of each kind in lower case, named as a field that holds
// it (`one`), as a function the Dart layer declares (`_present`) and as
// nothing else (`loan`). Each is refused: the first two do not compile, and
// that the third does hangs on every field, parameter and local beside it.
#[test]
fn a_type_in_lower_case_is_refused_whether_it_compiles_or_not() {
    let tools = match Tools::found("names_lower_case") {
        Ok(tools) => tools,
        Err(why) => return skipped(&why),
    };
    let names = [("one", false), ("_present", false), ("loan", true)];
    let tried: Vec<(&str, &str, bool, Schema)> = KINDS
        .iter()
        .flat_map(|(kind, source)| {
            let placeholder = one_of(source);
            names.map(|(name, compiles)| {
                let schema = with_type(placeholder.clone(), "Tried", name);
                (*kind, name, compiles, schema)
            })
        })
        .collect();
    let samples: Vec<Sample> = tried
        .iter()
        .enumerate()
        .map(|(index, (.., schema))| Sample::whole(schema, index))
        .collect();
    let broken = tools.compile("lower_case", &samples);
    for ((kind, name, compiles, schema), broken) in tried.iter().zip(&broken) {
        let problems = refused(schema);
        assert!(
            problems
                .iter()
                .any(|problem| problem.contains("its first letter is lower case")),
            "{kind} `{name}`: {problems:?}"
        );
        assert_eq!(broken.is_empty(), *compiles, "{kind} `{name}`");
    }
}
