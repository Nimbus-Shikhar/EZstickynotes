//! ezstickynotes-ffi: a *tiny* C ABI over `ezstickynotes-core` + `smart-paste`.
//!
//! Design rules (do not grow this surface casually):
//!
//! 1. **Only C primitives cross the bridge.** Every function takes
//!    `const char*` / `int` / `double` and returns either nothing, an int, a
//!    double, or a single owned `char*` holding UTF-8 (structured data is
//!    shipped as JSON strings, decoded on the other side).
//! 2. **Memory ownership rule for every returned pointer.** Every function
//!    that returns `char*` transfers ownership of a heap allocation made by
//!    Rust (`CString::into_raw`). The caller MUST release it with
//!    [`ezsn_string_free`] — and with nothing else (`free()` from libc is not
//!    guaranteed to pair with Rust's allocator). Returning `NULL` signals
//!    "no result / error"; `NULL` is always safe to pass to
//!    [`ezsn_string_free`]. Borrowed `const char*` arguments are read-only
//!    and never retained past the call.
//! 3. **No GUI types, ever.** This crate links only the GUI-free logic
//!    crates, keeping the golden rule intact: `ezstickynotes-core` and
//!    `smart-paste` know nothing about any window system.
//! 4. Panics never cross the FFI boundary: every exported function wraps its
//!    body in `catch_unwind` and degrades to `NULL` / a neutral value.
//!
//! Threading: all state lives behind one mutex, so calls are safe from any
//! thread but are serialized; call from a single thread when possible.
//!
//! The matching C header lives in [`include/ezstickynotes.h`] (hand-written,
//! cbindgen-compatible; see `cbindgen.toml` and `README.md` in this crate).

use std::ffi::{CStr, CString};
use std::os::raw::{c_char, c_double, c_int};
use std::panic::{catch_unwind, AssertUnwindSafe};
use std::path::PathBuf;
use std::sync::Mutex;

use ezstickynotes_core::store::default_notes_dir;
use ezstickynotes_core::{FiredState, Note, PaperColor, Scheduler, Store};
use smart_paste::{ClipboardData, Options, PastePlan, Thresholds};
use serde_json::json;

// ---------------------------------------------------------------------------
// Plan codes returned by `ezsn_classify` (mirrored in ezstickynotes.h).
// ---------------------------------------------------------------------------

/// Insert verbatim, no transform.
pub const EZSN_PLAN_PASSTHROUGH: c_int = 0;
/// Plain prose paragraph insert.
pub const EZSN_PLAN_PROSE: c_int = 1;
/// Insert as markdown source.
pub const EZSN_PLAN_MARKDOWN: c_int = 2;
/// Insert as markdown source and upgrade `- [ ]` task lists.
pub const EZSN_PLAN_MARKDOWN_TASKS: c_int = 3;
/// Wrap in a fenced code block.
pub const EZSN_PLAN_CODE: c_int = 4;
/// A single whole-URL paste: render as a link line.
pub const EZSN_PLAN_LINK_CARD: c_int = 5;
/// Every line was a file path: render as a link list.
pub const EZSN_PLAN_FILE_PATH_LIST: c_int = 6;
/// Image data (unreachable via the text-only `ezsn_classify`).
pub const EZSN_PLAN_IMAGE: c_int = 7;

// ---------------------------------------------------------------------------
// Keys for `ezsn_get_threshold` (mirrored in ezstickynotes.h).
// ---------------------------------------------------------------------------

pub const EZSN_TH_MIN_CODE_LENGTH: c_int = 0;
pub const EZSN_TH_CODE_MIN_WEAK: c_int = 1;
pub const EZSN_TH_SYMBOL_DENSITY: c_int = 2;
pub const EZSN_TH_PROSE_MAX_SYMBOL_DENSITY: c_int = 3;
pub const EZSN_TH_STOP_WORD: c_int = 4;
pub const EZSN_TH_MD_HIGH_NEEDED: c_int = 5;
pub const EZSN_TH_MD_MEDIUM_NEEDED: c_int = 6;

