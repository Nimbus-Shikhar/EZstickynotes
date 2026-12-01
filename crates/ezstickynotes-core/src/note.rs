//! The note model: YAML frontmatter + markdown body, one `.md` file per note.

use serde::{Deserialize, Serialize};
use time::format_description::well_known::Rfc3339;
use time::OffsetDateTime;
use ulid::Ulid;

#[derive(Debug, thiserror::Error)]
pub enum NoteError {
    #[error("yaml frontmatter error: {0}")]
    Yaml(#[from] serde_yaml_ng::Error),
    #[error("io error: {0}")]
    Io(#[from] std::io::Error),
}

/// The paper colors a note can be painted with. Serialization is canonical
/// (lowercase variant name); deserialization also accepts the GUI palette's
/// legacy names (green→Mint, blue→Sky, pink→Rose, purple→Lilac, orange→Peach)
/// so notes written by the app's own editor always load.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum PaperColor {
    Yellow,
    Mint,
    Sky,
    Lilac,
    Rose,
    Peach,
    Slate,
}

impl<'de> serde::Deserialize<'de> for PaperColor {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        let s = String::deserialize(d)?;
        Ok(match s.as_str() {
            "yellow" => PaperColor::Yellow,
            "mint" | "green" => PaperColor::Mint,
            "sky" | "blue" => PaperColor::Sky,
            "lilac" | "purple" => PaperColor::Lilac,
            "rose" | "pink" => PaperColor::Rose,
            "peach" | "orange" => PaperColor::Peach,
            "slate" | "gray" | "grey" => PaperColor::Slate,
            other => {
                return Err(serde::de::Error::unknown_variant(
                    other,
                    &["yellow", "mint", "sky", "lilac", "rose", "peach", "slate"],
                ))
            }
        })
    }
}

impl Default for PaperColor {
    fn default() -> Self {
        PaperColor::Yellow
    }
}

impl PaperColor {
    pub const ALL: [PaperColor; 7] = [
        PaperColor::Yellow,
        PaperColor::Mint,
        PaperColor::Sky,
        PaperColor::Lilac,
        PaperColor::Rose,
        PaperColor::Peach,
        PaperColor::Slate,
    ];

    pub fn next(self) -> Self {
        let idx = Self::ALL.iter().position(|c| *c == self).unwrap_or(0);
        Self::ALL[(idx + 1) % Self::ALL.len()]
    }

    /// Parse a color name used by the CLI (`--color mint`).
    pub fn from_name(name: &str) -> Option<Self> {
        Self::ALL
            .iter()
            .find(|c| serde_plain_name(c).eq_ignore_ascii_case(name.trim()))
            .copied()
    }
}

fn serde_plain_name(c: &PaperColor) -> String {
    serde_yaml_ng::to_string(c)
        .unwrap_or_default()
        .trim()
        .to_string()
}

/// Metadata persisted in the YAML frontmatter block of each note file.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct NoteMeta {
    pub id: String,
    #[serde(default)]
    pub color: PaperColor,
    #[serde(default)]
    pub pinned: bool,
    #[serde(default)]
    pub locked: bool,
    #[serde(default)]
    pub tags: Vec<String>,
    /// RFC 3339 timestamps (UTC). When one passes, a desktop notification fires.
    /// Accepts either a bare `remind: "<RFC3339>"` string or a list of them;
    /// a single reminder round-trips as a bare string.
    #[serde(default, with = "remind_field")]
    pub remind: Vec<String>,
    #[serde(default = "now_rfc3339")]
    pub created: String,
    #[serde(default = "now_rfc3339")]
    pub modified: String,
}

pub fn now_rfc3339() -> String {
    OffsetDateTime::now_utc().format(&Rfc3339).unwrap_or_default()
}

/// A single sticky note: frontmatter metadata + markdown body.
#[derive(Debug, Clone)]
pub struct Note {
    pub meta: NoteMeta,
    pub body: String,
}

impl Note {
    /// Create a fresh note (new ULID, empty body).
    pub fn new(color: PaperColor) -> Self {
        Self::with_body(color, String::new())
    }

    pub fn with_body(color: PaperColor, body: String) -> Self {
        let now = now_rfc3339();
        Self {
            meta: NoteMeta {
                id: Ulid::new().to_string(),
                color,
                pinned: false,
                locked: false,
                tags: Vec::new(),
                remind: Vec::new(),
                created: now.clone(),
                modified: now,
            },
            body,
        }
    }

    /// Parse a note from raw file contents.
    ///
    /// A file with no frontmatter is adopted as a plain note (any `.md` file
    /// dropped into the notes folder becomes a sticky note).
    pub fn from_raw(raw: &str) -> Result<Self, NoteError> {
        if let Some((front, body)) = split_frontmatter(raw) {
            let meta: NoteMeta = serde_yaml_ng::from_str(front)?;
            Ok(Self {
                meta,
                body: body.to_string(),
            })
        } else {
            Ok(Self::with_body(PaperColor::default(), raw.to_string()))
        }
    }

    /// Render back to raw file contents.
    pub fn to_raw(&self) -> String {
        let yaml = serde_yaml_ng::to_string(&self.meta).unwrap_or_default();
        format!("---\n{yaml}---\n\n{}", self.body)
    }

