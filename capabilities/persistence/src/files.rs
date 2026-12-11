//! A value of the app state kept in a file of its own beside the store:
//! [`FileBytes`], wherever a model holds it. Its row names the file by its
//! key – the SHA-256 of the bytes, [`FileKey`] –, the bytes lie in the
//! store's folder of files ([`crate::PersistenceEffects::write_file`] …).
//! The runtime writes the file before the row, reads the files after the
//! load – off the start, while the app runs – and removes a file no row
//! names any more.

use std::collections::HashMap;
use std::fmt;

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

/// The name of a file of the store: the SHA-256 of the bytes it holds. One
/// file a content – the same bytes in two places are one file, a value
/// moved from one place to another keeps its file, and the bytes read are
/// checked against it.
#[derive(Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
pub struct FileKey([u8; 32]);

impl FileKey {
    /// The key of `bytes`.
    pub fn of(bytes: &[u8]) -> Self {
        Self(Sha256::digest(bytes).into())
    }

    /// The key as its file's name: 64 lowercase hex digits.
    pub fn hex(&self) -> String {
        self.0.iter().map(|byte| format!("{byte:02x}")).collect()
    }

    /// The key a file's name (or a row's column) names; none for a text
    /// that is no key.
    pub fn from_hex(text: &str) -> Option<Self> {
        if text.len() != 64 {
            return None;
        }
        let mut digest = [0_u8; 32];
        for (byte, pair) in digest.iter_mut().zip(text.as_bytes().chunks(2)) {
            let pair = std::str::from_utf8(pair).ok()?;
            if pair.bytes().any(|digit| digit.is_ascii_uppercase()) {
                return None;
            }
            *byte = u8::from_str_radix(pair, 16).ok()?;
        }
        Some(Self(digest))
    }
}

impl fmt::Debug for FileKey {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let hex = self.hex();
        write!(f, "FileKey({}…)", &hex[..12])
    }
}

/// Bytes a model keeps in a file of their own beside the store, not in a
/// row: the type is the mark – a field of it, wherever it sits in a model,
/// is stored as a file, its column naming the file (`NULL` for
/// [`Self::Absent`]). For what is large, read rarely and whole (a
/// thumbnail): the row stays small, and the load does not wait for it.
///
/// The app runs before its files are read: a value the store names is
/// [`Self::Loading`] after the load, until the runtime read its file – off
/// the start, on a thread of its own – and landed it in the model as
/// [`Self::Loaded`]; a file that is not there then (a backup restored
/// without the files, a file deleted) lands as [`Self::Absent`]. The
/// landing is a change of the model like a step's: its views are stale,
/// its watchers fire. It replaces only a value still `Loading` – one the
/// model replaced meanwhile stays as it is.
#[derive(Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub enum FileBytes {
    /// The bytes, here.
    Loaded(Vec<u8>),
    /// Kept in its file, not read yet – after the load, until the runtime
    /// read it. Neither here nor absent: not shown, not asked for again.
    Loading(FileKey),
    /// None: never had, or its file was not there when it was read.
    #[default]
    Absent,
}

impl FileBytes {
    /// The bytes, if here.
    pub fn bytes(&self) -> Option<&[u8]> {
        match self {
            Self::Loaded(bytes) => Some(bytes),
            Self::Loading(_) | Self::Absent => None,
        }
    }

    /// Whether there are none: never had, or the file was not there.
    pub fn is_absent(&self) -> bool {
        matches!(self, Self::Absent)
    }

    /// Whether they lie in their file, not read yet.
    pub fn is_loading(&self) -> bool {
        matches!(self, Self::Loading(_))
    }

    /// The column that names the value's file: its key – of the bytes
    /// here, or the one it was loaded by –; `NULL` when absent. The
    /// generated SQL code's: the runtime's save writes the file of a
    /// loaded value before the row that names it.
    #[doc(hidden)]
    pub fn amboss_column(&self) -> Option<String> {
        match self {
            Self::Loaded(bytes) => Some(FileKey::of(bytes).hex()),
            Self::Loading(key) => Some(key.hex()),
            Self::Absent => None,
        }
    }

    /// The value a column names, as the load reads it: its file not read
    /// yet ([`Self::Loading`]), or [`Self::Absent`]. The generated SQL
    /// code's.
    #[doc(hidden)]
    pub fn amboss_from_column(column: Option<String>) -> rusqlite::Result<Self> {
        match column {
            None => Ok(Self::Absent),
            Some(text) => FileKey::from_hex(&text).map(Self::Loading).ok_or_else(|| {
                rusqlite::Error::FromSqlConversionFailure(
                    0,
                    rusqlite::types::Type::Text,
                    Box::new(std::io::Error::other(format!(
                        "a file-backed column names no file: '{text}'"
                    ))),
                )
            }),
        }
    }

