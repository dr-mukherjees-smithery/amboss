//! Bytes to the shells: what a shell emits, pulls and asks crosses as
//! FlatBuffers (the generated `api` module's writers and readers,
//! [`CoreFlat`]), and what the runtime hands a shell is a [`ShellBytes`] –
//! an owned buffer given away, which the shell gives back through the one
//! exported [`amboss_bytes_free`]. Each shell's bridge wraps these calls in
//! its own async call (off the UI thread); only the bytes go around it.
//!
//! A pull hands a view only when it changed for the shell that pulls: the
//! shell holds the digest of the bytes it was handed last ([`ViewDigest`],
//! XXH3-128) and sends it with its next pull; a pull whose bytes have that
//! digest hands nothing ([`Pulled::Unchanged`]) – the shell keeps what it
//! holds. The runtime remembers no pull: a new viewer sends no digest and
//! is handed the view, two viewers of one view each hold their own digest,
//! and a view's arguments are each pull's own.
//!
//! The open's answer ([`Runtime::open_answer`], [`failed_open_answer`]): a
//! shell names at its open the views it shows first, and the runtime pulls
//! each right after the app's state is loaded, as a pull with no digest
//! held – the bytes and their digest, which the shell's views start from.
//! The answer holds the app's constants too (its `#[amboss::shell_start]`
//! function's value), an open that failed among them, whose answer says
//! why ([`crate::OpenFailure`]) beside the error and its text. No stale notice is
//! lost between the answer and the shell's first listen: no step runs
//! before the shell emits, starts, resumes or leaves the foreground – the
//! bridge starts no job and no platform events at its open –, so the views
//! the answer holds are current until then, and a shell that listens first
//! hears every notice of every later step.

use std::mem::ManuallyDrop;

use amboss_core::flat::{Finished, OpenView, OpenedView};
use amboss_core::{CoreCapabilities, CoreError, CoreFlat, OpenFailed};
use xxhash_rust::xxh3::xxh3_128;

use crate::Runtime;
use crate::shell_order::Received;

/// Bytes handed to a shell: an owned `Vec<u8>` given away, laid out for the
/// shell's FFI (`#[repr(C)]`: `ptr`, `len`, `cap`, `head`) – the bytes are
/// the `Vec`'s from `head` on: a pulled view's lie at the back of the
/// buffer its builder wrote, handed as they lie. A shell reads them
/// through [`ShellBytes::as_slice`] (the transport hands their start and
/// length) and gives the buffer back once, through [`amboss_bytes_free`].
/// Dropped in Rust it frees itself; its fields are private, so only the
/// runtime makes one, from a `Vec`.
#[repr(C)]
#[derive(Debug)]
pub struct ShellBytes {
    ptr: *mut u8,
    len: usize,
    cap: usize,
    head: usize,
}

// SAFETY: a `ShellBytes` owns its buffer alone, as the `Vec<u8>` it was;
// nothing else points into it.
unsafe impl Send for ShellBytes {}
// SAFETY: `&ShellBytes` only reads the bytes, as `&Vec<u8>` does.
unsafe impl Sync for ShellBytes {}

impl ShellBytes {
    /// The buffer given away: its bytes, its length and its capacity.
    pub(crate) fn new(bytes: Vec<u8>) -> Self {
        Self::from_parts(bytes, 0)
    }

    /// A finished buffer given away as it lies: its bytes from its head
    /// on, no copy.
    pub(crate) fn finished(bytes: Finished) -> Self {
        let (buffer, head) = bytes.into_parts();
        Self::from_parts(buffer, head)
    }

    fn from_parts(bytes: Vec<u8>, head: usize) -> Self {
        let mut bytes = ManuallyDrop::new(bytes);
        Self {
            ptr: bytes.as_mut_ptr(),
            len: bytes.len(),
            cap: bytes.capacity(),
            head: head.min(bytes.len()),
        }
    }

