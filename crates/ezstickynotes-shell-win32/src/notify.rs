//! Toast notifications (Windows) — WinRT via the **`windows` crate**.
//!
//! ## Choice: `windows`-crate WinRT, not `tauri-winrt-notification`
//!
//! The shell half of this crate already links the `windows` crate; using its
//! WinRT projections keeps exactly one WinRT binding set in the tree.
//! `tauri-winrt-notification` would add a second projection of the same
//! `Windows.UI.Notifications` namespace with its own pinned `windows`/`windows-core`
//! versions (duplicate bindings, version-unification risk across the
//! workspace) while providing only a thin wrapper over the exact three calls
//! below. Raw WinRT also gives full control of the toast XML (actions,
//! sounds, `scenario`), which the wrapper does not expose.
//!
//! ## Real implementation path (stub level here)
//!
//! 1. The app needs an **AppUserModelID** (AUMID) that is visible to the
//!    Shell — for an unpackaged app this means either a Start-menu shortcut
//!    with `System.AppUserModel.ID` set (created by the installer), or a
//!    registered package identity. Until then `show_toast` uses the AUMID
//!    string passed in; Windows silently drops toasts for unknown AUMIDs.
//!    This is the single biggest gap vs. the Linux `notify-rust` path.
//! 2. The calling thread must have an initialized COM apartment
//!    (`CoInitializeEx(COINIT_APARTMENTTHREADED)`); the GTK main loop already
//!    initializes COM on the main thread on Windows.
//! 3. `show_toast` builds the toast XML (see [`toast_xml`]), loads it into an
//!    `XmlDocument`, wraps it in a `ToastNotification` and shows it through
//!    `ToastNotificationManager::CreateToastNotifierWithId(aumid)`.
//! 4. Buttons/actions would be added as `<action>` elements plus
//!    `ToastNotification.add_Activated` event handlers (not in the stub).

/// XML-escape a string for embedding in toast template text.
pub fn escape_xml(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for c in s.chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&apos;"),
            _ => out.push(c),
        }
    }
    out
}

/// Build the `ToastGeneric` toast XML for a title/body pair
/// (pure; the WinRT call site loads this with `XmlDocument::LoadXml`).
pub fn toast_xml(title: &str, body: &str) -> String {
    format!(
        "<toast><visual><binding template=\"ToastGeneric\">\
         <text>{}</text><text>{}</text>\
         </binding></visual></toast>",
        escape_xml(title),
        escape_xml(body)
    )
}

/// Show a toast notification for the app identified by `app_id` (AUMID).
///
/// Stub level: compiles and is the real call shape; see the module docs for
/// the AUMID prerequisite. Mirrors `notify-rust` usage on Linux
/// (`Notification::new().summary(title).body(body).show()`).
#[cfg(windows)]
pub fn show_toast(app_id: &str, title: &str, body: &str) -> windows::core::Result<()> {
    use windows::Data::Xml::Dom::XmlDocument;
    use windows::UI::Notifications::{ToastNotification, ToastNotificationManager};

    let xml = XmlDocument::new()?;
    xml.LoadXml(&windows::core::HSTRING::from(toast_xml(title, body)))?;
    let toast = ToastNotification::CreateToastNotification(&xml)?;
    let notifier =
        ToastNotificationManager::CreateToastNotifierWithId(&windows::core::HSTRING::from(app_id))?;
    notifier.Show(&toast)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn toast_xml_escapes_markup() {
        let xml = toast_xml("a<b>&c", "line\n\"quoted\"");
        assert!(xml.contains("<text>a&lt;b&gt;&amp;c</text>"));
        assert!(xml.contains("<text>line\n&quot;quoted&quot;</text>"));
        assert!(xml.starts_with("<toast>"));
        assert!(xml.ends_with("</toast>"));
    }

    #[test]
    fn toast_xml_plain_text_passthrough() {
        let xml = toast_xml("Title", "Body");
        assert!(xml.contains("<text>Title</text><text>Body</text>"));
    }
}
