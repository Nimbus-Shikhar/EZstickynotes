# Windows build handover

Purpose: boot into the Windows partition and verify the EZstickynotes Windows
shell. This documents build → run → what to look for → what to report back.

## 1. Prerequisites (one-time, on Windows)

1. Install Rust: https://rustup.rs (run `rustup-init.exe`, default options).
2. Install Git: https://git-scm.com/download/win (default options).
3. No Visual Studio full install needed — `rustup` prompts for the
   "Visual Studio C++ Build Tools" and installs them automatically. Accept that
   prompt (it's the MSVC linker the build needs).

## 2. Build

Open PowerShell:

```powershell
git clone https://github.com/Nimbus-Shikhar/EZstickynotes.git
cd EZstickynotes
cargo build -p ezstickynotes-shell-win32
```

Expected: builds clean. The full GTK frontend does NOT build on Windows yet
(it needs gtk4 devel libraries) — only the shell crate is the gate here.

## 3. What to test (in order, ~10 minutes)

1. **Build**: the `cargo build` above must succeed.
2. **Unit tests**: `cargo test -p ezstickynotes-shell-win32` — expected: all
   pass (these run natively on Windows and exercise the real win32 constants
   against the compiled code, unlike the Linux type-check).
3. **Report back**: note PASS/FAIL per step and paste any error text.
   A visual smoke test (an actual window appearing) is not available yet —
   the shell crate only implements the window operations; the note UI on
   Windows is the next milestone.

## 4. What we know is NOT implemented yet (expected failures — do not debug)

- No actual note UI on Windows — the shell crate only creates/manages native
  windows; the note widget tree is GTK and comes later.
- Notifications (WinRT toast) and tray are compile-checked stubs.
- The GTK frontend (what you run on Linux) is not part of this build.

Anything that panics, fails to link, or opens no window is a FINDING — write
down the exact error text from the PowerShell output.
