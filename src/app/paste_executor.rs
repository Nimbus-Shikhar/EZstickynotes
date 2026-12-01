//! paste_executor: applies a `smart_paste::PastePlan` to the editor's
//! `gtk::TextView` (M4).
//!
//! Bridge only: every DECISION lives in the GUI-free `smart-paste` crate
//! (`classify`) or in the pure helpers below; this module performs exactly the
//! I/O the chosen plan describes - buffer edits on the editor `TextView` and,
//! for image pastes, a WebP store under the notes' `assets/` dir. The app
//! editor is a plain `gtk::TextView` (NOT sourceview - see
//! `render::NoteView::edit` / `wire_edit_keys`), so all edits go through
//! `gtk::TextBuffer` with `begin_user_action`/`end_user_action` grouping, the
//! same undo discipline as the markdown formatting helpers in `render.rs`.
//!
//! GUI-free split: everything except `execute` / `execute_clipboard` /
//! `force_plain` / `undo_last` is pure Rust (no gtk, no glib in the signature),
//! so the decision logic is unit-testable without a display.
//!
//! Requires `smart-paste = { path = "crates/smart-paste" }` in `[dependencies]`
//! (plus the `webp` feature on `image`); see the M4 integration notes.

use std::cell::RefCell;
use std::path::{Path, PathBuf};

use gtk::prelude::TextViewExt as _;
use gtk::prelude::TextBufferExt as _; // .buffer() on gtk::TextView
use image::ImageEncoder as _; // .write_image() on image::codecs::webp::WebPEncoder

use smart_paste::{ClipboardData, ImageBytes, Options, PastePlan};

// -- Constants ---------------------------------------------------------------

/// Longest image edge (px) that may be copied into `assets/`. A clipboard
/// image whose larger side exceeds this is NEVER stored at full size - the
/// paste degrades to a link/placeholder instead (`ImageStoreDecision::LinkOnly`).
pub const MAX_EDGE: u32 = 4096;

/// WebP encoder quality target (0-100). NOTE: `image` 0.25's WebP encoder is
/// lossless-only (`WebPEncoder::new_lossless`); the constant is the policy knob
/// for the day a lossy encoder is swapped in - see `encode_webp`.
pub const WEBP_QUALITY: u8 = 85;

// -- Pure helpers (no GTK; unit-tested below) ---------------------------------

/// The longest-image-edge policy: `Store` copies (and re-encodes) the bitmap
/// into `assets/`; `LinkOnly` refuses to copy a full-size bitmap past the cap.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ImageStoreDecision {
    /// Within `MAX_EDGE` on both axes: store the bitmap.
    Store,
    /// Over `MAX_EDGE` on either axis: never copy full-size; link instead.
    LinkOnly,
}

/// PURE: decide whether a pasted image of `width` x `height` may be copied
/// into `assets/` or must be linked instead of copied (`MAX_EDGE` cap).
pub fn image_store_decision(width: u32, height: u32) -> ImageStoreDecision {
    if width.max(height) > MAX_EDGE {
        ImageStoreDecision::LinkOnly
    } else {
        ImageStoreDecision::Store
    }
}

/// PURE: the stored file name for a pasted image: `paste_<uuid>.webp`.
/// Deterministic in `uuid` - the randomness lives entirely in `new_uuid`, so
/// the same id always names the same file.
pub fn webp_filename(uuid: &str) -> String {
    format!("paste_{uuid}.webp")
}

/// PURE: the markdown-relative path a stored image is referenced by. The
/// renderer resolves image references against the notes dir (`base_dir`), the
/// same convention as `attachments/<id>/...`, so `assets/...` next to the
/// notes directory is exactly what the inserted `![](...)` must contain.
pub fn assets_rel_path(uuid: &str) -> String {
    format!("assets/{}", webp_filename(uuid))
}