// ---------------------------------------------------------------------------
// Global state: one Store + one Scheduler behind a mutex, created lazily.
// ---------------------------------------------------------------------------

struct State {
    store: Store,
    scheduler: Scheduler,
}

static OVERRIDE_DIR: Mutex<Option<PathBuf>> = Mutex::new(None);
static STATE: Mutex<Option<State>> = Mutex::new(None);

fn init_state() -> State {
    let dir = OVERRIDE_DIR
        .lock()
        .ok()
        .and_then(|g| g.clone())
        .unwrap_or_else(default_notes_dir);
    let store = Store::open(dir).expect("ezstickynotes-ffi: cannot open notes dir");
    let fired = store.load_fired().fired;
    State {
        store,
        scheduler: Scheduler::new(fired),
    }
}

/// Run `f` with the lazily-initialized global state; `None` if the mutex was
/// poisoned by a panic (treated as "unavailable" by every caller).
fn with_state<T>(f: impl FnOnce(&mut State) -> T) -> Option<T> {
    let mut guard = STATE.lock().ok()?;
    if guard.is_none() {
        *guard = Some(init_state());
    }
    let state = guard.as_mut()?;
    Some(f(state))
}

// ---------------------------------------------------------------------------
// Small helpers
// ---------------------------------------------------------------------------

/// # Safety
/// `p` must be a valid NUL-terminated UTF-8 C string, or NULL.
unsafe fn str_from<'a>(p: *const c_char) -> Option<&'a str> {
    if p.is_null() {
        return None;
    }
    CStr::from_ptr(p).to_str().ok()
}

/// Hand a Rust-owned string to the caller (transfer of ownership; the caller
/// must free it with [`ezsn_string_free`]). Interior NULs yield NULL.
fn owner(s: String) -> *mut c_char {
    match CString::new(s) {
        Ok(cs) => cs.into_raw(),
        Err(_) => std::ptr::null_mut(),
    }
}

fn plan_code(plan: &PastePlan) -> c_int {
    match plan {
        PastePlan::Passthrough => EZSN_PLAN_PASSTHROUGH,
        PastePlan::Prose => EZSN_PLAN_PROSE,
        PastePlan::Markdown { upgrade_tasks: false } => EZSN_PLAN_MARKDOWN,
        PastePlan::Markdown { upgrade_tasks: true } => EZSN_PLAN_MARKDOWN_TASKS,
        PastePlan::Code { .. } => EZSN_PLAN_CODE,
        PastePlan::LinkCard(_) => EZSN_PLAN_LINK_CARD,
        PastePlan::FilePathList(_) => EZSN_PLAN_FILE_PATH_LIST,
        PastePlan::Image { .. } => EZSN_PLAN_IMAGE,
    }
}

/// Only allow ids that are safe to use as a file name when a caller pins an
/// explicit id (ULIDs and simple slugs qualify).
fn is_safe_id(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= 64
        && !id.starts_with('.')
        && id
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
}

// ---------------------------------------------------------------------------
// Exported C ABI
// ---------------------------------------------------------------------------

/// Point the store at a specific notes directory (used by tests and by
/// frontends that want a custom location, e.g. an app-container path).
/// Pass `NULL` to return to the default
/// (`$EZSTICKYNOTES_NOTES_DIR` / `$XDG_DATA_HOME/ezstickynotes/notes`).
/// Resets all cached state; the new store (and its persisted fired-set) is
/// loaded on the next call.
///
/// # Safety
/// `path` must be a valid NUL-terminated UTF-8 C string, or NULL.
#[no_mangle]
pub extern "C" fn ezsn_set_notes_dir(path: *const c_char) {
    let _ = catch_unwind(AssertUnwindSafe(|| unsafe {
        let dir = str_from(path).map(PathBuf::from);
        if let Ok(mut g) = OVERRIDE_DIR.lock() {
            *g = dir;
        }
        if let Ok(mut g) = STATE.lock() {
            *g = None; // re-initialized lazily on next use
        }
    }));
}

