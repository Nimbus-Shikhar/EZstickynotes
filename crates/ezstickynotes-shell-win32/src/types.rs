//! Host-safe mirror types and pure decision logic for the Windows shell.
//!
//! Everything in this module compiles (and is unit-tested) on **any** host —
//! no win32 calls, no `windows`-crate types. The win32-facing module
//! [`crate::shell`] consumes these types; the constants in [`style_bits`]
//! mirror the stable Win32 `WS_*` / `WS_EX_*` ABI values so the style
//! arithmetic can be tested off-Windows (a `#[cfg(windows)]` test asserts the
//! mirrors match the real `windows`-crate constants).
//!
//! Mirrors of the Linux-side types (kept structurally identical so the GTK
//! frontend can map between them 1:1):
//! - [`SurfaceLayer`]  ⇄ `crate::platform::surfaces::SurfaceLayer`
//! - [`KeyboardMode`]  ⇄ `gtk4_layer_shell::KeyboardMode`
//! - [`MonitorInfo`]   ⇄ `crate::platform::shell::MonitorInfo`

/// Which layer a note surface lives on. Mirrors
/// `crate::platform::surfaces::SurfaceLayer` (Front / Desktop).
#[derive(Clone, Copy, PartialEq, Eq, Debug, Hash)]
pub enum SurfaceLayer {
    /// Above normal windows (Wayland: layer `Top`).
    Front,
    /// Above the wallpaper, below every normal window (Wayland: layer
    /// `Bottom`; see [`z_order_for`] for the Win32 approximation).
    Desktop,
}

/// Whether a surface accepts keyboard input right now. Mirrors
/// `gtk4_layer_shell::KeyboardMode`.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Hash)]
pub enum KeyboardMode {
    /// Never takes keyboard focus (the default for dock/tab-style notes).
    None,
    /// Exclusive: the surface takes and holds keyboard focus on demand
    /// (programmatic focus via `SetFocus`/`SetActiveWindow`).
    Exclusive,
    /// On-demand: focus is taken only when the user clicks the surface;
    /// the window manager decides otherwise.
    OnDemand,
}

/// One monitor's identity + geometry, in virtual-desktop (screen) coordinates.
/// Mirrors `crate::platform::shell::MonitorInfo` field-for-field.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MonitorInfo {
    /// Display device name (Win32: `MONITORINFOEXW.szDevice`, e.g. `\\.\DISPLAY1`).
    pub name: String,
    /// Origin X in virtual-desktop coordinates.
    pub x: i32,
    /// Origin Y in virtual-desktop coordinates.
    pub y: i32,
    /// Width in pixels.
    pub w: i32,
    /// Height in pixels.
    pub h: i32,
}

/// Mirror of the stable Win32 style bits used by this crate, as plain `u32`.
///
/// These values are part of the frozen Win32 ABI (`winuser.h`); they are
/// mirrored here so style composition logic is testable off-Windows.
/// `crate::shell` converts them into the `windows`-crate newtypes
/// (`WINDOW_STYLE(bits)` / `WINDOW_EX_STYLE(bits)`).
pub mod style_bits {
    /// `WS_POPUP` — no frame, no title bar (the note window base style).
    pub const WS_POPUP: u32 = 0x8000_0000;
    /// `WS_EX_TOPMOST` — above all non-topmost windows.
    pub const WS_EX_TOPMOST: u32 = 0x0000_0008;
    /// `WS_EX_TRANSPARENT` — window (and its whole rect) is transparent to
    /// hit-testing: the click-through stand-in for Wayland input regions.
    pub const WS_EX_TRANSPARENT: u32 = 0x0000_0020;
    /// `WS_EX_TOOLWINDOW` — no taskbar button, no Alt-Tab entry.
    pub const WS_EX_TOOLWINDOW: u32 = 0x0000_0080;
    /// `WS_EX_LAYERED` — enables per-window alpha via `SetLayeredWindowAttributes`.
    pub const WS_EX_LAYERED: u32 = 0x0008_0000;
    /// `WS_EX_NOACTIVATE` — window never becomes the foreground window when
    /// clicked (dock/tab-style notes must not steal focus from the user's
    /// work); focus is then granted programmatically only.
    pub const WS_EX_NOACTIVATE: u32 = 0x0800_0000;
}

/// The base window style for a note host window: frameless.
pub const fn base_window_style() -> u32 {
    style_bits::WS_POPUP
}