/// Generate a random UUID v4 (lowercase, hyphenated). Reads `/dev/urandom`;
/// falls back to a time/pid/ASLR-seeded splitmix64 when it cannot be read.
/// No `uuid` crate dependency (the app crate does not carry one).
pub fn new_uuid() -> String {
    use std::io::Read;
    let mut bytes = [0u8; 16];
    let ok = std::fs::File::open("/dev/urandom")
        .and_then(|mut f| f.read_exact(&mut bytes))
        .is_ok();
    if !ok {
        bytes = fallback_bytes();
    }
    // Set the version-4 and variant bits (RFC 4122 section 4.4).
    bytes[6] = (bytes[6] & 0x0f) | 0x40;
    bytes[8] = (bytes[8] & 0x3f) | 0x80;
    format_uuid(bytes)
}

/// PURE: `8-4-4-4-12` lowercase-hex rendering of 16 UUID bytes.
fn format_uuid(b: [u8; 16]) -> String {
    let hex = |s: &[u8]| s.iter().map(|b| format!("{b:02x}")).collect::<String>();
    format!(
        "{}-{}-{}-{}-{}",
        hex(&b[0..4]),
        hex(&b[4..6]),
        hex(&b[6..8]),
        hex(&b[8..10]),
        hex(&b[10..16])
    )
}

/// Fallback entropy for `new_uuid` when `/dev/urandom` is unreadable: time,
/// pid and an ASLR-affected stack address through splitmix64. Not
/// cryptographically strong, but only a file-name salt.
fn fallback_bytes() -> [u8; 16] {
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_nanos() as u64)
        .unwrap_or(0);
    let pid = std::process::id() as u64;
    let stack = &nanos as *const u64 as u64;
    let mut state = nanos ^ pid.rotate_left(32) ^ stack.rotate_left(17);
    let mut out = [0u8; 16];
    for chunk in out.chunks_exact_mut(8) {
        state = state.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut z = state;
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        z ^= z >> 31;
        chunk.copy_from_slice(&z.to_le_bytes());
    }
    out
}

/// Length of the longest run of backticks in `s` (drives fence sizing).
fn longest_backtick_run(s: &str) -> usize {
    let mut max = 0;
    let mut cur = 0;
    for c in s.chars() {
        if c == '`' {
            cur += 1;
            max = max.max(cur);
        } else {
            cur = 0;
        }
    }
    max
}

/// PURE: wrap `code` in a fenced code block. The fence is always at least
/// three backticks and grows one past the longest backtick run inside the
/// body, so content that itself contains fences stays parseable markdown.
pub fn fenced_code_block(lang: Option<&str>, code: &str) -> String {
    let fence = "`".repeat((longest_backtick_run(code) + 1).max(3));
    // The body always starts on the line after the info string and the closing
    // fence always starts on its own line.
    let body = match code {
        "" => String::from("\n"),
        c if c.ends_with('\n') => format!("\n{c}"),
        c => format!("\n{c}\n"),
    };
    format!("{fence}{}{body}{fence}\n", lang.unwrap_or(""))
}

/// PURE: render a file-path list as a markdown link list, one `[name](path)`
/// per line, labelling each link with its file name.
pub fn markdown_link_list(paths: &[String]) -> String {
    paths
        .iter()
        .map(|p| {
            let name = std::path::Path::new(p)
                .file_name()
                .and_then(|n| n.to_str())
                .unwrap_or(p.as_str());
            format!("[{name}]({p})")
        })
        .collect::<Vec<_>>()
        .join("\n")
}

/// PURE: a single URL as a markdown autolink line (`<url>`).
pub fn autolink(url: &str) -> String {
    format!("<{url}>")
}

/// PURE: the markdown image reference for a stored asset path.
pub fn image_markdown(rel_path: &str) -> String {
    format!("![]({rel_path})")
}

