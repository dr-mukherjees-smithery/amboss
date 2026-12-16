//! The JNI entries of Kotlin's `ch.smithery.amboss.shell.NativeShell`
//! (`androidlib/`), for a Kotlin shell; a Dart shell on Android uses the C
//! ABI as on Apple. [`export_shell!`] exports one entry per call, each
//! handing on to the generic function here of the same name.
//!
//! The convention, after `amboss_ffi_android`'s: an entry returns its value
//! (`null` = unchanged) and fails only by throwing – a
//! `NativeShellFailure(status, bytes, message)` with the status and bytes
//! the C ABI hands. Kotlin runs the entries that do work (open, pull,
//! query, the save) on its IO dispatcher, so they answer as they return;
//! an emitted event's answer and the stale notices come as up-calls from
//! the runtime's threads, attached to the JVM, on objects of the library
//! Kotlin handed in. A pulled view's, a query's or the open's answer's
//! bytes stay where the runtime wrote them: Kotlin reads them through a direct `ByteBuffer` and
//! gives their token back through `freeBytes` once the buffer is
//! unreachable. A shell function's call (`call`) takes no handle and
//! answers as it returns, its result copied into a `ByteArray`.
//!
//! [`export_shell!`]: crate::export_shell

use std::ffi::c_void;
use std::sync::Arc;

pub use jni;
use jni::JNIEnv;
use jni::objects::{
    GlobalRef, JByteArray, JByteBuffer, JClass, JLongArray, JObject, JString, JThrowable, JValue,
};
use jni::sys::{jbyteArray, jint, jlong, jobject, jstring};

use crate::{
    Bytes, BytesRuntime, Pulled, Refusal, RuntimeListener, Shell, Tell, ViewDigest,
    amboss_shell_bytes_free, ask_query, call_function, delete_at_next_open, emit_event, hand,
    lifecycle, open_runtime, pull_view, save_after, set_aside_at, status, untold,
};

/// The exception every entry throws, `(status, bytes, message)`.
const FAILURE: &str = "ch/smithery/amboss/shell/NativeShellFailure";

/// A handle from an `Arc` of the runtime, given away to Kotlin.
fn into_handle<R>(shell: Arc<Shell<R>>) -> jlong {
    Arc::into_raw(shell).expose_provenance() as jlong
}

/// The runtime behind `shell`, one more owner of it.
///
/// # Safety
///
/// `shell` is 0 or a handle [`open`] returned and [`free`] has not given
/// back.
unsafe fn runtime_of<R>(shell: jlong) -> Result<Arc<Shell<R>>, Refusal> {
    if shell == 0 {
        return Err(Refusal::not_made("no runtime: the handle is 0"));
    }
    let shell = std::ptr::with_exposed_provenance::<Shell<R>>(shell as usize);
    // SAFETY: the caller's contract: an `Arc<Shell<R>>` `into_handle` gave
    // away and still alive.
    unsafe {
        Arc::increment_strong_count(shell);
        Ok(Arc::from_raw(shell))
    }
}

/// Throws the refusal as a `NativeShellFailure`; a JNI call's pending
/// exception gives way to it.
fn throw(env: &mut JNIEnv<'_>, refusal: Refusal) {
    let _ = env.exception_clear();
    let status = refusal.status();
    let message = refusal.describe();
    let bytes = refusal.into_bytes();
    if let Err(error) = throw_failure(env, status, bytes.as_slice(), &message) {
        log::error!("throwing `{message}` to Kotlin: {error}");
        let _ = env.exception_clear();
        let _ = env.throw_new("java/lang/IllegalStateException", message);
    }
}

fn throw_failure(
    env: &mut JNIEnv<'_>,
    status: i32,
    bytes: &[u8],
    message: &str,
) -> jni::errors::Result<()> {
    let bytes = env.byte_array_from_slice(bytes)?;
    let message = env.new_string(message)?;
    let failure = env.new_object(
        FAILURE,
        "(I[BLjava/lang/String;)V",
        &[
            JValue::Int(status),
            JValue::Object(&bytes),
            JValue::Object(&message),
        ],
    )?;
    env.throw(JThrowable::from(failure))
}

