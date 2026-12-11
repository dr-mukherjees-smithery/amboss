//! Where the app's sources name what they define: the file, the line and
//! the column of a type, a variant, a field, a function, a parameter. The
//! generator reads the files itself, so no span of theirs leads the compiler
//! there – an error says the place in its text.

use std::collections::BTreeMap;
use std::fmt;
use std::path::{Path, PathBuf};

use syn::ext::IdentExt as _;
use syn::{Fields, FnArg, Ident, ImplItem, Item, Pat, Signature, Type};

use crate::parsing::scan_crate::is_marked;

/// A source the generator read: its text, and its file – none of a source
/// the generator carries, which a label names.
#[derive(Debug, Clone)]
pub struct SourceFile {
    pub path: Option<PathBuf>,
    pub label: String,
    pub source: String,
}

impl SourceFile {
    /// The file as an error names it: below its workspace's directory, as
    /// rustc does.
    fn shown(&self) -> String {
        self.path
            .as_deref()
            .and_then(in_workspace)
            .unwrap_or_else(|| self.label.clone())
    }
}

/// The file's path below the workspace it belongs to – the nearest directory
/// above it whose `Cargo.toml` has a `[workspace]` –, none where there is
/// none.
fn in_workspace(path: &Path) -> Option<String> {
    let path = path.canonicalize().ok()?;
    let root = path.ancestors().skip(1).find(|directory| {
        std::fs::read_to_string(directory.join("Cargo.toml")).is_ok_and(|manifest| {
            manifest
                .lines()
                .any(|line| line.trim_start().starts_with("[workspace"))
        })
    })?;
    let below = path.strip_prefix(root).ok()?;
    let components: Vec<String> = below
        .components()
        .map(|component| component.as_os_str().to_string_lossy().into_owned())
        .collect();
    Some(components.join("/"))
}

/// A place in a file: its line and its column, from 1, as rustc counts them.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub struct Place {
    pub file: String,
    pub line: usize,
    pub column: usize,
}

impl fmt::Display for Place {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}:{}:{}", self.file, self.line, self.column)
    }
}

/// The places by the path of names that leads to each – a type's field by
/// the type's and its own –, without a raw identifier's `r#`.
#[derive(Debug, Default)]
pub struct Places {
    types: BTreeMap<Vec<String>, Place>,
    methods: BTreeMap<Vec<String>, Place>,
    views: BTreeMap<Vec<String>, Place>,
    shell_fns: BTreeMap<Vec<String>, Place>,
}

impl Places {
    /// The places of everything the files define at their top level. A file
    /// that does not parse has none.
    pub fn of(files: &[SourceFile]) -> Self {
        let mut places = Places::default();
        let _positions = Positions::told();
        for file in files {
            let Ok(ast) = syn::parse_file(&file.source) else {
                continue;
            };
            let named = file.shown();
            for item in &ast.items {
                places.note(&named, item);
            }
        }
        places
    }

    /// A struct or an enum (`["Loan"]`), a variant (`["State", "Open"]`), a
    /// field of one or of the other (`["Loan", "title"]`, `["State",
    /// "Open", "since"]`).
    pub fn of_type(&self, names: &[&str]) -> Option<&Place> {
        self.types.get(&path(names))
    }

    /// A method (`["ShelfModel", "lend"]`), a parameter of one.
    pub fn of_method(&self, names: &[&str]) -> Option<&Place> {
        self.methods.get(&path(names))
    }

    /// A function marked `#[amboss::view]`, a parameter of one.
    pub fn of_view(&self, names: &[&str]) -> Option<&Place> {
        self.views.get(&path(names))
    }

    /// A function marked `#[amboss::shell_fn]`, a parameter of one.
    pub fn of_shell_fn(&self, names: &[&str]) -> Option<&Place> {
        self.shell_fns.get(&path(names))
    }

    fn note(&mut self, file: &str, item: &Item) {
        match item {
            Item::Struct(item) => {
                note_at(&mut self.types, file, &[], &item.ident);
                note_fields(&mut self.types, file, &[&item.ident], &item.fields);
            }
            Item::Enum(item) => {
                note_at(&mut self.types, file, &[], &item.ident);
                for variant in &item.variants {
                    note_at(&mut self.types, file, &[&item.ident], &variant.ident);
                    let owner = [&item.ident, &variant.ident];
                    note_fields(&mut self.types, file, &owner, &variant.fields);
                }
            }
            Item::Impl(item) if item.trait_.is_none() => {
                let Type::Path(of) = &*item.self_ty else {
                    return;
                };
                let Some(owner) = of.path.segments.last().map(|segment| &segment.ident) else {
                    return;
                };
                for member in &item.items {
                    if let ImplItem::Fn(function) = member {
                        note_function(&mut self.methods, file, &[owner], &function.sig);
                    }
                }
            }
            Item::Fn(item) if is_marked(&item.attrs, "view") => {
                note_function(&mut self.views, file, &[], &item.sig);
            }
            Item::Fn(item) if is_marked(&item.attrs, "shell_fn") => {
                note_function(&mut self.shell_fns, file, &[], &item.sig);
            }
            _ => {}
        }
    }
}

