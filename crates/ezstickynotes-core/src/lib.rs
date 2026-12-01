//! ezstickynotes-core: the brain of ezstickynotes.
//!
//! Pure Rust, no GUI dependencies, fully cross-platform. Everything the UI
//! does is just a view over this crate:
//!
//! - notes are plain `.md` files with a tiny YAML frontmatter block
//! - todos are markdown task-list items with optional `@due(...)` stamps
//! - reminders are RFC 3339 timestamps in the note's frontmatter
//!
//! Because the store is just a folder of markdown files, the notes survive
//! any editor, any sync tool, and any future UI. This is the crate that
//! will also power the eventual full notes app.

pub mod note;
pub mod notif;
pub mod schedule;
pub mod store;
pub mod todo;

pub use note::{Note, NoteError, NoteMeta, PaperColor};
pub use notif::{NotifError, Notifier};
pub use schedule::{SchedEvent, Scheduler};
pub use store::{FiredState, Store, StoreError};

/// Re-exported so the UI crate always uses the same `time` version as the core.
pub use time;
