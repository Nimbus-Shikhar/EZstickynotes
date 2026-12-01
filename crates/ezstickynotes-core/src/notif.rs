//! Notification abstraction. The core never links a notification daemon;
//! the UI crate plugs one in (notify-rust on Linux: D-Bus, picked up by
//! Noctalia, mako, dunst, whatever runs on the compositor).

#[derive(Debug, thiserror::Error)]
pub enum NotifError {
    #[error("notification failed: {0}")]
    Failed(String),
}

pub trait Notifier: Send + Sync + 'static {
    /// Fire a desktop notification: summary (title) + body.
    fn notify(&self, summary: &str, body: &str) -> Result<(), NotifError>;
}

/// Format a [`crate::schedule::SchedEvent`] for notification display.
pub fn describe_event(
    event: &crate::schedule::SchedEvent,
) -> (String, String) {
    use crate::schedule::SchedEvent;
    match event {
        SchedEvent::NoteReminder { note_title, .. } => (
            format!("Reminder: {note_title}"),
            "Time is up on this sticky note.".to_string(),
        ),
        SchedEvent::TodoDue { note_title, text, .. } => (
            format!("Todo due: {text}"),
            format!("From note: {note_title}"),
        ),
    }
}