/// A Kotlin `ByteArray`'s bytes, copied; a failed copy's exception
/// cleared.
fn bytes_of(env: &mut JNIEnv<'_>, array: &JByteArray<'_>, what: &str) -> Result<Vec<u8>, Refusal> {
    env.convert_byte_array(array).map_err(|error| {
        let _ = env.exception_clear();
        Refusal::not_made(format!("{what}: {error}"))
    })
}

/// Hands `bytes` to Kotlin without a copy: a direct `ByteBuffer` over
/// them, their token written to `token_out[0]`.
fn handed_buffer<'local>(
    env: &mut JNIEnv<'local>,
    bytes: Bytes,
    token_out: &JLongArray<'_>,
) -> Result<JByteBuffer<'local>, Refusal> {
    let handed = hand(bytes);
    let token = handed.token.expose_provenance() as jlong;
    // SAFETY: the bytes stay where they are until Kotlin gives the token
    // back (`NativeShell.freeBytes`), which it does once the buffer is
    // unreachable and never before; Kotlin reads them through a read-only
    // view.
    let buffer = unsafe { env.new_direct_byte_buffer(handed.ptr.cast_mut(), handed.len) }.and_then(
        |buffer| {
            env.set_long_array_region(token_out, 0, &[token])
                .map(|()| buffer)
        },
    );
    buffer.map_err(|error| {
        let _ = env.exception_clear();
        // SAFETY: the token `hand` just made, which Kotlin never got:
        // given back once, here.
        unsafe { amboss_shell_bytes_free(handed.token) };
        Refusal::not_made(format!("handing the bytes to Kotlin: {error}"))
    })
}

