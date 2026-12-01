//! Win32 implementation of the `PlatformShell` operations
//! (mirror of `src/platform/shell.rs::PlatformShell`, minus the gtk types).
//!
//! **This whole module is `#[cfg(windows)]`** — it links user32/gdi32 through
//! the `windows` crate and must never be compiled (let alone run) on the
//! Linux dev boxes.
//!
//! ## The mirror surface
//!
//! `PlatformShell` (gtk-flavoured)            → this module (win32-flavoured)
//! - `list_monitors(&self)`                   → [`list_monitors()`]
//! - `create_surface(&self, &Application, usize, SurfaceLayer)`
//!                                            → [`create_surface(hinstance, monitor, layer, title)`]
//!   (the `gtk::Application` parameter becomes the Win32 `HINSTANCE` every
//!   window class must be registered against; everything else is 1:1)
//! - `set_layer(&self, &Surf, SurfaceLayer)`  → [`set_layer(&WinSurface, SurfaceLayer)`]
//! - `set_keyboard_mode(&self, &Surf, KeyboardMode)`
//!                                            → [`set_keyboard_mode(&WinSurface, KeyboardMode)`]
//! - (input region, gtk-only concept)         → [`set_click_through(&WinSurface, bool)`]
//!   whole-window `WS_EX_TRANSPARENT` toggle standing in for Wayland's
//!   per-region input shapes.
//!
//! [`Win32Shell`] bundles the same operations behind a local
//! [`PlatformShellWin`] trait so a future `PlatformShell for Win32Shell`
//! adapter in the frontend crate is a mechanical shim.
//!
//! ## Surface creation details
//!
//! - Class `EZstickyNoteHost` is registered once per process
//!   (`RegisterClassW`, `WNDPROC = DefWindowProcW`); the note windows are
//!   plain message hosts — all painting/input belongs to the GTK widget tree
//!   on the GTK-first path, or to a future renderer on the native path.
//! - Style: [`crate::types::base_window_style`] (`WS_POPUP`) +
//!   [`crate::types::base_ex_style`] (`WS_EX_TOOLWINDOW | WS_EX_LAYERED |
//!   WS_EX_NOACTIVATE`). The window is created **hidden**; call [`show`]
//!   (`ShowWindow(SW_SHOWNOACTIVATE)`) when ready.
//! - Position/size: the target monitor's geometry from
//!   [`list_monitors`] in virtual-desktop coordinates.
//! - `WS_EX_LAYERED` is activated with `SetLayeredWindowAttributes(LWA_ALPHA,
//!   255)` so per-window opacity can be dialed later without re-creating the
//!   window.
//!
//! ## Keyboard focus policy
//!
//! `WS_EX_NOACTIVATE` means clicking a note never steals focus from the
//! user's work (the Windows analogue of Wayland keyboard-mode `None`).
//! [`KeyboardMode::Exclusive`] grants focus programmatically
//! (`SetFocus` + `SetActiveWindow`) — e.g. when the user starts typing into a
//! note via the tray menu. [`KeyboardMode::OnDemand`] is the same mechanism,
//! triggered from the click handler instead of up front. Note the Win32
//! constraint: `SetFocus` only works for windows of the calling thread.
//!
//! All functions in this module must be called on the thread that owns the
//! window (the GTK main thread on the GTK-first path).

use std::sync::OnceLock;

use windows::core::{BOOL, Error, HSTRING, PCWSTR, Result};
use windows::Win32::Foundation::{
    COLORREF, E_BOUNDS, HINSTANCE, HWND, LPARAM, LRESULT, RECT, WPARAM,
};
use windows::Win32::Graphics::Gdi::{
    EnumDisplayMonitors, GetMonitorInfoW, HDC, HMONITOR, MONITORINFOEXW, MONITORINFO,
};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::Input::KeyboardAndMouse::{SetFocus, SetActiveWindow};
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, DestroyWindow, GetWindowLongPtrW, RegisterClassW,
    SetLayeredWindowAttributes, SetWindowLongPtrW, SetWindowPos, ShowWindow,
    SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOSIZE, SW_SHOWNOACTIVATE, WINDOW_EX_STYLE, WINDOW_STYLE,
    WNDCLASSW, GWL_EXSTYLE, HWND_BOTTOM, HWND_NOTOPMOST, HWND_TOPMOST, LWA_ALPHA, SW_HIDE,
};

