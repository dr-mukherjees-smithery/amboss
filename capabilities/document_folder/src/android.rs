//! The folder on Android: a picked folder (Storage Access Framework)
//! through Kotlin (`ch.smithery.amboss.documentfolder.DocumentFolder`), the
//! app's own folder found there; a path is `std::fs`
//! ([`crate::StdDocumentFolder`]). No iCloud: every file is downloaded and
//! has no conflict versions. Both are watched once opened (Kotlin's
//! `FolderWatch`): a picked folder as far as its provider notifies, a path
//! through `FileObserver`; what changed comes back through
//! `DocumentFolder.nativeChanged` into the [`crate::platform_events`].

use std::path::Path;
use std::sync::OnceLock;

use amboss_ffi_android::jni::{
    JniError, cache_class, call_static_java_method, jbytearray_from_slice, jvalue_to_opt_vec_u8,
    jvalue_to_string, jvalue_to_unit, jvalue_to_vec_u8, with_class,
};
use jni::JNIEnv;
use jni::objects::{GlobalRef, JClass, JString, JValue};

use crate::document_folder::apply_in_order;
use crate::{
    CheckedRemoval, CheckedWrite, ConflictVersion, DocumentFolderEffects, DocumentFolderError,
    FolderEntry, FolderInfo, FolderLocation, FolderOp, FolderPath, LastingCause, WriteMode,
};

static DOCUMENT_FOLDER_CLASS: OnceLock<GlobalRef> = OnceLock::new();

/// The typed failures `DocumentFolder.kt` throws (`AmbossFailure`).
const NOT_FOUND: i32 = 1;
const EXISTS: i32 = 2;
const NO_SPACE: i32 = 4;
const NO_PERMISSION: i32 = 5;
const READ_ONLY: i32 = 6;
const FOLDER_GONE: i32 = 7;

/// Caches the Kotlin class; called from `AmbossJni.nativeInit`'s thread.
pub fn init(env: &mut JNIEnv) {
    cache_class(
        env,
        &DOCUMENT_FOLDER_CLASS,
        "ch/smithery/amboss/documentfolder/DocumentFolder",
    );
}

/// The app's own folder for its documents (its external files folder).
pub(crate) fn app_folder() -> Result<String, JniError> {
    with_class(&DOCUMENT_FOLDER_CLASS, |env, class| {
        call_static_java_method(
            env,
            class,
            "appFolder",
            "()Ljava/lang/String;",
            &[],
            jvalue_to_string,
        )
    })
}

/// Starts watching the folder at `root` (opened): `FolderWatch`'s
/// `FileObserver`s report what changes in it.
pub(crate) fn watch_path(root: &Path) -> Result<(), JniError> {
    with_class(&DOCUMENT_FOLDER_CLASS, |env, class| {
        let root = jni_text(env, &root.to_string_lossy())?;
        call_static_java_method(
            env,
            class,
            "watchPath",
            "(Ljava/lang/String;)V",
            &[JValue::Object(&root)],
            jvalue_to_unit,
        )
    })
}

/// `DocumentFolder.nativeChanged(String)`: the watcher saw the item at
/// `relative` (a path inside the folder) change, appear or go.
#[unsafe(no_mangle)]
#[allow(
    non_snake_case,
    reason = "JNI names an entry after its Kotlin class and method"
)]
pub extern "system" fn Java_ch_smithery_amboss_documentfolder_DocumentFolder_nativeChanged(
    mut env: JNIEnv<'_>,
    _class: JClass<'_>,
    relative: JString<'_>,
) {
    let Ok(relative) = env.get_string(&relative) else {
        return;
    };
    let relative: String = relative.into();
    if let Some(event) = crate::wire::android_event(&relative) {
        crate::platform_events::report(event);
    }
}

fn failure(path: &str, error: JniError) -> DocumentFolderError {
    let path = path.to_string();
    match error {
        JniError::Failure {
            code: NOT_FOUND, ..
        } => DocumentFolderError::NotFound { path },
        JniError::Failure { code: EXISTS, .. } => DocumentFolderError::Exists { path },
        JniError::Failure { code, msg } => match lasting_cause(code) {
            Some(cause) => DocumentFolderError::Lasting {
                path,
                cause,
                reason: msg,
            },
            None => DocumentFolderError::Io {
                path,
                reason: JniError::Failure { code, msg }.to_string(),
            },
        },
        other => DocumentFolderError::Io {
            path,
            reason: other.to_string(),
        },
    }
}