    /// The bytes, as the shell reads them.
    pub fn as_slice(&self) -> &[u8] {
        // SAFETY: `ptr` holds the `len` initialised bytes of the `Vec`
        // `new` took apart, owned by `self` until it is dropped.
        let buffer = unsafe { std::slice::from_raw_parts(self.ptr, self.len) };
        buffer.get(self.head..).unwrap_or_default()
    }

    /// The size of the buffer: what is freed when it is given back.
    pub fn capacity(&self) -> usize {
        self.cap
    }
}

impl Drop for ShellBytes {
    fn drop(&mut self) {
        // A zeroed struct from a shell holds no buffer.
        if self.ptr.is_null() {
            return;
        }
        // SAFETY: the parts of the `Vec` `new` took apart, given back once:
        // a dropped `ShellBytes` is never read again.
        drop(unsafe { Vec::from_raw_parts(self.ptr, self.len, self.cap) });
    }
}

/// Gives back bytes the runtime handed a shell: the shell calls it once
/// for each [`ShellBytes`], when it read them.
///
/// Exported from `amboss_runtime` itself: every app's library links the
/// runtime exactly once – Cargo builds one `amboss_runtime` per app –, so
/// its cdylib or staticlib exports the symbol exactly once, and a shell
/// finds it by name. A macro each bridge calls would export it from the
/// bridge – once if called once, a link error if twice, missing if
/// forgotten.
#[unsafe(no_mangle)]
pub extern "C" fn amboss_bytes_free(bytes: ShellBytes) {
    drop(bytes);
}

/// The digest of a view's bytes: XXH3-128, in its canonical form (the hash
/// big-endian, as `XXH128_canonicalFromHash` writes it). A shell keeps it
/// beside the bytes it was handed and sends it with its next pull.
pub type ViewDigest = [u8; 16];

/// The digest of `bytes`.
fn digest_of(bytes: &[u8]) -> ViewDigest {
    xxh3_128(bytes).to_be_bytes()
}

/// What a pull hands a shell.
#[derive(Debug)]
pub enum Pulled {
    /// The view's bytes have the digest the shell sent: it keeps what it
    /// holds.
    Unchanged,
    /// The view's bytes, and their digest for the shell to keep and send
    /// with its next pull of this view with these arguments.
    Changed {
        bytes: ShellBytes,
        digest: ViewDigest,
    },
}

impl<A: CoreFlat, C: CoreCapabilities<A>> Runtime<A, C> {
    /// The event a shell emitted, from its bytes (an `EventMessage`),
    /// decoded and received as [`Self::receive`] receives it: call its
    /// command with [`Self::call_command`]. Bytes
    /// that are no message of the schema (`Malformed`), or an argument its
    /// type's validating function refused (`RefusedArgument`, the function's
    /// error in its `refusal`), are refused with the error itself, as a
    /// change's error is – the bridge words a refusal the user can answer,
    /// whichever refused it, and hands any other as its bytes
    /// ([`Self::error_bytes`]); nothing is received.
    pub fn receive_event(&self, event_bytes: &[u8]) -> Result<Received<A>, A::Error> {
        A::event_from_flat(event_bytes).map(|event| self.receive(event))
    }

    /// The view of `kind` (`ViewKind as u16`) a shell pulls with the bytes
    /// of its arguments (a `ViewArgs_<View>`, none for a view without
    /// parameters), read under the read locks of what it borrows and
    /// written as the shells read it once they are let go – the writing and
    /// the digest hold no lock: [`Pulled::Unchanged`] when those bytes have
    /// the digest the shell holds (`held`, from the pull that handed it what it
    /// shows; none for a viewer that holds nothing yet), else the bytes and
    /// their digest. A pull the view refuses (an unknown kind, malformed
    /// arguments, a model recovering) is the error's bytes; a recovering
    /// model is reloaded, as [`Self::process_query`] does.
    pub fn pull_view(
        &self,
        kind: u16,
        args: &[u8],
        held: Option<ViewDigest>,
    ) -> Result<Pulled, ShellBytes> {
        let bytes = self
            .capabilities
            .view_to_flat(kind, args, &self.app_state)
            .map_err(|error| self.refused(error))?;
        let digest = digest_of(bytes.as_slice());
        if held == Some(digest) {
            return Ok(Pulled::Unchanged);
        }
        Ok(Pulled::Changed {
            bytes: ShellBytes::finished(bytes),
            digest,
        })
    }