/// PURE: normalise `* [ ]` / `+ [x]` task bullets to the canonical `- [ ]` /
/// `- [x]` form (the renderer's task parser expects `-`), preserving
/// indentation, checkbox state and the rest of the line.
pub fn upgrade_task_checkboxes(md: &str) -> String {
    md.lines()
        .map(|line| {
            let trimmed = line.trim_start();
            let indent = &line[..line.len() - trimmed.len()];
            for bullet in ["* ", "+ "] {
                if let Some(rest) = trimmed.strip_prefix(bullet) {
                    if let Some(task) = task_marker(rest) {
                        return format!("{indent}- {task}");
                    }
                }
            }
            line.to_string()
        })
        .collect::<Vec<_>>()
        .join("\n")
}

/// The `[ ]` / `[x]` / `[X]` checkbox marker at the start of `rest`, normalised
/// to lowercase, with the remainder of the line attached.
fn task_marker(rest: &str) -> Option<String> {
    let (mark, rest) = if let Some(r) = rest.strip_prefix("[ ]") {
        ("[ ]", r)
    } else if let Some(r) = rest.strip_prefix("[x]") {
        ("[x]", r)
    } else if let Some(r) = rest.strip_prefix("[X]") {
        ("[x]", r)
    } else {
        return None;
    };
    // A checkbox must be followed by a space or end-of-line (`[x]y` is not one).
    if !rest.is_empty() && !rest.starts_with(' ') {
        return None;
    }
    let rest = rest.strip_prefix(' ').unwrap_or(rest);
    Some(format!("{mark} {rest}").trim_end().to_string())
}

// -- The executor -------------------------------------------------------------

/// One undo checkpoint: the editor buffer's full text as it was immediately
/// before a paste transform was applied, plus the caret offset to restore.
/// Plain data (no GTK types) so the stack itself stays GUI-free.
struct UndoCheckpoint {
    text: String,
    cursor: i32,
}

/// Applies smart-paste plans to the editor `TextView`. One per note is fine;
/// the only state is the pre-paste undo stack (see `push_undo_checkpoint`).
pub struct PasteExecutor {
    /// Where pasted images are stored: `assets/` NEXT TO the notes, i.e.
    /// `<notes_dir>/assets` - the directory the inserted `assets/...` reference
    /// resolves against (the renderer's `base_dir` is the notes dir).
    pub assets_dir: PathBuf,
    /// Pre-paste buffer snapshots, one per applied transform (LIFO).
    undo: RefCell<Vec<UndoCheckpoint>>,
}

impl PasteExecutor {
    /// Build an executor storing images under `<notes_dir>/assets`.
    pub fn new(notes_dir: &Path) -> Self {
        Self {
            assets_dir: notes_dir.join("assets"),
            undo: RefCell::new(Vec::new()),
        }
    }

    /// THE Ctrl+V entry: classify the clipboard data the shortcut hook read,
    /// then apply the resulting plan. Classification is fresh every call (the
    /// `smart-paste` defaults; no persisted options yet).
    pub fn execute_clipboard(&self, data: &ClipboardData, view: &gtk::TextView) {
        let plan = smart_paste::classify(data, &Options::default());
        self.execute(&plan, data, view);
    }

