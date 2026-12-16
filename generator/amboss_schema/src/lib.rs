//! What crosses to the shells as FlatBuffers, and its schema.
//!
//! An app's views go to the shells as FlatBuffers, and its commands, query
//! results and errors cross the same way. What crosses is found by
//! reachability – from the views' returns, the commands' and the queries'
//! parameters and results, the errors – over the types of the crate's
//! scan and of the contracts it names ([`TypeRegistry`]); no annotation
//! marks it. Each reached Rust type is mapped by the function of its shape
//! ([`mapping`]):
//!
//! | Rust | schema |
//! |---|---|
//! | struct (named, tuple of two or more, unit) | `table`, fields in declaration order (`field0`, … for a tuple's) |
//! | struct (named, tuple of two or more) all of whose fields are fixed-size – a scalar, a fieldless enum, such a struct or a newtype over one, an array `[T; n]` of them (`n` a number) | `struct`, inline where it is held, laid out as flatc lays it out; an array's elements are the fields `<name>_0`, `<name>_1`, … (flatc 25.9.23 refuses arrays for Dart, Kotlin and Swift; the bytes are an array's). Not one over [`MOST_STRUCT_BYTES`], which stays a table |
//! | struct of one unnamed field (newtype) | its inner type's field – the name kept for the typed layers |
//! | fieldless enum | `enum : ubyte` (`ushort` over 256 variants, or marked `#[repr(u16)]`) |
//! | enum with data | `union` of a table per variant, `<Enum>_<Variant>` (a unit variant an empty table) |
//! | empty enum | nothing – no field and no variant holds it |
//! | struct or enum marked `#[amboss::worded]` | its phrase: the union `CorePhrase` ([`PHRASE_UNION`]) of the app's phrases' part, merged in by the codegen step; in a view only ([`Mapped::Worded`]) |
//! | `Option<scalar>`, `Option<fieldless enum>` | a wrapper table `Opt<T> { value }` (Dart has no optional scalars) |
//! | `Option<other>` | the field, absent for `None` (a struct's too) |
//! | `Vec<T>`, `&[T]`, `VecDeque<T>` | `[T]` – of structs one block of them; an element a vector cannot hold (a union, bytes, a vector, an `Option` – of a struct too) in an entry table `<T>Entry { value }` |
//! | `HashSet<T>`, `BTreeSet<T>` | `[T]`, a `HashSet` written sorted |
//! | `HashMap<K, V>`, `BTreeMap<K, V>` | `[<K><V>Entry]` of `key` and `value`, a `HashMap` written sorted by its keys |
//! | `(A, B)` | a table `<A><B>Tuple { field0, field1 }` |
//! | `()` | the empty table `Unit` |
//! | `Vec<u8>`, `&[u8]`, `[u8; N]`, `uuid::Uuid` | `[ubyte]` (Dart reads no fixed arrays: a length is checked when read; the Rust typed layer reads `[u8; N]` where `N` is a number) |
//! | `String`, `&str`, `Box<str>`, `Cow<str>` | `string` |
//! | `bool`, `u8` … `u64`, `i8` … `i64`, `f32`, `f64` | the scalar; `usize` / `isize` as `ulong` / `long` |
//! | `&T`, `Box<T>`, `Arc<T>`, `Rc<T>`, `Cow<T>` | `T` |
//!
//! A tuple's fields are `field0`, `field1`, … – a name beginning with `_`
//! is private in Dart. The commands are a table per command
//! (`<Model>Command_<Command>`, a field per parameter the shell passes), a
//! union per model (`<Model>Command`) and the union `Event` of a table
//! `Event_<Model>` per model under the root table `EventMessage` – a shell
//! emits an event, which names one model's command; the
//! queries the same (`QueryMessage`), a query's result a table of its own
//! (`<Model>QueryOutcome_<Query> { value }`); the errors under
//! `ErrorMessage`, beside their display text (`message`). A view's root is the table of the type it returns, or a
//! table `View_<View> { value }` around any other type; the arguments a
//! shell pulls a view with are a table `ViewArgs_<View>`, a field per
//! parameter the shell passes – none for a view without such parameters.
//! What a shell opens the app with – the app's type marked
//! `#[amboss::shell_open]` – is rooted in `OpenMessage { open }`, the views
//! it names at the open in `OpenViews { views: [OpenView] }`, and the
//! open's answer in `OpenAnswer { constants, outcome: OpenOutcome }` – the
//! app's constants (the value of its function marked
//! `#[amboss::shell_start]`; no field without one) and the views pulled at
//! the open or the error it failed with and why ([`open_items`]).
//! A shell function (`#[amboss::shell_fn]`, a pure function a shell calls
//! synchronously) has a table `ShellFnArgs_<Function>`, a field per
//! parameter – none for a function without parameters –, and a table
//! `ShellFnResult_<Function> { value }` around what it returns.
//!
//! [`reachable`] maps the roots, [`emit_fbs`] writes the `.fbs`, [`dart`]
//! the Dart typed layer over `flatc --dart`'s readers ([`write_dart`] both
//! files, for the app's codegen step), [`kotlin`] the Kotlin one, which
//! reads the bytes itself ([`write_kotlin`]), [`swift`] the Swift one beside
//! `flatc --swift`'s code ([`write_swift`]), [`rust`] the Rust one over
//! `amboss_core::flat` ([`write_rust`]) – no flatc. The proc macro (the Rust
//! writer and reader) and the app's codegen step (the `.fbs`, the shells'
//! typed layers; `generate_core_api_macro::codegen`, which reads the app's
//! crate as the macro reads it) both map through this crate, so they agree.