/// The base extended style for a note host window on `layer`.
///
/// Always: `WS_EX_TOOLWINDOW` (no taskbar presence) + `WS_EX_LAYERED`
/// (per-window alpha for translucent notes) + `WS_EX_NOACTIVATE`
/// (clicking a note never steals focus; see [`KeyboardMode`]).
/// `WS_EX_TOPMOST` is *not* baked in: the z-order is owned by
/// [`z_order_for`] / `SetWindowPos` so `set_layer` stays a single source of
/// truth, mirroring how layer-shell lets `set_layer` move surfaces.
pub const fn base_ex_style(_layer: SurfaceLayer) -> u32 {
    style_bits::WS_EX_TOOLWINDOW
        | style_bits::WS_EX_LAYERED
        | style_bits::WS_EX_NOACTIVATE
}

/// Set or clear one style bit (pure; used for the `WS_EX_TRANSPARENT`
/// click-through toggle via `GetWindowLongPtrW`/`SetWindowLongPtrW`).
pub fn toggle_style_bit(current: u32, bit: u32, enable: bool) -> u32 {
    if enable {
        current | bit
    } else {
        current & !bit
    }
}

/// Z-order actions applied by `SetWindowPos`, in order.
///
/// Win32 has no "below all normal windows" layer like Wayland's
/// `zwlr_layer_shell` bottom layer, so [`SurfaceLayer::Desktop`] is
/// approximated: drop out of the topmost band (`HWND_NOTOPMOST`), then sink
/// to the very bottom of the Z-order (`HWND_BOTTOM`), which sits above only
/// the desktop/workspace windows. The faithful equivalent (parenting into the
/// `Progman`/`WorkerW` wallpaper hierarchy) is deliberately out of scope for
/// this port scaffold — see the crate's known-gaps list.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum ZOrder {
    /// `HWND_TOPMOST` — top of the always-on-top band.
    TopMost,
    /// `HWND_NOTOPMOST` — leave the always-on-top band.
    NoTopMost,
    /// `HWND_BOTTOM` — very bottom of the Z-order.
    Bottom,
}

/// The `SetWindowPos` z-order steps for a layer, in application order.
pub fn z_order_steps(layer: SurfaceLayer) -> &'static [ZOrder] {
    match layer {
        SurfaceLayer::Front => &[ZOrder::TopMost],
        SurfaceLayer::Desktop => &[ZOrder::NoTopMost, ZOrder::Bottom],
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn style_bits_match_win32_abi_values() {
        // Frozen winuser.h values (verified against the real constants by the
        // #[cfg(windows)] test in crate::shell).
        assert_eq!(style_bits::WS_POPUP, 0x8000_0000);
        assert_eq!(style_bits::WS_EX_TOPMOST, 0x8);
        assert_eq!(style_bits::WS_EX_TRANSPARENT, 0x20);
        assert_eq!(style_bits::WS_EX_TOOLWINDOW, 0x80);
        assert_eq!(style_bits::WS_EX_LAYERED, 0x8_0000);
        assert_eq!(style_bits::WS_EX_NOACTIVATE, 0x0800_0000);
    }

    #[test]
    fn base_styles_are_frameless_and_non_activating() {
        assert_eq!(base_window_style(), style_bits::WS_POPUP);
        let ex = base_ex_style(SurfaceLayer::Front);
        assert_eq!(ex & style_bits::WS_EX_TOPMOST, 0); // z-order owned by set_layer
        assert_ne!(ex & style_bits::WS_EX_TOOLWINDOW, 0);
        assert_ne!(ex & style_bits::WS_EX_NOACTIVATE, 0);
        assert_eq!(base_ex_style(SurfaceLayer::Desktop), ex); // layer-independent
    }

    #[test]
    fn toggle_style_bit_sets_and_clears() {
        let bit = style_bits::WS_EX_TRANSPARENT;
        let base = base_ex_style(SurfaceLayer::Front);
        let click_through = toggle_style_bit(base, bit, true);
        assert_ne!(click_through & bit, 0);
        // Idempotent, and clearing restores the base exactly.
        assert_eq!(toggle_style_bit(click_through, bit, true), click_through);
        assert_eq!(toggle_style_bit(click_through, bit, false), base);
    }

    #[test]
    fn z_order_steps_match_layers() {
        assert_eq!(
            z_order_steps(SurfaceLayer::Front),
            &[ZOrder::TopMost]
        );
        assert_eq!(
            z_order_steps(SurfaceLayer::Desktop),
            &[ZOrder::NoTopMost, ZOrder::Bottom]
        );
    }
}
