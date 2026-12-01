//! smart-paste: classifies clipboard content and decides how it is inserted.
//!
//! Pure Rust, no GUI dependencies: `classify` is a pure function over
//! [`ClipboardData`], so the GTK frontend (and any future Windows frontend)
//! only performs the I/O the returned [`PastePlan`] describes.
//!
//! Behavioural spec: a paste is either passed through untouched (own copies,
//! forced plain) or transformed into one of: markdown, a fenced code block,
//! a single link card, a file-path list, or an image reference. Plain prose
//! stays prose — meeting notes, grocery lists and homework must never become
//! code blocks, which is why classification is two-sided: code signals must
//! win *and* prose gates / carve-outs must not veto.

pub mod text;

use std::path::PathBuf;

/// Content as observed on the clipboard, before any decision.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ClipboardData {
    /// Our own clipboard content (marker format present): never re-formatted.
    OwnCopy { text: String },
    /// `text/markdown` was offered explicitly.
    Markdown(String),
    /// `text/html` was offered; `plain` is the text/plain fallback (may be empty).
    Html { html: String, plain: String },
    /// Plain text only.
    Text(String),
    /// Bitmap image data (`image/png` etc.).
    Image(ImageBytes),
    /// A `text/uri-list`.
    Urls(Vec<String>),
}

/// Raw image bytes plus the MIME type they were advertised as.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ImageBytes {
    pub mime: String,
    pub bytes: Vec<u8>,
}

/// What the editor should do with the paste.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PastePlan {
    /// Insert verbatim, no transform.
    Passthrough,
    /// Insert the markdown source; optionally normalise task lists.
    Markdown { upgrade_tasks: bool },
    /// Wrap in a fenced code block, with a best-effort language tag.
    Code { lang: Option<&'static str> },
    /// Plain paragraph insert.
    Prose,
    /// A single whole-URL paste becomes a link line.
    LinkCard(String),
    /// Every line was a file path: insert as a link list.
    FilePathList(Vec<String>),
    /// Image data: the executor copies/re-encodes to `assets/` and fills in
    /// the reference path; `classify` returns an empty path as a placeholder.
    Image { ref_path: PathBuf },
}

/// Behaviour knobs. The defaults are initial guesses to be tuned against the
/// test corpus, not constants recovered from any other product.
#[derive(Debug, Clone, PartialEq)]
pub struct Thresholds {
    /// Pastes shorter than this are never classified as code.
    pub min_code_length: usize,
    /// Weak code signals needed to classify as code without a strong signal.
    pub code_min_weak: u32,
    /// Symbol chars / non-whitespace chars at or above which a text scores a
    /// weak "code" signal.
    pub symbol_density_threshold: f64,
    /// Below this density (together with stop words) text is considered
    /// natural language and code classification is vetoed.
    pub prose_max_symbol_density: f64,
    /// Stop-word tokens / total tokens at or above which text reads as prose.
    pub stop_word_threshold: f64,
    /// High-confidence markdown patterns needed to classify as markdown.
    pub md_high_needed: u32,
    /// Medium markdown patterns needed when no high-confidence pattern is present.
    pub md_medium_needed: u32,
}

impl Default for Thresholds {
    fn default() -> Self {
        Thresholds {
            min_code_length: 20,
            code_min_weak: 2,
            symbol_density_threshold: 0.30,
            prose_max_symbol_density: 0.20,
            stop_word_threshold: 0.06,
            md_high_needed: 1,
            md_medium_needed: 2,
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct Options {
    pub auto_detect_code: bool,
    pub thresholds: Thresholds,
}

impl Default for Options {
    fn default() -> Self {
        Options {
            auto_detect_code: true,
            thresholds: Thresholds::default(),
        }
    }
}

/// Decide what to do with clipboard content. Pure: no I/O, no clock, no RNG.
pub fn classify(data: &ClipboardData, opts: &Options) -> PastePlan {
    match data {
        ClipboardData::OwnCopy { .. } => PastePlan::Passthrough,
        ClipboardData::Markdown(s) => PastePlan::Markdown {
            upgrade_tasks: text::has_task_list(s),
        },
        ClipboardData::Html { html, plain } => {
            // The editor is markdown source: strip markup and classify the
            // text that survives. Never attempt rich-HTML import.
            let text = if plain.is_empty() {
                text::strip_html_tags(html)
            } else {
                plain.clone()
            };
            classify_text(&text, opts)
        }
        ClipboardData::Text(s) => classify_text(s, opts),
        ClipboardData::Image(_) => PastePlan::Image {
            ref_path: PathBuf::new(),
        },
        ClipboardData::Urls(urls) => classify_urls(urls),
    }
}

fn classify_urls(urls: &[String]) -> PastePlan {
    let http: Vec<&String> = urls
        .iter()
        .filter(|u| text::is_web_url(u))
        .collect();
    if urls.len() == 1 && http.len() == 1 {
        return PastePlan::LinkCard(urls[0].clone());
    }
    let local: Vec<String> = urls
        .iter()
        .filter_map(|u| text::file_url_to_path(u))
        .collect();
    if !local.is_empty() && local.len() == urls.len() {
        return PastePlan::FilePathList(local);
    }
    PastePlan::Passthrough
}

fn classify_text(s: &str, opts: &Options) -> PastePlan {
    text::classify_text(s, opts)
}