pub mod crossing;
pub mod dart;
pub mod emit;
mod files;
mod flatc_names;
pub mod kotlin;
pub mod mapping;
mod reach;
mod refusal;
mod refused_names;
pub mod rust;
pub mod swift;
mod walk;

use std::collections::BTreeSet;
use std::fmt;

pub use generate_sql_schema_macro::TypeRegistry;

pub use crossing::{
    CallKind, CrossingType, Field, FlatType, Origin, Shape, StructField, StructLayout, UnionMember,
};
pub use dart::{DartFiles, WriteError, emit_dart, write_dart};
pub use emit::{NAMESPACE, emit_fbs};
pub use kotlin::{KotlinFiles, emit_kotlin, write_kotlin};
pub use mapping::{Indirection, MapKind, Mapped, PHRASE_UNION, Scalar, Seq, Text, UNIT, Width};
pub use rust::{RustFiles, emit_rust, write_rust};
pub use swift::{SwiftFiles, emit_swift, write_swift};

/// What the schema is reached from.
#[derive(Debug, Clone, Default)]
pub struct Roots {
    /// The views, each by its function's name and its return type.
    pub views: Vec<ViewRoot>,
    /// The commands and queries a shell reaches, per model.
    pub models: Vec<ModelRoots>,
    /// The error a shell is handed (`ProcessingError`), under
    /// `ErrorMessage`.
    pub error: Option<syn::Type>,
    /// What a shell opens the app with – the type marked
    /// `#[amboss::shell_open]` –, under `OpenMessage`.
    pub open: Option<syn::Type>,
    /// The shell functions (`#[amboss::shell_fn]`), in the order of their
    /// kinds.
    pub shell_fns: Vec<ShellFnRoot>,
    /// The open's answer, `OpenAnswer` – none where only what comes in is
    /// reached (the reader's roots).
    pub answer: Option<AnswerRoot>,
    /// Whether the views a shell names at its open are reached:
    /// `OpenViews { views: [OpenView] }` – not on the writer's side.
    pub open_views: bool,
    /// Further types the schema holds whole (`ViewKind`).
    pub types: Vec<syn::Type>,
}

/// The open's answer: `OpenAnswer { constants, outcome: OpenOutcome }`,
/// `constants` the type the app's function marked `#[amboss::shell_start]`
/// returns – no field where the app marks none. `OpenOutcome` and what it
/// holds are [`open_items`]'s, which the caller hands among the generated
/// items.
#[derive(Debug, Clone, Default)]
pub struct AnswerRoot {
    pub constants: Option<syn::Type>,
}