use crate::types::{
    base_ex_style, base_window_style, style_bits, toggle_style_bit, KeyboardMode, MonitorInfo,
    SurfaceLayer, ZOrder,
};

/// The window class registered for note host windows (UTF-16, lazily built
/// once; the `HSTRING` lives in the static so the pointer stays valid).
const CLASS_NAME_STR: &str = "EZstickyNoteHost";
static CLASS_NAME: OnceLock<HSTRING> = OnceLock::new();

/// Borrowed `PCWSTR` for [`CLASS_NAME_STR`], valid for the process lifetime.
fn class_name() -> PCWSTR {
    let s = CLASS_NAME.get_or_init(|| HSTRING::from(CLASS_NAME_STR));
    PCWSTR::from_raw(s.as_ptr())
}

/// Process-wide cache of the registered class atom (`RegisterClassW` result).
static CLASS_ATOM: OnceLock<u16> = OnceLock::new();

/// A note surface on Windows: the `HWND` plus the bookkeeping the Linux
/// `Surf` struct carries (`monitor`, `layer`).
///
/// There is no `fixed`/widget tree here — on the GTK-first path the GTK
/// widget tree lives in the `gtk::ApplicationWindow` that owns this `HWND`;
/// wrap its handle with [`WinSurface::borrowing`].
pub struct WinSurface {
    /// The native window handle.
    pub hwnd: HWND,
    /// Index into [`list_monitors`] the surface was created for.
    pub monitor: usize,
    /// Current layer (kept in sync by [`set_layer`]).
    pub layer: SurfaceLayer,
    owned: bool,
}

impl WinSurface {
    /// Wrap an `HWND` owned by someone else (the GTK/gdk window on the
    /// GTK-first path). Dropping this wrapper does **not** destroy the window.
    pub fn borrowing(hwnd: HWND) -> Self {
        Self {
            hwnd,
            monitor: 0,
            layer: SurfaceLayer::Front,
            owned: false,
        }
    }

    /// Wrap an `HWND` created by [`create_surface`]. Dropping this wrapper
    /// destroys the window (`DestroyWindow`).
    pub fn owned(hwnd: HWND, monitor: usize, layer: SurfaceLayer) -> Self {
        Self {
            hwnd,
            monitor,
            layer,
            owned: true,
        }
    }
}

impl Drop for WinSurface {
    fn drop(&mut self) {
        if self.owned {
            // Documented best-effort teardown: a failed DestroyWindow here
            // means the window is already gone or belongs to another thread.
            unsafe {
                let _ = DestroyWindow(self.hwnd);
            }
        }
    }
}

// SAFETY: an HWND is just an integer handle; the Win32 ownership rules are
// documented above (use on the owning thread). The handle itself may be moved
// between threads, matching how the GTK side passes surfaces around.
unsafe impl Send for WinSurface {}

/// The local mirror of the `PlatformShell` trait — same operations, same
/// signatures, `gtk::Application` → `HINSTANCE`, `Surf` → `WinSurface`,
/// fallible where the underlying win32 calls are.
pub trait PlatformShellWin {
    /// Enumerate the monitors the notes can be placed on, in a stable order.
    fn list_monitors(&self) -> Vec<MonitorInfo>;

    /// Create one transparent, frameless surface on the given monitor+layer
    /// (created hidden; call [`show`] to present it).
    fn create_surface(
        &self,
        monitor: usize,
        layer: SurfaceLayer,
        title: &str,
    ) -> Result<WinSurface>;

