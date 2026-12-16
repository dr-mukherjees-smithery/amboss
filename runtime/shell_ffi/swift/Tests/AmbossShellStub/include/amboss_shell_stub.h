// The C ABI of amboss_shell.h in C, in place of an app's Rust library, for
// the native transport's tests. Only amboss_shell_call, amboss_shell_open,
// amboss_shell_set_aside and the lifecycle's calls – amboss_shell_resume,
// leave, save and background, which answer and are noted – do work; every
// other call is not made.
//
// amboss_shell_open by the message's first byte:
//   0  opens, a handle of the stub's own, answering the views' bytes;
//   1  fails, answering the message's bytes;
//   else (none too) is not made, the reason "no app".
// Each answer is handed with a token, counted here.
//
// amboss_shell_call by kind:
//   0  answers the arguments' bytes as the result;
//   1  fails with the arguments' bytes as its ErrorMessage;
//   2  is not made, the reason "no function";
//   3  answers AMBOSS_SHELL_STUB_LARGE bytes, each the low byte of its place;
//   else an unknown status, 99.
// Bytes that fit the caller's buffer are copied into it; others are handed
// with a token, counted here.
//
// amboss_shell_set_aside by the path:
//   "missing"  NO_STATE, "no state lies at missing: nothing to set aside";
//   "taken"    NO_FREE_NAME, "every name for it is taken";
//   "locked"   NOT_RENAMED, "locked was not renamed";
//   none       is not made, "no database's path";
//   else       answers `<path>.set-aside-<at_ms>`, the time's milliseconds.
// amboss_shell_delete_at_next_open by the path:
//   "locked"   is not made, "locked: the marker was not written";
//   none       is not made, "no database's path";
//   else       answers with no bytes.
// Each answer is handed with a token, counted here.
#ifndef AMBOSS_SHELL_STUB_H
#define AMBOSS_SHELL_STUB_H

#include <stddef.h>

#define AMBOSS_SHELL_STUB_LARGE 5000

// The answers handed with a token so far.
size_t amboss_shell_stub_handed(void);
// The tokens given back so far.
size_t amboss_shell_stub_freed(void);
// The lifecycle's calls and the emits so far, a letter each, in the order
// they came: `r` resume, `l` leave, `s` save, `b` background, `e` emit –
// upper case where the call came on the main thread.
const char *amboss_shell_stub_lifecycle(void);

#endif  // AMBOSS_SHELL_STUB_H