    /// The file this value names in the store, if any, with the bytes to
    /// write when they are here. The runtime's save reads it of its
    /// snapshot and leaves the snapshot's value [`Self::Loading`] by the
    /// key, so the row is written without the bytes hashed twice.
    #[doc(hidden)]
    pub fn amboss_name_by_key(&mut self) -> Option<(FileKey, Option<Vec<u8>>)> {
        match std::mem::take(self) {
            Self::Loaded(bytes) => {
                let key = FileKey::of(&bytes);
                *self = Self::Loading(key);
                Some((key, Some(bytes)))
            }
            Self::Loading(key) => {
                *self = Self::Loading(key);
                Some((key, None))
            }
            Self::Absent => None,
        }
    }

    /// The file read for a value that waits for it: `Loading` by a key
    /// `read` holds becomes [`Self::Loaded`] or [`Self::Absent`]; any other
    /// value stays as it is.
    #[doc(hidden)]
    pub fn amboss_land(&mut self, read: &FilesRead) -> Landed {
        let Self::Loading(key) = self else {
            return Landed::Nothing;
        };
        match read.found.get(key) {
            None => Landed::Nothing,
            Some(Some(bytes)) => {
                *self = Self::Loaded(bytes.clone());
                Landed::Loaded
            }
            Some(None) => {
                *self = Self::Absent;
                Landed::Absent
            }
        }
    }
}

/// `None` is [`FileBytes::Absent`], bytes are [`FileBytes::Loaded`].
impl From<Option<Vec<u8>>> for FileBytes {
    fn from(bytes: Option<Vec<u8>>) -> Self {
        bytes.map_or(Self::Absent, Self::Loaded)
    }
}

/// The bytes are not printed: a value is told by its standing and size.
impl fmt::Debug for FileBytes {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Loaded(bytes) => write!(f, "Loaded({} bytes)", bytes.len()),
            Self::Loading(key) => write!(f, "Loading({key:?})"),
            Self::Absent => write!(f, "Absent"),
        }
    }
}

/// What the start's read of the files found: each key's bytes, or none –
/// its file not there, or holding other bytes than its key names.
#[derive(Debug, Default)]
pub struct FilesRead {
    found: HashMap<FileKey, Option<Vec<u8>>>,
}

impl FilesRead {
    /// The file of `key` holds `bytes`.
    pub fn found(&mut self, key: FileKey, bytes: Vec<u8>) {
        self.found.insert(key, Some(bytes));
    }

    /// The file of `key` is not there.
    pub fn absent(&mut self, key: FileKey) {
        self.found.insert(key, None);
    }

    pub fn is_empty(&self) -> bool {
        self.found.is_empty()
    }

    /// The keys whose file was found.
    pub fn found_keys(&self) -> impl Iterator<Item = &FileKey> {
        self.found
            .iter()
            .filter(|(_, bytes)| bytes.is_some())
            .map(|(key, _)| key)
    }
}

/// What landing a file did to one value ([`FileBytes::amboss_land`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Landed {
    /// The value did not wait for a file read now.
    Nothing,
    /// Its bytes are here.
    Loaded,
    /// Its file was not there: it is absent – the row naming it is out of
    /// date, the model is saved again.
    Absent,
}

#[cfg(test)]
mod tests {
    use super::*;

    // Scenario: a key is the SHA-256 of the bytes, written as its file's
    // name and read back from it; a name that is no key – too short,
    // upper case, not hex – names none.
    #[test]
    fn a_key_is_the_bytes_digest_and_its_name_reads_back() {
        let key = FileKey::of(b"abc");
        assert_eq!(
            key.hex(),
            "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
        );
        assert_eq!(FileKey::from_hex(&key.hex()), Some(key));
        assert_eq!(FileKey::from_hex("abc"), None);
        assert_eq!(FileKey::from_hex(&key.hex().to_uppercase()), None);
        assert_eq!(FileKey::from_hex(&"g".repeat(64)), None);
        assert_ne!(FileKey::of(b"thumbnail"), FileKey::of(b"thumbnail!"));
    }

