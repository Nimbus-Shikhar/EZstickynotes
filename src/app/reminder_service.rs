//! The reminder service (milestone M2): polls the notes folder once a minute
//! and turns due reminders (frontmatter `remind:` stamps) and overdue
//! `@due(...)` todos into desktop notifications.
//!
//! ALL scheduler logic lives in `ezstickynotes-core` (`schedule::Scheduler`):
//! this module is glue + notification delivery only. It
//!
//! - loads notes through `ezstickynotes_core::store::Store`,
//! - asks the `Scheduler` what is due (fire-once, keyed `noteid:kind:stamp`),
//! - marks the persisted `FiredState` on disk BEFORE any notification is sent,
//!   so a crash or restart can never re-announce (at-most-once semantics),
//! - and delivers via `notify-rust` (D-Bus → mako / dunst / Noctalia / …).
//!
//! # Startup semantics (no re-announce after restart)
//!
//! Everything already due when the service starts is SEEDED: marked in the
//! persisted fired-state without notifying (`ReminderService::seed_startup`,
//! called once by [`start`]). A stale reminder from yesterday must not blast
//! the user at launch; anything that becomes due later fires normally.
//!
//! # Click-to-open (wiring contract)
//!
//! `DesktopNotifier` attaches a `default` ("Open") action to every reminder.
//! When the user activates it, the note's id is routed to the callback slot
//! (`ActivateSlot`) that the controller installs via
//! `ReminderHandle::set_on_activate` / `ReminderService::set_on_activate`.
//! The callback fires on the notification daemon's thread (notify-rust blocks
//! a worker thread in `wait_for_action`), so it must NOT touch GTK directly —
//! it is `Send + Sync` precisely so the controller can marshal onto the GTK
//! main thread over an mpsc channel, the SAME bridge the watcher and tray use:
//!
//! ```ignore
//! // controller.rs, right after start_default():
//! let (tx, rx) = std::sync::mpsc::channel::<String>();
//! reminders.set_on_activate(move |id| { let _ = tx.send(id.to_owned()); });
//! glib::timeout_add_local(Duration::from_millis(100), move || {
//!     while let Ok(id) = rx.try_recv() { /* ctrl.borrow_mut().focus_note(&id) */ }
//!     glib::ControlFlow::Continue
//! });
//! ```
//!
//! # Cargo.toml (integrator patch — the ONLY dependency change needed)
//!
//! ```toml
//! notify-rust = "4"                                   # D-Bus notifications (zbus backend, no C deps)
//! ezstickynotes-core = { path = "crates/ezstickynotes-core" }
//! ```
//!
//! `time` is NOT needed: the core re-exports it (`ezstickynotes_core::time`)
//! so the UI always uses the same version. Then add the module in
//! `src/app/mod.rs` (`pub mod reminder_service;`) and call [`start_default`]
//! from the composition root (see the integration hook in the PR description).

use std::sync::{Arc, Mutex};

use gtk::glib;

use ezstickynotes_core::notif::{describe_event, NotifError, Notifier};
use ezstickynotes_core::schedule::{SchedEvent, Scheduler};
use ezstickynotes_core::store::{default_notes_dir, FiredState, Store, StoreError};
use ezstickynotes_core::time::OffsetDateTime;

/// Poll cadence: one scheduler tick per minute; reminders are minute-precision
/// by design, so sub-second latency buys nothing.
const POLL_SECS: u32 = 60;

/// The controller-installed "focus/raise this note" callback. `Send + Sync`
/// because notify-rust invokes it from its own thread; the closure is expected
/// to marshal onto the GTK main thread (module header, "Click-to-open").
pub type ActivateFn = Box<dyn Fn(&str) + Send + Sync + 'static>;

/// Shared, late-settable slot for the [`ActivateFn`]. An `Arc` so the service,
/// the handle and the notify-rust worker thread can all hold a handle to the
/// one slot the controller fills in (possibly after startup — clicks before
/// that are simply dropped).
pub type ActivateSlot = Arc<Mutex<Option<ActivateFn>>>;