    /// Raise/lower a note's host surface (drag lift, bring-to-front).
    fn set_layer(&self, surface: &WinSurface, layer: SurfaceLayer) -> Result<()>;

    /// Whether the surface accepts keyboard input right now.
    fn set_keyboard_mode(&self, surface: &WinSurface, mode: KeyboardMode) -> Result<()>;

    /// Click-through control: the `WS_EX_TRANSPARENT` stand-in for the
    /// Wayland input region (`true` = clicks fall through the window).
    fn set_click_through(&self, surface: &WinSurface, enable: bool) -> Result<()>;
}

/// The win32 implementation of [`PlatformShellWin`] and of the free-function
/// mirror API. Holds the `HINSTANCE` the window class is registered against.
pub struct Win32Shell {
    hinstance: HINSTANCE,
}

impl Win32Shell {
    /// Create the shell. `hinstance` is the module handle of the executable
    /// (`GetModuleHandleW(None)` is used when you pass `None` from the GTK
    /// frontend — see [`default_hinstance`]).
    pub fn new(hinstance: HINSTANCE) -> Self {
        Self { hinstance }
    }
}

impl Default for Win32Shell {
    fn default() -> Self {
        Self::new(default_hinstance())
    }
}

impl PlatformShellWin for Win32Shell {
    fn list_monitors(&self) -> Vec<MonitorInfo> {
        list_monitors()
    }

    fn create_surface(
        &self,
        monitor: usize,
        layer: SurfaceLayer,
        title: &str,
    ) -> Result<WinSurface> {
        create_surface(self.hinstance, monitor, layer, title)
    }

    fn set_layer(&self, surface: &WinSurface, layer: SurfaceLayer) -> Result<()> {
        set_layer(surface, layer)
    }

    fn set_keyboard_mode(&self, surface: &WinSurface, mode: KeyboardMode) -> Result<()> {
        set_keyboard_mode(surface, mode)
    }

    fn set_click_through(&self, surface: &WinSurface, enable: bool) -> Result<()> {
        set_click_through(surface, enable)
    }
}

/// The module handle of the running executable — the stand-in for the
/// `gtk::Application` parameter of `PlatformShell::create_surface`.
pub fn default_hinstance() -> HINSTANCE {
    // SAFETY: GetModuleHandleW(None) returns the executable's module handle;
    // it cannot fail for a running process (documented to return the exe
    // base address), and we treat an impossible null as a zeroed HINSTANCE.
    let hmodule = unsafe { GetModuleHandleW(PCWSTR::null()) }.unwrap_or_default();
    // HMODULE and HINSTANCE are the same representation (*mut c_void); the
    // exe's module handle is its HINSTANCE.
    HINSTANCE(hmodule.0)
}

/// The default `WNDPROC`: note host windows handle no messages themselves.
unsafe extern "system" fn note_wndproc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    // SAFETY: default window procedure; parameters are passed through as-is.
    unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) }
}

/// Register the note-host window class once per process.
fn ensure_class(hinstance: HINSTANCE) -> Result<u16> {
    if let Some(atom) = CLASS_ATOM.get() {
        return Ok(*atom);
    }
    let wc = WNDCLASSW {
        style: Default::default(),
        lpfnWndProc: Some(note_wndproc),
        cbClsExtra: 0,
        cbWndExtra: 0,
        hInstance: hinstance,
        hIcon: Default::default(),
        hCursor: Default::default(),
        // NULL brush: the window background is painted by the owner (GTK or a
        // future renderer); never flash white on resize.
        hbrBackground: Default::default(),
        lpszMenuName: PCWSTR::null(),
        lpszClassName: class_name(),
    };
    // SAFETY: wc points to a fully initialized WNDCLASSW with static strings.
    let atom = unsafe { RegisterClassW(&wc) };
    if atom == 0 {
        return Err(Error::from_thread());
    }
    let _ = CLASS_ATOM.set(atom);
    Ok(atom)
}