    /// Apply `plan` to the editor. `source` is the clipboard data the plan was
    /// classified FROM and must travel with it: `PastePlan` carries no text
    /// payload for `Passthrough`/`Markdown`/`Code`/`Prose` (and an empty
    /// `ref_path` placeholder for `Image`), so the source text/bytes are the
    /// only place the payload lives.
    pub fn execute(&self, plan: &PastePlan, source: &ClipboardData, view: &gtk::TextView) {
        // Undo checkpoint BEFORE any transform: snapshot the pre-paste buffer
        // text (Passthrough inserts verbatim, exactly like the native paste,
        // so it needs no checkpoint of its own).
        if !matches!(plan, PastePlan::Passthrough) {
            self.push_undo_checkpoint(view);
        }
        match plan {
            PastePlan::Passthrough | PastePlan::Prose => {
                Self::insert_at_cursor(view, &text_of(source));
            }
            PastePlan::Markdown { upgrade_tasks } => {
                let text = text_of(source);
                let text = if *upgrade_tasks {
                    upgrade_task_checkboxes(&text)
                } else {
                    text
                };
                Self::insert_at_cursor(view, &text);
            }
            PastePlan::Code { lang } => {
                let block = fenced_code_block(*lang, &text_of(source));
                Self::insert_at_cursor(view, &block);
            }
            PastePlan::LinkCard(url) => {
                Self::insert_at_cursor(view, &autolink(url));
            }
            PastePlan::FilePathList(paths) => {
                Self::insert_at_cursor(view, &markdown_link_list(paths));
            }
            PastePlan::Image { ref_path } => {
                if !ref_path.as_os_str().is_empty() {
                    // The plan already names a stored asset: reference it.
                    Self::insert_at_cursor(view, &image_markdown(&ref_path.to_string_lossy()));
                } else if let ClipboardData::Image(img) = source {
                    self.insert_image(img, view);
                } else {
                    eprintln!("[ezstickynotes] paste: Image plan without image data");
                }
            }
        }
    }

    /// THE Ctrl+Shift+V entry: paste `text` verbatim, bypassing classification
    /// entirely (no markdown/code/link transforms, no image store).
    pub fn force_plain(&self, view: &gtk::TextView, text: &str) {
        self.push_undo_checkpoint(view);
        Self::insert_at_cursor(view, text);
    }

    /// Undo the most recent paste transform: restore the buffer text captured
    /// by the last checkpoint and put the caret back. Returns `false` when the
    /// stack is empty (nothing to undo - the caller keeps GTK's native undo).
    pub fn undo_last(&self, view: &gtk::TextView) -> bool {
        let Some(cp) = self.undo.borrow_mut().pop() else {
            return false;
        };
        let buffer = view.buffer();
        buffer.begin_user_action();
        let mut start = buffer.start_iter();
        let mut end = buffer.end_iter();
        buffer.delete(&mut start, &mut end);
        let mut at = buffer.start_iter();
        buffer.insert(&mut at, &cp.text);
        let cursor = buffer.iter_at_offset(cp.cursor.min(buffer.char_count()));
        buffer.place_cursor(&cursor);
        buffer.end_user_action();
        true
    }

    /// Decode, cap-check, re-encode and store a pasted bitmap, then insert the
    /// markdown reference. Over `MAX_EDGE` nothing is copied - a placeholder
    /// comment carrying the original dimensions is inserted instead, so the
    /// paste is never silently dropped and never stores a full-size bitmap.
    fn insert_image(&self, img: &ImageBytes, view: &gtk::TextView) {
        match self.store_image(img) {
            Ok(ImageOutcome::Stored(rel)) => {
                Self::insert_at_cursor(view, &image_markdown(&rel));
            }
            Ok(ImageOutcome::OverCap(w, h)) => {
                eprintln!(
                    "[ezstickynotes] paste: image {w}x{h} over the {MAX_EDGE}px cap; linked, not copied"
                );
                let note = format!(
                    "<!-- clipboard image {w}x{h}: over the {MAX_EDGE}px cap, not copied -->\n"
                );
                Self::insert_at_cursor(view, &note);
            }
            Err(e) => eprintln!("[ezstickynotes] paste: image store failed: {e}"),
        }
    }