/// The types of the open, the same in every app, as the schema maps them:
/// `OpenView` and `OpenedView` – `amboss_core::flat`'s – and
/// `OpenFailure` – `amboss_core`'s –, which the generated `api` module
/// re-exports, and `OpenOutcome`, which it writes: the views pulled at the
/// open, or the error the open failed with, its display text, why and
/// whether opening again may work. The
/// generator hands them among its own items
/// ([`reachable`]'s `generated`) wherever [`Roots::answer`] or
/// [`Roots::open_views`] is set. `OpenFailure`'s variants are
/// `amboss_core::OpenFailure`'s, in its order: the generated writer
/// matches the re-exported type on them, so one missing does not compile.
pub fn open_items() -> Vec<syn::Item> {
    vec![
        syn::parse_quote! {
            #[derive(Debug, Clone, PartialEq, Eq)]
            pub struct OpenView {
                pub kind: u16,
                pub args: Vec<u8>,
            }
        },
        syn::parse_quote! {
            #[derive(Debug, Clone, PartialEq, Eq)]
            pub struct OpenedView {
                pub kind: u16,
                pub args_digest: Option<[u8; 16]>,
                pub bytes: Vec<u8>,
                pub digest: [u8; 16],
            }
        },
        syn::parse_quote! {
            #[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
            pub enum OpenFailure {
                StorageFull,
                NoAccess,
                Unreadable,
                NewerVersion,
                ShellMistake,
                Panicked,
                Other,
            }
        },
        syn::parse_quote! {
            /// How the open went, as the open's answer holds it: the views
            /// the shell named, pulled right after the app's state was
            /// loaded, or the error the open failed with, its display text,
            /// why, and whether opening again may work – the reason's
            /// (`amboss_core::OpenFailure::may_open_again`), so no shell
            /// guesses it.
            #[derive(Debug)]
            pub enum OpenOutcome {
                Opened { views: Vec<OpenedView> },
                Failed {
                    error: ProcessingError,
                    message: String,
                    reason: OpenFailure,
                    may_open_again: bool,
                },
            }
        },
    ]
}

/// A shell function: its name, the parameters the shell passes in their
/// order (`ShellFnArgs_<Function>`) – each as the owned type that crosses,
/// a `&str` as `String` – and the value it returns
/// (`ShellFnResult_<Function>`): a `Result`'s `Ok`. `None` where only one
/// side is reached (the writer's roots, the reader's).
#[derive(Debug, Clone)]
pub struct ShellFnRoot {
    pub name: syn::Ident,
    pub params: Option<Vec<(syn::Ident, syn::Type)>>,
    pub returns: Option<syn::Type>,
}

/// The table of the arguments a shell calls the shell function `function`
/// with: `ShellFnArgs_<Function>`. A function without parameters has none.
pub fn shell_fn_args_table(function: &syn::Ident) -> String {
    format!("ShellFnArgs_{}", reach::pascal(&function.to_string()))
}

/// The table of what the shell function `function` returns:
/// `ShellFnResult_<Function> { value }`.
pub fn shell_fn_result_table(function: &syn::Ident) -> String {
    format!("ShellFnResult_{}", reach::pascal(&function.to_string()))
}

/// A view: its function's name, the parameters the shell passes in their
/// order (`ViewArgs_<View>`), and the type it returns – `None` where only
/// what comes in is reached (the reader's roots).
#[derive(Debug, Clone)]
pub struct ViewRoot {
    pub name: syn::Ident,
    pub params: Vec<(syn::Ident, syn::Type)>,
    pub returns: Option<syn::Type>,
}

/// The table of the arguments a shell pulls the view `view` with:
/// `ViewArgs_<View>`. A view without parameters has none.
pub fn view_args_table(view: &syn::Ident) -> String {
    format!("ViewArgs_{}", reach::pascal(&view.to_string()))
}

/// The commands and queries of a model a shell reaches.
#[derive(Debug, Clone)]
pub struct ModelRoots {
    pub model: syn::Ident,
    pub commands: Vec<CallRoot>,
    pub queries: Vec<CallRoot>,
}

/// A command or a query: its function's name, the parameters the shell
/// passes in their order, and – a query's – the value it returns (its
/// `Result`'s `Ok`).
#[derive(Debug, Clone)]
pub struct CallRoot {
    pub name: syn::Ident,
    pub params: Vec<(syn::Ident, syn::Type)>,
    pub returns: Option<syn::Type>,
}