    // Scenario: the bytes are read only when here; loading and absent are
    // told apart, and none is an empty value.
    #[test]
    fn the_bytes_are_read_only_when_here() {
        let loaded = FileBytes::Loaded(vec![1, 2]);
        let loading = FileBytes::Loading(FileKey::of(&[1, 2]));
        assert_eq!(loaded.bytes(), Some(&[1_u8, 2][..]));
        assert_eq!(loading.bytes(), None);
        assert!(loading.is_loading() && !loading.is_absent());
        assert!(FileBytes::Absent.is_absent() && !FileBytes::Absent.is_loading());
        assert_eq!(FileBytes::from(None), FileBytes::Absent);
        assert_eq!(FileBytes::from(Some(vec![3])), FileBytes::Loaded(vec![3]));
        assert_eq!(FileBytes::default(), FileBytes::Absent);
    }

    // Scenario: the column names the file by the bytes' key – here or
    // loading by it, the same –, absent is NULL; read back, a key is
    // loading, NULL absent, and a text that is no key is refused.
    #[test]
    fn a_column_names_the_file_and_reads_back_as_loading() {
        let key = FileKey::of(b"photo");
        assert_eq!(
            FileBytes::Loaded(b"photo".to_vec()).amboss_column(),
            Some(key.hex())
        );
        assert_eq!(FileBytes::Loading(key).amboss_column(), Some(key.hex()));
        assert_eq!(FileBytes::Absent.amboss_column(), None);
        assert_eq!(
            FileBytes::amboss_from_column(Some(key.hex())).ok(),
            Some(FileBytes::Loading(key))
        );
        assert_eq!(
            FileBytes::amboss_from_column(None).ok(),
            Some(FileBytes::Absent)
        );
        assert!(FileBytes::amboss_from_column(Some("photo".into())).is_err());
    }

    // Scenario: the save names a loaded value by its key and hands its
    // bytes to be written; the snapshot keeps the key only. A loading
    // value hands its key without bytes – its file is there –, an absent
    // one nothing.
    #[test]
    fn the_save_names_a_value_by_its_key() {
        let key = FileKey::of(b"photo");
        let mut loaded = FileBytes::Loaded(b"photo".to_vec());
        assert_eq!(
            loaded.amboss_name_by_key(),
            Some((key, Some(b"photo".to_vec())))
        );
        assert_eq!(loaded, FileBytes::Loading(key));
        let mut loading = FileBytes::Loading(key);
        assert_eq!(loading.amboss_name_by_key(), Some((key, None)));
        assert_eq!(loading, FileBytes::Loading(key));
        assert_eq!(FileBytes::Absent.amboss_name_by_key(), None);
    }

    // Scenario: the files read land on the values that wait for them: a
    // found file's bytes, a missing one absent. A value not waiting – here
    // already, absent, or waiting for a file not read – stays as it is.
    #[test]
    fn a_read_file_lands_only_on_a_value_that_waits_for_it() {
        let (found, gone, unread) = (
            FileKey::of(b"found"),
            FileKey::of(b"gone"),
            FileKey::of(b"unread"),
        );
        let mut read = FilesRead::default();
        read.found(found, b"found".to_vec());
        read.absent(gone);
        let mut waiting = FileBytes::Loading(found);
        assert_eq!(waiting.amboss_land(&read), Landed::Loaded);
        assert_eq!(waiting, FileBytes::Loaded(b"found".to_vec()));
        let mut missing = FileBytes::Loading(gone);
        assert_eq!(missing.amboss_land(&read), Landed::Absent);
        assert_eq!(missing, FileBytes::Absent);
        let mut received_meanwhile = FileBytes::Loaded(b"new".to_vec());
        assert_eq!(received_meanwhile.amboss_land(&read), Landed::Nothing);
        assert_eq!(received_meanwhile, FileBytes::Loaded(b"new".to_vec()));
        let mut other = FileBytes::Loading(unread);
        assert_eq!(other.amboss_land(&read), Landed::Nothing);
        assert_eq!(other, FileBytes::Loading(unread));
        assert_eq!(read.found_keys().collect::<Vec<_>>(), vec![&found]);
    }

    // Scenario: a value is printed by its standing and size, never its
    // bytes.
    #[test]
    fn the_bytes_are_never_printed() {
        let printed = format!("{:?}", FileBytes::Loaded(vec![7; 300]));
        assert_eq!(printed, "Loaded(300 bytes)");
        let key = FileKey::of(b"x");
        assert_eq!(
            format!("{:?}", FileBytes::Loading(key)),
            format!("Loading(FileKey({}…))", &key.hex()[..12])
        );
    }
}