/// Returns the notes directory in use.
///
/// Ownership: returns an owned `char*` (UTF-8 path) that the caller must free
/// with [`ezsn_string_free`]; `NULL` only on unrecoverable error.
#[no_mangle]
pub extern "C" fn ezsn_notes_dir() -> *mut c_char {
    catch_unwind(AssertUnwindSafe(|| {
        let dir = with_state(|st| st.store.dir.clone()).unwrap_or_default();
        owner(dir.to_string_lossy().into_owned())
    }))
    .unwrap_or(std::ptr::null_mut())
}

/// List all notes, oldest first, as a JSON array string:
/// `[{"id","title","color","pinned","created","modified","remind":[...]},…]`.
/// Bodies are not included; load one with [`ezsn_load_note`].
///
/// Ownership: returns an owned `char*` that the caller must free with
/// [`ezsn_string_free`]; `NULL` on error.
#[no_mangle]
pub extern "C" fn ezsn_list_notes() -> *mut c_char {
    catch_unwind(AssertUnwindSafe(|| {
        let json = with_state(|st| {
            let arr: Vec<_> = st
                .store
                .load_notes()
                .iter()
                .map(|n| {
                    json!({
                        "id": n.meta.id,
                        "title": n.title(),
                        "color": serde_json::to_value(&n.meta.color).unwrap_or(json!("yellow")),
                        "pinned": n.meta.pinned,
                        "created": n.meta.created,
                        "modified": n.meta.modified,
                        "remind": n.meta.remind,
                    })
                })
                .collect();
            serde_json::to_string(&arr).unwrap_or_else(|_| "[]".to_string())
        });
        match json {
            Some(s) => owner(s),
            None => std::ptr::null_mut(),
        }
    }))
    .unwrap_or(std::ptr::null_mut())
}

/// Load one note (by exact id or unambiguous prefix) as a JSON object:
/// `{"id","title","color","pinned","locked","tags","remind":[...],
///   "created","modified","body"}`.
///
/// Ownership: returns an owned `char*` that the caller must free with
/// [`ezsn_string_free`]; `NULL` if the note does not exist (not an error) or
/// on error.
///
/// # Safety
/// `id` must be a valid NUL-terminated UTF-8 C string, or NULL.
#[no_mangle]
pub extern "C" fn ezsn_load_note(id: *const c_char) -> *mut c_char {
    catch_unwind(AssertUnwindSafe(|| unsafe {
        let id = str_from(id).unwrap_or("").trim().to_string();
        if id.is_empty() {
            return std::ptr::null_mut();
        }
        let json = with_state(|st| {
            st.store.find_note(&id).map(|n| {
                json!({
                    "id": n.meta.id,
                    "title": n.title(),
                    "color": serde_json::to_value(&n.meta.color).unwrap_or(json!("yellow")),
                    "pinned": n.meta.pinned,
                    "locked": n.meta.locked,
                    "tags": n.meta.tags,
                    "remind": n.meta.remind,
                    "created": n.meta.created,
                    "modified": n.meta.modified,
                    "body": n.body,
                })
            })
        });
        // with_state yields Option<Option<Value>> (outer = state available,
        // inner = note found); flatten so a missing note -> NULL pointer.
        let json = match json.flatten() {
            Some(v) => v,
            None => return std::ptr::null_mut(),
        };
        match serde_json::to_string(&json) {
            Ok(s) => owner(s),
            Err(_) => std::ptr::null_mut(),
        }
    }))
    .unwrap_or(std::ptr::null_mut())
}