    /// A shell's query from its bytes (a `QueryMessage`), answered with its
    /// result's bytes – every time, as [`Self::process_query`] answers: a
    /// query keeps no digest. A query refused is the error's bytes.
    pub fn query_bytes(&self, bytes: &[u8]) -> Result<ShellBytes, ShellBytes> {
        let query = A::query_from_flat(bytes).map_err(|error| self.error_bytes(&error))?;
        let outcome = self
            .process_query(query)
            .map_err(|error| self.error_bytes(&error))?;
        A::outcome_to_flat(&outcome)
            .map(ShellBytes::new)
            .map_err(|error| self.error_bytes(&error))
    }

    /// The open's answer for the views a shell names at its open – the bytes
    /// of its `OpenViews` (a typed layer's `ShellOpen.views`; no bytes name
    /// none) –, as an `OpenAnswer`: the app's constants, and each view
    /// pulled as [`Self::pull_view`] pulls it for a viewer that holds
    /// nothing yet – its bytes, their digest and, for a view with
    /// arguments, the arguments' digest –, in the order named. The bridge
    /// calls it right after the activation, before anything steps the
    /// runtime. A view refused – bytes that are no `OpenViews`, a kind no
    /// view has, arguments it cannot read – fails the open as the shell's
    /// mistake ([`crate::OpenFailure::ShellMistake`]): `Err` holds the answer of
    /// an open that failed (the constants, the error, its text and why),
    /// and the shell holds no runtime.
    pub fn open_answer(&self, views: &[u8]) -> Result<Vec<u8>, Vec<u8>> {
        let opened = A::open_views_from_flat(views).and_then(|views| {
            views
                .into_iter()
                .map(|view| self.opened_view(view))
                .collect::<Result<Vec<_>, _>>()
        });
        match opened {
            Ok(views) => Ok(A::open_answer_to_flat(Ok(views))),
            Err(error) => Err(failed_open_answer::<A>(OpenFailed::shell_mistake(error))),
        }
    }

    /// One view named at the open, pulled.
    fn opened_view(&self, view: OpenView) -> Result<OpenedView, A::Error> {
        let bytes = self
            .capabilities
            .view_to_flat(view.kind, &view.args, &self.app_state)?
            .into_vec();
        Ok(OpenedView {
            kind: view.kind,
            args_digest: (!view.args.is_empty()).then(|| digest_of(&view.args)),
            digest: digest_of(&bytes),
            bytes,
        })
    }

    /// An error as a shell reads it, an `ErrorMessage` – a received change's,
    /// as the byte calls hand their own.
    pub fn error_bytes(&self, error: &A::Error) -> ShellBytes {
        ShellBytes::new(A::error_to_flat(error))
    }

    /// The error's bytes; a model met recovering is reloaded first.
    fn refused(&self, error: A::Error) -> ShellBytes {
        if error.is_model_recovering() {
            self.recover_poisoned_models();
        }
        self.error_bytes(&error)
    }
}

/// The answer of an open that failed – a message the app could not read
/// or refused, a state that did not load –, as an `OpenAnswer`: the app's
/// constants, the error, its text and why ([`crate::OpenFailure`]). What a bridge
/// hands the shell in place of a runtime.
pub fn failed_open_answer<A: CoreFlat>(failed: OpenFailed<A::Error>) -> Vec<u8> {
    A::open_answer_to_flat(Err(failed))
}
