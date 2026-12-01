//! Text classification: the two-sided "code signals vs prose gates" design.
//!
//! Decision order for plain text (first match wins):
//! 1. shorter than `min_code_length` → prose
//! 2. a single whole URL → link card
//! 3. every line a file path → file-path list
//! 4. markdown score passes → markdown (task-list upgrade flagged)
//! 5. code: (strong signal OR ≥ `code_min_weak` weak) AND no prose veto AND
//!    no carve-out → code block
//! 6. otherwise prose

use crate::{Options, PastePlan};
use std::sync::OnceLock;

// ---------------------------------------------------------------- patterns

fn re(pattern: &str) -> regex::Regex {
    static CACHE: OnceLock<std::sync::Mutex<Vec<(String, regex::Regex)>>> = OnceLock::new();
    let cache = CACHE.get_or_init(|| std::sync::Mutex::new(Vec::new()));
    let mut guard = cache.lock().unwrap();
    if let Some((_, r)) = guard.iter().find(|(p, _)| p == pattern) {
        return r.clone();
    }
    let r = regex::Regex::new(pattern).expect("static regex");
    guard.push((pattern.to_string(), r.clone()));
    r
}

// ------------------------------------------------------------ entry point

pub fn classify_text(s: &str, opts: &Options) -> PastePlan {
    let t = &opts.thresholds;
    if s.chars().count() < t.min_code_length {
        return PastePlan::Prose;
    }
    if is_single_url(s) {
        return PastePlan::LinkCard(s.trim().to_string());
    }
    let lines: Vec<&str> = s.lines().filter(|l| !l.trim().is_empty()).collect();
    if lines.len() > 1 && is_all_path_lines(&lines) {
        return PastePlan::FilePathList(lines.iter().map(|l| l.trim().to_string()).collect());
    }
    let (high, medium) = markdown_score(s);
    if high >= t.md_high_needed || (high == 0 && medium >= t.md_medium_needed) {
        return PastePlan::Markdown {
            upgrade_tasks: has_task_list(s),
        };
    }
    if opts.auto_detect_code && is_likely_code(s, &lines, t) {
        return PastePlan::Code {
            lang: guess_language(s),
        };
    }
    PastePlan::Prose
}

// ---------------------------------------------------------- special shapes

pub fn is_web_url(s: &str) -> bool {
    let s = s.trim();
    s.starts_with("http://") || s.starts_with("https://")
}

fn is_single_url(s: &str) -> bool {
    let t = s.trim();
    if t.lines().count() != 1 {
        return false;
    }
    let scheme = |p: &str| {
        t.starts_with(p)
            && t.len() > p.len()
            && t[p.len()..]
                .chars()
                .all(|c| !c.is_whitespace())
    };
    scheme("https://")
        || scheme("http://")
        || scheme("ftp://")
        || scheme("file://")
        || scheme("mailto:")
}

/// `file:///path` → `/path` (percent-decoded), else `None`.
pub fn file_url_to_path(u: &str) -> Option<String> {
    let rest = u.strip_prefix("file://")?;
    let path = rest.split_once('/').map(|(_, p)| p).unwrap_or(rest);
    let path = format!("/{path}");
    if !path.starts_with('/') {
        return None;
    }
    Some(percent_decode(&path))
}

