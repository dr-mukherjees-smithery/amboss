//! The crate scanned: every `.rs` file below the crate's directory – its
//! own `src/` and the sub-crates' – parsed once, with the module path it
//! is reached by. What a model, a view or a type is, the generator reads
//! from the items themselves: a model derives `Model`, a view carries
//! `#[view]`.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use proc_macro2::Span;
use syn::{Item, ItemFn, ItemStruct, Path as SynPath, Result};

use crate::parsing::file_location_2_base_path::file_location_2_base_path;
use crate::parsing::parse_source::parse_source;
use crate::parsing::places::SourceFile;
use crate::parsing::read_rust_files::{ParsedFile, SourceCodeString, resolve_against_crate};

/// A file of the scan: where it lies, the module path it is reached by,
/// its source and its syntax.
pub struct ScannedFile {
    /// The file's path below the scanned directory, as an error names it.
    pub file: String,
    /// Where the file lies.
    pub path: PathBuf,
    pub base_path: SynPath,
    pub source: String,
    pub ast: syn::File,
}

impl ScannedFile {
    /// The file as the readers of a single file take it.
    pub fn parsed_file(&self) -> ParsedFile {
        ParsedFile {
            base_path: self.base_path.clone(),
            source_code: SourceCodeString(self.source.clone()),
        }
    }

    /// The file as the places of what it defines are read from it.
    pub fn source_file(&self) -> SourceFile {
        SourceFile {
            path: Some(self.path.clone()),
            label: self.file.clone(),
            source: self.source.clone(),
        }
    }
}

/// Every `.rs` file below `crate_dir` that lies in a `src/` directory –
/// the crate's own (`src/domain/model.rs` is `crate::domain::model`) and
/// its sub-crates' (`trust/src/contact.rs` is `trust::contact`: a
/// sub-crate's directory is named as the crate). `target/` and hidden
/// directories are skipped, and so is a file outside a `src/` – a build
/// script, an integration test, an example. In path order.
pub fn read_crate(crate_dir: &Path) -> Result<Vec<ScannedFile>> {
    let mut found = Vec::new();
    walk(crate_dir, crate_dir, &mut found)?;
    found.sort();
    found
        .into_iter()
        .filter_map(|relative| {
            let components: Vec<String> = relative
                .components()
                .map(|component| component.as_os_str().to_string_lossy().into_owned())
                .collect();
            module_path_in_crate(&components).map(|base_path| (relative, base_path))
        })
        .map(|(relative, base_path)| read(&crate_dir.join(&relative), &relative, base_path))
        .collect::<Result<Vec<_>>>()
        .map(reached_from_outside)
}

/// A sub-crate's file whose module the crate keeps private (`mod values;`,
/// its items re-exported by the module that declares it – `pub use
/// values::…`) is reached by that module's path: the generated code is the
/// app's, outside the sub-crate, and names the re-export
/// (`notebook_document::InkName`, not `notebook_document::values::InkName`).
/// The crate's own files keep their paths, privacy holds not inside a crate.
fn reached_from_outside(mut files: Vec<ScannedFile>) -> Vec<ScannedFile> {
    let public: std::collections::HashMap<String, bool> = files
        .iter()
        .flat_map(|file| {
            let parent = path_segments(&file.base_path);
            file.ast.items.iter().filter_map(move |item| match item {
                Item::Mod(module) => Some((
                    format!("{parent}::{}", module.ident),
                    matches!(module.vis, syn::Visibility::Public(_)),
                )),
                _ => None,
            })
        })
        .collect();
    for file in &mut files {
        let segments: Vec<String> = path_segments(&file.base_path)
            .split("::")
            .map(str::to_string)
            .collect();
        if segments.first().is_none_or(|root| root == "crate") {
            continue;
        }
        let reached = (1..segments.len())
            .find(|&end| {
                !public
                    .get(&segments[..=end].join("::"))
                    .copied()
                    .unwrap_or(true)
            })
            .unwrap_or(segments.len());
        if reached < segments.len()
            && let Ok(path) = syn::parse_str(&segments[..reached].join("::"))
        {
            file.base_path = path;
        }
    }
    files
}

fn path_segments(path: &SynPath) -> String {
    path.segments
        .iter()
        .map(|segment| segment.ident.to_string())
        .collect::<Vec<_>>()
        .join("::")
}

