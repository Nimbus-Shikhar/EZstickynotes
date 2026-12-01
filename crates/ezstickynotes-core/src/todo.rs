//! Todo extraction from markdown task-list items.
//!
//! A todo is any line of the form
//!
//! ```text
//! - [ ] buy oat milk @due(2026-12-05 14:30)
//! - [x] ship v0.1
//! ```
//!
//! The `@due(...)` stamp accepts `YYYY-MM-DD`, `YYYY-MM-DD HH:MM` or
//! `YYYY-MM-DDTHH:MM` (date-only dues fire at 09:00 local). Due stamps are
//! plain text, so the notes stay readable anywhere that understands markdown
//! task lists.

use time::format_description::FormatItem;
use time::macros::format_description;
use time::OffsetDateTime;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TodoItem {
    /// 0-based line index in the note body.
    pub line: usize,
    /// Display text (the `@due(...)` stamp is stripped).
    pub text: String,
    pub done: bool,
    pub due: Option<OffsetDateTime>,
}

const DATE_ONLY: &[FormatItem] = format_description!("[year]-[month]-[day]");
const DATETIME: &[FormatItem] = format_description!("[year]-[month]-[day] [hour]:[minute]");

/// Parse all todo items out of a note body.
pub fn parse_todos(body: &str) -> Vec<TodoItem> {
    let mut out = Vec::new();
    for (i, line) in body.lines().enumerate() {
        let trimmed = line.trim_start();
        let (done, rest) = if let Some(r) = trimmed.strip_prefix("- [x] ") {
            (true, r)
        } else if let Some(r) = trimmed.strip_prefix("- [X] ") {
            (true, r)
        } else if let Some(r) = trimmed.strip_prefix("- [ ] ") {
            (false, r)
        } else {
            continue;
        };
        let (text, due) = extract_due(rest);
        out.push(TodoItem {
            line: i,
            text: text.trim().to_string(),
            done,
            due,
        });
    }
    out
}

/// Pull a trailing `@due(...)` stamp out of a todo line.
fn extract_due(rest: &str) -> (String, Option<OffsetDateTime>) {
    let Some(at) = rest.find("@due(") else {
        return (rest.to_string(), None);
    };
    if !rest[at..].starts_with("@due(") {
        return (rest.to_string(), None);
    }
    let inner = &rest[at + 5..];
    let Some(close) = inner.find(')') else {
        return (rest.to_string(), None);
    };
    let spec = inner[..close].trim();
    let head = &rest[..at];
    let due = parse_due(spec);
    (format!("{head}{}", inner[close + 1..].trim_start()), due)
}

/// Parse a due-date spec. Date-only dues are nudged to 09:00.
pub fn parse_due(spec: &str) -> Option<OffsetDateTime> {
    let spec = spec.trim();
    if let Ok(d) = time::Date::parse(spec, DATE_ONLY) {
        let t = d.with_time(time::Time::from_hms(9, 0, 0).ok()?);
        return Some(t.assume_utc());
    }
    let parsed = spec.replace('T', " ");
    if let Ok(t) = time::PrimitiveDateTime::parse(&parsed, DATETIME) {
        return Some(t.assume_utc());
    }
    None
}

/// Toggle the `[ ]`/`[x]` marker on one body line. Returns the new body.
pub fn toggle(body: &str, line: usize) -> Option<String> {
    let mut lines: Vec<String> = body.lines().map(str::to_string).collect();
    let target = lines.get_mut(line)?;
    let t = target.trim_start();
    let new_marker = if t.starts_with("- [ ] ") {
        "- [x] "
    } else if t.starts_with("- [x] ") || t.starts_with("- [X] ") {
        "- [ ] "
    } else {
        return None;
    };
    let indent_len = target.len() - t.len();
    let rest = t[6..].to_string();
    *target = format!("{}{}{}", " ".repeat(indent_len), new_marker, rest);
    let mut out = lines.join("\n");
    if body.ends_with('\n') {
        out.push('\n');
    }
    Some(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_todos_with_due() {
        let body = "# List\n\n- [ ] milk @due(2026-12-05)\n- [x] done thing\n- not a todo\n- [ ] write docs @due(2026-12-24T18:30)\n";
        let todos = parse_todos(body);
        assert_eq!(todos.len(), 3);
        assert_eq!(todos[0].text, "milk");
        assert!(!todos[0].done);
        assert!(todos[0].due.is_some());
        assert_eq!(todos[0].due.unwrap().day(), 5);
        assert_eq!(todos[0].due.unwrap().hour(), 9); // date-only -> 09:00
        assert!(todos[1].done);
        assert_eq!(todos[1].text, "done thing");
        assert_eq!(todos[2].text, "write docs");
        assert_eq!(todos[2].due.unwrap().hour(), 18);
    }

    #[test]
    fn toggle_roundtrip() {
        let body = "- [ ] alpha\n- [x] beta\n";
        let once = toggle(body, 0).unwrap();
        assert_eq!(once, "- [x] alpha\n- [x] beta\n");
        let twice = toggle(&once, 0).unwrap();
        assert_eq!(twice, body);
        // toggling a done item back
        let back = toggle(body, 1).unwrap();
        assert_eq!(back, "- [ ] alpha\n- [ ] beta\n");
    }

    #[test]
    fn toggle_preserves_indentation_and_trailing_text() {
        let body = "  - [ ] pay rent @due(2026-12-01 09:00) #urgent\n";
        let toggled = toggle(body, 0).unwrap();
        assert_eq!(toggled, "  - [x] pay rent @due(2026-12-01 09:00) #urgent\n");
    }

    #[test]
    fn no_due_means_none() {
        let todos = parse_todos("- [ ] walk the dog\n");
        assert_eq!(todos[0].due, None);
        assert_eq!(todos[0].text, "walk the dog");
    }
}