/// The schema: every crossing type by name, each view's root table and
/// each shell function's tables.
#[derive(Debug, Clone)]
pub struct Schema {
    pub types: Vec<CrossingType>,
    pub views: Vec<ViewTable>,
    /// The shell functions, in the order of their kinds: the function at
    /// `n` is called with the kind `n`.
    pub shell_fns: Vec<ShellFnTables>,
    /// The types marked `#[amboss::withheld]`, by name – newtypes, which
    /// are no type of the schema, among them: a typed layer prints no value
    /// of one, only its name and "withheld". The `.fbs` and the bytes hold
    /// nothing of it.
    pub withheld: BTreeSet<String>,
}

impl Schema {
    /// The schema type of that name.
    pub fn get(&self, name: &str) -> Option<&CrossingType> {
        self.types.iter().find(|crossing| crossing.name == name)
    }

    /// The name a typed layer prints instead of the type's values, where
    /// they are withheld: its own – the enum's for a member's table of a
    /// marked enum, as which member a value is is a value too.
    pub fn withheld_as(&self, crossing: &CrossingType) -> Option<String> {
        let owner = match &crossing.origin {
            Origin::Variant { owner, .. } => Some(owner.to_string()),
            _ => None,
        };
        std::iter::once(crossing.name.clone())
            .chain(owner)
            .find(|name| self.withheld.contains(name))
    }

    /// The types marked `#[amboss::worded]` its fields hold, each once, by
    /// name.
    pub fn worded(&self) -> Vec<syn::Ident> {
        let mut worded: Vec<syn::Ident> = Vec::new();
        for crossing in &self.types {
            let Shape::Table(fields) = &crossing.shape else {
                continue;
            };
            for ident in fields.iter().filter_map(|field| field.mapped.worded()) {
                if !worded.contains(ident) {
                    worded.push(ident.clone());
                }
            }
        }
        worded.sort_by_key(ToString::to_string);
        worded
    }

    /// Whether every worded value has its phrase: the union `CorePhrase`
    /// ([`PHRASE_UNION`]), which the app's phrases' part defines – the
    /// shells' readers of a schema without it would name a type that is
    /// not there.
    ///
    /// # Errors
    /// A worded type in a schema without the union, naming each.
    pub fn phrased(self) -> Result<Schema, SchemaError> {
        let worded = self.worded();
        let phrases = self
            .get(PHRASE_UNION)
            .is_some_and(|crossing| matches!(crossing.shape, Shape::Union(_)));
        if worded.is_empty() || phrases {
            return Ok(self);
        }
        Err(SchemaError {
            names: Vec::new(),
            problems: worded
                .iter()
                .map(|ident| {
                    format!(
                        "`{ident}` is marked `#[amboss::worded]`: it crosses as its phrase, the \
                         union `{PHRASE_UNION}` of the phrases' part – merge it in \
                         (`amboss_i18n_catalog`'s `Catalog::schema_part`)"
                    )
                })
                .collect(),
        })
    }

    /// The schema and `other` as one – the app's and a part of its own,
    /// such as the phrases' (`amboss_i18n_catalog`): a type both hold
    /// alike is held once, the types by name.
    ///
    /// # Errors
    /// Two types of one name that differ, or whose readers would share a
    /// name, or a name nothing a shell compiles takes ([`reachable`]'s
    /// checks, over both parts).
    pub fn merged(self, other: Schema) -> Result<Schema, SchemaError> {
        let mut types: std::collections::BTreeMap<String, CrossingType> = self
            .types
            .into_iter()
            .map(|crossing| (crossing.name.clone(), crossing))
            .collect();
        let mut problems = Vec::new();
        for crossing in other.types {
            match types.get(&crossing.name) {
                Some(held) if held != &crossing => problems.push(format!(
                    "both parts of the schema hold a type `{}`, each its own",
                    crossing.name
                )),
                Some(_) => {}
                None => {
                    types.insert(crossing.name.clone(), crossing);
                }
            }
        }
        if !self.shell_fns.is_empty() && !other.shell_fns.is_empty() {
            problems.push(
                "both parts of the schema hold shell functions: their kinds would clash"
                    .to_string(),
            );
        }
        refusal::refuse(problems, Vec::new(), None)?;
        let mut views = self.views;
        views.extend(other.views);
        let mut shell_fns = self.shell_fns;
        shell_fns.extend(other.shell_fns);
        let mut withheld = self.withheld;
        withheld.extend(other.withheld);
        let merged = Schema {
            types: types.into_values().collect(),
            views,
            shell_fns,
            withheld,
        };
        let mut refused = reach::name_clashes(&merged.types);
        refused.extend(refused_names::refused_names(&merged));
        // The app's own names were asked where its schema was built: what is
        // refused here lies between the parts, or in a part no source names.
        refusal::refuse(Vec::new(), refused, None)?;
        Ok(merged)
    }
}

