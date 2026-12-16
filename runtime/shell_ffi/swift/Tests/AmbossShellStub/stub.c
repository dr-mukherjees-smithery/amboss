#include "amboss_shell_stub.h"

#include <ctype.h>
#include <pthread.h>
#include <stdatomic.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>

#include "amboss_shell.h"

static atomic_size_t handed = 0;
static atomic_size_t freed = 0;

size_t amboss_shell_stub_handed(void) { return atomic_load(&handed); }
size_t amboss_shell_stub_freed(void) { return atomic_load(&freed); }

void amboss_shell_bytes_free(void *token) {
  if (token == NULL) {
    return;
  }
  free(token);
  atomic_fetch_add(&freed, 1);
}

// `bytes` for the caller: in its buffer where they fit, else a copy handed
// with its token.
static void place(const uint8_t *bytes, size_t len, uint8_t *buffer, size_t capacity,
                  AmbossHandedBytes *out) {
  if (out == NULL) {
    return;
  }
  if (buffer != NULL && len <= capacity) {
    if (len > 0) {
      memcpy(buffer, bytes, len);
    }
    out->ptr = buffer;
    out->len = len;
    out->token = NULL;
    return;
  }
  uint8_t *copy = malloc(len > 0 ? len : 1);
  if (len > 0) {
    memcpy(copy, bytes, len);
  }
  out->ptr = copy;
  out->len = len;
  out->token = copy;
  atomic_fetch_add(&handed, 1);
}

int32_t amboss_shell_call(uint16_t kind, const uint8_t *args, size_t args_len, uint8_t *buffer,
                          size_t capacity, AmbossHandedBytes *out) {
  static const char no_function[] = "no function";
  switch (kind) {
    case 0:
      place(args, args_len, buffer, capacity, out);
      return AMBOSS_SHELL_ANSWERED;
    case 1:
      place(args, args_len, buffer, capacity, out);
      return AMBOSS_SHELL_FAILED;
    case 2:
      place((const uint8_t *)no_function, sizeof(no_function) - 1, buffer, capacity, out);
      return AMBOSS_SHELL_NOT_MADE;
    case 3: {
      uint8_t large[AMBOSS_SHELL_STUB_LARGE];
      for (size_t at = 0; at < AMBOSS_SHELL_STUB_LARGE; at++) {
        large[at] = (uint8_t)at;
      }
      place(large, AMBOSS_SHELL_STUB_LARGE, buffer, capacity, out);
      return AMBOSS_SHELL_ANSWERED;
    }
    default:
      place(NULL, 0, buffer, capacity, out);
      return 99;
  }
}

int32_t amboss_shell_set_aside(const uint8_t *db_path, size_t db_path_len, int64_t at_ms,
                               AmbossHandedBytes *out) {
  static const struct {
    const char *path;
    const char *why;
    int32_t status;
  } refused[] = {
      {"missing", "no state lies at missing: nothing to set aside", AMBOSS_SHELL_NO_STATE},
      {"taken", "every name for it is taken", AMBOSS_SHELL_NO_FREE_NAME},
      {"locked", "locked was not renamed", AMBOSS_SHELL_NOT_RENAMED},
  };
  static const char no_path[] = "no database's path";
  if (db_path_len == 0) {
    place((const uint8_t *)no_path, sizeof(no_path) - 1, NULL, 0, out);
    return AMBOSS_SHELL_NOT_MADE;
  }
  for (size_t at = 0; at < sizeof(refused) / sizeof(refused[0]); at++) {
    if (db_path_len == strlen(refused[at].path) &&
        memcmp(db_path, refused[at].path, db_path_len) == 0) {
      place((const uint8_t *)refused[at].why, strlen(refused[at].why), NULL, 0, out);
      return refused[at].status;
    }
  }
  char suffix[48];
  int suffix_len = snprintf(suffix, sizeof(suffix), ".set-aside-%lld", (long long)at_ms);
  size_t len = db_path_len + (size_t)suffix_len;
  uint8_t *answer = malloc(len);
  memcpy(answer, db_path, db_path_len);
  memcpy(answer + db_path_len, suffix, (size_t)suffix_len);
  place(answer, len, NULL, 0, out);
  free(answer);
  return AMBOSS_SHELL_ANSWERED;
}

int32_t amboss_shell_delete_at_next_open(const uint8_t *db_path, size_t db_path_len,
                                         AmbossHandedBytes *out) {
  static const char no_path[] = "no database's path";
  static const char locked[] = "locked: the marker was not written";
  if (db_path_len == 0) {
    place((const uint8_t *)no_path, sizeof(no_path) - 1, NULL, 0, out);
    return AMBOSS_SHELL_NOT_MADE;
  }
  if (db_path_len == 6 && memcmp(db_path, "locked", 6) == 0) {
    place((const uint8_t *)locked, sizeof(locked) - 1, NULL, 0, out);
    return AMBOSS_SHELL_NOT_MADE;
  }
  place(NULL, 0, NULL, 0, out);
  return AMBOSS_SHELL_ANSWERED;
}