/// Map a [`ZOrder`] step to the `SetWindowPos` insertion handle.
const fn zorder_hwnd(z: ZOrder) -> HWND {
    match z {
        ZOrder::TopMost => HWND_TOPMOST,
        ZOrder::NoTopMost => HWND_NOTOPMOST,
        ZOrder::Bottom => HWND_BOTTOM,
    }
}

/// Enumerate the monitors the notes can be placed on, in a stable order
/// (Win32 enumeration order = virtual-desktop left-to-right, top-to-bottom),
/// mirroring `PlatformShell::list_monitors`.
pub fn list_monitors() -> Vec<MonitorInfo> {
    let mut monitors: Vec<MonitorInfo> = Vec::new();
    let out: *mut Vec<MonitorInfo> = &mut monitors;
    // SAFETY: the callback only reads monitor info and appends to `out`,
    // which lives across the EnumDisplayMonitors call.
    unsafe {
        let _ = EnumDisplayMonitors(
            None,
            None,
            Some(enum_monitors_proc),
            LPARAM(out as isize),
        );
    }
    monitors
}

/// `EnumDisplayMonitors` callback: append one [`MonitorInfo`] per monitor.
unsafe extern "system" fn enum_monitors_proc(
    hmonitor: HMONITOR,
    _hdc: HDC,
    _rect: *mut RECT,
    lparam: LPARAM,
) -> BOOL {
    let out = unsafe { &mut *(lparam.0 as *mut Vec<MonitorInfo>) };
    let mut info = MONITORINFOEXW::default();
    info.monitorInfo.cbSize = core::mem::size_of::<MONITORINFOEXW>() as u32;
    // SAFETY: info is a correctly sized, initialized MONITORINFOEXW.
    if unsafe {
        GetMonitorInfoW(hmonitor, &mut info as *mut MONITORINFOEXW as *mut MONITORINFO)
    }
    .as_bool()
    {
        let name_len = info
            .szDevice
            .iter()
            .position(|&c| c == 0)
            .unwrap_or(info.szDevice.len());
        let g = info.monitorInfo.rcMonitor;
        out.push(MonitorInfo {
            name: String::from_utf16_lossy(&info.szDevice[..name_len]),
            x: g.left,
            y: g.top,
            w: g.right - g.left,
            h: g.bottom - g.top,
        });
    }
    // Continue enumeration even if one monitor's info read failed.
    BOOL(1)
}

/// Create one transparent, frameless note surface on the given monitor+layer
/// (hidden; see module docs). Mirrors `PlatformShell::create_surface`.
pub fn create_surface(
    hinstance: HINSTANCE,
    monitor: usize,
    layer: SurfaceLayer,
    title: &str,
) -> Result<WinSurface> {
    ensure_class(hinstance)?;
    let monitors = list_monitors();
    let mon = monitors.get(monitor).ok_or_else(|| {
        Error::new(
            E_BOUNDS,
            format!("monitor index {monitor} out of range"),
        )
    })?;
    let title_wide = HSTRING::from(title);
    // SAFETY: class registered above; all pointers are valid for the call;
    // the window is created on the calling thread which becomes its owner.
    let hwnd = unsafe {
        CreateWindowExW(
            WINDOW_EX_STYLE(base_ex_style(layer)),
            class_name(),
            PCWSTR::from_raw(title_wide.as_ptr()),
            WINDOW_STYLE(base_window_style()),
            mon.x,
            mon.y,
            mon.w,
            mon.h,
            None,
            None,
            Some(hinstance),
            None,
        )?
    };
    // Activate the layered machinery (per-window alpha becomes adjustable).
    // SAFETY: hwnd is a freshly created window on this thread.
    unsafe {
        SetLayeredWindowAttributes(hwnd, COLORREF(0), 255, LWA_ALPHA)?;
    }
    // A Front-layer surface must be born topmost: WS_EX_TOPMOST in the
    // ex-style alone does not establish topmost z-order on Windows — only
    // SetWindowPos(HWND_TOPMOST) does. Desktop-layer surfaces stay
    // non-topmost here; set_layer() retargets them later.
    if layer == SurfaceLayer::Front {
        // SAFETY: hwnd is valid (created above); SWP_NOMOVE|SWP_NOSIZE keep
        // the CreateWindowExW geometry untouched.
        unsafe {
            SetWindowPos(
                hwnd,
                Some(HWND_TOPMOST),
                0,
                0,
                0,
                0,
                SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE,
            )?;
        }
    }
    Ok(WinSurface::owned(hwnd, monitor, layer))
}