/// Delivery backend for one reminder. Split from the core [`Notifier`] trait
/// because click-to-open needs the note id, which the core trait's
/// `notify(summary, body)` signature cannot carry. Any plain [`Notifier`]
/// doubles as a reminder notifier by ignoring the click (that fallback is what
/// the test double exercises).
pub trait ReminderNotifier: Send + Sync + 'static {
    /// Deliver one reminder. `note_id` identifies the note to focus/raise when
    /// the user activates the notification; route that click through
    /// `on_activate` (the controller-installed callback slot).
    fn notify_reminder(
        &self,
        summary: &str,
        body: &str,
        note_id: &str,
        on_activate: &ActivateSlot,
    ) -> Result<(), NotifError>;
}

/// The Linux notifier: D-Bus notifications via `notify-rust`. Also implements
/// the core [`Notifier`] trait (plain form, no click action) so it can be used
/// anywhere a `Notifier` is expected.
pub struct DesktopNotifier;

impl Notifier for DesktopNotifier {
    fn notify(&self, summary: &str, body: &str) -> Result<(), NotifError> {
        show_notification(summary, body, None, None)
    }
}

impl ReminderNotifier for DesktopNotifier {
    fn notify_reminder(
        &self,
        summary: &str,
        body: &str,
        note_id: &str,
        on_activate: &ActivateSlot,
    ) -> Result<(), NotifError> {
        show_notification(summary, body, Some(note_id.to_string()), Some(on_activate.clone()))
    }
}

/// The bundled two-tone chime, played on fire. Written once to the cache dir
/// and handed to whatever player is available (paplay / pw-play / aplay);
/// a silent desktop (no audio server, no player) just skips it.
const NOTIFICATION_SOUND: &[u8] = include_bytes!("../../assets/sounds/notification.wav");

/// Best-effort chime on a detached thread: audio failures must never delay or
/// break the notification itself.
fn play_notification_sound() {
    std::thread::spawn(|| {
        let path = std::env::temp_dir().join("ezstickynotes-notification.wav");
        if let Err(e) = std::fs::write(&path, NOTIFICATION_SOUND) {
            eprintln!("[ezstickynotes] reminders: sound cache write failed: {e}");
            return;
        }
        for player in ["paplay", "pw-play", "aplay"] {
            match std::process::Command::new(player).arg(&path).output() {
                Ok(o) if o.status.success() => return,
                Ok(_) => continue, // player exists but failed (no audio server)
                Err(_) => continue, // player not installed
            }
        }
    });
}

/// Show one desktop notification, optionally with a "default" (Open) action
/// wired to `on_activate(note_id)`.
fn show_notification(
    summary: &str,
    body: &str,
    note_id: Option<String>,
    on_activate: Option<ActivateSlot>,
) -> Result<(), NotifError> {
    let mut notification = notify_rust::Notification::new();
    notification
        .summary(summary)
        .body(body)
        .appname("EZstickynotes")
        .icon("ezstickynotes")
        .timeout(notify_rust::Timeout::Default);
    if note_id.is_some() {
        // "default" is the action most daemons fire when the notification
        // BODY is clicked (not the close button).
        notification.action("default", "Open");
    }
    let handle = notification.show().map_err(|e| NotifError::Failed(e.to_string()))?;

    if let (Some(note_id), Some(on_activate)) = (note_id, on_activate) {
        // `wait_for_action` blocks its thread until the notification is closed,
        // so wait OFF the GTK main thread. The callback marshals to the GTK
        // thread itself (module header, "Click-to-open").
        std::thread::spawn(move || {
            handle.wait_for_action(|action: &str| {
                if action == "default" || action == "activate" {
                    if let Some(activate) =
                        on_activate.lock().expect("poisoned activate slot").as_ref()
                    {
                        activate(&note_id);
                    }
                }
            });
        });
    }
    Ok(())
}