/// Calls into Kotlin from whichever thread the runtime tells on, attached
/// to the JVM for the call (a thread already attached stays so), its local
/// references freed after; a Kotlin exception is logged and cleared.
fn up_call(what: &str, call: impl FnOnce(&mut JNIEnv<'_>) -> jni::errors::Result<()>) {
    let mut env = match amboss_ffi_android::jni::attach_env() {
        Ok(env) => env,
        Err(error) => {
            log::error!("{what}: no JVM to tell: {error}");
            return;
        }
    };
    if let Err(error) = env.with_local_frame(8, |env| call(env)) {
        if env.exception_check().unwrap_or(false) {
            let _ = env.exception_describe();
            let _ = env.exception_clear();
        }
        log::error!("{what}: {error}");
    }
}

/// `NativeShell.open(message: ByteArray, views: ByteArray, handle:
/// LongArray, token: LongArray): ByteBuffer`: opens the app's runtime with
/// `message` – the bytes of its `OpenMessage` (a typed layer's
/// `ShellOpen.message`) – on the caller's thread, Kotlin's IO dispatcher,
/// and returns the open's answer: the bytes of an `OpenAnswer` – the app's
/// constants and the views `views` names (an `OpenViews`, a typed layer's
/// `ShellOpen.views`; empty for none), pulled once the state is loaded –,
/// handed as a query's result is, their token written to `token[0]`; the
/// handle to `handle[0]`. An open that failed returns its answer too – the
/// constants and the error – with the handle 0; throws only why the open
/// was not made. Keeps the process's JVM for the up-calls (as
/// `AmbossJni.nativeInit` does; the first one kept wins).
pub fn open<R: BytesRuntime>(
    env: &mut JNIEnv<'_>,
    message: &JByteArray<'_>,
    views: &JByteArray<'_>,
    handle_out: &JLongArray<'_>,
    token_out: &JLongArray<'_>,
) -> jobject {
    if let Ok(jvm) = env.get_java_vm() {
        amboss_ffi_android::jni::set_jvm(jvm);
    }
    let opened = bytes_of(env, message, "the open message")
        .and_then(|message| Ok((message, bytes_of(env, views, "the open's views")?)))
        .and_then(
            |(message, views)| match open_runtime::<R>(&message, &views) {
                Ok((shell, answer)) => Ok((into_handle(shell), answer)),
                Err(Refusal::Failed(answer)) => Ok((0, answer)),
                Err(refusal) => Err(refusal),
            },
        )
        .and_then(|(handle, answer)| {
            let handed = env
                .set_long_array_region(handle_out, 0, &[handle])
                .map_err(|error| {
                    let _ = env.exception_clear();
                    Refusal::not_made(format!("handing the handle to Kotlin: {error}"))
                })
                .and_then(|()| handed_buffer(env, answer, token_out));
            handed.inspect_err(|_| {
                // SAFETY: the handle `into_handle` just made (or 0), which
                // Kotlin never got: given back once, here.
                unsafe { free::<R>(handle) };
            })
        });
    match opened {
        Ok(buffer) => buffer.into_raw(),
        Err(refusal) => {
            throw(env, refusal);
            std::ptr::null_mut()
        }
    }
}

/// `NativeShell.free(shell: Long)`: gives the handle back.
///
/// # Safety
///
/// `shell` is 0 or a handle [`open`] returned, given back once; no entry
/// takes it after.
pub unsafe fn free<R>(shell: jlong) {
    if shell == 0 {
        return;
    }
    // SAFETY: the caller's contract: the `Arc` `into_handle` gave away,
    // given back once.
    let shell = unsafe {
        Arc::from_raw(std::ptr::with_exposed_provenance::<Shell<R>>(
            shell as usize,
        ))
    };
    if crate::caught(|| drop(shell)).is_err() {
        log::error!("NativeShell.free: dropping the runtime panicked");
    }
}

/// `NativeShell.listen(shell: Long, listener: NativeListener)`: the
/// listener every later step reports to – `stale(ShortArray)` with a
/// step's view kinds, `unhandled(String)` –, called on the runtime's
/// threads; `released()` once it is used no more (replaced, the runtime's
/// end, or this call refused – before it throws), as the C ABI's `release`.
///
/// # Safety
///
/// `shell` is 0 or a live handle.
pub unsafe fn listen<R: BytesRuntime>(env: &mut JNIEnv<'_>, shell: jlong, listener: &JObject<'_>) {
    let listener = env
        .new_global_ref(listener)
        .map(KotlinListener)
        .map_err(|error| {
            let _ = env.exception_clear();
            Refusal::not_made(format!("holding the listener: {error}"))
        });
    let listened = listener.and_then(|listener| {
        // SAFETY: the caller's contract.
        let shell = unsafe { runtime_of::<R>(shell) }?;
        lifecycle(|| shell.runtime.listen(Arc::new(listener)))
    });
    if let Err(refusal) = listened {
        throw(env, refusal);
    }
}

/// A lifecycle entry: `start`, `resume`, `leave`, and `background` – the
/// save of a shell not moved to the two calls, whose leave Kotlin's
/// `AmbossShellRuntime` tells before it.
///
/// # Safety
///
/// `shell` is 0 or a live handle.
pub unsafe fn lifecycle_call<R: BytesRuntime>(env: &mut JNIEnv<'_>, shell: jlong, call: fn(&R)) {
    // SAFETY: the caller's contract.
    let called =
        unsafe { runtime_of::<R>(shell) }.and_then(|shell| lifecycle(|| call(&shell.runtime)));
    if let Err(refusal) = called {
        throw(env, refusal);
    }
}

/// `NativeShell.save(shell: Long)`: writes everything pending before it
/// returns – on the caller's thread, Kotlin's IO dispatcher, once the events
/// emitted before it are answered.
///
/// # Safety
///
/// `shell` is 0 or a live handle.
pub unsafe fn save<R: BytesRuntime>(env: &mut JNIEnv<'_>, shell: jlong) {
    // SAFETY: the caller's contract.
    let saved = unsafe { runtime_of::<R>(shell) }
        .and_then(|shell| save_after(&shell, shell.unanswered.so_far()));
    if let Err(refusal) = saved {
        throw(env, refusal);
    }
}

/// `NativeShell.emit(shell: Long, event: ByteArray, answer:
/// NativeAnswer)`: emits the event, which the runtime receives – numbered
/// before this returns; `answer.answered(status: Int, bytes: ByteArray?)`
/// is called once its command's change was made – from the thread that
/// made it, attached – or before this returns when the bytes are no event.
///
/// # Safety
///
/// `shell` is 0 or a live handle.
pub unsafe fn emit<R: BytesRuntime>(
    env: &mut JNIEnv<'_>,
    shell: jlong,
    event: &JByteArray<'_>,
    answer: &JObject<'_>,
) {
    let answer = match env.new_global_ref(answer) {
        Ok(answer) => answer,
        Err(error) => {
            throw(
                env,
                Refusal::not_made(format!("holding the answer: {error}")),
            );
            return;
        }
    };
    let tell = Tell::new(
        move |ended: Result<(), Refusal>| answer_kotlin(&answer, ended),
        untold,
    );
    // SAFETY: the caller's contract.
    let called = unsafe { runtime_of::<R>(shell) }
        .and_then(|shell| bytes_of(env, event, "the event").map(|event| (shell, event)));
    match called {
        Ok((shell, event)) => emit_event(&shell, &event, move |ended| tell.tell(ended)),
        Err(refusal) => tell.tell(Err(refusal)),
    }
}

/// Tells Kotlin's `NativeAnswer` how an emitted event ended.
fn answer_kotlin(answer: &GlobalRef, ended: Result<(), Refusal>) {
    let (status, bytes) = match ended {
        Ok(()) => (status::ANSWERED, None),
        Err(refusal) => (refusal.status(), Some(refusal.into_bytes())),
    };
    up_call("an emitted event's answer", |env| {
        let bytes = match &bytes {
            Some(bytes) => JObject::from(env.byte_array_from_slice(bytes.as_slice())?),
            None => JObject::null(),
        };
        env.call_method(
            answer.as_obj(),
            "answered",
            "(I[B)V",
            &[JValue::Int(status), JValue::Object(&bytes)],
        )?;
        Ok(())
    });
}

/// `NativeShell.pull(shell: Long, kind: Int, args: ByteArray, held:
/// ByteArray?, digest: ByteArray, token: LongArray): ByteBuffer?`: the
/// view's bytes as a direct buffer, their digest written to `digest` (16
/// bytes) and their token to `token[0]`; `null` when unchanged (a `held`
/// of another length than 16 holds nothing); throws a refusal. On the
/// caller's thread.
///
/// # Safety
///
/// `shell` is 0 or a live handle.
#[allow(
    clippy::too_many_arguments,
    reason = "a JNI entry: the digest and the token come back through arrays Kotlin hands in"
)]
pub unsafe fn pull<R: BytesRuntime>(
    env: &mut JNIEnv<'_>,
    shell: jlong,
    kind: jint,
    args: &JByteArray<'_>,
    held: &JByteArray<'_>,
    digest_out: &JByteArray<'_>,
    token_out: &JLongArray<'_>,
) -> jobject {
    // SAFETY: the caller's contract.
    let pulled =
        unsafe { pulled::<R>(env, shell, kind, args, held) }.and_then(|pulled| match pulled {
            Pulled::Unchanged => Ok(None),
            Pulled::Changed { bytes, digest } => {
                let digest = digest.map(|byte| i8::from_ne_bytes([byte]));
                env.set_byte_array_region(digest_out, 0, &digest)
                    .map_err(|error| {
                        let _ = env.exception_clear();
                        Refusal::not_made(format!("writing the digest: {error}"))
                    })?;
                handed_buffer(env, Bytes::Runtime(bytes), token_out).map(Some)
            }
        });
    match pulled {
        Ok(Some(buffer)) => buffer.into_raw(),
        Ok(None) => std::ptr::null_mut(),
        Err(refusal) => {
            throw(env, refusal);
            std::ptr::null_mut()
        }
    }
}