/// The cause of a typed failure `DocumentFolder.kt` tells as lasting.
fn lasting_cause(code: i32) -> Option<LastingCause> {
    match code {
        NO_SPACE => Some(LastingCause::NoSpace),
        NO_PERMISSION => Some(LastingCause::NoPermission),
        READ_ONLY => Some(LastingCause::ReadOnly),
        FOLDER_GONE => Some(LastingCause::FolderGone),
        _ => None,
    }
}

fn jni_text<'a>(env: &mut JNIEnv<'a>, text: &str) -> Result<jni::objects::JString<'a>, JniError> {
    env.new_string(text)
        .map_err(|error| JniError::JniCall(error.to_string()))
}

/// A folder the user picked, by its tree URI.
#[derive(Debug, Clone)]
pub struct PickedFolder {
    tree: String,
}

impl PickedFolder {
    pub fn new(tree: String) -> Self {
        Self { tree }
    }

    fn move_or_remove(&self, op: &FolderOp) -> Result<(), DocumentFolderError> {
        match op {
            FolderOp::Move {
                from,
                to,
                missing_ok,
            } => with_class(&DOCUMENT_FOLDER_CLASS, |env, class| {
                let tree = jni_text(env, &self.tree)?;
                let from_j = jni_text(env, from.as_str())?;
                let to_j = jni_text(env, to.as_str())?;
                call_static_java_method(
                    env,
                    class,
                    "move",
                    "(Ljava/lang/String;Ljava/lang/String;Ljava/lang/String;Z)V",
                    &[
                        JValue::Object(&tree),
                        JValue::Object(&from_j),
                        JValue::Object(&to_j),
                        JValue::Bool(u8::from(*missing_ok)),
                    ],
                    jvalue_to_unit,
                )
            })
            .map_err(|error| match failure(from.as_str(), error) {
                DocumentFolderError::Exists { .. } => DocumentFolderError::Exists {
                    path: to.to_string(),
                },
                other => other,
            }),
            FolderOp::Remove { path, missing_ok } => {
                with_class(&DOCUMENT_FOLDER_CLASS, |env, class| {
                    let tree = jni_text(env, &self.tree)?;
                    let path_j = jni_text(env, path.as_str())?;
                    call_static_java_method(
                        env,
                        class,
                        "remove",
                        "(Ljava/lang/String;Ljava/lang/String;Z)V",
                        &[
                            JValue::Object(&tree),
                            JValue::Object(&path_j),
                            JValue::Bool(u8::from(*missing_ok)),
                        ],
                        jvalue_to_unit,
                    )
                })
                .map_err(|error| failure(path.as_str(), error))
            }
        }
    }
}

impl DocumentFolderEffects for PickedFolder {
    fn open(&self) -> Result<FolderInfo, DocumentFolderError> {
        with_class(&DOCUMENT_FOLDER_CLASS, |env, class| {
            let tree = jni_text(env, &self.tree)?;
            call_static_java_method(
                env,
                class,
                "open",
                "(Ljava/lang/String;)V",
                &[JValue::Object(&tree)],
                jvalue_to_unit,
            )
        })
        .map_err(|error| failure("", error))?;
        Ok(FolderInfo {
            location: FolderLocation::Picked,
        })
    }

    fn list(&self, folder: FolderPath) -> Result<Vec<FolderEntry>, DocumentFolderError> {
        let json = with_class(&DOCUMENT_FOLDER_CLASS, |env, class| {
            let tree = jni_text(env, &self.tree)?;
            let folder_j = jni_text(env, folder.as_str())?;
            call_static_java_method(
                env,
                class,
                "list",
                "(Ljava/lang/String;Ljava/lang/String;)Ljava/lang/String;",
                &[JValue::Object(&tree), JValue::Object(&folder_j)],
                jvalue_to_string,
            )
        })
        .map_err(|error| failure(folder.as_str(), error))?;
        crate::wire::entries(&folder, json.as_bytes())
    }

