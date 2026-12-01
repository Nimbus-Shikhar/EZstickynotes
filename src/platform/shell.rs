//! Platform shell abstraction — the seam for the Windows and macOS ports.
//!
//! The GTK frontend (render.rs, controller.rs) must never call
//! `gtk4_layer_shell` directly; every compositor/OS-specific window operation
//! goes through this trait. The Linux/Wayland implementation lives in
//! [`LinuxShell`] and delegates to `gtk4-layer-shell`. Future ports implement
//! the same operations natively:
//!
//! | Operation            | Wayland (current)            | Windows                     | macOS                        |
//! |----------------------|------------------------------|-----------------------------|------------------------------|
//! | surface create       | layer-shell `ApplicationWindow` | `WS_EX_TOPMOST` frameless `HWND` | `NSWindow` + `NSVisualEffectView` |
//! | `set_layer`          | `zwlr_layer_shell_v1`        | `SetWindowPos(HWND_TOPMOST)` | `NSWindow.level`             |
//! | `set_keyboard_mode`  | layer-shell keyboard interactivity | `SetFocus`/`SetActiveWindow` | `makeKeyWindow`           |
//! | input region         | `gdk_surface.set_input_region` | `SetWindowRgn`/`WS_EX_TRANSPARENT` | `setIgnoresMouseEvents` |
//! | monitor list         | `gdk::Display::monitors`     | `EnumDisplayMonitors`       | `NSScreen.screens`           |
//!
//! Ports live in `frontends/<os>/` (or here for the trait impls) and must keep
//! the golden rule: GUI crates never leak types into the logic crates
//! (`ezstickynotes-core`, `smart-paste`).

use gtk::prelude::*;
use gtk4_layer_shell::KeyboardMode;

use crate::platform::surfaces::Surf;

/// A note surface's layer — re-exported from [`crate::platform::surfaces`].
pub use crate::platform::surfaces::SurfaceLayer;

/// The operations the frontend needs from the platform's window system.
/// One implementation per OS; the GTK widget tree itself stays shared.
pub trait PlatformShell {
    /// Enumerate the monitors the notes can be placed on, in a stable order.
    fn list_monitors(&self) -> Vec<MonitorInfo>;

    /// Create one transparent, frameless surface on the given monitor+layer.
    fn create_surface(&self, app: &gtk::Application, monitor: usize, layer: SurfaceLayer) -> Surf;

    /// Raise/lower a note's host surface (drag lift, bring-to-front).
    fn set_layer(&self, surface: &Surf, layer: SurfaceLayer);

    /// Whether the surface accepts keyboard input right now.
    fn set_keyboard_mode(&self, surface: &Surf, mode: KeyboardMode);
}

/// One monitor's identity + geometry, in surface coordinates.
#[derive(Clone, Debug)]
pub struct MonitorInfo {
    pub name: String,
    pub x: i32,
    pub y: i32,
    pub w: i32,
    pub h: i32,
}

/// The Linux/Wayland implementation: delegates to gtk4-layer-shell.
pub struct LinuxShell;

impl PlatformShell for LinuxShell {
    fn list_monitors(&self) -> Vec<MonitorInfo> {
        let display = gtk::gdk::Display::default().expect("no GDK display");
        let monitors = display.monitors();
        (0..monitors.n_items())
            .filter_map(|i| monitors.item(i).and_downcast::<gtk::gdk::Monitor>())
            .map(|m| {
                let g = m.geometry();
                MonitorInfo {
                    // Explicit trait call: the blanket prelude makes `.name()`
                    // ambiguous between MonitorExt and EventControllerExt.
                    // `name` is a property in gdk4 0.11 (not a MonitorExt method).
                    name: m
                        .property::<Option<String>>("name")
                        .unwrap_or_else(|| "unnamed".to_string()),
                    x: g.x(),
                    y: g.y(),
                    w: g.width(),
                    h: g.height(),
                }
            })
            .collect()
    }

    fn create_surface(
        &self,
        app: &gtk::Application,
        monitor: usize,
        layer: SurfaceLayer,
    ) -> Surf {
        Surf::build(app, monitor, layer, "ezstickynotes")
    }

    fn set_layer(&self, surface: &Surf, layer: SurfaceLayer) {
        surface.set_layer(layer);
    }

    fn set_keyboard_mode(&self, surface: &Surf, mode: KeyboardMode) {
        surface.set_keyboard_mode(mode);
    }
}