/// Show a note surface without stealing focus (`ShowWindow(SW_SHOWNOACTIVATE)`).
pub fn show(surface: &WinSurface) -> Result<()> {
    // SAFETY: caller guarantees the owning-thread rule (module docs).
    let _ = unsafe { ShowWindow(surface.hwnd, SW_SHOWNOACTIVATE) };
    Ok(())
}

/// Hide a note surface without destroying it.
pub fn hide(surface: &WinSurface) -> Result<()> {
    // SAFETY: caller guarantees the owning-thread rule (module docs).
    let _ = unsafe { ShowWindow(surface.hwnd, SW_HIDE) };
    Ok(())
}

/// Raise/lower a note's host surface between [`SurfaceLayer::Front`]
/// (`HWND_TOPMOST`) and [`SurfaceLayer::Desktop`] (`HWND_NOTOPMOST` +
/// `HWND_BOTTOM`; see [`crate::types::z_order_steps`]).
/// Mirrors `PlatformShell::set_layer`.
pub fn set_layer(surface: &WinSurface, layer: SurfaceLayer) -> Result<()> {
    let flags = SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE;
    for step in crate::types::z_order_steps(layer) {
        // SAFETY: caller guarantees the owning-thread rule (module docs).
        unsafe {
            SetWindowPos(surface.hwnd, Some(zorder_hwnd(*step)), 0, 0, 0, 0, flags)?;
        }
    }
    Ok(())
}

/// Whether the surface accepts keyboard input right now.
/// Mirrors `PlatformShell::set_keyboard_mode`.
///
/// - [`KeyboardMode::None`]: release focus (the window keeps
///   `WS_EX_NOACTIVATE`, so clicks never take focus back).
/// - [`KeyboardMode::Exclusive`] / [`KeyboardMode::OnDemand`]: take focus
///   now (`SetFocus` + `SetActiveWindow`); for `OnDemand` the frontend calls
///   this from its click handler instead of up front.
pub fn set_keyboard_mode(surface: &WinSurface, mode: KeyboardMode) -> Result<()> {
    match mode {
        KeyboardMode::None => {
            // SAFETY: hwnd belongs to the calling thread (module docs).
            unsafe { SetFocus(None::<HWND>)? };
        }
        KeyboardMode::Exclusive | KeyboardMode::OnDemand => {
            // SAFETY: hwnd belongs to the calling thread (module docs).
            unsafe {
                SetFocus(Some(surface.hwnd))?;
                SetActiveWindow(surface.hwnd)?;
            }
        }
    }
    Ok(())
}

/// Click-through control: toggle `WS_EX_TRANSPARENT` on the window's
/// extended style. `true` makes the whole window transparent to mouse input
/// (the whole-window stand-in for the Wayland per-region input shapes in
/// `src/platform/input_region.rs`).
pub fn set_click_through(surface: &WinSurface, enable: bool) -> Result<()> {
    // SAFETY: hwnd belongs to the calling thread; GWL_EXSTYLE access is
    // plain style arithmetic (module docs).
    unsafe {
        let current = GetWindowLongPtrW(surface.hwnd, GWL_EXSTYLE);
        let updated = toggle_style_bit(
            current as u32,
            style_bits::WS_EX_TRANSPARENT,
            enable,
        );
        SetWindowLongPtrW(surface.hwnd, GWL_EXSTYLE, updated as isize);
    }
    Ok(())
}