// A handle no call but amboss_shell_free takes: the stub's one runtime.
static uint8_t stub_runtime = 0;

void amboss_shell_open(const uint8_t *message, size_t message_len, const uint8_t *views,
                       size_t views_len, void *context, AmbossShellOpened opened) {
  static const char no_app[] = "no app";
  if (opened == NULL) {
    return;
  }
  AmbossHandedBytes answer = {NULL, 0, NULL};
  switch (message_len > 0 ? message[0] : 0xff) {
    case 0:
      place(views, views_len, NULL, 0, &answer);
      opened(context, AMBOSS_SHELL_ANSWERED, (AmbossShell *)&stub_runtime, answer.ptr, answer.len,
             answer.token);
      return;
    case 1:
      place(message, message_len, NULL, 0, &answer);
      opened(context, AMBOSS_SHELL_FAILED, NULL, answer.ptr, answer.len, answer.token);
      return;
    default:
      place((const uint8_t *)no_app, sizeof(no_app) - 1, NULL, 0, &answer);
      opened(context, AMBOSS_SHELL_NOT_MADE, NULL, answer.ptr, answer.len, answer.token);
      return;
  }
}

// What the tests do not call: not made, with nothing handed.

void amboss_shell_free(AmbossShell *shell) { (void)shell; }

static int32_t not_made(AmbossHandedBytes *out_error) {
  if (out_error != NULL) {
    out_error->ptr = NULL;
    out_error->len = 0;
    out_error->token = NULL;
  }
  return AMBOSS_SHELL_NOT_MADE;
}

int32_t amboss_shell_listen(const AmbossShell *shell, void *context, AmbossShellStale stale,
                            AmbossShellUnhandled unhandled, AmbossShellRelease release,
                            AmbossHandedBytes *out_error) {
  (void)shell;
  (void)stale;
  (void)unhandled;
  if (release != NULL) {
    release(context);
  }
  return not_made(out_error);
}

int32_t amboss_shell_start(const AmbossShell *shell, AmbossHandedBytes *out_error) {
  (void)shell;
  return not_made(out_error);
}

// The lifecycle calls and the emits so far, a letter each, in their order:
// upper case on the main thread, lower case on another.
static char lifecycle[16];
static atomic_size_t lifecycle_calls = 0;

const char *amboss_shell_stub_lifecycle(void) { return lifecycle; }

static void note(char call) {
  size_t at = atomic_fetch_add(&lifecycle_calls, 1);
  if (at < sizeof(lifecycle) - 1) {
    lifecycle[at] = pthread_main_np() ? (char)toupper(call) : call;
  }
}

int32_t amboss_shell_resume(const AmbossShell *shell, AmbossHandedBytes *out_error) {
  (void)shell;
  (void)out_error;
  note('r');
  return AMBOSS_SHELL_ANSWERED;
}

int32_t amboss_shell_leave(const AmbossShell *shell, AmbossHandedBytes *out_error) {
  (void)shell;
  (void)out_error;
  note('l');
  return AMBOSS_SHELL_ANSWERED;
}

void amboss_shell_save(const AmbossShell *shell, void *context, AmbossShellDone done) {
  (void)shell;
  note('s');
  if (done != NULL) {
    done(context, AMBOSS_SHELL_ANSWERED, NULL, 0, NULL);
  }
}

void amboss_shell_background(const AmbossShell *shell, void *context, AmbossShellDone done) {
  (void)shell;
  note('b');
  if (done != NULL) {
    done(context, AMBOSS_SHELL_ANSWERED, NULL, 0, NULL);
  }
}

void amboss_shell_emit(const AmbossShell *shell, const uint8_t *event, size_t event_len,
                       void *context, AmbossShellDone answered) {
  (void)shell;
  (void)event;
  (void)event_len;
  note('e');
  if (answered != NULL) {
    answered(context, AMBOSS_SHELL_NOT_MADE, NULL, 0, NULL);
  }
}

void amboss_shell_pull(const AmbossShell *shell, uint16_t kind, const uint8_t *args,
                       size_t args_len, bool has_held, uint64_t held_high, uint64_t held_low,
                       void *context, AmbossShellPulled pulled) {
  (void)shell;
  (void)kind;
  (void)args;
  (void)args_len;
  (void)has_held;
  (void)held_high;
  (void)held_low;
  if (pulled != NULL) {
    pulled(context, AMBOSS_SHELL_NOT_MADE, NULL, 0, NULL, 0, 0);
  }
}

void amboss_shell_query(const AmbossShell *shell, const uint8_t *query, size_t query_len,
                        void *context, AmbossShellDone answered) {
  (void)shell;
  (void)query;
  (void)query_len;
  if (answered != NULL) {
    answered(context, AMBOSS_SHELL_NOT_MADE, NULL, 0, NULL);
  }
}