/// Create or update a note.
///
/// - `id` empty/NULL: create a new note with a fresh ULID.
/// - `id` matching an existing note: update it (id prefixes accepted).
/// - `id` unknown but a safe slug: create a new note with that exact id.
/// - `body`: the full markdown body (replaces the previous body).
/// - `remind_json`: `NULL` or `""` leaves reminders unchanged; otherwise a
///   JSON array of RFC 3339 strings, e.g. `["2026-01-01T09:00:00Z"]`,
///   which *replaces* the reminder list.
///
/// Returns the id actually used (so the caller learns the id of a note it
/// just created).
///
/// Ownership: returns an owned `char*` (UTF-8 id) that the caller must free
/// with [`ezsn_string_free`]; `NULL` on error (bad `remind_json`, unwritable
/// store, …).
///
/// # Safety
/// All pointer arguments must be valid NUL-terminated UTF-8 C strings or NULL.
#[no_mangle]
pub extern "C" fn ezsn_save_note(
    id: *const c_char,
    body: *const c_char,
    remind_json: *const c_char,
) -> *mut c_char {
    catch_unwind(AssertUnwindSafe(|| unsafe {
        let body = str_from(body).unwrap_or("").to_string();
        let id = str_from(id).unwrap_or("").trim().to_string();
        let remind: Option<Vec<String>> = match str_from(remind_json) {
            None | Some("") => None,
            Some(json) => match serde_json::from_str(json) {
                Ok(v) => Some(v),
                Err(_) => return std::ptr::null_mut(), // malformed remind_json
            },
        };

        let result = with_state(|st| -> Result<String, String> {
            if id.is_empty() {
                let mut note = Note::new(PaperColor::Yellow);
                note.body = body;
                if let Some(r) = &remind {
                    note.meta.remind = r.clone();
                }
                st.store.save_note(&mut note).map_err(|e| e.to_string())?;
                Ok(note.meta.id)
            } else if let Some(mut note) = st.store.find_note(&id) {
                note.body = body;
                if let Some(r) = &remind {
                    note.meta.remind = r.clone();
                }
                st.store.save_note(&mut note).map_err(|e| e.to_string())?;
                Ok(note.meta.id)
            } else if is_safe_id(&id) {
                let mut note = Note::new(PaperColor::Yellow);
                note.body = body;
                note.meta.id = id.clone();
                if let Some(r) = &remind {
                    note.meta.remind = r.clone();
                }
                st.store.save_note(&mut note).map_err(|e| e.to_string())?;
                Ok(note.meta.id)
            } else {
                Err(format!("unusable note id: {id}"))
            }
        });

        match result {
            Some(Ok(id)) => owner(id),
            _ => std::ptr::null_mut(),
        }
    }))
    .unwrap_or(std::ptr::null_mut())
}

/// Run one scheduler tick "now": inspect every note for passed frontmatter
/// `remind:` timestamps and overdue open `@due(...)` todos, and return the
/// events to notify as a JSON array:
///
/// ```json
/// [{"key":"<id>:reminder:<at>","kind":"reminder","note_id":"…","title":"…","at":"…"},
///  {"key":"<id>:due:<due>",     "kind":"due",     "note_id":"…","title":"…","text":"…","due":"…"}]
/// ```
///
/// Dedup model: the returned events are marked as fired *in memory* (a second
/// tick never repeats them in this session). **Persistence is the caller's
/// job**: after successfully surfacing an event (e.g. the OS accepted the
/// notification), call [`ezsn_mark_fired`] with its `key` so restarts do not
/// re-notify. Events never persisted re-fire on the next launch.
///
/// Ownership: returns an owned `char*` that the caller must free with
/// [`ezsn_string_free`]; `NULL` on error.
#[no_mangle]
pub extern "C" fn ezsn_scheduler_tick() -> *mut c_char {
    catch_unwind(AssertUnwindSafe(|| {
        let json = with_state(|st| {
            let notes = st.store.load_notes();
            let now = ezstickynotes_core::time::OffsetDateTime::now_utc();
            let events = st.scheduler.tick(&notes, now);
            let arr: Vec<_> = events
                .iter()
                .map(|e| match e {
                    ezstickynotes_core::SchedEvent::NoteReminder { note_id, note_title, at } => {
                        json!({
                            "key": e.key(), "kind": "reminder",
                            "note_id": note_id, "title": note_title, "at": at,
                        })
                    }
                    ezstickynotes_core::SchedEvent::TodoDue { note_id, note_title, text, due } => {
                        json!({
                            "key": e.key(), "kind": "due",
                            "note_id": note_id, "title": note_title, "text": text, "due": due,
                        })
                    }
                })
                .collect();
            serde_json::to_string(&arr).unwrap_or_else(|_| "[]".to_string())
        });
        match json {
            Some(s) => owner(s),
            None => std::ptr::null_mut(),
        }
    }))
    .unwrap_or(std::ptr::null_mut())
}