/// The files and directories named instead of the crate – Amboss's own
/// fixtures, which share one test crate. A path resolves as a listed file
/// always did (`tests/…` and `../…` from the crate's directory); a
/// directory is read with every `.rs` below it. A file's module path is
/// its path's: `tests/shelf_file/mod.rs` is `crate::shelf_file`.
pub fn read_entries(entries: &[String]) -> Result<Vec<ScannedFile>> {
    let mut scanned = Vec::new();
    for entry in entries {
        let resolved = resolve_against_crate(entry);
        if resolved.is_dir() {
            let mut found = Vec::new();
            walk(&resolved, &resolved, &mut found)?;
            found.sort();
            for relative in found {
                let location = format!("{}/{}", entry.trim_end_matches('/'), path_text(&relative));
                let base_path = file_location_2_base_path(&location);
                scanned.push(read(
                    &resolved.join(&relative),
                    Path::new(&location),
                    base_path,
                )?);
            }
        } else {
            let base_path = file_location_2_base_path(entry);
            scanned.push(read(&resolved, Path::new(entry), base_path)?);
        }
    }
    Ok(scanned)
}

/// The struct of the file that derives `Model` – the file's domain model;
/// a file holds at most one.
pub fn model_struct(file: &ScannedFile) -> Result<Option<&ItemStruct>> {
    let models = models_in(&file.ast);
    match models.as_slice() {
        [] => Ok(None),
        [model] => Ok(Some(model)),
        [first, second, ..] => Err(syn::Error::new(
            Span::call_site(),
            format!(
                "`{}` holds two domain models, `{}` and `{}`: a model is a file of its own",
                file.file, first.ident, second.ident
            ),
        )),
    }
}

/// The structs of a file that derive `Model`.
pub fn models_in(ast: &syn::File) -> Vec<&ItemStruct> {
    ast.items
        .iter()
        .filter_map(|item| match item {
            Item::Struct(item_struct) if derives(&item_struct.attrs, "Model") => Some(item_struct),
            _ => None,
        })
        .collect()
}

/// The view functions of the file: each `fn` marked `#[view]` (by the
/// mark's last segment: `#[amboss::view]`).
pub fn view_functions(file: &ScannedFile) -> Vec<&ItemFn> {
    file.ast
        .items
        .iter()
        .filter_map(|item| match item {
            Item::Fn(item_fn) if is_marked(&item_fn.attrs, "view") => Some(item_fn),
            _ => None,
        })
        .collect()
}

/// Whether the attributes derive `derive` – by the derive path's last
/// segment, so `Model`, `amboss::Model` and `amboss_generator::Model` all
/// count.
pub fn derives(attrs: &[syn::Attribute], derive: &str) -> bool {
    attrs
        .iter()
        .filter(|attr| attr.path().is_ident("derive"))
        .any(|attr| {
            attr.parse_args_with(
                syn::punctuated::Punctuated::<SynPath, syn::Token![,]>::parse_terminated,
            )
            .is_ok_and(|paths| {
                paths
                    .iter()
                    .any(|path| path.segments.last().is_some_and(|s| s.ident == derive))
            })
        })
}

/// Whether an attribute's path ends in `mark` (`#[amboss::view]`).
pub fn is_marked(attrs: &[syn::Attribute], mark: &str) -> bool {
    attrs
        .iter()
        .any(|attr| attr.path().segments.last().is_some_and(|s| s.ident == mark))
}

/// Every struct and enum name the files define more than once, with the
/// files that define it, in their order.
pub fn doubled_names(files: &[ScannedFile]) -> BTreeMap<String, Vec<String>> {
    let mut defined: BTreeMap<String, Vec<String>> = BTreeMap::new();
    for file in files {
        for item in &file.ast.items {
            let ident = match item {
                Item::Struct(item_struct) => &item_struct.ident,
                Item::Enum(item_enum) => &item_enum.ident,
                _ => continue,
            };
            defined
                .entry(ident.to_string())
                .or_default()
                .push(file.file.clone());
        }
    }
    defined.retain(|_, files| files.len() > 1);
    defined
}