    /// Human-readable title: first non-empty body line, markdown noise stripped.
    pub fn title(&self) -> String {
        for line in self.body.lines() {
            let t = line.trim();
            if t.is_empty() {
                continue;
            }
            let t = t.trim_start_matches('#').trim();
            let t = t.trim_matches(|c| c == '#' || c == ' ');
            if !t.is_empty() {
                return t.chars().take(80).collect();
            }
        }
        "(empty note)".to_string()
    }

    /// Stable file name for this note on disk.
    pub fn file_name(&self) -> String {
        format!("{}.md", self.meta.id)
    }
}

/// Split `---\n<yaml>\n---\n<body>` into `(yaml, body)`.
pub fn split_frontmatter(raw: &str) -> Option<(&str, &str)> {
    let rest = raw.strip_prefix("---\n")?;
    let end = rest.find("\n---")?;
    let yaml = &rest[..end];
    let body = &rest[end + 4..];
    // one newline directly after the closing `---`, plus the blank line
    // canonical files keep between frontmatter and body
    let body = body.strip_prefix('\n').unwrap_or(body);
    let body = body.strip_prefix('\n').unwrap_or(body);
    Some((yaml, body))
}

/// Parse an RFC 3339 reminder stamp.
pub fn parse_remind(s: &str) -> Option<OffsetDateTime> {
    OffsetDateTime::parse(s.trim(), &Rfc3339).ok()
}

/// Serde support for `remind`: a bare `remind: "<RFC3339>"` string and a
/// `remind: ["<RFC3339>", …]` list both deserialize to `Vec<String>`;
/// a single-element list serializes back as a bare string.
mod remind_field {
    pub fn deserialize<'de, D>(d: D) -> Result<Vec<String>, D::Error>
    where
        D: serde::Deserializer<'de>,
    {
        use serde::Deserialize as _;
        #[derive(serde::Deserialize)]
        #[serde(untagged)]
        enum OneOrMany {
            One(String),
            Many(Vec<String>),
        }
        match OneOrMany::deserialize(d)? {
            OneOrMany::One(s) => Ok(vec![s]),
            OneOrMany::Many(v) => Ok(v),
        }
    }

    pub fn serialize<S: serde::Serializer>(v: &Vec<String>, s: S) -> Result<S::Ok, S::Error> {
        if v.len() == 1 {
            s.serialize_str(&v[0])
        } else {
            serde::Serialize::serialize(v, s)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn roundtrip() {
        let mut n = Note::new(PaperColor::Mint);
        n.body = "# Shopping\n- [ ] milk\n".into();
        n.meta.remind.push("2026-12-05T09:00:00Z".into());
        let raw = n.to_raw();
        let back = Note::from_raw(&raw).unwrap();
        assert_eq!(back.meta.id, n.meta.id);
        assert_eq!(back.meta.color, PaperColor::Mint);
        assert_eq!(back.body, "# Shopping\n- [ ] milk\n");
        assert_eq!(back.meta.remind.len(), 1);
        assert!(parse_remind(&back.meta.remind[0]).is_some());
    }

    #[test]
    fn adopts_plain_markdown() {
        let n = Note::from_raw("just a body\n").unwrap();
        assert_eq!(n.body, "just a body\n");
        assert_eq!(n.meta.color, PaperColor::default());
        assert!(!n.meta.id.is_empty());
    }

    #[test]
    fn color_accepts_gui_palette_names_as_aliases() {
        // The app's own editor writes waynote palette names ("green" etc.);
        // the core store must load them instead of skipping the note.
        for (gui, canonical) in [
            ("green", "mint"),
            ("blue", "sky"),
            ("pink", "rose"),
            ("purple", "lilac"),
        ] {
            let raw = format!("---\nid: t\ncolor: {gui}\n---\nbody\n");
            let n = Note::from_raw(&raw).unwrap();
            let back = n.to_raw();
            assert!(
                back.contains(&format!("color: {canonical}")),
                "{gui} should deserialize and round-trip as {canonical}: {back}"
            );
        }
    }

    #[test]
    fn remind_accepts_bare_string_frontmatter() {
        // and a single reminder round-trips as a bare string.
        for form in [
            "---\nid: test-123\nremind: \"2026-12-05T09:00:00Z\"\n---\nbody\n",
            "---\nid: test-123\nremind: [\"2026-12-05T09:00:00Z\"]\n---\nbody\n",
        ] {
            let n = Note::from_raw(form).unwrap();
            assert_eq!(n.meta.remind, vec!["2026-12-05T09:00:00Z".to_string()]);
        }
        let raw = Note::from_raw("---\nid: test-123\nremind: \"2026-12-05T09:00:00Z\"\n---\nbody\n")
            .unwrap()
            .to_raw();
        assert!(
            raw.contains("remind: 2026-12-05T09:00:00Z")
                || raw.contains("remind: \"2026-12-05T09:00:00Z\""),
            "round-trip keeps the bare-string form: {raw}"
        );
    }

    #[test]
    fn title_extraction() {
        let mut n = Note::new(PaperColor::Slate);
        n.body = "\n\n  \n## Rust docs to read\nrest\n".into();
        assert_eq!(n.title(), "Rust docs to read");
    }

    #[test]
    fn color_cycle_and_name() {
        assert_eq!(PaperColor::Yellow.next(), PaperColor::Mint);
        assert_eq!(PaperColor::Slate.next(), PaperColor::Yellow);
        assert_eq!(PaperColor::from_name("LILAC"), Some(PaperColor::Lilac));
        assert_eq!(PaperColor::from_name("nope"), None);
    }
}
