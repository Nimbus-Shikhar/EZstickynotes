//! The notes folder: load, save (atomically), and trash notes.
//!
//! The store is intentionally boring: one folder, one `.md` file per note,
//! atomic writes via tmp-file + rename, deletes move to a `.trash`
//! subfolder so nothing is ever lost by accident.

use crate::note::{now_rfc3339, Note, NoteError};
use serde::{Deserialize, Serialize};
use std::fs;
use std::path::{Path, PathBuf};

#[derive(Debug, thiserror::Error)]
pub enum StoreError {
    #[error("io error: {0}")]
    Io(#[from] std::io::Error),
    #[error("note error: {0}")]
    Note(#[from] NoteError),
    #[error("state error: {0}")]
    State(#[from] serde_json::Error),
}

#[derive(Clone)]
pub struct Store {
    /// The notes folder, e.g. `~/.local/share/ezstickynotes/notes`.
    pub dir: PathBuf,
    /// Where fired-reminder bookkeeping lives (`<dir>/.state.json`).
    state_path: PathBuf,
}

impl Store {
    pub fn open(dir: PathBuf) -> Result<Self, StoreError> {
        fs::create_dir_all(&dir)?;
        let trash = dir.join(".trash");
        fs::create_dir_all(&trash)?;
        let state_path = dir.join(".state.json");
        Ok(Self { dir, state_path })
    }

    /// Load all notes, sorted oldest-first (stable for the UI).
    pub fn load_notes(&self) -> Vec<Note> {
        let mut notes: Vec<Note> = Vec::new();
        let Ok(entries) = fs::read_dir(&self.dir) else {
            return notes;
        };
        for entry in entries.flatten() {
            let path = entry.path();
            if path.extension().and_then(|e| e.to_str()) != Some("md") {
                continue;
            }
            let Ok(raw) = fs::read_to_string(&path) else {
                continue;
            };
            match Note::from_raw(&raw) {
                Ok(note) => notes.push(note),
                Err(e) => {
                    eprintln!("ezstickynotes: skipping unreadable note {}: {e}", path.display());
                }
            }
        }
        notes.sort_by(|a, b| a.meta.created.cmp(&b.meta.created));
        notes
    }

    /// Save a note atomically. Updates `modified`.
    pub fn save_note(&self, note: &mut Note) -> Result<(), StoreError> {
        note.meta.modified = now_rfc3339();
        let path = self.dir.join(note.file_name());
        let tmp = self.dir.join(format!(".{}.tmp", note.meta.id));
        fs::write(&tmp, note.to_raw())?;
        fs::rename(&tmp, &path)?;
        Ok(())
    }

    /// Move a note file to `.trash/` (never a hard delete).
    pub fn delete_note(&self, id: &str) -> Result<(), StoreError> {
        let path = self.dir.join(format!("{id}.md"));
        if !path.exists() {
            return Ok(());
        }
        let stamp = now_rfc3339().replace(':', "-");
        let trashed = self.dir.join(".trash").join(format!("{stamp}-{id}.md"));
        fs::rename(&path, trashed)?;
        Ok(())
    }

    /// Find a note by (possibly truncated) id prefix.
    pub fn find_note(&self, id_prefix: &str) -> Option<Note> {
        self.load_notes()
            .into_iter()
            .find(|n| n.meta.id.starts_with(id_prefix))
    }

    /// Fired-reminder bookkeeping so notifications never repeat.
    pub fn load_fired(&self) -> FiredState {
        fs::read_to_string(&self.state_path)
            .ok()
            .and_then(|raw| serde_json::from_str(&raw).ok())
            .unwrap_or_default()
    }

    pub fn save_fired(&self, state: &FiredState) -> Result<(), StoreError> {
        let tmp = self.dir.join(".state.json.tmp");
        fs::write(&tmp, serde_json::to_string_pretty(state)?)?;
        fs::rename(&tmp, &self.state_path)?;
        Ok(())
    }
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct FiredState {
    /// Dedup keys of the form `noteid:kind:timestamp`.
    pub fired: Vec<String>,
}

/// Default notes directory: `$XDG_DATA_HOME/ezstickynotes/notes` (usually
/// `~/.local/share/ezstickynotes/notes`). Override with `EZSTICKYNOTES_NOTES_DIR`.
pub fn default_notes_dir() -> PathBuf {
    if let Ok(p) = std::env::var("EZSTICKYNOTES_NOTES_DIR") {
        return PathBuf::from(p);
    }
    let base = dirs_or_home();
    base.join("ezstickynotes").join("notes")
}

fn dirs_or_home() -> PathBuf {
    // local data dir, falling back to ~/.local/share without the dirs crate
    if let Some(data) = std::env::var_os("XDG_DATA_HOME") {
        let p = PathBuf::from(data);
        if p.is_absolute() {
            return p;
        }
    }
    let home = std::env::var_os("HOME")
        .map(PathBuf::from)
        .unwrap_or_else(|| Path::new(".").to_path_buf());
    home.join(".local").join("share")
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::note::PaperColor;

    fn tmp_store(tag: &str) -> Store {
        let dir = std::env::temp_dir().join(format!("ezstickynotes-test-{tag}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        Store::open(dir).unwrap()
    }

    #[test]
    fn save_load_roundtrip() {
        let store = tmp_store("roundtrip");
        let mut n = Note::new(PaperColor::Rose);
        n.body = "- [ ] call dentist\n".into();
        store.save_note(&mut n).unwrap();

        let loaded = store.load_notes();
        assert_eq!(loaded.len(), 1);
        assert_eq!(loaded[0].meta.id, n.meta.id);
        assert_eq!(loaded[0].body, "- [ ] call dentist\n");
    }

    #[test]
    fn delete_moves_to_trash() {
        let store = tmp_store("trash");
        let mut n = Note::new(PaperColor::Sky);
        store.save_note(&mut n).unwrap();
        assert_eq!(store.load_notes().len(), 1);
        store.delete_note(&n.meta.id).unwrap();
        assert_eq!(store.load_notes().len(), 0);
        assert!(store.dir.join(".trash").read_dir().unwrap().next().is_some());
    }

    #[test]
    fn fired_state_roundtrip() {
        let store = tmp_store("fired");
        let mut st = FiredState::default();
        st.fired.push("abc:reminder:123".into());
        store.save_fired(&st).unwrap();
        assert_eq!(store.load_fired().fired, vec!["abc:reminder:123".to_string()]);
    }

    #[test]
    fn find_by_id_prefix() {
        let store = tmp_store("find");
        let mut n = Note::new(PaperColor::Peach);
        store.save_note(&mut n).unwrap();
        let found = store.find_note(&n.meta.id[..8]);
        assert!(found.is_some());
        assert!(store.find_note("zzzz").is_none());
    }

    #[test]
    fn ignores_non_markdown_files() {
        let store = tmp_store("ignore");
        fs::write(store.dir.join("readme.txt"), "hello").unwrap();
        fs::write(store.dir.join("real.md"), "# hi\n").unwrap();
        assert_eq!(store.load_notes().len(), 1);
    }
}