    /// Decode `img`, apply the `MAX_EDGE` decision, re-encode as WebP
    /// (`WEBP_QUALITY` policy; lossless with `image` 0.25 - see `encode_webp`)
    /// and write `assets/paste_<uuid>.webp` atomically (tmp file + rename, the
    /// `ezstickynotes-core` store convention: a crash never leaves a half
    /// image behind). Returns the markdown-relative path on success.
    fn store_image(&self, img: &ImageBytes) -> Result<ImageOutcome, String> {
        let decoded = image::load_from_memory(&img.bytes).map_err(|e| e.to_string())?;
        let (w, h) = (decoded.width(), decoded.height());
        if image_store_decision(w, h) == ImageStoreDecision::LinkOnly {
            return Ok(ImageOutcome::OverCap(w, h));
        }
        let rgba = decoded.to_rgba8();
        let encoded = encode_webp(rgba.as_raw(), w, h)?;
        let uuid = new_uuid();
        let rel = assets_rel_path(&uuid);
        let path = self.assets_dir.join(webp_filename(&uuid));
        std::fs::create_dir_all(&self.assets_dir).map_err(|e| e.to_string())?;
        let tmp = self.assets_dir.join(format!("{}.tmp", webp_filename(&uuid)));
        std::fs::write(&tmp, &encoded).map_err(|e| e.to_string())?;
        std::fs::rename(&tmp, &path).map_err(|e| e.to_string())?;
        Ok(ImageOutcome::Stored(rel))
    }

    /// Snapshot the editor buffer's full text + caret as an undo checkpoint.
    fn push_undo_checkpoint(&self, view: &gtk::TextView) {
        let buffer = view.buffer();
        let (start, end) = (buffer.start_iter(), buffer.end_iter());
        let text = buffer.text(&start, &end, true).to_string();
        let cursor = buffer.cursor_position();
        self.undo.borrow_mut().push(UndoCheckpoint { text, cursor });
    }

    /// Insert `text` at the cursor as ONE undo step (GTK-native undo also sees
    /// it as a single action, matching `wrap_with_marker` in `render.rs`).
    fn insert_at_cursor(view: &gtk::TextView, text: &str) {
        let buffer = view.buffer();
        buffer.begin_user_action();
        buffer.insert_at_cursor(text);
        buffer.end_user_action();
    }
}

/// What `store_image` decided for one pasted image.
enum ImageOutcome {
    /// Stored under `assets/`; carries the markdown-relative path.
    Stored(String),
    /// Over `MAX_EDGE`: nothing written; carries the original dimensions.
    OverCap(u32, u32),
}

/// Encode raw RGBA8 pixels as WebP. `image` 0.25's WebP encoder is
/// lossless-only, so `WEBP_QUALITY` cannot be applied yet; the encoder choice
/// is centralised here so a lossy encoder (honouring the quality knob) is a
/// one-line swap.
fn encode_webp(rgba: &[u8], width: u32, height: u32) -> Result<Vec<u8>, String> {
    let mut cursor = std::io::Cursor::new(Vec::new());
    let encoder = image::codecs::webp::WebPEncoder::new_lossless(&mut cursor);
    encoder
        .write_image(rgba, width, height, image::ExtendedColorType::Rgba8)
        .map_err(|e| e.to_string())?;
    Ok(cursor.into_inner())
}

/// The text a `ClipboardData` carries, for verbatim insertion. HTML falls back
/// to tag-stripping when no `text/plain` alternate was offered (the editor is
/// markdown source - never rich-HTML import; same rule as `classify`).
fn text_of(data: &ClipboardData) -> String {
    match data {
        ClipboardData::OwnCopy { text } => text.clone(),
        ClipboardData::Markdown(s) => s.clone(),
        ClipboardData::Html { html, plain } => {
            if plain.is_empty() {
                smart_paste::text::strip_html_tags(html)
            } else {
                plain.clone()
            }
        }
        ClipboardData::Text(s) => s.clone(),
        ClipboardData::Image(_) => String::new(),
        ClipboardData::Urls(urls) => urls.join("\n"),
    }
}

// -- Tests (GUI-free parts only) ----------------------------------------------

#[cfg(test)]
mod tests {
    use super::*;

    // -- fenced-code wrapping -------------------------------------------------

    #[test]
    fn fenced_code_block_uses_language_tag() {
        assert_eq!(
            fenced_code_block(Some("rust"), "fn main() {}"),
            "```rust\nfn main() {}\n```\n"
        );
    }