    fn read(&self, path: FolderPath) -> Result<Vec<u8>, DocumentFolderError> {
        with_class(&DOCUMENT_FOLDER_CLASS, |env, class| {
            let tree = jni_text(env, &self.tree)?;
            let path_j = jni_text(env, path.as_str())?;
            call_static_java_method(
                env,
                class,
                "read",
                "(Ljava/lang/String;Ljava/lang/String;)[B",
                &[JValue::Object(&tree), JValue::Object(&path_j)],
                jvalue_to_vec_u8,
            )
        })
        .map_err(|error| failure(path.as_str(), error))
    }

    fn write(
        &self,
        path: FolderPath,
        bytes: Vec<u8>,
        mode: WriteMode,
    ) -> Result<(), DocumentFolderError> {
        with_class(&DOCUMENT_FOLDER_CLASS, |env, class| {
            let tree = jni_text(env, &self.tree)?;
            let path_j = jni_text(env, path.as_str())?;
            let bytes_j = jbytearray_from_slice(env, &bytes)?;
            call_static_java_method(
                env,
                class,
                "write",
                "(Ljava/lang/String;Ljava/lang/String;[BZ)V",
                &[
                    JValue::Object(&tree),
                    JValue::Object(&path_j),
                    JValue::Object(&bytes_j),
                    JValue::Bool(u8::from(mode == WriteMode::CreateNew)),
                ],
                jvalue_to_unit,
            )
        })
        .map_err(|error| failure(path.as_str(), error))
    }

    /// Copy-on-write as far as the Storage Access Framework goes (Kotlin):
    /// the bytes to a temporary document beside, the file read again and
    /// compared, written in place only if unchanged.
    fn write_if_unchanged(
        &self,
        path: FolderPath,
        expected: Vec<u8>,
        bytes: Vec<u8>,
    ) -> Result<CheckedWrite, DocumentFolderError> {
        with_class(&DOCUMENT_FOLDER_CLASS, |env, class| {
            let tree = jni_text(env, &self.tree)?;
            let path_j = jni_text(env, path.as_str())?;
            let expected_j = jbytearray_from_slice(env, &expected)?;
            let bytes_j = jbytearray_from_slice(env, &bytes)?;
            call_static_java_method(
                env,
                class,
                "writeIfUnchanged",
                "(Ljava/lang/String;Ljava/lang/String;[B[B)[B",
                &[
                    JValue::Object(&tree),
                    JValue::Object(&path_j),
                    JValue::Object(&expected_j),
                    JValue::Object(&bytes_j),
                ],
                jvalue_to_opt_vec_u8,
            )
        })
        .map(crate::wire::checked_write)
        .map_err(|error| failure(path.as_str(), error))
    }

    /// The file read and compared, deleted right after only if unchanged
    /// (Kotlin).
    fn remove_if_unchanged(
        &self,
        path: FolderPath,
        expected: Vec<u8>,
    ) -> Result<CheckedRemoval, DocumentFolderError> {
        with_class(&DOCUMENT_FOLDER_CLASS, |env, class| {
            let tree = jni_text(env, &self.tree)?;
            let path_j = jni_text(env, path.as_str())?;
            let expected_j = jbytearray_from_slice(env, &expected)?;
            call_static_java_method(
                env,
                class,
                "removeIfUnchanged",
                "(Ljava/lang/String;Ljava/lang/String;[B)[B",
                &[
                    JValue::Object(&tree),
                    JValue::Object(&path_j),
                    JValue::Object(&expected_j),
                ],
                jvalue_to_opt_vec_u8,
            )
        })
        .map(crate::wire::checked_removal)
        .map_err(|error| failure(path.as_str(), error))
    }

    fn apply(&self, ops: Vec<FolderOp>) -> Result<(), DocumentFolderError> {
        apply_in_order(&ops, |op| self.move_or_remove(op))
    }

    fn conflict_versions(
        &self,
        _path: FolderPath,
    ) -> Result<Vec<ConflictVersion>, DocumentFolderError> {
        Ok(Vec::new())
    }

    fn resolve_conflicts(&self, _path: FolderPath) -> Result<(), DocumentFolderError> {
        Ok(())
    }

    fn folder_path(&self) -> Result<String, DocumentFolderError> {
        Ok(self.tree.clone())
    }
}
