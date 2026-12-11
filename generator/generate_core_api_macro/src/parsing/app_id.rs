//! The app id, read from `[workspace.metadata.amboss]` of the root
//! `Cargo.toml` of the workspace the app crate belongs to. There, next to
//! the version, scripts and Gradle (`cargo metadata`) read it too.

use std::path::{Path, PathBuf};

// The app id's own rule, compiled here as well: the generator depends on no
// capability crate (the clock's and the persistence's depend on it).
#[path = "../../../../capabilities/device_info/src/app_id.rs"]
#[allow(dead_code)]
mod contract;

const ADD_THIS: &str = "[workspace.metadata.amboss]\n\
     # The id the app is published under: Apple's bundle identifier and\n\
     # Android's application id. Both stores lock it at the first release;\n\
     # it names the app's stored data and its key-derivation labels.\n\
     app_id = \"app.example\"";

/// Where the app id came from: its value and the root `Cargo.toml`, as a
/// path relative to the app crate (`../Cargo.toml`), so generated code can
/// name the file without a machine's absolute path.
#[derive(Debug, PartialEq, Eq)]
pub struct WorkspaceAppId {
    pub app_id: String,
    pub manifest_from_crate: String,
}

/// Walks up from `crate_root` to the first `Cargo.toml` with a
/// `[workspace]` table and reads its `app_id`. Every failure says what to
/// add, and where.
pub fn read_app_id(crate_root: &Path) -> Result<WorkspaceAppId, String> {
    let (manifest, levels_up) = workspace_manifest(crate_root)?;
    let text = std::fs::read_to_string(&manifest).map_err(|error| {
        format!(
            "generate_core_api: cannot read {}: {error}",
            manifest.display()
        )
    })?;
    let table: toml::Table = text.parse().map_err(|error| {
        format!(
            "generate_core_api: cannot parse {}: {error}",
            manifest.display()
        )
    })?;
    let value = table
        .get("workspace")
        .and_then(|workspace| workspace.get("metadata"))
        .and_then(|metadata| metadata.get("amboss"))
        .and_then(|amboss| amboss.get("app_id"))
        .ok_or_else(|| {
            format!(
                "generate_core_api: {} has no `app_id` under `[workspace.metadata.amboss]`. Add:\n\n{ADD_THIS}",
                manifest.display()
            )
        })?;
    let app_id = value.as_str().ok_or_else(|| {
        format!(
            "generate_core_api: `app_id` in {} must be a string, e.g. `app_id = \"app.example\"`",
            manifest.display()
        )
    })?;
    contract::AppId::validate(app_id).map_err(|reason| {
        format!(
            "generate_core_api: `app_id = \"{app_id}\"` in {} is no app id: {reason}",
            manifest.display()
        )
    })?;
    Ok(WorkspaceAppId {
        app_id: app_id.to_string(),
        manifest_from_crate: format!("{}Cargo.toml", "../".repeat(levels_up)),
    })
}

fn workspace_manifest(crate_root: &Path) -> Result<(PathBuf, usize), String> {
    crate_root
        .ancestors()
        .enumerate()
        .map(|(levels_up, dir)| (dir.join("Cargo.toml"), levels_up))
        .find(|(manifest, _)| is_workspace_manifest(manifest))
        .ok_or_else(|| {
            format!(
                "generate_core_api: no workspace Cargo.toml above {}. The app id is read from the \
                 workspace's root Cargo.toml; add there:\n\n{ADD_THIS}",
                crate_root.display()
            )
        })
}

fn is_workspace_manifest(manifest: &Path) -> bool {
    std::fs::read_to_string(manifest)
        .ok()
        .and_then(|text| text.parse::<toml::Table>().ok())
        .is_some_and(|table| table.contains_key("workspace"))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A throwaway workspace: a root `Cargo.toml` with `root` as its text and
    /// an app crate one level below.
    fn workspace(name: &str, root: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("amboss-app-id-{}-{name}", std::process::id()));
        let crate_dir = dir.join("app_core");
        std::fs::create_dir_all(&crate_dir).expect("the temporary workspace");
        std::fs::write(dir.join("Cargo.toml"), root).expect("the root manifest");
        std::fs::write(
            crate_dir.join("Cargo.toml"),
            "[package]\nname = \"app_core\"\nversion = \"0.1.0\"\n",
        )
        .expect("the crate manifest");
        crate_dir
    }

    // Scenario: the root manifest names the app id; the generator reads it
    // and the manifest's path from the crate.
    #[test]
    fn the_app_id_comes_from_the_workspace_root() {
        let crate_dir = workspace(
            "found",
            "[workspace]\nmembers = [\"app_core\"]\n\n[workspace.metadata.amboss]\napp_id = \"app.example\"\n",
        );
        assert_eq!(
            read_app_id(&crate_dir),
            Ok(WorkspaceAppId {
                app_id: "app.example".to_string(),
                manifest_from_crate: "../Cargo.toml".to_string(),
            })
        );
    }

    // Scenario: without the table, without the key, or with a value that is
    // not a string, the error names the file and what to add.
    #[test]
    fn a_missing_app_id_says_what_to_add() {
        for (name, root) in [
            ("no-table", "[workspace]\nmembers = [\"app_core\"]\n"),
            (
                "no-key",
                "[workspace]\nmembers = [\"app_core\"]\n\n[workspace.metadata.amboss]\nother = 1\n",
            ),
        ] {
            let error = read_app_id(&workspace(name, root)).expect_err("no app id");
            assert!(
                error.contains("Cargo.toml has no `app_id` under `[workspace.metadata.amboss]`"),
                "{error}"
            );
            assert!(error.contains("app_id = \"app.example\""), "{error}");
        }
        let error = read_app_id(&workspace(
            "not-a-string",
            "[workspace]\nmembers = [\"app_core\"]\n\n[workspace.metadata.amboss]\napp_id = 7\n",
        ))
        .expect_err("not a string");
        assert!(error.contains("`app_id` in"), "{error}");
        assert!(error.contains("must be a string"), "{error}");
    }

    // Scenario: a value no store would take is refused with the reason.
    #[test]
    fn an_invalid_app_id_is_refused_with_its_reason() {
        let error = read_app_id(&workspace(
            "invalid",
            "[workspace]\nmembers = [\"app_core\"]\n\n[workspace.metadata.amboss]\napp_id = \"example\"\n",
        ))
        .expect_err("one segment");
        assert!(error.contains("`app_id = \"example\"`"), "{error}");
        assert!(
            error.contains("at least two dot-separated segments"),
            "{error}"
        );
    }
}