/// The pull's inputs read, and the pull.
///
/// # Safety
///
/// `shell` is 0 or a live handle.
unsafe fn pulled<R: BytesRuntime>(
    env: &mut JNIEnv<'_>,
    shell: jlong,
    kind: jint,
    args: &JByteArray<'_>,
    held: &JByteArray<'_>,
) -> Result<Pulled, Refusal> {
    // SAFETY: the caller's contract.
    let shell = unsafe { runtime_of::<R>(shell) }?;
    let kind =
        u16::try_from(kind).map_err(|_| Refusal::not_made(format!("no view kind {kind}")))?;
    let args = bytes_of(env, args, "the view's arguments")?;
    let held = if held.is_null() {
        None
    } else {
        ViewDigest::try_from(bytes_of(env, held, "the digest held")?.as_slice()).ok()
    };
    pull_view(&shell.runtime, kind, &args, held)
}

/// `NativeShell.query(shell: Long, query: ByteArray, token: LongArray):
/// ByteBuffer`: the result's bytes as a direct buffer, their token written
/// to `token[0]`; throws a refusal. On the caller's thread.
///
/// # Safety
///
/// `shell` is 0 or a live handle.
pub unsafe fn query<R: BytesRuntime>(
    env: &mut JNIEnv<'_>,
    shell: jlong,
    query: &JByteArray<'_>,
    token_out: &JLongArray<'_>,
) -> jobject {
    // SAFETY: the caller's contract.
    let answered = unsafe { runtime_of::<R>(shell) }
        .and_then(|shell| Ok((shell, bytes_of(env, query, "the query")?)))
        .and_then(|(shell, query)| ask_query(&shell.runtime, &query))
        .and_then(|bytes| handed_buffer(env, bytes, token_out));
    match answered {
        Ok(buffer) => buffer.into_raw(),
        Err(refusal) => {
            throw(env, refusal);
            std::ptr::null_mut()
        }
    }
}

