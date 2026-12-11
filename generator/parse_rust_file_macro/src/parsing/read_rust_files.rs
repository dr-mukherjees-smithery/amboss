use log::{debug, trace};
use proc_macro2::Span;
use std::path::{Path, PathBuf};
use syn::{Path as SynPath, Result};

use crate::parsing::file_location_2_base_path::file_location_2_base_path;

#[derive(Debug, PartialEq, Clone)]
pub struct SourceCodeString(pub String);

pub struct ParsedFile {
    pub base_path: SynPath,
    pub source_code: SourceCodeString,
}

fn find_crate_root_from_call_site() -> Option<PathBuf> {
    // proc_macro2 spans carry call-site information when the "span-locations"
    // feature is enabled. If unavailable, fall back to current_dir-based
    // resolution later.
    std::env::var("CARGO_MANIFEST_DIR").ok().map(PathBuf::from)
}

fn find_workspace_root(crt_root: &Path) -> Option<PathBuf> {
    let mut dir = crt_root.to_path_buf();
    loop {
        let candidate = dir.join("Cargo.lock");
        if candidate.exists() {
            return Some(dir);
        }
        if !dir.pop() {
            return None;
        }
    }
}

fn resolve_file_path(
    file_path: &str,
    crate_root: Option<&Path>,
    workspace_root: Option<&Path>,
) -> PathBuf {
    let candidate = Path::new(file_path);

    if candidate.is_absolute() {
        return candidate.to_path_buf();
    }

    // Relative to the crate that invokes the macro: its own `src` / `tests`,
    // or a sibling reached with `..` — neither depends on where a lockfile is.
    if (candidate.starts_with("src")
        || candidate.starts_with("tests")
        || candidate.starts_with(".."))
        && let Some(root) = crate_root
    {
        return root.join(candidate);
    }

    if let Some(workspace) = workspace_root {
        return workspace.join(candidate);
    }

    candidate.to_path_buf()
}

/// A path as a listed file resolves: `src/…`, `tests/…` and `../…` from
/// the crate that invokes the macro, any other relative path from the
/// workspace's root.
pub fn resolve_against_crate(file_path: &str) -> PathBuf {
    let crate_root = find_crate_root_from_call_site();
    let workspace_root = crate_root.as_deref().and_then(find_workspace_root);
    resolve_file_path(file_path, crate_root.as_deref(), workspace_root.as_deref())
}

/// reads multiple rust files, generates use statements for them and returns their content in one concatenated String
pub fn read_rust_file_content(file_paths: Vec<String>) -> Result<Vec<ParsedFile>> {
    let crate_root = find_crate_root_from_call_site();
    let workspace_root = crate_root.as_deref().and_then(find_workspace_root);

    file_paths
        .iter()
        .map(|file_path| {
            let resolved_path =
                resolve_file_path(file_path, crate_root.as_deref(), workspace_root.as_deref());

            std::fs::read_to_string(&resolved_path)
                .map_err(|io_error| {
                    syn::Error::new(
                            Span::call_site(),
                            format!(
                                "Error loading the given file: {io_error}\nLooked in: {resolved_path:?}\nFile paths need to start from the project root."
                            ),
                        )
                    })
                .map(|source| {
                    trace!("File content:\n{}", source);
                    let base_path = file_location_2_base_path(file_path);
                    debug!("Base path is: {:#?}", base_path);
                    ParsedFile {
                        base_path,
                        source_code: SourceCodeString(source),
                    }
                })
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_file_relative_to_crate_root() {
        let result = read_rust_file_content(vec!["src/lib.rs".to_string()])
            .expect("should load lib.rs from calling crate");
        assert!(
            !result.is_empty(),
            "expected at least one parsed file for src/lib.rs"
        );
    }

    // Scenario: a crate names a file of a sibling crate with `..`; it is
    // found from the crate's own directory, wherever the workspace's
    // lockfile is.
    #[test]
    fn a_sibling_path_resolves_from_the_crate_root() {
        let resolved = resolve_file_path(
            "../app_core/src/domain/model.rs",
            Some(Path::new("/repo/shell")),
            Some(Path::new("/elsewhere")),
        );
        assert_eq!(
            resolved,
            PathBuf::from("/repo/shell/../app_core/src/domain/model.rs")
        );
    }

    // Scenario: any other relative path starts at the workspace root.
    #[test]
    fn a_plain_path_resolves_from_the_workspace_root() {
        let resolved = resolve_file_path(
            "app_core/src/domain/model.rs",
            Some(Path::new("/repo/shell")),
            Some(Path::new("/repo")),
        );
        assert_eq!(
            resolved,
            PathBuf::from("/repo/app_core/src/domain/model.rs")
        );
    }
}