fn percent_decode(s: &str) -> String {
    let bytes = s.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' && i + 2 < bytes.len() {
            if let (Some(h), Some(l)) = (hex_val(bytes[i + 1]), hex_val(bytes[i + 2])) {
                out.push(h * 16 + l);
                i += 3;
                continue;
            }
        }
        out.push(bytes[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

fn hex_val(b: u8) -> Option<u8> {
    match b {
        b'0'..=b'9' => Some(b - b'0'),
        b'a'..=b'f' => Some(b - b'a' + 10),
        b'A'..=b'F' => Some(b - b'A' + 10),
        _ => None,
    }
}

fn is_path_line(l: &str) -> bool {
    let t = l.trim();
    let unix = t.starts_with('/') || t.starts_with("~/");
    let win = t.len() >= 3
        && t.as_bytes()[1] == b':'
        && t.as_bytes()[2] == b'\\'
        && t.as_bytes()[0].is_ascii_alphabetic();
    let body = if unix { &t[usize::from(t.starts_with('~')) + 1..] } else if win { &t[3..] } else { return false };
    !body.is_empty()
        && body
            .chars()
            .all(|c| c.is_alphanumeric() || " ._-/\\".contains(c))
}

fn is_all_path_lines(lines: &[&str]) -> bool {
    !lines.is_empty() && lines.iter().all(|l| is_path_line(l))
}

// ---------------------------------------------------------------- markdown

/// Returns (high, medium) markdown-confidence counts.
fn markdown_score(s: &str) -> (u32, u32) {
    let mut high = 0u32;
    let mut medium = 0u32;

    if re(r"(?m)^#{1,6}\s+\S").is_match(s) {
        high += 1; // ATX heading
    }
    if re(r"(?m)^```\w*\s*$").is_match(s) {
        high += 1; // fenced code block
    }
    if re(r"(?m)^\|.*\w.*\|\s*\n\|[-: |]+\|\s*$").is_match(s) {
        high += 1; // table with separator row
    }
    if has_task_list(s) {
        high += 1; // task list
    }
    if re(r"(?m)^!?\[[^\]]+\]\([^)\s]+\)?").is_match(s) {
        high += 1; // link or image
    }

    if re(r"\*\*[^*\n]+\*\*(?m:)|(^|\s)__[^_\n]+__").is_match(s) {
        medium += 1; // bold
    }
    if re(r"(^|\s)\*[^*\n]+\*($|\s)|(?:^|\s)_[^_\n]+_($|\s)").is_match(s) {
        medium += 1; // italic
    }
    if re(r"~~[^~\n]+~~").is_match(s) {
        medium += 1; // strikethrough
    }
    if re(r"`[^`\n]+`").is_match(s) {
        medium += 1; // inline code
    }
    if re(r"(?m)^\s*>\s+\S").is_match(s) {
        medium += 1; // blockquote
    }
    if re(r"(?m)^\s*\d+[.)]\s+\S").is_match(s) {
        medium += 1; // ordered list
    }

    (high, medium)
}

pub fn has_task_list(s: &str) -> bool {
    re(r"(?m)^\s*[-*+] \[[ xX]\] ").is_match(s)
}

// ------------------------------------------------------------- code signals

#[derive(PartialEq)]
enum Strength {
    Strong,
    Weak,
}

fn is_likely_code(s: &str, lines: &[&str], t: &crate::Thresholds) -> bool {
    let mut weak = 0u32;
    let mut strong = false;
    for sig in signal_scan(s, lines) {
        match sig {
            Strength::Strong => strong = true,
            Strength::Weak => weak += 1,
        }
    }
    let density = symbol_density(s);
    if density >= t.symbol_density_threshold {
        weak += 1;
    }
    let veto = is_prose_veto(s, density, t);
    let carve = is_carve_out(s, lines);
    (strong || weak >= t.code_min_weak) && !veto && !carve
}

/// One pass over the lines collecting strong/weak signals.
fn signal_scan(s: &str, lines: &[&str]) -> Vec<Strength> {
    let mut out = Vec::new();
    let mut pushed = |s: Strength| out.push(s);

    // shebang
    if re(r"(?m)^#!.*\b(sh|bash|dash|zsh|python\d*)\b").is_match(s) {
        pushed(Strength::Strong);
    }
    // function / type definitions
    if re(r"(?m)^\s*(async\s+)?def\s+\w+\s*\(|^\s*fn\s+\w+|^\s*(pub\s+)?function\s+\w+|^\s*func\s+\w+|^\s*class\s+\w+").is_match(s) {
        pushed(Strength::Strong);
    }
    // imports
    if re(r"(?m)^\s*(use |import |from\s+\S+\s+import|#include|using )").is_match(s) {
        pushed(Strength::Strong);
    }
    // SQL statement starts
    if re(r"(?im)^\s*(SELECT\s|INSERT\s+INTO\s|UPDATE\s+\w+\s+SET\s|DELETE\s+FROM\s|CREATE\s+(TABLE|INDEX|VIEW)|ALTER\s+TABLE\s)").is_match(s) {
        pushed(Strength::Strong);
    }
    // unified diff hunk
    if re(r"(?m)^@@\s+-\d+(,\d+)?\s+\+\d+(,\d+)?\s*@@").is_match(s) {
        pushed(Strength::Strong);
    }
    // Dockerfile directive
    if re(r"(?m)^(FROM|RUN|CMD|COPY|ADD|ENV|EXPOSE|ENTRYPOINT|WORKDIR|ARG)\s+\S").is_match(s) {
        pushed(Strength::Strong);
    }
    // INI section
    if re(r"(?m)^\s*\[[A-Za-z_][\w.\-]*\]\s*$").is_match(s) {
        pushed(Strength::Strong);
    }
    // dotenv
    if re(r"(?m)^[A-Z][A-Z0-9_]*=\S").is_match(s) {
        pushed(Strength::Strong);
    }
    // YAML shape: a key line followed by an indented list/KV
    if re(r"(?m)^[A-Za-z_][\w-]*:\s*$").is_match(s)
        && re(r"(?m)^\s+-\s+\S|^\s+\w[\w-]*:\s*\S").is_match(s)
    {
        pushed(Strength::Strong);
    }
    // JSON: balanced braces + quoted keys
    if looks_like_json(s) {
        pushed(Strength::Strong);
    }
    // CLI verbs starting lines (weak)
    let verbs = [
        "apt", "brew", "cargo", "chmod", "curl", "git", "grep", "jq", "kill", "kubectl", "ls",
        "mv", "npm", "pip", "rm", "scp", "sed", "ssh", "sudo", "systemctl", "tar", "wget", "xargs",
        "dnf", "yarn", "pnpm", "make", "cmake", "docker", "podman",
    ];
    let mut verb_lines = 0u32;
    for l in lines {
        let first = l.trim().split_whitespace().next().unwrap_or("");
        let bare = first.trim_end_matches(|c: char| !c.is_ascii_alphanumeric());
        if verbs.contains(&bare) {
            verb_lines += 1;
        }
    }
    if verb_lines > 0 {
        if verb_lines * 2 >= lines.len() as u32 {
            // command lines dominate the paste (one-liners, command batches)
            pushed(Strength::Strong);
        } else {
            for _ in 0..verb_lines.min(2) {
                pushed(Strength::Weak);
            }
        }
    }
    out
}

fn looks_like_json(s: &str) -> bool {
    let t = s.trim();
    if !(t.starts_with('{') || t.starts_with('[')) {
        return false;
    }
    if !re(r#""[^"]+"\s*:"#).is_match(t) {
        return false;
    }
    let (open, close) = if t.starts_with('{') {
        ('{', '}')
    } else {
        ('[', ']')
    };
    let mut depth = 0i32;
    let mut in_str = false;
    let mut esc = false;
    for c in t.chars() {
        if esc {
            esc = false;
            continue;
        }
        match c {
            '\\' if in_str => esc = true,
            '"' => in_str = !in_str,
            c if c == open && !in_str => depth += 1,
            c if c == close && !in_str => depth -= 1,
            _ => {}
        }
    }
    depth == 0 && !in_str
}

pub fn symbol_density(s: &str) -> f64 {
    let symbols = "(){}[]<>;:=+-*/%&|!@#$^~`\\'\"";
    let mut sym = 0u32;
    let mut total = 0u32;
    for c in s.chars() {
        if c.is_whitespace() {
            continue;
        }
        total += 1;
        if symbols.contains(c) {
            sym += 1;
        }
    }
    if total == 0 {
        0.0
    } else {
        sym as f64 / total as f64
    }
}

fn is_prose_veto(s: &str, density: f64, t: &crate::Thresholds) -> bool {
    let (ratio, hits) = stop_word_stats(s);
    // One stray English keyword ("from" in a Dockerfile) must not veto code.
    hits >= 2 && ratio >= t.stop_word_threshold && density < t.prose_max_symbol_density
}

/// Multilingual stop words (English + German minimum).
const STOP_WORDS: &[&str] = &[
    // English
    "the", "and", "for", "are", "but", "not", "you", "all", "can", "her", "was", "one", "our",
    "out", "day", "get", "has", "him", "his", "how", "its", "new", "now", "old", "see", "two",
    "way", "who", "with", "this", "that", "from", "they", "have", "will", "your", "what", "when",
    "them", "then", "than", "there", "these", "those", "into", "about", "their", "which", "would",
    "could", "should", "been", "being", "were", "does", "done",
    // German
    "der", "die", "das", "und", "ist", "im", "in", "den", "dem", "des", "ein", "eine", "einer",
    "einen", "einem", "das", "dass", "mit", "für", "auf", "für", "von", "zu", "zur", "zum", "nicht",
    "auch", "als", "wie", "bei", "aus", "dem", "sich", "wir", "sie", "er", "es", "ich", "werden",
    "wird", "wurde", "haben", "hat", "sind", "war",
];

pub fn stop_word_ratio(s: &str) -> f64 {
    stop_word_stats(s).0
}

/// (stop-word tokens / total tokens, stop-word token count)
fn stop_word_stats(s: &str) -> (f64, u32) {
    let mut words = 0u32;
    let mut stops = 0u32;
    for tok in s.split(|c: char| !c.is_alphanumeric()) {
        if tok.is_empty() {
            continue;
        }
        words += 1;
        if STOP_WORDS.contains(&tok.to_ascii_lowercase().as_str()) {
            stops += 1;
        }
    }
    if words == 0 {
        (0.0, 0)
    } else {
        (stops as f64 / words as f64, stops)
    }
}

// --------------------------------------------------------------- carve-outs

fn is_carve_out(s: &str, lines: &[&str]) -> bool {
    is_bullet_list(lines)
        || is_timestamped(lines)
        || is_numeric_parenthetical(lines)
        || is_math(s)
        || is_prose_with_parentheticals(s)
}

fn is_bullet_list(lines: &[&str]) -> bool {
    if lines.len() < 2 {
        return false;
    }
    let bullets = lines
        .iter()
        .filter(|l| {
            // "- " / "* " / "+ " must be followed by content: diff lines like
            // "-    let x = 1;" are not bullets.
            re(r"^\s*[-*+] \S").is_match(l)
                || (l.trim_start().starts_with(|c: char| c.is_ascii_digit())
                    && re(r"^\s*\d+[.)]\s").is_match(l))
        })
        .count();
    bullets * 2 >= lines.len()
}

fn is_timestamped(lines: &[&str]) -> bool {
    if lines.len() < 2 {
        return false;
    }
    let stamped = lines
        .iter()
        .filter(|l| re(r"^\s*\[?\d{1,2}:\d{2}(:\d{2})?\s*(AM|PM|am|pm)?\]?\s").is_match(l))
        .count();
    stamped * 2 >= lines.len()
}

fn is_numeric_parenthetical(lines: &[&str]) -> bool {
    let scored = lines
        .iter()
        .filter(|l| {
            re(r"\(\s*\d+\s*[-–]\s*\d+\s*\)")
                .is_match(l)
                || re(r"\(\s*\d+\s*/\s*\d+\s*\)").is_match(l)
        })
        .count();
    scored > 0 && scored * 3 >= lines.len()
}

fn is_math(s: &str) -> bool {
    // simple equations / arithmetic: lines of numbers joined by operators
    let arithmetic = re(r"(?m)^\s*[\d\s().+\-*/=^]+$").is_match(s)
        // same line only: \s would span newlines and let "8080\n- 9090"
        // (a YAML list) read as subtraction
        && re(r"\d[ \t]*[-+*/=][ \t]*\d").is_match(s);
    if arithmetic {
        return true;
    }
    // math formulas use distinctive symbols
    s.contains(|c: char| "πθΣ∫≈≤≥∑√∞≠".contains(c))
}

fn is_prose_with_parentheticals(s: &str) -> bool {
    // sentences that read as prose and use parentheticals
    re(r"[a-z]{3,}[^.!?\n]*\([^)]+\)").is_match(s) && stop_word_ratio(s) >= 0.10
}

// ------------------------------------------------------------ html / lang

pub fn strip_html_tags(html: &str) -> String {
    const BLOCK_TAGS: &[&str] = &[
        "p", "div", "br", "br/", "li", "ul", "ol", "h1", "h2", "h3", "h4", "h5", "h6", "tr",
        "table", "blockquote", "pre",
    ];
    let mut out = String::with_capacity(html.len());
    let mut in_tag = false;
    let mut tag_name = String::new();
    let mut in_entity = false;
    let mut entity = String::new();
    for c in html.chars() {
        match (in_tag, c) {
            (true, '>') => {
                in_tag = false;
                if BLOCK_TAGS.contains(&tag_name.as_str()) {
                    out.push('\n');
                }
                tag_name.clear();
            }
            (true, _) if tag_name.len() < 12 && c.is_ascii_alphanumeric() => tag_name.push(c),
            (true, _) => {}
            (false, '<') => in_tag = true,
            (false, '&') => {
                in_entity = true;
                entity.clear();
            }
            (false, ';') if in_entity => {
                in_entity = false;
                match entity.as_str() {
                    "amp" => out.push('&'),
                    "lt" => out.push('<'),
                    "gt" => out.push('>'),
                    "quot" => out.push('"'),
                    "nbsp" => out.push(' '),
                    _ => {}
                }
            }
            (false, _) if in_entity => entity.push(c),
            (false, _) => out.push(c),
        }
    }
    out
}

pub fn guess_language(s: &str) -> Option<&'static str> {
    if re(r"(?m)^#!.*\b(python\d*)\b").is_match(s) {
        return Some("python");
    }
    if re(r"(?m)^#!.*\b(sh|bash|dash|zsh)\b").is_match(s) {
        return Some("sh");
    }
    if re(r"(?m)^\s*(fn\s+\w+|let\s+mut\s|use\s+\w+::|impl\s+\w+)").is_match(s) {
        return Some("rust");
    }
    if re(r"(?m)^\s*def\s+\w+\s*\(|^\s*import\s+\w+").is_match(s) {
        return Some("python");
    }
    if re(r"(?m)^\s*(function\s+\w+|const\s+\w+\s*=|let\s+\w+\s*=|=>)").is_match(s) {
        return Some("typescript");
    }
    if re(r"(?im)^\s*(SELECT\s|INSERT\s+INTO\s|UPDATE\s|DELETE\s+FROM\s)").is_match(s) {
        return Some("sql");
    }
    if looks_like_json(s) {
        return Some("json");
    }
    if re(r"(?m)^@@\s+-\d+").is_match(s) {
        return Some("diff");
    }
    if re(r"(?m)^(FROM|RUN|CMD|COPY)\s+\S").is_match(s) {
        return Some("dockerfile");
    }
    if re(r"(?m)^[A-Za-z_][\w-]*:\s*$").is_match(s) {
        return Some("yaml");
    }
    if re(r"(?m)^\s*\[[A-Za-z_][\w.\-]*\]\s*$").is_match(s) {
        return Some("ini");
    }
    if re(r"(?m)^[A-Z][A-Z0-9_]*=\S").is_match(s) {
        // dotenv is usually highlighted as ini, but a bare KEY=value block
        // carries no stronger hint; leave the language untagged.
        return None;
    }
    None
}