/// `NativeShell.call(kind: Int, args: ByteArray): ByteArray`: calls the
/// shell function of `kind` (`ShellFnKind`'s value) with the bytes of its
/// arguments, on the caller's thread – no handle, the app need not be open
/// –, and returns the bytes of its result, copied into a `ByteArray` of
/// Kotlin's own: nothing is to give back. Throws the core's refusal
/// (`FAILED`, its `ErrorMessage`) or why the call was not made.
pub fn call<R: BytesRuntime>(
    env: &mut JNIEnv<'_>,
    kind: jint,
    args: &JByteArray<'_>,
) -> jbyteArray {
    let called = u16::try_from(kind)
        .map_err(|_| Refusal::not_made(format!("no shell function kind {kind}")))
        .and_then(|kind| Ok((kind, bytes_of(env, args, "the function's arguments")?)))
        .and_then(|(kind, args)| {
            call_function::<R, _>(kind, &args, |result| env.byte_array_from_slice(result))
        })
        .and_then(|result| {
            result.map_err(|error| {
                let _ = env.exception_clear();
                Refusal::not_made(format!("handing the result to Kotlin: {error}"))
            })
        });
    match called {
        Ok(result) => result.into_raw(),
        Err(refusal) => {
            throw(env, refusal);
            std::ptr::null_mut()
        }
    }
}

/// `NativeShell.freeBytes(token: Long)`: gives back the bytes behind a
/// token `pull` or `query` wrote. Exported from this crate itself, as
/// [`amboss_shell_bytes_free`] is.
#[unsafe(no_mangle)]
#[allow(
    non_snake_case,
    reason = "JNI names an entry after its Kotlin class and method"
)]
pub extern "system" fn Java_ch_smithery_amboss_shell_NativeShell_freeBytes(
    _env: JNIEnv<'_>,
    _class: JClass<'_>,
    token: jlong,
) {
    let token = std::ptr::with_exposed_provenance_mut::<c_void>(token as usize);
    // SAFETY: Kotlin gives each token back once (`NativeBytes`' release),
    // a token `handed_buffer` wrote, or 0.
    unsafe { amboss_shell_bytes_free(token) };
}