/// The GUI-free reminder engine: store + scheduler + delivery. No glib/gtk
/// types in the public API — the glib glue lives in [`start`]/[`start_default`]
/// and the unit tests run without a display.
pub struct ReminderService {
    store: Store,
    scheduler: Scheduler,
    notifier: Box<dyn ReminderNotifier>,
    on_activate: ActivateSlot,
}

impl ReminderService {
    /// Build over an open store, seeding the scheduler's fire-once set from the
    /// persisted `FiredState` (so reminders already announced in a previous
    /// session never come back).
    pub fn new(store: Store) -> Self {
        let fired = store.load_fired();
        Self {
            scheduler: Scheduler::new(fired.fired),
            notifier: Box::new(DesktopNotifier),
            on_activate: Arc::new(Mutex::new(None)),
            store,
        }
    }

    /// Swap the delivery backend (alternative notifiers; the unit tests).
    pub fn with_notifier(mut self, notifier: Box<dyn ReminderNotifier>) -> Self {
        self.notifier = notifier;
        self
    }

    /// Install the notification-click callback (see [`ReminderHandle`]).
    pub fn set_on_activate(&self, f: impl Fn(&str) + Send + Sync + 'static) {
        *self.on_activate.lock().expect("poisoned activate slot") = Some(Box::new(f));
    }

    /// Fired keys so far (diagnostics / tests).
    pub fn fired_keys(&self) -> Vec<String> {
        self.scheduler.fired_keys()
    }

    /// Startup pass: mark every ALREADY-DUE reminder/todo as fired WITHOUT
    /// notifying, so a launch never replays yesterday's reminders. Returns how
    /// many were seeded.
    pub fn seed_startup(&mut self) -> Result<usize, StoreError> {
        self.seed_at(Self::now())
    }

    fn seed_at(&mut self, now: OffsetDateTime) -> Result<usize, StoreError> {
        let notes = self.store.load_notes();
        let events = self.scheduler.tick(&notes, now);
        if events.is_empty() {
            return Ok(0);
        }
        // Marked, never announced.
        self.persist_fired()?;
        Ok(events.len())
    }

    /// One poll cycle: fire everything newly due. Returns how many
    /// notifications were dispatched (0 most minutes).
    pub fn poll(&mut self) -> usize {
        self.poll_at(Self::now())
    }

    fn poll_at(&mut self, now: OffsetDateTime) -> usize {
        // Re-load from disk every tick, so edits made between polls (by the
        // app itself or any external editor) are honored: completing or
        // removing a todo cancels its pending fire for free.
        let notes = self.store.load_notes();
        let events = self.scheduler.tick(&notes, now);
        if events.is_empty() {
            return 0;
        }
        // RESTART SAFETY: persist the fired-state BEFORE any notification goes
        // out. If the write fails, skip the notification entirely rather than
        // announce something a restart would then re-announce.
        if let Err(e) = self.persist_fired() {
            eprintln!(
                "[ezstickynotes] reminders: could not persist fired-state ({e}); \
                 skipping {} notification(s) so they cannot repeat after a restart",
                events.len()
            );
            return 0;
        }
        for event in &events {
            self.deliver(event);
        }
        events.len()
    }

    /// Write the scheduler's full fired set to disk (atomic tmp + rename, via
    /// the store). One write per firing batch, not per notification.
    fn persist_fired(&self) -> Result<(), StoreError> {
        self.store.save_fired(&FiredState {
            fired: self.scheduler.fired_keys(),
        })
    }

    fn deliver(&self, event: &SchedEvent) {
        let note_id = match event {
            SchedEvent::NoteReminder { note_id, .. } | SchedEvent::TodoDue { note_id, .. } => {
                note_id
            }
        };
        let (summary, body) = describe_event(event);
        if let Err(e) = self.notifier.notify_reminder(&summary, &body, note_id, &self.on_activate) {
            eprintln!("[ezstickynotes] reminders: notification failed: {e}");
        }
        play_notification_sound();
    }