/// The module path of a file below the crate's directory, by its path's
/// components: `None` outside a `src/` directory.
fn module_path_in_crate(components: &[String]) -> Option<SynPath> {
    let src = components.iter().position(|component| component == "src")?;
    let root = match src {
        0 => "crate".to_string(),
        _ => components[src - 1].replace('-', "_"),
    };
    let mut modules: Vec<String> = components[src + 1..].to_vec();
    let file = modules.pop()?;
    let stem = file.strip_suffix(".rs")?;
    match (modules.is_empty(), stem) {
        (true, "lib" | "main") | (_, "mod") => {}
        _ => modules.push(stem.to_string()),
    }
    let path = std::iter::once(root)
        .chain(modules)
        .collect::<Vec<_>>()
        .join("::");
    syn::parse_str(&path).ok()
}

/// The `.rs` files below `dir`, as paths relative to `root`; `target/`
/// and hidden directories skipped.
fn walk(root: &Path, dir: &Path, found: &mut Vec<PathBuf>) -> Result<()> {
    let entries = std::fs::read_dir(dir).map_err(|error| io_error(dir, &error))?;
    for entry in entries {
        let entry = entry.map_err(|error| io_error(dir, &error))?;
        let path = entry.path();
        let name = entry.file_name().to_string_lossy().into_owned();
        let file_type = entry.file_type().map_err(|error| io_error(&path, &error))?;
        if file_type.is_dir() {
            if name != "target" && !name.starts_with('.') {
                walk(root, &path, found)?;
            }
        } else if file_type.is_file() && name.ends_with(".rs") {
            found.push(path.strip_prefix(root).unwrap_or(&path).to_path_buf());
        }
    }
    Ok(())
}

fn read(path: &Path, shown: &Path, base_path: SynPath) -> Result<ScannedFile> {
    let source = std::fs::read_to_string(path).map_err(|error| io_error(path, &error))?;
    let ast = parse_source(&source).map_err(|error| {
        syn::Error::new(
            Span::call_site(),
            format!("cannot parse `{}`: {error}", shown.display()),
        )
    })?;
    Ok(ScannedFile {
        file: path_text(shown),
        path: path.to_path_buf(),
        base_path,
        source,
        ast,
    })
}

fn path_text(path: &Path) -> String {
    path.components()
        .map(|component| component.as_os_str().to_string_lossy().into_owned())
        .collect::<Vec<_>>()
        .join("/")
}

fn io_error(path: &Path, error: &std::io::Error) -> syn::Error {
    syn::Error::new(
        Span::call_site(),
        format!("cannot read `{}`: {error}", path.display()),
    )
}

#[cfg(test)]
mod tests {
    use quote::ToTokens;

    use super::*;

    /// A crate written to a directory of its own for one test, removed
    /// when the test ends.
    struct FixtureCrate(PathBuf);

    impl FixtureCrate {
        fn new(name: &str, files: &[(&str, &str)]) -> Self {
            let dir =
                std::env::temp_dir().join(format!("amboss_scan_{name}_{}", std::process::id()));
            let _ = std::fs::remove_dir_all(&dir);
            for (path, source) in files {
                let file = dir.join(path);
                std::fs::create_dir_all(file.parent().expect("a file lies in a directory"))
                    .expect("the fixture's directory is made");
                std::fs::write(&file, source).expect("the fixture's file is written");
            }
            Self(dir)
        }
    }

    impl Drop for FixtureCrate {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    const SHELF_MODEL: &str = "
        #[derive(Default, amboss::Model)]
        pub struct ShelfModel { #[persist] books: Vec<Book> }
        pub enum ShelfModelError {}
    ";
    const TALLY_MODEL: &str = "
        #[derive(Default, amboss::Model)]
        pub struct TallyModel { #[ephemeral] count: u32 }
    ";
    const VIEWS: &str = "
        #[amboss::view]
        pub fn shelf(shelf: &ShelfModel) -> Vec<String> { Vec::new() }
        pub fn helper() -> u32 { 0 }
    ";
    const PART: &str = "#[derive(Clone)] pub struct Book { pub title: String }";