/// `NativeShell.setAside(dbPath: String, atMs: Long): String`: sets the
/// app's state at `dbPath` aside at `atMs` (milliseconds since 1970-01-01
/// UTC) – the database and the files beside it renamed, so the next open
/// there starts empty – on the caller's thread, no handle: after an open
/// that failed, before the next. Returns the set-aside database's path;
/// throws why the state was not set aside (a status per kind – `NO_STATE`,
/// `NO_FREE_NAME`, `NOT_RENAMED` –, its bytes UTF-8 text) or why the call
/// was not made. Exported from this crate itself, as `freeBytes` is: it
/// needs no app.
#[unsafe(no_mangle)]
#[allow(
    non_snake_case,
    reason = "JNI names an entry after its Kotlin class and method"
)]
pub extern "system" fn Java_ch_smithery_amboss_shell_NativeShell_setAside<'local>(
    mut env: JNIEnv<'local>,
    _class: JClass<'local>,
    db_path: JString<'local>,
    at_ms: jlong,
) -> jstring {
    let set_aside = env
        .get_string(&db_path)
        .map(String::from)
        .map_err(|error| Refusal::not_made(format!("the database's path: {error}")))
        .and_then(|path| set_aside_at(path.as_bytes(), at_ms))
        .and_then(|path| {
            env.new_string(path)
                .map_err(|error| Refusal::not_made(format!("handing the path to Kotlin: {error}")))
        });
    match set_aside {
        Ok(path) => path.into_raw(),
        Err(refusal) => {
            throw(&mut env, refusal);
            std::ptr::null_mut()
        }
    }
}

/// `NativeShell.deleteAtNextOpen(dbPath: String)`: asks for the app's state
/// at `dbPath` to be deleted at the next open – a marker beside the
/// database – on the caller's thread, no handle: the runtime that is open
/// goes on as it is. Throws why the call was not made (`NOT_MADE`, its
/// bytes UTF-8 text): a path that is no UTF-8 or blank, a marker not
/// written. Exported from this crate itself: it needs no app.
#[unsafe(no_mangle)]
#[allow(
    non_snake_case,
    reason = "JNI names an entry after its Kotlin class and method"
)]
pub extern "system" fn Java_ch_smithery_amboss_shell_NativeShell_deleteAtNextOpen<'local>(
    mut env: JNIEnv<'local>,
    _class: JClass<'local>,
    db_path: JString<'local>,
) {
    let asked = env
        .get_string(&db_path)
        .map(String::from)
        .map_err(|error| Refusal::not_made(format!("the database's path: {error}")))
        .and_then(|path| delete_at_next_open(path.as_bytes()));
    if let Err(refusal) = asked {
        throw(&mut env, refusal);
    }
}

/// Kotlin's `NativeListener` as the runtime's listener; dropped, it tells
/// Kotlin `released()`.
struct KotlinListener(GlobalRef);

impl Drop for KotlinListener {
    fn drop(&mut self) {
        up_call("a listener's release", |env| {
            env.call_method(self.0.as_obj(), "released", "()V", &[])?;
            Ok(())
        });
    }
}

impl RuntimeListener for KotlinListener {
    fn views_stale(&self, kinds: &[u16]) {
        up_call("a stale notice", |env| {
            let Ok(len) = i32::try_from(kinds.len()) else {
                return Ok(());
            };
            let shorts: Vec<i16> = kinds
                .iter()
                .map(|kind| i16::from_ne_bytes(kind.to_ne_bytes()))
                .collect();
            let array = env.new_short_array(len)?;
            env.set_short_array_region(&array, 0, &shorts)?;
            env.call_method(self.0.as_obj(), "stale", "([S)V", &[JValue::Object(&array)])?;
            Ok(())
        });
    }

    fn unhandled_error(&self, message: &str) {
        up_call("an unhandled error", |env| {
            let message = env.new_string(message)?;
            env.call_method(
                self.0.as_obj(),
                "unhandled",
                "(Ljava/lang/String;)V",
                &[JValue::Object(&message)],
            )?;
            Ok(())
        });
    }
}