/// Persist a fired-event dedup key (see [`ezsn_scheduler_tick`]). Call this
/// once the event has actually been surfaced to the user. Also flushes every
/// in-session fired key to disk, so a crash after a delivered notification
/// does not replay it.
///
/// # Safety
/// `key` must be a valid NUL-terminated UTF-8 C string, or NULL (no-op).
#[no_mangle]
pub extern "C" fn ezsn_mark_fired(key: *const c_char) {
    let _ = catch_unwind(AssertUnwindSafe(|| unsafe {
        let key = match str_from(key) {
            Some(k) if !k.trim().is_empty() => k.trim().to_string(),
            _ => return,
        };
        let _ = with_state(|st| {
            let mut keys = st.scheduler.fired_keys();
            if !keys.iter().any(|k| k == &key) {
                keys.push(key.clone());
            }
            // Rebuild the scheduler so the key is suppressed in-memory too.
            st.scheduler = Scheduler::new(keys.iter().cloned());
            let _ = st.store.save_fired(&FiredState { fired: keys });
        });
    }));
}

/// Classify pasted text and return a plan code (`EZSN_PLAN_*` constants).
/// The text-only entry point covers prose, markdown, code, single URLs and
/// file-path lists; richer clipboard flavours (HTML, images, uri-lists) are
/// the frontend's job and map onto these codes on the far side.
///
/// Never panics; unknown/NULL input returns [`EZSN_PLAN_PASSTHROUGH`].
///
/// # Safety
/// `text` must be a valid NUL-terminated UTF-8 C string, or NULL.
#[no_mangle]
pub extern "C" fn ezsn_classify(text: *const c_char) -> c_int {
    catch_unwind(AssertUnwindSafe(|| unsafe {
        match str_from(text) {
            Some(text) => {
                let plan = smart_paste::classify(&ClipboardData::Text(text.to_string()), &Options::default());
                plan_code(&plan)
            }
            None => EZSN_PLAN_PASSTHROUGH,
        }
    }))
    .unwrap_or(EZSN_PLAN_PASSTHROUGH)
}

/// Read one smart-paste tuning knob by key (`EZSN_TH_*` constants), returned
/// as a double (counts are exact integers in double form). Unknown keys
/// return `-1.0`. Values come from `smart_paste::Thresholds::default()` so
/// they can never drift from the classifier.
#[no_mangle]
pub extern "C" fn ezsn_get_threshold(key: c_int) -> c_double {
    catch_unwind(AssertUnwindSafe(|| {
        let t = Thresholds::default();
        match key {
            EZSN_TH_MIN_CODE_LENGTH => t.min_code_length as f64,
            EZSN_TH_CODE_MIN_WEAK => t.code_min_weak as f64,
            EZSN_TH_SYMBOL_DENSITY => t.symbol_density_threshold,
            EZSN_TH_PROSE_MAX_SYMBOL_DENSITY => t.prose_max_symbol_density,
            EZSN_TH_STOP_WORD => t.stop_word_threshold,
            EZSN_TH_MD_HIGH_NEEDED => t.md_high_needed as f64,
            EZSN_TH_MD_MEDIUM_NEEDED => t.md_medium_needed as f64,
            _ => -1.0,
        }
    }))
    .unwrap_or(-1.0)
}