    // Scenario: a crate holds two models in two files, a view in a third
    // and a type in a sub-crate; a build output lies in `target/`, a build
    // script beside `src/`. The scan finds the four files of `src/`
    // directories with their module paths, the models by their derive,
    // the view by its mark; `target/` and the build script are not read.
    #[test]
    fn the_scan_finds_models_views_and_sub_crate_types() {
        let fixture = FixtureCrate::new(
            "finds",
            &[
                ("src/lib.rs", "pub mod domain;"),
                ("src/domain/shelf_model.rs", SHELF_MODEL),
                ("src/domain/tally_model/mod.rs", TALLY_MODEL),
                ("src/views/shelf.rs", VIEWS),
                ("parts/src/book.rs", PART),
                ("target/debug/build/out/generated.rs", "pub struct Book;"),
                ("build.rs", "fn main() {}"),
            ],
        );

        let scanned = read_crate(&fixture.0).expect("the crate is read");

        let found: Vec<(String, String)> = scanned
            .iter()
            .map(|file| {
                (
                    file.file.clone(),
                    file.base_path
                        .to_token_stream()
                        .to_string()
                        .replace(' ', ""),
                )
            })
            .collect();
        assert_eq!(
            found,
            [
                ("parts/src/book.rs", "parts::book"),
                ("src/domain/shelf_model.rs", "crate::domain::shelf_model"),
                (
                    "src/domain/tally_model/mod.rs",
                    "crate::domain::tally_model"
                ),
                ("src/lib.rs", "crate"),
                ("src/views/shelf.rs", "crate::views::shelf"),
            ]
            .map(|(file, path)| (file.to_string(), path.to_string()))
        );
        let models: Vec<String> = scanned
            .iter()
            .filter_map(|file| model_struct(file).expect("one model a file"))
            .map(|model| model.ident.to_string())
            .collect();
        assert_eq!(models, ["ShelfModel", "TallyModel"]);
        let views: Vec<String> = scanned
            .iter()
            .flat_map(view_functions)
            .map(|view| view.sig.ident.to_string())
            .collect();
        assert_eq!(views, ["shelf"]);
        assert!(doubled_names(&scanned).is_empty());
    }

    // Scenario: a sub-crate keeps a module private and re-exports its
    // items (`mod values; pub use values::Book;`), another module public.
    // A file of the private module is reached by the crate's path, one of
    // the public module by its own; the crate's own private module keeps
    // its path.
    #[test]
    fn a_sub_crate_module_kept_private_is_reached_by_its_re_export() {
        let fixture = FixtureCrate::new(
            "private",
            &[
                ("src/lib.rs", "mod domain;"),
                ("src/domain/mod.rs", "pub struct Shelf;"),
                (
                    "parts/src/lib.rs",
                    "mod values; pub mod cover; pub use values::Book;",
                ),
                ("parts/src/values.rs", PART),
                ("parts/src/cover.rs", "pub struct Cover;"),
            ],
        );

        let scanned = read_crate(&fixture.0).expect("the crate is read");

        let found: Vec<(String, String)> = scanned
            .iter()
            .map(|file| {
                (
                    file.file.clone(),
                    file.base_path
                        .to_token_stream()
                        .to_string()
                        .replace(' ', ""),
                )
            })
            .collect();
        assert_eq!(
            found,
            [
                ("parts/src/cover.rs", "parts::cover"),
                ("parts/src/lib.rs", "parts"),
                ("parts/src/values.rs", "parts"),
                ("src/domain/mod.rs", "crate::domain"),
                ("src/lib.rs", "crate"),
            ]
            .map(|(file, path)| (file.to_string(), path.to_string()))
        );
    }

    // Scenario: two files define a struct of one name. The doubled name is
    // reported with both files.
    #[test]
    fn a_doubled_name_is_reported_with_both_files() {
        let fixture = FixtureCrate::new(
            "doubled",
            &[
                ("src/domain/shelf_model.rs", SHELF_MODEL),
                ("parts/src/book.rs", PART),
                ("src/domain/book.rs", "pub enum Book { Lent }"),
            ],
        );

        let scanned = read_crate(&fixture.0).expect("the crate is read");

        assert_eq!(
            doubled_names(&scanned),
            BTreeMap::from([(
                "Book".to_string(),
                vec![
                    "parts/src/book.rs".to_string(),
                    "src/domain/book.rs".to_string()
                ]
            )])
        );
    }

    // Scenario: a file holds two models – refused, naming the file and
    // both.
    #[test]
    fn two_models_in_one_file_are_refused() {
        let fixture = FixtureCrate::new(
            "two_models",
            &[(
                "src/domain/models.rs",
                &format!("{SHELF_MODEL}{TALLY_MODEL}"),
            )],
        );

        let scanned = read_crate(&fixture.0).expect("the crate is read");
        let error = model_struct(&scanned[0])
            .expect_err("two models in a file are an error")
            .to_string();

        assert!(
            error.contains(
                "`src/domain/models.rs` holds two domain models, `ShelfModel` and `TallyModel`"
            ),
            "{error}"
        );
    }
}
