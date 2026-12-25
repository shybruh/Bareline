//! Start with Windows, only in the tray.

use bareline_audio::win::registry::{Key, HKEY_CURRENT_USER};
use std::path::Path;

pub const HIDDEN: &str = "--hidden";
const NAME: &str = "Bareline";
const RUN: &str = r"Software\Microsoft\Windows\CurrentVersion\Run";
/// Where Task Manager keeps what the user turned off there.
const APPROVED: &str = r"Software\Microsoft\Windows\CurrentVersion\Explorer\StartupApproved\Run";

fn command(exe: &Path) -> String {
    format!("\"{}\" {HIDDEN}", exe.display())
}

fn program(command: &str) -> Option<&Path> {
    command.strip_prefix('"')?.split_once('"').map(|(p, _)| Path::new(p))
}

/// Odd numbers mean off.
fn allowed(value: Option<&[u8]>) -> bool {
    value.and_then(|v| v.first()).is_none_or(|b| b % 2 == 0)
}

fn entry() -> Option<String> {
    Key::read(HKEY_CURRENT_USER, RUN).ok()?.text(NAME)
}

fn set(on: bool) -> Result<(), String> {
    use bareline_audio::win::registry::Value;
    let key = Key::create(HKEY_CURRENT_USER, RUN).map_err(|e| e.message())?;
    if !on {
        return if entry().is_some() { key.remove(NAME).map_err(|e| e.message()) } else { Ok(()) };
    }
    let exe = std::env::current_exe().map_err(|e| e.to_string())?;
    key.set(NAME, &Value::text(&command(&exe))).map_err(|e| e.message())?;
    if let Ok(k) = Key::edit(HKEY_CURRENT_USER, APPROVED) {
        let _ = k.remove(NAME);
    }
    Ok(())
}

/// Follows the app if it was moved.
pub fn start() {
    if entry().is_some_and(|e| program(&e).is_none_or(|p| !p.exists())) {
        let _ = set(true);
    }
}

#[tauri::command]
pub fn startup_get() -> bool {
    let approved = Key::read(HKEY_CURRENT_USER, APPROVED).ok().and_then(|k| k.get(NAME));
    entry().is_some() && allowed(approved.as_ref().map(|v| &v.data[..]))
}

#[tauri::command]
pub fn startup_set(on: bool) -> Result<(), String> {
    set(on)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_its_own_command() {
        let exe = Path::new(r"C:\Some folder\bareline.exe");
        assert_eq!(program(&command(exe)), Some(exe));
        assert!(allowed(None) && allowed(Some(&[2, 0])) && !allowed(Some(&[3, 0])));
    }
}