    #[test]
    fn fenced_code_block_defaults_to_bare_fence() {
        assert_eq!(fenced_code_block(None, "x\n"), "```\nx\n```\n");
        // No trailing newline in the source: one is added before the closing fence.
        assert_eq!(fenced_code_block(None, "x"), "```\nx\n```\n");
        // Empty code still produces a well-formed (empty) block.
        assert_eq!(fenced_code_block(None, ""), "```\n```\n");
    }

    #[test]
    fn fenced_code_block_grows_fence_when_body_contains_backticks() {
        // A ``` fence inside the body would close a ``` block early: the fence
        // grows one past the longest run in the body.
        assert_eq!(
            fenced_code_block(Some("md"), "a\n```\nb\n"),
            "````md\na\n```\nb\n````\n"
        );
        // A `` (two-backtick) run inside the body only pushes the fence to 3.
        assert_eq!(fenced_code_block(None, "a `` b"), "```\na `` b\n```\n");
    }

    // -- webp naming determinism ----------------------------------------------

    #[test]
    fn webp_filename_is_deterministic_and_shaped() {
        let uuid = "01934f5a-1234-7abc-89de-f0123456789a";
        assert_eq!(
            webp_filename(uuid),
            "paste_01934f5a-1234-7abc-89de-f0123456789a.webp"
        );
        // Same uuid in, same filename out - the naming adds no randomness.
        assert_eq!(webp_filename(uuid), webp_filename(uuid));
        // The inserted reference resolves under assets/ next to the notes dir.
        assert_eq!(
            assets_rel_path(uuid),
            "assets/paste_01934f5a-1234-7abc-89de-f0123456789a.webp"
        );
    }

    #[test]
    fn generated_uuids_are_v4_and_unique() {
        let a = new_uuid();
        let b = new_uuid();
        assert_eq!(a.len(), 36);
        assert_eq!(a.chars().filter(|c| *c == '-').count(), 4, "{a} is not hyphenated");
        assert_eq!(a.as_bytes()[14], b'4', "version nibble must be 4: {a}");
        let variant = a.as_bytes()[19];
        assert!((b'8'..=b'b').contains(&variant), "variant bits must be 10xx: {a}");
        assert_ne!(a, b, "two generated uuids must differ");
    }

    // -- MAX_EDGE capping decision --------------------------------------------

    #[test]
    fn images_at_or_under_max_edge_are_stored() {
        assert_eq!(image_store_decision(1920, 1080), ImageStoreDecision::Store);
        // Exactly at the cap on BOTH axes is still within it (strictly-greater test).
        assert_eq!(image_store_decision(MAX_EDGE, MAX_EDGE), ImageStoreDecision::Store);
    }

    #[test]
    fn images_over_max_edge_on_either_axis_are_linked_not_stored() {
        assert_eq!(image_store_decision(MAX_EDGE + 1, 10), ImageStoreDecision::LinkOnly);
        assert_eq!(image_store_decision(10, MAX_EDGE + 1), ImageStoreDecision::LinkOnly);
        assert_eq!(image_store_decision(8192, 8192), ImageStoreDecision::LinkOnly);
    }

    // -- supporting pure helpers ----------------------------------------------

    #[test]
    fn file_path_list_becomes_markdown_links() {
        assert_eq!(
            markdown_link_list(&["/a/b/report.pdf".to_string(), "/c.md".to_string()]),
            "[report.pdf](/a/b/report.pdf)\n[c.md](/c.md)"
        );
    }

    #[test]
    fn task_upgrade_normalises_star_and_plus_bullets() {
        assert_eq!(
            upgrade_task_checkboxes("* [ ] milk\n+ [X] done\n- [ ] keep\nplain"),
            "- [ ] milk\n- [x] done\n- [ ] keep\nplain"
        );
        // Not a task line: untouched (`[x]y` has no space after the bracket).
        assert_eq!(upgrade_task_checkboxes("* [x]y"), "* [x]y");
    }
}