    /// UTC now — matches the core's `now_rfc3339` bookkeeping, and reminders
    /// are minute-precision, so the local-offset ambiguity is not worth it.
    fn now() -> OffsetDateTime {
        OffsetDateTime::now_utc()
    }
}

/// Keeps the reminder poll loop alive and carries the click-to-open slot to
/// the controller. Keep it alive for the app's lifetime, like `TrayHandle`.
pub struct ReminderHandle {
    /// The 60 s poll source. Dropping a `SourceId` does NOT stop the source in
    /// glib, so this is kept for explicit cancellation (`self._source.remove()`)
    /// rather than as an RAII guard.
    _source: glib::SourceId,
    on_activate: ActivateSlot,
}

impl ReminderHandle {
    /// Install the "user clicked the notification" callback; called with the id
    /// of the note to focus/raise. Runs on the notification daemon's thread —
    /// marshal to the GTK main thread (module header, "Click-to-open").
    pub fn set_on_activate(&self, f: impl Fn(&str) + Send + Sync + 'static) {
        *self.on_activate.lock().expect("poisoned activate slot") = Some(Box::new(f));
    }
}

/// Start the reminder service: seed already-due reminders as notified (no
/// re-announce at launch), then poll every [`POLL_SECS`] seconds on the GTK
/// main thread.
pub fn start(mut service: ReminderService) -> ReminderHandle {
    if let Err(e) = service.seed_startup() {
        eprintln!("[ezstickynotes] reminders: startup seed failed: {e}");
    }
    let on_activate = service.on_activate.clone();
    let source = glib::timeout_add_seconds_local(POLL_SECS, move || {
        let fired = service.poll();
        if fired > 0 {
            eprintln!("[ezstickynotes] reminders: fired {fired} notification(s)");
        }
        glib::ControlFlow::Continue
    });
    ReminderHandle { _source: source, on_activate }
}

/// One-call startup for the composition root: open the default notes store
/// (`$XDG_DATA_HOME/ezstickynotes/notes`, override with
/// `EZSTICKYNOTES_NOTES_DIR`), seed, install the poll.
///
/// NON-FATAL: returns `None` (with a log line) when the store cannot be
/// opened; the app runs normally without reminders, like the tray.
pub fn start_default() -> Option<ReminderHandle> {
    let dir = default_notes_dir();
    let store = match Store::open(dir.clone()) {
        Ok(store) => store,
        Err(e) => {
            eprintln!(
                "[ezstickynotes] reminders: cannot open notes store at {}: {e}; \
                 reminders disabled",
                dir.display()
            );
            return None;
        }
    };
    Some(start(ReminderService::new(store)))
}

#[cfg(test)]
mod tests {
    use super::*;

    use std::fs;
    use std::path::{Path, PathBuf};

    use ezstickynotes_core::time::format_description::well_known::Rfc3339;
    use ezstickynotes_core::time::Duration;
    use ezstickynotes_core::{Note, PaperColor};

    /// Test double: records every notification together with a snapshot of the
    /// on-disk fired-state taken AT SEND TIME — which is how the tests prove
    /// the mark-before-send ordering without a real notification daemon.
    #[derive(Clone)]
    struct RecordingNotifier {
        state_path: PathBuf,
        calls: Arc<Mutex<Vec<(String, String)>>>,
        state_at_send: Arc<Mutex<Vec<String>>>,
    }

    impl RecordingNotifier {
        fn new(state_path: PathBuf) -> Self {
            Self {
                state_path,
                calls: Arc::new(Mutex::new(Vec::new())),
                state_at_send: Arc::new(Mutex::new(Vec::new())),
            }
        }

        fn record(&self, summary: &str, body: &str) {
            self.calls
                .lock()
                .unwrap()
                .push((summary.to_string(), body.to_string()));
            let snapshot =
                fs::read_to_string(&self.state_path).unwrap_or_else(|_| "<no state file>".into());
            self.state_at_send.lock().unwrap().push(snapshot);
        }