/// Exports the JNI entries of `NativeShell` for `$runtime`, each handing
/// on to [`crate::android`]'s function of the same name.
#[doc(hidden)]
#[macro_export]
macro_rules! __export_jni {
    ($runtime:ty) => {
        #[unsafe(no_mangle)]
        #[allow(
            non_snake_case,
            reason = "JNI names an entry after its Kotlin class and method"
        )]
        pub extern "system" fn Java_ch_smithery_amboss_shell_NativeShell_open(
            mut env: $crate::android::jni::JNIEnv<'_>,
            _class: $crate::android::jni::objects::JClass<'_>,
            message: $crate::android::jni::objects::JByteArray<'_>,
            views: $crate::android::jni::objects::JByteArray<'_>,
            handle: $crate::android::jni::objects::JLongArray<'_>,
            token: $crate::android::jni::objects::JLongArray<'_>,
        ) -> $crate::android::jni::sys::jobject {
            $crate::android::open::<$runtime>(&mut env, &message, &views, &handle, &token)
        }

        #[unsafe(no_mangle)]
        #[allow(
            non_snake_case,
            reason = "JNI names an entry after its Kotlin class and method"
        )]
        pub extern "system" fn Java_ch_smithery_amboss_shell_NativeShell_free(
            _env: $crate::android::jni::JNIEnv<'_>,
            _class: $crate::android::jni::objects::JClass<'_>,
            shell: $crate::android::jni::sys::jlong,
        ) {
            // SAFETY: Kotlin's `AmbossShellRuntime` frees its handle once,
            // when no call holds it (its lock).
            unsafe { $crate::android::free::<$runtime>(shell) }
        }

        #[unsafe(no_mangle)]
        #[allow(
            non_snake_case,
            reason = "JNI names an entry after its Kotlin class and method"
        )]
        pub extern "system" fn Java_ch_smithery_amboss_shell_NativeShell_listen(
            mut env: $crate::android::jni::JNIEnv<'_>,
            _class: $crate::android::jni::objects::JClass<'_>,
            shell: $crate::android::jni::sys::jlong,
            listener: $crate::android::jni::objects::JObject<'_>,
        ) {
            // SAFETY: Kotlin's `AmbossShellRuntime` passes its live handle.
            unsafe { $crate::android::listen::<$runtime>(&mut env, shell, &listener) }
        }

        #[unsafe(no_mangle)]
        #[allow(
            non_snake_case,
            reason = "JNI names an entry after its Kotlin class and method"
        )]
        pub extern "system" fn Java_ch_smithery_amboss_shell_NativeShell_start(
            mut env: $crate::android::jni::JNIEnv<'_>,
            _class: $crate::android::jni::objects::JClass<'_>,
            shell: $crate::android::jni::sys::jlong,
        ) {
            // SAFETY: Kotlin's `AmbossShellRuntime` passes its live handle.
            unsafe {
                $crate::android::lifecycle_call::<$runtime>(&mut env, shell, |runtime| {
                    $crate::BytesRuntime::start(runtime)
                })
            }
        }

        #[unsafe(no_mangle)]
        #[allow(
            non_snake_case,
            reason = "JNI names an entry after its Kotlin class and method"
        )]
        pub extern "system" fn Java_ch_smithery_amboss_shell_NativeShell_resume(
            mut env: $crate::android::jni::JNIEnv<'_>,
            _class: $crate::android::jni::objects::JClass<'_>,
            shell: $crate::android::jni::sys::jlong,
        ) {
            // SAFETY: Kotlin's `AmbossShellRuntime` passes its live handle.
            unsafe {
                $crate::android::lifecycle_call::<$runtime>(&mut env, shell, |runtime| {
                    $crate::BytesRuntime::resume(runtime)
                })
            }
        }

        #[unsafe(no_mangle)]
        #[allow(
            non_snake_case,
            reason = "JNI names an entry after its Kotlin class and method"
        )]
        pub extern "system" fn Java_ch_smithery_amboss_shell_NativeShell_leave(
            mut env: $crate::android::jni::JNIEnv<'_>,
            _class: $crate::android::jni::objects::JClass<'_>,
            shell: $crate::android::jni::sys::jlong,
        ) {
            // SAFETY: Kotlin's `AmbossShellRuntime` passes its live handle.
            unsafe {
                $crate::android::lifecycle_call::<$runtime>(&mut env, shell, |runtime| {
                    $crate::BytesRuntime::leave(runtime)
                })
            }
        }

        #[unsafe(no_mangle)]
        #[allow(
            non_snake_case,
            reason = "JNI names an entry after its Kotlin class and method"
        )]
        pub extern "system" fn Java_ch_smithery_amboss_shell_NativeShell_save(
            mut env: $crate::android::jni::JNIEnv<'_>,
            _class: $crate::android::jni::objects::JClass<'_>,
            shell: $crate::android::jni::sys::jlong,
        ) {
            // SAFETY: Kotlin's `AmbossShellRuntime` passes its live handle.
            unsafe { $crate::android::save::<$runtime>(&mut env, shell) }
        }

        #[unsafe(no_mangle)]
        #[allow(
            non_snake_case,
            reason = "JNI names an entry after its Kotlin class and method"
        )]
        pub extern "system" fn Java_ch_smithery_amboss_shell_NativeShell_background(
            mut env: $crate::android::jni::JNIEnv<'_>,
            _class: $crate::android::jni::objects::JClass<'_>,
            shell: $crate::android::jni::sys::jlong,
        ) {
            // SAFETY: Kotlin's `AmbossShellRuntime` passes its live handle.
            unsafe {
                $crate::android::lifecycle_call::<$runtime>(&mut env, shell, |runtime| {
                    $crate::BytesRuntime::save(runtime)
                })
            }
        }

        #[unsafe(no_mangle)]
        #[allow(
            non_snake_case,
            reason = "JNI names an entry after its Kotlin class and method"
        )]
        pub extern "system" fn Java_ch_smithery_amboss_shell_NativeShell_emit(
            mut env: $crate::android::jni::JNIEnv<'_>,
            _class: $crate::android::jni::objects::JClass<'_>,
            shell: $crate::android::jni::sys::jlong,
            event: $crate::android::jni::objects::JByteArray<'_>,
            answer: $crate::android::jni::objects::JObject<'_>,
        ) {
            // SAFETY: Kotlin's `AmbossShellRuntime` passes its live handle.
            unsafe { $crate::android::emit::<$runtime>(&mut env, shell, &event, &answer) }
        }

        #[unsafe(no_mangle)]
        #[allow(
            non_snake_case,
            reason = "JNI names an entry after its Kotlin class and method"
        )]
        pub extern "system" fn Java_ch_smithery_amboss_shell_NativeShell_pull(
            mut env: $crate::android::jni::JNIEnv<'_>,
            _class: $crate::android::jni::objects::JClass<'_>,
            shell: $crate::android::jni::sys::jlong,
            kind: $crate::android::jni::sys::jint,
            args: $crate::android::jni::objects::JByteArray<'_>,
            held: $crate::android::jni::objects::JByteArray<'_>,
            digest: $crate::android::jni::objects::JByteArray<'_>,
            token: $crate::android::jni::objects::JLongArray<'_>,
        ) -> $crate::android::jni::sys::jobject {
            // SAFETY: Kotlin's `AmbossShellRuntime` passes its live handle.
            unsafe {
                $crate::android::pull::<$runtime>(
                    &mut env, shell, kind, &args, &held, &digest, &token,
                )
            }
        }

        #[unsafe(no_mangle)]
        #[allow(
            non_snake_case,
            reason = "JNI names an entry after its Kotlin class and method"
        )]
        pub extern "system" fn Java_ch_smithery_amboss_shell_NativeShell_query(
            mut env: $crate::android::jni::JNIEnv<'_>,
            _class: $crate::android::jni::objects::JClass<'_>,
            shell: $crate::android::jni::sys::jlong,
            query: $crate::android::jni::objects::JByteArray<'_>,
            token: $crate::android::jni::objects::JLongArray<'_>,
        ) -> $crate::android::jni::sys::jobject {
            // SAFETY: Kotlin's `AmbossShellRuntime` passes its live handle.
            unsafe { $crate::android::query::<$runtime>(&mut env, shell, &query, &token) }
        }

        #[unsafe(no_mangle)]
        #[allow(
            non_snake_case,
            reason = "JNI names an entry after its Kotlin class and method"
        )]
        pub extern "system" fn Java_ch_smithery_amboss_shell_NativeShell_call(
            mut env: $crate::android::jni::JNIEnv<'_>,
            _class: $crate::android::jni::objects::JClass<'_>,
            kind: $crate::android::jni::sys::jint,
            args: $crate::android::jni::objects::JByteArray<'_>,
        ) -> $crate::android::jni::sys::jbyteArray {
            $crate::android::call::<$runtime>(&mut env, kind, &args)
        }
    };
}