/// Free a `char*` returned by any `ezsn_*` function in this crate.
/// Passing `NULL` is a no-op. This is the ONLY valid way to release those
/// pointers — they are allocated by Rust and may not be freed with `free()`.
#[no_mangle]
pub extern "C" fn ezsn_string_free(s: *mut c_char) {
    if s.is_null() {
        return;
    }
    let _ = catch_unwind(AssertUnwindSafe(|| unsafe {
        drop(CString::from_raw(s));
    }));
}

// ---------------------------------------------------------------------------
// Tests: the ABI functions are exercised through their C signatures and run
// on Linux (and anywhere else Rust tests run). All state is process-global,
// so every test holds a shared lock and installs its own notes directory via
// ezsn_set_notes_dir (which also resets cached state).
// ---------------------------------------------------------------------------

#[cfg(test)]
mod tests {
    use super::*;
    use std::ffi::CString;
    use std::sync::Mutex;

    /// Serializes tests that touch the process-global FFI state.
    static TEST_LOCK: Mutex<()> = Mutex::new(());

    /// Path for a test notes dir. Does NOT touch the filesystem, so a test
    /// can re-point at the same directory later without wiping it.
    fn test_dir(tag: &str) -> CString {
        CString::new(
            std::env::temp_dir()
                .join(format!("ezsn-ffi-test-{tag}-{}", std::process::id()))
                .to_string_lossy()
                .into_owned(),
        )
        .unwrap()
    }

    /// Run `f` with the FFI pointed at a fresh temp notes dir.
    fn with_fresh_dir<T>(tag: &str, f: impl FnOnce() -> T) -> T {
        let _guard = TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let dir = test_dir(tag);
        let _ = std::fs::remove_dir_all(dir.to_str().unwrap());
        ezsn_set_notes_dir(dir.as_ptr());
        let out = f();
        ezsn_set_notes_dir(std::ptr::null()); // back to default
        let _ = std::fs::remove_dir_all(dir.to_str().unwrap());
        out
    }

    fn cstr(s: &str) -> CString {
        CString::new(s).unwrap()
    }

    fn take(ptr: *mut c_char) -> Option<String> {
        if ptr.is_null() {
            return None;
        }
        let s = unsafe { CStr::from_ptr(ptr) }.to_string_lossy().into_owned();
        ezsn_string_free(ptr);
        Some(s)
    }

    #[test]
    fn notes_dir_roundtrip() {
        with_fresh_dir("dir", || {
            let got = take(ezsn_notes_dir()).unwrap();
            assert!(got.contains("ezsn-ffi-test-dir"), "got: {got}");
        });
    }

    #[test]
    fn create_load_list_roundtrip() {
        with_fresh_dir("crud", || {
            // Create with an empty id -> fresh ULID comes back.
            let body = cstr("# Shopping\n- [ ] milk\n");
            let id = take(ezsn_save_note(std::ptr::null(), body.as_ptr(), std::ptr::null()))
                .expect("save should return the new id");
            assert!(!id.is_empty());

            // Load it back: body round-trips.
            let cid = cstr(&id);
            let loaded = take(ezsn_load_note(cid.as_ptr())).expect("note should load");
            let v: serde_json::Value = serde_json::from_str(&loaded).unwrap();
            assert_eq!(v["body"], "# Shopping\n- [ ] milk\n");
            assert_eq!(v["title"], "Shopping");

            // And it shows up in the listing.
            let list = take(ezsn_list_notes()).unwrap();
            let arr: serde_json::Value = serde_json::from_str(&list).unwrap();
            assert_eq!(arr.as_array().unwrap().len(), 1);
            assert_eq!(arr[0]["id"], id.as_str());
        });
    }

