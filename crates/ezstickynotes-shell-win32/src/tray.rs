//! System tray icon + menu (Windows) — via the **`tray-icon`** crate.
//!
//! `tray-icon` wraps `Shell_NotifyIconW` with the correct hidden message
//! window, DPI-aware icons and the popup-menu dance (`SetForegroundWindow`
//! before `TrackPopupMenu`, the classic tray-menu focus pitfall) — exactly
//! the parts that are easy to get subtly wrong by hand, and the direct
//! analogue of the `ksni` tray used on Linux.
//!
//! ## Real implementation path (stub level here)
//!
//! 1. `create_tray` builds the icon + menu and returns a handle that must be
//!    kept alive for the tray to stay visible (dropping it removes the icon).
//! 2. Menu events are polled from `tray_icon::menu::MenuEvent::receiver()` —
//!    on the GTK-first path, pump them from a `glib::idle_add_local` (or map
//!    the channel into the GLib main context); each `MenuItem` gets a unique
//!    id (`with_id`) so the handler can dispatch Show/Hide/Quit.
//! 3. The tray needs a Win32 message pump on its thread. The GTK main loop
//!    pumps the Win32 event loop on the main thread, so creating the tray on
//!    the main thread is sufficient there; on a dedicated thread you must run
//!    a `GetMessageW` loop yourself.
//! 4. A real icon replaces [`placeholder_icon_rgba`] (embed the app icon with
//!    `include_bytes!` + an RGBA decode, mirroring `src/platform/user_assets.rs`).

/// Generate a placeholder tray icon: a `size`×`size` sticky-note yellow
/// square with a darker fold corner. Pure and host-safe so the exact byte
/// layout can be unit-tested off-Windows; the real icon replaces this.
pub fn placeholder_icon_rgba(size: u32) -> Vec<u8> {
    let mut rgba = Vec::with_capacity((size * size * 4) as usize);
    for y in 0..size {
        for x in 0..size {
            // Fold corner: bottom-right triangle darker.
            let folded = (x + y) as i64 > 2 * size as i64 - size as i64 / 3 - 2;
            let (r, g, b) = if folded { (214, 158, 46) } else { (252, 211, 77) };
            rgba.extend_from_slice(&[r, g, b, 255]);
        }
    }
    rgba
}

/// The tray handle: keep it alive for the tray icon to stay visible
/// (dropping it removes the icon, mirroring `ksni`'s menu lifetime on Linux).
#[cfg(windows)]
pub struct Tray {
    /// Held (never read) purely to keep the tray icon alive; dropping the
    /// `Tray` removes the icon from the notification area.
    #[allow(dead_code)]
    inner: tray_icon::TrayIcon,
    // The menu items must outlive the menu's use; muda items are refcounted,
    // but holding them here makes the Show/Hide/Quit wiring explicit.
    _items: TrayMenuItems,
}

/// The menu items the real event loop dispatches on
/// (`tray_icon::menu::MenuEvent` carries each item's id).
#[cfg(windows)]
pub struct TrayMenuItems {
    show: tray_icon::menu::MenuItem,
    hide: tray_icon::menu::MenuItem,
    quit: tray_icon::menu::MenuItem,
}

/// Error surfaced by [`create_tray`]: `tray-icon` 0.27 uses distinct error
/// types for icon decoding, menu building and platform calls, with no common
/// `From` conversions, so we normalize them here.
#[cfg(windows)]
#[derive(Debug)]
pub enum TrayError {
    /// The placeholder/embedded icon bytes were rejected.
    Icon(tray_icon::BadIcon),
    /// Building or populating the menu failed.
    Menu(tray_icon::menu::Error),
    /// The platform call (Shell_NotifyIconW) failed.
    Platform(tray_icon::Error),
}

#[cfg(windows)]
impl std::fmt::Display for TrayError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            TrayError::Icon(e) => write!(f, "tray icon: {e}"),
            TrayError::Menu(e) => write!(f, "tray menu: {e}"),
            TrayError::Platform(e) => write!(f, "tray platform: {e}"),
        }
    }
}

#[cfg(windows)]
impl std::error::Error for TrayError {}

/// Create the tray icon with the Show/Hide/Quit menu (stub level: the menu is
/// built and attached, but events are not wired; see the module docs).
#[cfg(windows)]
pub fn create_tray(tooltip: &str) -> Result<Tray, TrayError> {
    use tray_icon::menu::{Menu, MenuItem, PredefinedMenuItem};
    use tray_icon::TrayIconBuilder;

    let icon = tray_icon::Icon::from_rgba(placeholder_icon_rgba(32), 32, 32)
        .map_err(TrayError::Icon)?;
    let items = TrayMenuItems {
        show: MenuItem::new("Show notes", true, None),
        hide: MenuItem::new("Hide notes", true, None),
        quit: MenuItem::new("Quit", true, None),
    };
    let menu = Menu::new();
    menu.append(&items.show).map_err(TrayError::Menu)?;
    menu.append(&items.hide).map_err(TrayError::Menu)?;
    menu.append(&PredefinedMenuItem::separator())
        .map_err(TrayError::Menu)?;
    menu.append(&items.quit).map_err(TrayError::Menu)?;

    let inner = TrayIconBuilder::new()
        .with_tooltip(tooltip)
        .with_icon(icon)
        .with_menu(Box::new(menu))
        .build()
        .map_err(TrayError::Platform)?;
    Ok(Tray {
        inner,
        _items: items,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn placeholder_icon_has_rgba_layout() {
        let rgba = placeholder_icon_rgba(16);
        assert_eq!(rgba.len(), 16 * 16 * 4);
        // Fully opaque.
        assert!(rgba.chunks_exact(4).all(|px| px[3] == 255));
        // Contains both palette colors (base + fold corner).
        assert!(rgba.chunks_exact(4).any(|px| px[0] == 252 && px[1] == 211));
        assert!(rgba.chunks_exact(4).any(|px| px[0] == 214 && px[1] == 158));
    }
}