/// A view and the table its bytes are rooted in: the table of the type it
/// returns (`mapped`), or the wrapper `View_<View>` around it.
#[derive(Debug, Clone, PartialEq)]
pub struct ViewTable {
    pub view: syn::Ident,
    pub table: String,
    pub mapped: Mapped,
}

/// A shell function and its tables: the kind a shell calls it by – its
/// place among the app's shell functions, by name –, the table of its
/// arguments (`ShellFnArgs_<Function>`; none for a function without
/// parameters) and the table of its result (`ShellFnResult_<Function>`),
/// whose `value` is mapped as `returns` – `None` for a function returning
/// `()`, whose result table is empty.
#[derive(Debug, Clone, PartialEq)]
pub struct ShellFnTables {
    pub function: syn::Ident,
    pub kind: u16,
    pub args: Option<String>,
    pub result: String,
    pub returns: Option<Mapped>,
}

/// What the schema cannot map – every problem, each naming where it is.
#[derive(Debug, Clone, PartialEq)]
pub struct SchemaError {
    /// The names that have to change, a message each: which languages – or
    /// which languages' generated code – do not take it, where the app's
    /// source names it, and why.
    pub names: Vec<String>,
    /// What else cannot be mapped.
    pub problems: Vec<String>,
}

impl SchemaError {
    /// Of one problem, which is no name's.
    pub fn of(problem: impl Into<String>) -> Self {
        Self {
            names: Vec::new(),
            problems: vec![problem.into()],
        }
    }

    /// What the app's developer is told: a message per name, and one of the
    /// rest.
    pub fn messages(&self) -> Vec<String> {
        let rest = (!self.problems.is_empty()).then(|| {
            format!(
                "what crosses to the shells cannot be mapped to FlatBuffers: {}",
                self.problems.join("; ")
            )
        });
        self.names.iter().cloned().chain(rest).collect()
    }
}

impl fmt::Display for SchemaError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.messages().join("\n"))
    }
}

impl std::error::Error for SchemaError {}

/// The root tables of the messages a shell sends and is handed.
pub use reach::{
    ERROR_MESSAGE, EVENT_MESSAGE, MOST_STRUCT_BYTES, OPEN_ANSWER, OPEN_MESSAGE, OPEN_VIEWS,
    QUERY_MESSAGE, WITHHELD, WORDED,
};

/// Every type reached from the roots, mapped: the registry's (the crate's
/// scan, the contracts) and `generated`, the items the generator writes
/// itself (`ProcessingError`, `ViewKind`), found first. A type that maps
/// to nothing – not found, generic, a kind no shell reads – is a problem,
/// and so is a name with which something a shell compiles does not compile:
/// flatc's Dart or Swift code, a typed layer –, or that of a type or a model
/// whose first letter is lower case. Every problem is returned at once.
pub fn reachable(
    registry: &TypeRegistry,
    generated: &[syn::Item],
    roots: &Roots,
) -> Result<Schema, SchemaError> {
    reach::Mapper::new(registry, generated).reach(roots, true)
}

/// The same of `roots`, a part of those [`reachable`] mapped: their names
/// are not asked again.
pub fn part_reachable(
    registry: &TypeRegistry,
    generated: &[syn::Item],
    roots: &Roots,
) -> Result<Schema, SchemaError> {
    reach::Mapper::new(registry, generated).reach(roots, false)
}
