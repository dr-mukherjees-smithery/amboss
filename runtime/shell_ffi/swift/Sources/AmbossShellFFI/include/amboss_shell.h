// The shells' byte transport (amboss_shell_ffi): the C ABI an app's Rust
// library exports (`amboss_shell_ffi::export_shell!`), for Swift and for
// Dart through dart:ffi – on Apple and Android alike. The crate's README is
// the design; amboss_shell_ffi's Rust tests drive every call below.
//
// One convention, after amboss_ffi_apple's: a status, out-pointers, no
// struct returned by value, no varargs.
//
// - A call that does work (open, pull, query, save) and an emitted
//   event's answer return at once and answer through a callback, exactly
//   once, from one of the runtime's threads – or, when the call is refused
//   at once, on the calling thread before it returns. No call blocks for
//   the work, and no callback must run on any particular thread.
// - A callback may run after its call returned (a Dart
//   NativeCallable.listener runs later on its isolate), so everything it
//   is handed is by value or owned: bytes come as (bytes, len, token),
//   the shell's until it gives the token back through
//   amboss_shell_bytes_free – once, from any thread. A digest comes as two
//   halves, each big-endian: its first eight bytes and its last eight.
// - Every input (a path, an event, a view's arguments, a query) is read
//   or copied before the call returns.
// - Synchronous and cheap: amboss_shell_listen, amboss_shell_start,
//   amboss_shell_resume, amboss_shell_leave, amboss_shell_free,
//   amboss_shell_bytes_free, and the part of amboss_shell_emit before its
//   answer (the event read and received – numbered in the order the shell
//   emits).
// - Leaving the foreground is two calls: amboss_shell_leave as it happens,
//   on the thread amboss_shell_resume is called on – the two are heard in
//   the order they are called –, then, once the shell has emitted what it
//   had queued, amboss_shell_save. A shell that queues nothing calls both
//   at once.
// - Three calls answer as they return, on the calling thread, with no
//   handle: amboss_shell_call, a shell function's – a pure function of the
//   core, which may be called once per frame –, amboss_shell_set_aside and
//   amboss_shell_delete_at_next_open, which need no app open.
// - `context` is the shell's own, handed back to its callbacks unread;
//   callbacks take it on any thread, and a listener's concurrently.

#ifndef AMBOSS_SHELL_H
#define AMBOSS_SHELL_H

#include <stdbool.h>
#include <stddef.h>
#include <stdint.h>

