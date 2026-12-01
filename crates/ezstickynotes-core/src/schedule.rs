//! The reminder scheduler: turns notes into notification events.
//!
//! Every `Scheduler::tick` inspects all notes for
//!
//! - frontmatter `remind` timestamps that have passed, and
//! - `@due(...)` todos that are open and overdue,
//!
//! fires each once, and remembers what it fired (persisted via the store)
//! so restarts never re-notify.

use crate::note::{parse_remind, Note};
use crate::todo;
use std::collections::HashSet;
use time::OffsetDateTime;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SchedEvent {
    NoteReminder {
        note_id: String,
        note_title: String,
        at: String,
    },
    TodoDue {
        note_id: String,
        note_title: String,
        text: String,
        due: String,
    },
}

impl SchedEvent {
    /// Dedup key, stable across restarts.
    pub fn key(&self) -> String {
        match self {
            SchedEvent::NoteReminder { note_id, at, .. } => {
                format!("{note_id}:reminder:{at}")
            }
            SchedEvent::TodoDue { note_id, due, .. } => format!("{note_id}:due:{due}"),
        }
    }
}

#[derive(Debug, Clone, Default)]
pub struct Scheduler {
    fired: HashSet<String>,
}

impl Scheduler {
    pub fn new(fired: impl IntoIterator<Item = String>) -> Self {
        Self {
            fired: fired.into_iter().collect(),
        }
    }

    pub fn fired_keys(&self) -> Vec<String> {
        self.fired.iter().cloned().collect()
    }

    /// Check all notes at `now`, returning the events to notify.
    pub fn tick(&mut self, notes: &[Note], now: OffsetDateTime) -> Vec<SchedEvent> {
        let mut events = Vec::new();
        for note in notes {
            let title = note.title();
            for stamp in &note.meta.remind {
                if let Some(at) = parse_remind(stamp) {
                    if now >= at {
                        let event = SchedEvent::NoteReminder {
                            note_id: note.meta.id.clone(),
                            note_title: title.clone(),
                            at: stamp.clone(),
                        };
                        if self.fired.insert(event.key()) {
                            events.push(event);
                        }
                    }
                }
            }
            for item in todo::parse_todos(&note.body) {
                let Some(due) = item.due else {
                    continue;
                };
                if item.done || now < due {
                    continue;
                }
                let event = SchedEvent::TodoDue {
                    note_id: note.meta.id.clone(),
                    note_title: title.clone(),
                    text: item.text.clone(),
                    due: stamp_of(due),
                };
                if self.fired.insert(event.key()) {
                    events.push(event);
                }
            }
        }
        events
    }
}

fn stamp_of(t: OffsetDateTime) -> String {
    use time::format_description::well_known::Rfc3339;
    t.format(&Rfc3339).unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::note::Note;
    use time::macros::datetime;

    #[test]
    fn fires_note_reminder_once() {
        let mut n = Note::new(crate::note::PaperColor::Yellow);
        n.body = "# GP appointment\n".into();
        n.meta.remind.push("2026-11-01T09:00:00Z".into());

        let mut sched = Scheduler::new(Vec::new());
        let now = datetime!(2026-11-01 09:00:01 UTC);
        let first = sched.tick(&[n.clone()], now);
        assert_eq!(first.len(), 1);
        assert!(matches!(first[0], SchedEvent::NoteReminder { .. }));
        // second tick: nothing new
        let second = sched.tick(&[n], now);
        assert!(second.is_empty());
    }

    #[test]
    fn fires_overdue_open_todo_once() {
        let mut n = Note::new(crate::note::PaperColor::Mint);
        n.body = "- [ ] pay rent @due(2026-10-01)\n- [x] old thing @due(2026-10-01)\n".into();
        let mut sched = Scheduler::new(Vec::new());
        let now = datetime!(2026-11-30 12:00:00 UTC);
        let events = sched.tick(&[n.clone()], now);
        assert_eq!(events.len(), 1);
        assert!(matches!(events[0], SchedEvent::TodoDue { .. }));
        assert!(sched.tick(&[n], now).is_empty());
    }

    #[test]
    fn future_items_do_not_fire() {
        let mut n = Note::new(crate::note::PaperColor::Sky);
        n.body = "- [ ] book flights @due(2027-01-01)\n".into();
        n.meta.remind.push("2027-01-01T00:00:00Z".into());
        let mut sched = Scheduler::new(Vec::new());
        let now = datetime!(2026-11-30 12:00:00 UTC);
        assert!(sched.tick(&[n], now).is_empty());
    }

    #[test]
    fn fired_set_survives_restart() {
        let keys = vec!["abc:reminder:2026-11-01T09:00:00Z".to_string()];
        let mut sched = Scheduler::new(keys);
        let mut n = Note::new(crate::note::PaperColor::Rose);
        n.meta.remind.push("2026-11-01T09:00:00Z".into());
        n.meta.id = "abc".into();
        let now = datetime!(2026-11-02 09:00:00 UTC);
        assert!(sched.tick(&[n], now).is_empty());
    }
}
