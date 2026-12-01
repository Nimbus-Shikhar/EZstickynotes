//! Autostart (Windows) — the per-user `HKCU\...\CurrentVersion\Run` key,
//! the Windows analogue of the systemd user unit / compositor exec-once used
//! on Linux (`src/platform/autostart.rs`).
//!
//! Stub level: the win32 calls below are the real implementation shape
//! (`winreg`, REG_SZ value named after the app, value = quoted exe path);
//! pure helpers here are unit-tested on any host.

/// The autostart registry key (per-user; no admin rights required).
pub const RUN_KEY_PATH: &str = r"Software\Microsoft\Windows\CurrentVersion\Run";

/// The value name written under [`RUN_KEY_PATH`].
pub const RUN_VALUE_NAME: &str = "EZstickynotes";

/// The command line stored in the Run value: the exe path, quoted so paths
/// with spaces survive `CreateProcess`-style parsing.
pub fn quoted_command_line(exe_path: &str) -> String {
    format!("\"{exe_path}\"")
}

/// Enable autostart: write the current executable's path into the
/// per-user Run key. Mirrors `systemctl --user enable` on Linux.
#[cfg(windows)]
pub fn enable() -> std::io::Result<()> {
    use winreg::enums::{HKEY_CURRENT_USER, KEY_SET_VALUE};
    let exe = std::env::current_exe()?;
    let hkcu = winreg::RegKey::predef(HKEY_CURRENT_USER);
    let run_key = hkcu.open_subkey_with_flags(RUN_KEY_PATH, KEY_SET_VALUE)?;
    run_key.set_value(RUN_VALUE_NAME, &quoted_command_line(exe.to_string_lossy().as_ref()))
}

/// Disable autostart: remove the Run value. Removing a missing value is
/// reported as success (idempotent), matching the Linux autostart semantics.
#[cfg(windows)]
pub fn disable() -> std::io::Result<()> {
    use winreg::enums::{HKEY_CURRENT_USER, KEY_QUERY_VALUE, KEY_SET_VALUE};
    let exe = std::env::current_exe()?;
    let hkcu = winreg::RegKey::predef(HKEY_CURRENT_USER);
    match hkcu.open_subkey_with_flags(RUN_KEY_PATH, KEY_QUERY_VALUE | KEY_SET_VALUE) {
        Ok(key) => match key.get_value::<String, _>(RUN_VALUE_NAME) {
            Ok(stored) if stored == quoted_command_line(exe.to_string_lossy().as_ref()) => {
                key.delete_value(RUN_VALUE_NAME)
            }
            // Not ours (or not set): treat as already-disabled.
            _ => Ok(()),
        },
        // No Run key at all: nothing to disable.
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(e) => Err(e),
    }
}

/// Whether the autostart Run value currently points at the running exe.
#[cfg(windows)]
pub fn is_enabled() -> std::io::Result<bool> {
    use winreg::enums::{HKEY_CURRENT_USER, KEY_QUERY_VALUE};
    let exe = std::env::current_exe()?;
    let hkcu = winreg::RegKey::predef(HKEY_CURRENT_USER);
    let run_key = hkcu.open_subkey_with_flags(RUN_KEY_PATH, KEY_QUERY_VALUE)?;
    let stored: String = run_key.get_value(RUN_VALUE_NAME).unwrap_or_default();
    Ok(stored == quoted_command_line(exe.to_string_lossy().as_ref()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn command_line_is_quoted() {
        assert_eq!(quoted_command_line(r"C:\Program Files\App\app.exe"), r#""C:\Program Files\App\app.exe""#);
    }

    #[test]
    fn run_key_path_is_per_user_current_version() {
        assert_eq!(
            RUN_KEY_PATH,
            r"Software\Microsoft\Windows\CurrentVersion\Run"
        );
    }
}