fn path(names: &[&str]) -> Vec<String> {
    names.iter().map(|name| (*name).to_string()).collect()
}

/// Notes the place of `ident`, of `owner`; of two so named the first.
fn note_at(places: &mut BTreeMap<Vec<String>, Place>, file: &str, owner: &[&Ident], ident: &Ident) {
    let names = owner
        .iter()
        .copied()
        .chain([ident])
        .map(|ident| ident.unraw().to_string())
        .collect();
    let start = ident.span().start();
    places.entry(names).or_insert_with(|| Place {
        file: file.to_string(),
        line: start.line,
        column: start.column + 1,
    });
}

fn note_fields(
    places: &mut BTreeMap<Vec<String>, Place>,
    file: &str,
    owner: &[&Ident],
    fields: &Fields,
) {
    for ident in fields.iter().filter_map(|field| field.ident.as_ref()) {
        note_at(places, file, owner, ident);
    }
}

fn note_function(
    places: &mut BTreeMap<Vec<String>, Place>,
    file: &str,
    owner: &[&Ident],
    signature: &Signature,
) {
    note_at(places, file, owner, &signature.ident);
    let function: Vec<&Ident> = owner.iter().copied().chain([&signature.ident]).collect();
    for input in &signature.inputs {
        if let FnArg::Typed(parameter) = input
            && let Pat::Ident(named) = &*parameter.pat
        {
            note_at(places, file, &function, &named.ident);
        }
    }
}

/// While it is held, what is parsed knows its positions: the compiler's
/// tokens, which a macro parses a file into, know only the macro's call, so
/// `proc_macro2`'s own take their place. Nothing parsed meanwhile may be
/// kept.
struct Positions;

impl Positions {
    fn told() -> Self {
        proc_macro2::fallback::force();
        Positions
    }
}

impl Drop for Positions {
    fn drop(&mut self) {
        proc_macro2::fallback::unforce();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const SHELF: &str = "\
use std::fmt;

pub struct Loan {
    /// The title – ü.
    pub title: String,  pub r#type: u32,
}

pub enum State { Open, Lent { to: String } }

impl ShelfModel {
    pub fn lend(&mut self, title: String) {}
}

impl fmt::Display for ShelfModel {
    fn fmt(&self, f: u32) {}
}

#[amboss::view]
pub fn shelf(model: &ShelfModel, from: u32) -> Shelf {}

#[amboss::shell_fn]
pub fn doubled(count: u32) -> u32 {}

fn helper(count: u32) {}
";

    fn places() -> Places {
        Places::of(&[SourceFile {
            path: None,
            label: "src/shelf.rs".to_string(),
            source: SHELF.to_string(),
        }])
    }

    fn shown(place: Option<&Place>) -> String {
        place.map(Place::to_string).unwrap_or_default()
    }

    // Scenario: a file defines a struct, an enum, a model's method, a view
    // and a shell function. Each, its fields, variants and parameters are
    // found by name, a raw one without its `r#`, at the line and the column
    // rustc would name; what is no shell's – a trait's method, a helper – is
    // not.
    #[test]
    fn what_a_file_defines_is_found_by_its_names() {
        let places = places();
        assert_eq!(shown(places.of_type(&["Loan"])), "src/shelf.rs:3:12");
        assert_eq!(
            shown(places.of_type(&["Loan", "title"])),
            "src/shelf.rs:5:9"
        );
        assert_eq!(
            shown(places.of_type(&["Loan", "type"])),
            "src/shelf.rs:5:29"
        );
        assert_eq!(
            shown(places.of_type(&["State", "Lent"])),
            "src/shelf.rs:8:24"
        );
        assert_eq!(
            shown(places.of_type(&["State", "Lent", "to"])),
            "src/shelf.rs:8:31"
        );
        assert_eq!(
            shown(places.of_method(&["ShelfModel", "lend"])),
            "src/shelf.rs:11:12"
        );
        assert_eq!(
            shown(places.of_method(&["ShelfModel", "lend", "title"])),
            "src/shelf.rs:11:28"
        );
        assert_eq!(shown(places.of_view(&["shelf"])), "src/shelf.rs:19:8");
        assert_eq!(
            shown(places.of_view(&["shelf", "from"])),
            "src/shelf.rs:19:34"
        );
        assert_eq!(
            shown(places.of_shell_fn(&["doubled", "count"])),
            "src/shelf.rs:22:16"
        );
        assert_eq!(places.of_method(&["ShelfModel", "fmt"]), None);
        assert_eq!(places.of_view(&["helper"]), None);
    }

    // Scenario: a source of a workspace's crate. The place names the file
    // below the workspace's directory, as rustc does.
    #[test]
    fn a_file_is_named_below_its_workspace() {
        let manifest = Path::new(env!("CARGO_MANIFEST_DIR"));
        let places = Places::of(&[SourceFile {
            path: Some(manifest.join("src/parsing/places.rs")),
            label: "src/parsing/places.rs".to_string(),
            source: "pub struct Loan;".to_string(),
        }]);
        assert_eq!(
            shown(places.of_type(&["Loan"])),
            "generator/parse_rust_file_macro/src/parsing/places.rs:1:12"
        );
    }
}
