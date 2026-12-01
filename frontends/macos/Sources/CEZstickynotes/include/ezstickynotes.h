/*
 * ezstickynotes C ABI — hand-maintained, cbindgen-compatible header.
 *
 * Regenerate with:
 *   cbindgen --crate ezstickynotes-ffi --output crates/ezstickynotes-ffi/include/ezstickynotes.h
 * then diff against this file; keep the copy in
 * frontends/macos/Sources/CEZstickynotes/include/ in sync.
 *
 * MEMORY OWNERSHIP RULE (applies to every function below):
 *   - Every returned `char*` is owned by the CALLER. It was allocated by
 *     Rust (CString::into_raw) and MUST be released with ezsn_string_free().
 *     Never free() it directly — Rust's allocator is not libc's.
 *   - NULL means "no result / error" and is always safe to pass to
 *     ezsn_string_free().
 *   - `const char*` arguments are borrowed, read-only, and never retained
 *     past the call.
 *   - All structured data crosses as UTF-8 JSON strings.
 */
#ifndef EZSTICKYNOTES_H
#define EZSTICKYNOTES_H

#include <stdint.h>

#ifdef __cplusplus
extern "C" {
#endif

/* ---- plan codes returned by ezsn_classify ---------------------------- */

#define EZSN_PLAN_PASSTHROUGH        0  /* insert verbatim */
#define EZSN_PLAN_PROSE              1  /* plain paragraph */
#define EZSN_PLAN_MARKDOWN           2  /* markdown source */
#define EZSN_PLAN_MARKDOWN_TASKS     3  /* markdown + upgrade task lists */
#define EZSN_PLAN_CODE               4  /* fenced code block */
#define EZSN_PLAN_LINK_CARD          5  /* single whole-URL paste */
#define EZSN_PLAN_FILE_PATH_LIST     6  /* every line a file path */
#define EZSN_PLAN_IMAGE              7  /* image data (not via text API) */

/* ---- smart-paste threshold keys for ezsn_get_threshold ---------------- */

#define EZSN_TH_MIN_CODE_LENGTH          0
#define EZSN_TH_CODE_MIN_WEAK            1
#define EZSN_TH_SYMBOL_DENSITY           2
#define EZSN_TH_PROSE_MAX_SYMBOL_DENSITY 3
#define EZSN_TH_STOP_WORD                4
#define EZSN_TH_MD_HIGH_NEEDED           5
#define EZSN_TH_MD_MEDIUM_NEEDED         6

/* ---- lifecycle / storage --------------------------------------------- */

/* Point the store at a notes directory (NULL = default
 * $EZSTICKYNOTES_NOTES_DIR or $XDG_DATA_HOME/ezstickynotes/notes).
 * Resets cached state; the new store loads on the next call. */
void ezsn_set_notes_dir(const char *path);

/* Notes directory in use. OWNED — ezsn_string_free() it. */
char *ezsn_notes_dir(void);

/* All notes, oldest first, as a JSON array:
 * [{"id","title","color","pinned","created","modified","remind":[...]},...]
 * OWNED — ezsn_string_free() it. */
char *ezsn_list_notes(void);

/* One note (exact id or unambiguous prefix) as a JSON object:
 * {"id","title","color","pinned","locked","tags","remind":[...],
 *  "created","modified","body"}. NULL if not found. OWNED — free it. */
char *ezsn_load_note(const char *id);

/* Create/update a note. id ""/NULL creates a new note (fresh ULID);
 * unknown-but-safe id adopts that id; otherwise updates the match.
 * remind_json: NULL/"" = keep reminders, else JSON array of RFC 3339
 * strings that REPLACES the list.
 * Returns the id actually used. OWNED — ezsn_string_free() it;
 * NULL on error. */
char *ezsn_save_note(const char *id, const char *body, const char *remind_json);

/* ---- reminders -------------------------------------------------------- */

/* One scheduler tick "now": returns due events as a JSON array:
 * [{"key","kind":"reminder"|"due","note_id","title","at"|"text"+"due"},...]
 * Events are deduped in memory for this session; after successfully
 * surfacing one, persist it with ezsn_mark_fired(key) so restarts do not
 * re-notify. OWNED — ezsn_string_free() it. */
char *ezsn_scheduler_tick(void);

/* Persist a fired-event dedup key (flushes all in-session keys too). */
void ezsn_mark_fired(const char *key);

/* ---- smart paste ------------------------------------------------------- */

/* Classify pasted text; returns one of the EZSN_PLAN_* codes.
 * NULL input -> EZSN_PLAN_PASSTHROUGH. */
int32_t ezsn_classify(const char *text);

/* Read one tuning knob by EZSN_TH_* key; unknown keys return -1.0. */
double ezsn_get_threshold(int32_t key);

/* ---- memory ------------------------------------------------------------ */

/* Free any char* returned by this API. NULL is a no-op. This is the ONLY
 * valid way to release those pointers. */
void ezsn_string_free(char *s);

#ifdef __cplusplus
}
#endif

#endif /* EZSTICKYNOTES_H */