        fn calls(&self) -> Vec<(String, String)> {
            self.calls.lock().unwrap().clone()
        }

        fn snapshots(&self) -> Vec<String> {
            self.state_at_send.lock().unwrap().clone()
        }
    }

    impl Notifier for RecordingNotifier {
        fn notify(&self, summary: &str, body: &str) -> Result<(), NotifError> {
            self.record(summary, body);
            Ok(())
        }
    }

    impl ReminderNotifier for RecordingNotifier {
        fn notify_reminder(
            &self,
            summary: &str,
            body: &str,
            _note_id: &str,
            _on_activate: &ActivateSlot,
        ) -> Result<(), NotifError> {
            self.record(summary, body);
            Ok(())
        }
    }

    /// Fresh scratch notes dir (same pattern as the core's own tests).
    fn tmp_store(tag: &str) -> Store {
        let dir = std::env::temp_dir()
            .join(format!("ezstickynotes-reminder-{tag}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        Store::open(dir).unwrap()
    }

    fn rfc3339(t: OffsetDateTime) -> String {
        t.format(&Rfc3339).unwrap()
    }

    /// Parse a fixed RFC 3339 instant for the injected-clock tests (parsed via
    /// the core's `time` re-export, so no direct `time` dependency is needed).
    fn at(s: &str) -> OffsetDateTime {
        OffsetDateTime::parse(s, &Rfc3339).unwrap()
    }

    /// A service over `dir` with a recording notifier; returns the service and
    /// the recorder handle (the recorder's snapshots prove mark-before-send).
    fn service_over(dir: &Path) -> (ReminderService, RecordingNotifier) {
        let recorder = RecordingNotifier::new(dir.join(".state.json"));
        let service = ReminderService::new(Store::open(dir.to_path_buf()).unwrap())
            .with_notifier(Box::new(recorder.clone()));
        (service, recorder)
    }

    #[test]
    fn fires_due_reminders_once_and_marks_them_before_sending() {
        let store = tmp_store("fire-once");
        let dir = store.dir.clone();

        let mut note = Note::new(PaperColor::Yellow);
        note.body = "# GP appointment\n".into();
        let past = OffsetDateTime::now_utc() - Duration::minutes(5);
        note.meta.remind.push(rfc3339(past));
        store.save_note(&mut note).unwrap();
        let key = format!("\"{}:reminder:{}\"", note.meta.id, rfc3339(past));

        let (mut svc, recorder) = service_over(&dir);

        let now = OffsetDateTime::now_utc();
        assert_eq!(svc.poll_at(now), 1);

        // The notification went out …
        let calls = recorder.calls();
        assert_eq!(calls.len(), 1);
        assert_eq!(calls[0].0, "Reminder: GP appointment");
        assert_eq!(calls[0].1, "Time is up on this sticky note.");
        // … and the fired-state was ALREADY on disk when it did (the snapshot
        // is taken inside the notifier, i.e. after the mark).
        assert!(
            recorder.snapshots()[0].contains(&key),
            "fired-state must be persisted before the notification is sent"
        );

        // Second tick: fire-once, nothing new.
        assert_eq!(svc.poll_at(now), 0);
        assert_eq!(recorder.calls().len(), 1);

        // Restart: a fresh service over the same store must not re-announce.
        let (mut svc2, recorder2) = service_over(&dir);
        assert_eq!(svc2.poll_at(now + Duration::minutes(1)), 0);
        assert!(recorder2.calls().is_empty());
    }

    #[test]
    fn startup_seed_marks_already_due_without_announcing() {
        let store = tmp_store("seed");
        let dir = store.dir.clone();

        // One reminder already overdue by years, one still in the future.
        let mut past_note = Note::new(PaperColor::Rose);
        past_note.body = "# Old reminder\n".into();
        past_note.meta.remind.push("2020-01-01T09:00:00Z".to_string());
        store.save_note(&mut past_note).unwrap();

        let mut future_note = Note::new(PaperColor::Sky);
        future_note.body = "# Future reminder\n".into();
        future_note
            .meta
            .remind
            .push("2400-01-02T09:00:00Z".to_string());
        store.save_note(&mut future_note).unwrap();

        let (mut svc, recorder) = service_over(&dir);

        let now = OffsetDateTime::now_utc();
        // Seeded exactly the already-due one, silently.
        assert_eq!(svc.seed_startup().unwrap(), 1);
        assert!(recorder.calls().is_empty());

        // The seed is persisted: a fresh service (≈ restart) loads it, so the
        // overdue reminder never announces, not even on later polls.
        let (mut svc2, recorder2) = service_over(&dir);
        assert!(
            svc2.fired_keys().iter().any(|k| k.starts_with(&past_note.meta.id)),
            "seeded key must be in the persisted fired-state"
        );
        assert_eq!(svc2.poll_at(now + Duration::minutes(1)), 0);
        assert!(recorder2.calls().is_empty());

        // … but the future reminder is NOT swallowed by the seed: it fires
        // normally once its time has come.
        assert_eq!(svc.poll_at(at("2400-01-02T09:00:01Z")), 1);
        assert_eq!(recorder.calls().len(), 1);
        assert_eq!(recorder.calls()[0].0, "Reminder: Future reminder");
    }

    #[test]
    fn completing_a_todo_cancels_its_pending_fire() {
        let store = tmp_store("todo-cancel");
        let dir = store.dir.clone();

        // Two open todos due on different days: one to keep, one to complete
        // before it comes due.
        let mut note = Note::new(PaperColor::Mint);
        note.body = "- [ ] keep me @due(2400-01-02)\n- [ ] cancel me @due(2400-02-02)\n".into();
        store.save_note(&mut note).unwrap();

        let (mut svc, recorder) = service_over(&dir);

        assert_eq!(svc.poll_at(at("2400-01-01T00:00:00Z")), 0);
        assert!(recorder.calls().is_empty());

        // Complete "cancel me" before its due date.
        let mut loaded = store.load_notes();
        assert_eq!(loaded.len(), 1);
        loaded[0].body =
            "- [ ] keep me @due(2400-01-02)\n- [x] cancel me @due(2400-02-02)\n".into();
        store.save_note(&mut loaded[0]).unwrap();

        // The kept todo still fires on time …
        assert_eq!(svc.poll_at(at("2400-01-02T09:00:01Z")), 1);
        assert_eq!(recorder.calls()[0].0, "Todo due: keep me");
        // … and the completed one never does.
        assert_eq!(svc.poll_at(at("2400-02-03T00:00:00Z")), 0);
        assert_eq!(recorder.calls().len(), 1);
    }

    #[test]
    fn removing_a_note_cancels_its_pending_fire() {
        let store = tmp_store("note-cancel");
        let dir = store.dir.clone();

        // Two notes with future reminders: one stays, one is deleted before
        // its reminder comes due.
        let mut keep = Note::new(PaperColor::Peach);
        keep.body = "# Keep me\n".into();
        keep.meta.remind.push("2400-01-02T09:00:00Z".to_string());
        store.save_note(&mut keep).unwrap();

        let mut drop = Note::new(PaperColor::Yellow);
        drop.body = "# Delete me\n".into();
        drop.meta.remind.push("2400-03-02T09:00:00Z".to_string());
        store.save_note(&mut drop).unwrap();

        let (mut svc, recorder) = service_over(&dir);

        assert_eq!(svc.poll_at(at("2400-01-01T00:00:00Z")), 0);

        store.delete_note(&drop.meta.id).unwrap();

        // The surviving note still fires on time …
        assert_eq!(svc.poll_at(at("2400-01-02T09:00:01Z")), 1);
        assert_eq!(recorder.calls()[0].0, "Reminder: Keep me");
        // … and the removed note's reminder never fires.
        assert_eq!(svc.poll_at(at("2400-03-03T00:00:00Z")), 0);
        assert_eq!(recorder.calls().len(), 1);
    }
}