#ifdef __cplusplus
extern "C" {
#endif

// How a call ended, the same numbers in every shell.
// Done; the bytes, if the call hands any, are its answer.
#define AMBOSS_SHELL_ANSWERED 0
// The runtime refused it: the bytes are an ErrorMessage – an open's are its
// answer, the OpenAnswer of an open that failed.
#define AMBOSS_SHELL_FAILED 1
// A pull whose view has the digest held: no bytes; keep what you hold.
#define AMBOSS_SHELL_UNCHANGED 2
// An emitted event refused for a reason the user can answer: the bytes are
// the PhraseMessage to show where the user acted.
#define AMBOSS_SHELL_REFUSED 16
// The call was not made (a handle or an input missing, a panic, the
// runtime not opened): the bytes are the reason, UTF-8.
#define AMBOSS_SHELL_NOT_MADE 17
// amboss_shell_set_aside's own, why the state was not set aside – the
// bytes are the text, UTF-8: no state lies at the path, nor beside it (the
// next open starts empty all the same);
#define AMBOSS_SHELL_NO_STATE 32
// every name to set the state aside under is taken;
#define AMBOSS_SHELL_NO_FREE_NAME 33
// the file system refused a rename – the renames before it undone, but the
// files the text names.
#define AMBOSS_SHELL_NOT_RENAMED 34

// The app's runtime behind a handle. Each call that runs on a thread of
// its own holds the runtime, so amboss_shell_free while one runs frees
// nothing that call reads.
typedef struct AmbossShell AmbossShell;

// Bytes handed to the shell, written through an out-pointer: `len` bytes
// at `ptr`, the shell's until it gives `token` back. None: all zero.
typedef struct AmbossHandedBytes {
  const uint8_t *ptr;
  size_t len;
  void *token;
} AmbossHandedBytes;

// Gives back bytes the transport handed, by their token; NULL frees
// nothing. One pointer: a Dart NativeFinalizer's and Swift's
// Data(bytesNoCopy:deallocator:) can call it as it is.
void amboss_shell_bytes_free(void *token);

// The open's answer: the handle and the bytes of an OpenAnswer – the app's
// constants and the views named, pulled – (ANSWERED); no handle and the
// OpenAnswer of an open that failed – the constants, the error and its
// text – (FAILED); or no handle and why the open was not made (NOT_MADE,
// the reason's bytes).
typedef void (*AmbossShellOpened)(void *context, int32_t status, AmbossShell *shell,
                                  const uint8_t *bytes, size_t len, void *token);

// An emitted event's, a query's or the save's answer: the status and its
// bytes – a query's result, an ErrorMessage, a PhraseMessage, a reason;
// none for an emit or a save that was done.
typedef void (*AmbossShellDone)(void *context, int32_t status, const uint8_t *bytes, size_t len,
                                void *token);

// A pull's answer: ANSWERED with the view's bytes and their digest,
// UNCHANGED with nothing, or FAILED / NOT_MADE with the error's bytes.
typedef void (*AmbossShellPulled)(void *context, int32_t status, const uint8_t *bytes, size_t len,
                                  void *token, uint64_t digest_high, uint64_t digest_low);

// A stale notice: one view kind (ViewKind's value) a step made stale, one
// call per kind.
typedef void (*AmbossShellStale)(void *context, uint16_t kind);

// An error no domain code handled, as UTF-8 bytes given to the shell.
typedef void (*AmbossShellUnhandled)(void *context, const uint8_t *message, size_t len,
                                     void *token);

// The listener's context is used no more: the listener was replaced, or
// the runtime ended.
typedef void (*AmbossShellRelease)(void *context);

// Opens the app with `message` – the bytes of its `OpenMessage`, which a
// typed layer's `ShellOpen.message` writes: the database's path (created
// when missing) and what else the app's start needs –, on a thread of its
// own; `opened` answers with the handle and the open's answer. `views` –
// the bytes of an `OpenViews`, a typed layer's `ShellOpen.views`; NULL and
// 0 for none – names the views to show first: each is pulled once the
// state is loaded, its bytes and their digest in the answer, where the
// shell's views start. An open that failed (a message the app cannot read
// or refuses, a state that did not load, a view it cannot pull) answers
// FAILED with the constants and the error. Listen before the first call
// that does work (start, emit, resume, leave, save): no stale notice after
// the answer's views is missed then.
void amboss_shell_open(const uint8_t *message, size_t message_len, const uint8_t *views,
                       size_t views_len, void *context, AmbossShellOpened opened);

// Gives the handle back, once; NULL frees nothing.
void amboss_shell_free(AmbossShell *shell);

// The callbacks every later step reports to (any may be NULL); a second
// call replaces the first, whose `release` runs. `release` runs once for
// every call, a refused one too (before it returns), so the shell lets go
// of `context` there only. ANSWERED, or NOT_MADE with the reason written to
// `out_error` (may be NULL).
int32_t amboss_shell_listen(const AmbossShell *shell, void *context, AmbossShellStale stale,
                            AmbossShellUnhandled unhandled, AmbossShellRelease release,
                            AmbossHandedBytes *out_error);

// Reports the app's start, once: when the UI can take the start's work.
int32_t amboss_shell_start(const AmbossShell *shell, AmbossHandedBytes *out_error);

// The app came back to the foreground.
int32_t amboss_shell_resume(const AmbossShell *shell, AmbossHandedBytes *out_error);

// The app left the foreground: told as it happens, on the thread
// amboss_shell_resume is called on – never after work, never off another
// thread –, so whichever of the two was called last is how the app is. It
// writes nothing and ends nothing: an event emitted after it is received
// as before it.
int32_t amboss_shell_leave(const AmbossShell *shell, AmbossHandedBytes *out_error);

// Writes everything pending, after a leave: `done` answers once it is
// written, from a thread of its own. It waits for the answers of the events
// emitted before this call – their changes are in what is written –, at
// most ten seconds; one emitted after is not waited for. A return told
// meanwhile stays the last word: the app is saved and in the foreground.
// Before a restart or a move of the data: amboss_shell_leave first, and no
// amboss_shell_resume before it is over, or a job may write after the save.
void amboss_shell_save(const AmbossShell *shell, void *context, AmbossShellDone done);

// The leave and the save in one, of a shell not moved to the two calls: the
// leave is told before this returns, `done` answers once everything pending
// is written, from a thread of its own, which waits for no event. To be
// removed once no app's shell calls it.
void amboss_shell_background(const AmbossShell *shell, void *context, AmbossShellDone done);

// Emits an event (an EventMessage), which the runtime receives: numbered
// before this returns if it is ordered; `answered` hears ANSWERED once its
// command's change was made, or REFUSED / FAILED / NOT_MADE with the bytes.
void amboss_shell_emit(const AmbossShell *shell, const uint8_t *event, size_t event_len,
                       void *context, AmbossShellDone answered);

// Pulls the view `kind` with the bytes of its arguments (none for a view
// without parameters), for a shell holding the digest
// `held_high`/`held_low` when `has_held`, on a thread of its own.
void amboss_shell_pull(const AmbossShell *shell, uint16_t kind, const uint8_t *args,
                       size_t args_len, bool has_held, uint64_t held_high, uint64_t held_low,
                       void *context, AmbossShellPulled pulled);

// Asks a query (a QueryMessage), on a thread of its own; `answered` hears
// its result's bytes every time, or the error.
void amboss_shell_query(const AmbossShell *shell, const uint8_t *query, size_t query_len,
                        void *context, AmbossShellDone answered);

// Calls the shell function `kind` (ShellFnKind's value; an app's
// #[amboss::shell_fn]) with the bytes of its arguments (a
// ShellFnArgs_<Function>, which a typed layer's ShellFns writes; none for a
// function without parameters), on the calling thread, and answers as it
// returns: no handle – the app need not be open –, no callback, no lock.
// The answer's bytes are written to `out` (may be NULL): the function's
// result (ANSWERED, a ShellFnResult_<Function>), the ErrorMessage (FAILED:
// an argument refused, bytes that are no arguments, the function's own
// error) or the reason (NOT_MADE). Where they fit `capacity` they are
// copied into `buffer` – `out->ptr` is `buffer`, `out->token` is NULL,
// nothing is to give back and the call allocated nothing –; where they do
// not, or `buffer` is NULL, they are handed like any other bytes, with a
// token to give back. `buffer` overlaps neither `args` nor `out`; a shell
// keeps one per thread that calls.
int32_t amboss_shell_call(uint16_t kind, const uint8_t *args, size_t args_len, uint8_t *buffer,
                          size_t capacity, AmbossHandedBytes *out);

// Sets the app's state at `db_path` (UTF-8, the open message's path) aside
// at `at_ms` (milliseconds since 1970-01-01 UTC, the shell's clock): the
// database and the files beside it (-journal, -wal, -shm, -reserve) are
// renamed to `<name>.set-aside-<YYYYMMDDThhmmssZ>` – `.2`, `.3` … after it
// where that name is taken –, nothing deleted, nothing overwritten, so the
// next open there starts empty and the old state stays whole. Call it
// after an open that failed, before the next open; no handle. Writes to
// `out` (may be NULL), handed with a token: the set-aside database's path
// (ANSWERED, UTF-8), why the state was not set aside (UTF-8 text, a status
// per kind: NO_STATE – no state at the path –, NO_FREE_NAME – every name
// taken –, NOT_RENAMED – a rename refused, the renames before it undone)
// or why the call was not made (NOT_MADE).
int32_t amboss_shell_set_aside(const uint8_t *db_path, size_t db_path_len, int64_t at_ms,
                               AmbossHandedBytes *out);

// Asks for the app's state at `db_path` (UTF-8, the open message's path) to
// be deleted at the next open: a marker `<db_path>-delete` is written
// beside the database, and the app's open deletes the database, the files
// beside it and the marker before its store opens. The runtime that is
// open goes on as it is; no handle. ANSWERED with no bytes, or why the
// call was not made (NOT_MADE, the reason UTF-8 in `out` – may be NULL –,
// handed with a token).
int32_t amboss_shell_delete_at_next_open(const uint8_t *db_path, size_t db_path_len,
                                         AmbossHandedBytes *out);

#ifdef __cplusplus
}
#endif

#endif  // AMBOSS_SHELL_H