    #[test]
    fn save_existing_updates_body_and_reminders() {
        with_fresh_dir("update", || {
            let body = cstr("first");
            let id = take(ezsn_save_note(std::ptr::null(), body.as_ptr(), std::ptr::null())).unwrap();

            // Update by id prefix, and replace the reminder list.
            let body2 = cstr("second\n- [ ] call dentist @due(2020-01-01)\n");
            let remind = cstr(r#"["2030-01-01T09:00:00Z", "2030-06-01T09:00:00Z"]"#);
            let cid = cstr(&id[..8]);
            let same = take(ezsn_save_note(cid.as_ptr(), body2.as_ptr(), remind.as_ptr())).unwrap();
            assert_eq!(same, id);

            let loaded = take(ezsn_load_note(cstr(&id).as_ptr())).unwrap();
            let v: serde_json::Value = serde_json::from_str(&loaded).unwrap();
            assert_eq!(v["body"], "second\n- [ ] call dentist @due(2020-01-01)\n");
            assert_eq!(v["remind"].as_array().unwrap().len(), 2);

            // Empty remind_json leaves reminders untouched.
            let remind2 = cstr("");
            let _ = ezsn_save_note(cstr(&id).as_ptr(), body2.as_ptr(), remind2.as_ptr());
            let loaded = take(ezsn_load_note(cstr(&id).as_ptr())).unwrap();
            let v: serde_json::Value = serde_json::from_str(&loaded).unwrap();
            assert_eq!(v["remind"].as_array().unwrap().len(), 2);
        });
    }

    #[test]
    fn malformed_remind_json_is_an_error() {
        with_fresh_dir("badremind", || {
            let body = cstr("x");
            let bad = cstr("not json");
            assert!(ezsn_save_note(std::ptr::null(), body.as_ptr(), bad.as_ptr()).is_null());
            // Nothing was created.
            let list = take(ezsn_list_notes()).unwrap();
            assert_eq!(serde_json::from_str::<serde_json::Value>(&list).unwrap().as_array().unwrap().len(), 0);
        });
    }

    #[test]
    fn tick_fires_then_mark_fired_persists_across_reset() {
        with_fresh_dir("tick", || {
            // A note with a long-past reminder and an overdue open todo.
            let body = cstr("# GP appointment\n- [ ] pay rent @due(2020-01-01)\n");
            let remind = cstr(r#"["2020-01-01T09:00:00Z"]"#);
            let id = take(ezsn_save_note(
                cstr("testtick01").as_ptr(),
                body.as_ptr(),
                remind.as_ptr(),
            ))
            .unwrap();

            // First tick: two events (reminder + overdue todo).
            let first = take(ezsn_scheduler_tick()).unwrap();
            let arr = serde_json::from_str::<serde_json::Value>(&first)
                .unwrap()
                .as_array()
                .unwrap()
                .clone();
            assert_eq!(arr.len(), 2, "first tick: {first}");
            let kinds: Vec<&str> = arr.iter().map(|e| e["kind"].as_str().unwrap()).collect();
            assert!(kinds.contains(&"reminder") && kinds.contains(&"due"));

            // Second tick in the same session: deduped in memory.
            let second = take(ezsn_scheduler_tick()).unwrap();
            assert_eq!(serde_json::from_str::<serde_json::Value>(&second).unwrap().as_array().unwrap().len(), 0);

            // Persist the keys, then hard-reset the FFI state from disk.
            for e in &arr {
                let key = cstr(e["key"].as_str().unwrap());
                ezsn_mark_fired(key.as_ptr());
            }
            ezsn_set_notes_dir(std::ptr::null()); // forget state...

            let dir = test_dir("tick"); // ...and re-point at the SAME dir
            ezsn_set_notes_dir(dir.as_ptr());
            let third = take(ezsn_scheduler_tick()).unwrap();
            assert_eq!(
                serde_json::from_str::<serde_json::Value>(&third)
                    .unwrap()
                    .as_array()
                    .unwrap()
                    .len(),
                0,
                "marked events must not re-fire after restart: {third}"
            );
            assert_eq!(id, "testtick01");
        });
    }

    #[test]
    fn unmarked_events_refire_after_restart() {
        with_fresh_dir("refire", || {
            let body = cstr("reminder body\n");
            let remind = cstr(r#"["2020-01-01T09:00:00Z"]"#);
            ezsn_save_note(cstr("refire01").as_ptr(), body.as_ptr(), remind.as_ptr());

            let first = take(ezsn_scheduler_tick()).unwrap();
            assert_eq!(
                serde_json::from_str::<serde_json::Value>(&first).unwrap().as_array().unwrap().len(),
                1
            );
            // NO mark_fired: reset and expect the event again.
            let dir = test_dir("refire");
            ezsn_set_notes_dir(dir.as_ptr());
            let second = take(ezsn_scheduler_tick()).unwrap();
            assert_eq!(
                serde_json::from_str::<serde_json::Value>(&second).unwrap().as_array().unwrap().len(),
                1,
                "undelivered events must re-fire on next launch"
            );
        });
    }

    #[test]
    fn classify_plan_codes() {
        with_fresh_dir("classify", || {
            let classify = |s: &str| {
                let c = cstr(s);
                ezsn_classify(c.as_ptr())
            };
            // Single URL -> link card.
            assert_eq!(classify("https://example.com/docs/page"), EZSN_PLAN_LINK_CARD);
            // Markdown heading + task list -> markdown with task upgrade.
            assert_eq!(classify("# Title\n\n- [ ] buy milk\n\n- [x] done\n"), EZSN_PLAN_MARKDOWN_TASKS);
            // Code-ish text -> code block.
            let code = "function add(a, b) {\n  return a + b;\n}\nconst sum = add(1, 2);\nconsole.log(sum);";
            assert_eq!(classify(code), EZSN_PLAN_CODE);
            // Plain prose stays prose.
            assert_eq!(
                classify("This is a perfectly ordinary English sentence about meeting notes and groceries."),
                EZSN_PLAN_PROSE
            );
            // Short text is never code.
            assert_eq!(classify("hi"), EZSN_PLAN_PROSE);
            // NULL input is safe.
            assert_eq!(ezsn_classify(std::ptr::null()), EZSN_PLAN_PASSTHROUGH);
        });
    }

    #[test]
    fn thresholds_match_smart_paste_defaults() {
        let t = Thresholds::default();
        assert_eq!(ezsn_get_threshold(EZSN_TH_MIN_CODE_LENGTH), t.min_code_length as f64);
        assert_eq!(ezsn_get_threshold(EZSN_TH_CODE_MIN_WEAK), t.code_min_weak as f64);
        assert_eq!(ezsn_get_threshold(EZSN_TH_SYMBOL_DENSITY), t.symbol_density_threshold);
        assert_eq!(ezsn_get_threshold(EZSN_TH_PROSE_MAX_SYMBOL_DENSITY), t.prose_max_symbol_density);
        assert_eq!(ezsn_get_threshold(EZSN_TH_STOP_WORD), t.stop_word_threshold);
        assert_eq!(ezsn_get_threshold(EZSN_TH_MD_HIGH_NEEDED), t.md_high_needed as f64);
        assert_eq!(ezsn_get_threshold(EZSN_TH_MD_MEDIUM_NEEDED), t.md_medium_needed as f64);
    }

    #[test]
    fn string_free_is_null_safe() {
        ezsn_string_free(std::ptr::null_mut());
        let p = ezsn_notes_dir();
        assert!(!p.is_null());
        ezsn_string_free(p);
    }

    #[test]
    fn load_note_missing_returns_null() {
        with_fresh_dir("missing", || {
            let id = cstr("zzzznope");
            assert!(ezsn_load_note(id.as_ptr()).is_null());
            assert!(ezsn_load_note(std::ptr::null()).is_null());
        });
    }
}