// Windows-only tests: they call real win32 APIs, so they only compile (and
// run) on a Windows host under `cargo test` — never on the Linux dev boxes.
#[cfg(all(windows, test))]
mod tests {
    use super::*;
    use windows::Win32::UI::WindowsAndMessaging::{
        WS_EX_NOACTIVATE as W_EX_NOACTIVATE, WS_EX_TOOLWINDOW as W_EX_TOOLWINDOW,
        WS_EX_TOPMOST as W_EX_TOPMOST, WS_EX_TRANSPARENT as W_EX_TRANSPARENT,
        WS_EX_LAYERED as W_EX_LAYERED, WS_POPUP as W_POPUP,
    };

    /// The mirrored style-bit constants must equal the real `windows`-crate
    /// constants (guards against typos in the host-safe mirror).
    #[test]
    fn style_bits_match_windows_crate_constants() {
        assert_eq!(style_bits::WS_POPUP, W_POPUP.0);
        assert_eq!(style_bits::WS_EX_TOPMOST, W_EX_TOPMOST.0);
        assert_eq!(style_bits::WS_EX_TRANSPARENT, W_EX_TRANSPARENT.0);
        assert_eq!(style_bits::WS_EX_TOOLWINDOW, W_EX_TOOLWINDOW.0);
        assert_eq!(style_bits::WS_EX_LAYERED, W_EX_LAYERED.0);
        assert_eq!(style_bits::WS_EX_NOACTIVATE, W_EX_NOACTIVATE.0);
    }

    /// Real monitor enumeration must find at least one monitor with sane,
    /// non-degenerate geometry.
    #[test]
    fn lists_at_least_one_monitor() {
        let monitors = list_monitors();
        assert!(!monitors.is_empty(), "no monitors enumerated");
        for m in &monitors {
            assert!(m.w > 0 && m.h > 0, "degenerate monitor geometry: {m:?}");
            assert!(!m.name.is_empty());
        }
    }

    /// Full lifecycle on a real window: create hidden on monitor 0, check the
    /// style composition, toggle click-through, retarget the layer, destroy.
    #[test]
    fn surface_lifecycle_and_click_through() {
        let shell = Win32Shell::default();
        let surface = shell
            .create_surface(0, SurfaceLayer::Front, "ezstickynotes-test")
            .expect("CreateWindowExW failed");

        let base = unsafe { GetWindowLongPtrW(surface.hwnd, GWL_EXSTYLE) } as u32;
        assert_ne!(base & style_bits::WS_EX_TOPMOST, 0, "topmost not applied");
        assert_ne!(base & style_bits::WS_EX_TOOLWINDOW, 0);
        assert_ne!(base & style_bits::WS_EX_NOACTIVATE, 0);

        shell.set_click_through(&surface, true).unwrap();
        let on = unsafe { GetWindowLongPtrW(surface.hwnd, GWL_EXSTYLE) } as u32;
        assert_ne!(on & style_bits::WS_EX_TRANSPARENT, 0);
        shell.set_click_through(&surface, false).unwrap();
        let off = unsafe { GetWindowLongPtrW(surface.hwnd, GWL_EXSTYLE) } as u32;
        assert_eq!(off & style_bits::WS_EX_TRANSPARENT, 0);
        assert_eq!(off, base, "click-through round-trip must be lossless");

        shell.set_layer(&surface, SurfaceLayer::Desktop).unwrap();
        shell.set_layer(&surface, SurfaceLayer::Front).unwrap();

        drop(surface); // Drop -> DestroyWindow must not panic
    }
}
