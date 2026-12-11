//! The typed layers' files: written only when their content changed, so
//! an unchanged schema leaves the build tools' timestamps alone.

use std::fmt;
use std::fs;
use std::path::{Path, PathBuf};

use crate::SchemaError;

/// Why the schema's files were not written.
#[derive(Debug)]
pub enum WriteError {
    Schema(SchemaError),
    /// The `.fbs` path names no file stem to name the typed layer's file by.
    NoStem(PathBuf),
    Io {
        path: PathBuf,
        error: std::io::Error,
    },
}

impl fmt::Display for WriteError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            WriteError::Schema(error) => error.fmt(f),
            WriteError::NoStem(path) => write!(f, "`{}` names no file", path.display()),
            WriteError::Io { path, error } => write!(f, "{}: {error}", path.display()),
        }
    }
}

impl std::error::Error for WriteError {}

/// The stem of the `.fbs` file the typed layer's file is named by.
pub(crate) fn stem(fbs: &Path) -> Result<&str, WriteError> {
    fbs.file_stem()
        .and_then(|stem| stem.to_str())
        .ok_or_else(|| WriteError::NoStem(fbs.to_path_buf()))
}

/// Writes `content` to `path` unless the file holds it already.
pub(crate) fn write(path: &Path, content: &str) -> Result<(), WriteError> {
    if fs::read_to_string(path).is_ok_and(|existing| existing == content) {
        return Ok(());
    }
    let io = |error| WriteError::Io {
        path: path.to_path_buf(),
        error,
    };
    if let Some(folder) = path.parent() {
        fs::create_dir_all(folder).map_err(io)?;
    }
    fs::write(path, content).map_err(io)
}
