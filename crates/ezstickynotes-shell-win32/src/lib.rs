//! # ezstickynotes-shell-win32 — the Windows backend of the `PlatformShell` seam
//!
//! Native win32 implementation of the operations abstracted by
//! `src/platform/shell.rs` (`PlatformShell`) in the EZstickynotes workspace.
//! This crate is **platform/GUI-side only**: it never leaks types into (and
//! does not depend on) the logic crates `ezstickynotes-core` and `smart-paste`
//! — the golden rule is preserved because the dependency direction is
//! strictly `frontend -> this crate -> win32`, never into the core.
//!
//! ## Operation mapping (mirror of the table in `src/platform/shell.rs`)
//!
//! | `PlatformShell` op           | This crate (win32)                                   |
//! |------------------------------|------------------------------------------------------|
//! | surface create               | `CreateWindowExW`: `WS_POPUP` + `WS_EX_TOPMOST` + `WS_EX_TOOLWINDOW` + `WS_EX_NOACTIVATE` + `WS_EX_LAYERED` |
//! | `set_layer(Front)`           | `SetWindowPos(HWND_TOPMOST)`                          |
//! | `set_layer(Desktop)`         | `SetWindowPos(HWND_NOTOPMOST)` then `HWND_BOTTOM` (Win32 has no below-windows layer; see `shell` docs) |
//! | `set_keyboard_mode`          | `SetFocus` / `SetActiveWindow`; `None` = keep `WS_EX_NOACTIVATE` and drop focus |
//! | input region                 | `WS_EX_TRANSPARENT` toggle (`set_click_through`) — whole-window stand-in for Wayland's per-region input shapes |
//! | monitor list                 | `EnumDisplayMonitors` + `GetMonitorInfoW(MONITORINFOEXW)` |
//!
//! ## How the GTK frontend consumes this crate on Windows
//!
//! The GTK widget tree stays shared (render.rs / controller.rs are untouched).
//! On Windows the bridge between a GTK window and this crate is the native
//! surface handle:
//!
//! 1. Add the `gdk4-win32` dependency to the frontend, version-matched to the
//!    `gtk4` crate (the app uses `gtk 0.11`, so `gdk4-win32 = "0.11"`):
//!    ```toml
//!    gdk4-win32 = "0.11"
//!    ```
//! 2. Downcast the window's surface and take the `HWND`:
//!    ```ignore
//!    use gdk4_win32::prelude::Win32Surface;
//!    use windows::Win32::Foundation::HWND;
//!    use ezstickynotes_shell_win32::shell::WinSurface;
//!
//!    let gdk_surface = window.surface().expect("realized window");
//!    let hwnd = gdk_surface.native_handle();          // gdk4-win32's HWND
//!    let surf = WinSurface::borrowing(HWND(hwnd.0));  // HWND is a transparent
//!    // wrapper over *mut c_void, so field-copying `.0` across windows-crate
//!    // versions is the intended, safe bridge.
//!    ```
//! 3. Call the mirrored operations on that handle. The recommended
//!    integration is **GTK-first**: let GTK/gdk create and own the window
//!    (rendering, input, DnD all keep working), then use this crate only for
//!    the window-manager attributes GTK cannot express on Windows —
//!    `set_layer`, `set_keyboard_mode`, `set_click_through` — and
//!    `list_monitors()` for placement. `create_surface()` (a fully native
//!    `HWND` owned by this crate) exists for a future non-GTK frontend or for
//!    aux windows (quick-capture popup); do **not** mix one owner for a given
//!    `HWND` — `WinSurface::borrowing` never destroys the window, only
//!    `WinSurface::owned` (from `create_surface`) does, via `Drop`.
//! 4. No extra message pump is needed on the GTK path: the GTK main loop on
//!    Windows already pumps the Win32 event loop, so `WM_*` messages for the
//!    borrowed `HWND` are dispatched. For `create_surface()` windows on a
//!    non-GTK thread you must pump messages yourself (`GetMessageW` loop).
//!
//! ### gdk4-win32 dependency note
//!
//! `gdk4-win32` is **required** by the frontend on Windows builds (it is the
//! only supported way to reach the `HWND` of a GDK surface; raw
//! `gdk_surface.set_opaque_region`-style APIs do not exist for Win32). Gate it
//! like the rest of this crate:
//! `[target.'cfg(windows)'.dependencies] gdk4-win32 = "0.11"`.
//!
//! ## Dependency choices (notifications / tray / autostart)
//!
//! - **Toast: the `windows` crate (WinRT), not `tauri-winrt-notification`.**
//!   This crate already links `windows` for the shell layer; adding
//!   `tauri-winrt-notification` would pull a second WinRT projection of the
//!   same `Windows.UI.Notifications` namespace with its own pinned `windows`
//!   version (duplicate bindings, version-unification risk) while adding
//!   nothing we need. Raw WinRT via `windows` also gives full control of the
//!   toast XML (actions, sounds, scenario). See [`notify`].
//! - **Tray: the `tray-icon` crate.** Purpose-built, actively maintained,
//!   wraps `Shell_NotifyIconW` + popup menus correctly (DPI, hidden-window
//!   message sink). See [`tray`].
//! - **Autostart: the `winreg` crate** writing the per-user
//!   `HKCU\...\CurrentVersion\Run` value (the Windows analogue of the
//!   systemd user unit used on Linux). See [`autostart`].
//!
//! ## Threading rules (Win32)
//!
//! Every window must be created, manipulated and destroyed on the same
//! thread. GTK runs its windows on the main thread; call the borrowed-handle
//! operations from the GTK main loop (or `glib::idle_add_local`). The toast
//! API requires an initialized COM apartment on the calling thread
//! (GTK already initializes COM on the main thread on Windows; for other
//! threads call `CoInitializeEx(COINIT_APARTMENTTHREADED)` first).

#![warn(missing_docs)]

pub mod autostart;
#[cfg(windows)]
pub mod shell;
pub mod tray;
pub mod notify;
pub mod types;
