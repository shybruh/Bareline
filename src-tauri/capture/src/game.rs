//! Which window the user is playing in.

use bareline_audio::win::process;
use windows::Win32::Foundation::{HWND, RECT};
use windows::Win32::Graphics::Gdi::{GetMonitorInfoW, MonitorFromWindow, MONITORINFO, MONITOR_DEFAULTTONEAREST};
use windows::Win32::UI::WindowsAndMessaging::*;

#[derive(Clone, Debug, PartialEq)]
pub struct Window {
    pub handle: isize,
    pub title: String,
    /// Path of its program, or only the file name if that is all we get.
    pub path: String,
}

impl Window {
    /// The one in front, unless it is too small to be a game.
    pub fn in_front() -> Option<Self> {
        unsafe {
            let h = GetForegroundWindow();
            let mut r = RECT::default();
            GetClientRect(h, &mut r).ok()?;
            if r.right < 640 || r.bottom < 480 {
                return None;
            }
            let mut pid = 0;
            GetWindowThreadProcessId(h, Some(&mut pid));
            let mut text = [0; 256];
            let len = GetWindowTextW(h, &mut text) as usize;
            Some(Self { handle: h.0 as isize, title: String::from_utf16_lossy(&text[..len]), path: process::program(pid)? })
        }
    }

    pub fn open(&self) -> bool {
        unsafe { IsWindow(Some(HWND(self.handle as _))).as_bool() }
    }

    /// Covers a whole screen, taskbar included.
    pub fn fills_screen(&self) -> bool {
        unsafe {
            let h = HWND(self.handle as _);
            let mut r = RECT::default();
            let mut m = MONITORINFO { cbSize: size_of::<MONITORINFO>() as u32, ..Default::default() };
            let ok = GetClientRect(h, &mut r).is_ok() && GetMonitorInfoW(MonitorFromWindow(h, MONITOR_DEFAULTTONEAREST), &mut m).as_bool();
            ok && r.right >= m.rcMonitor.right - m.rcMonitor.left && r.bottom >= m.rcMonitor.bottom - m.rcMonitor.top
        }
    }

    /// File name of the program, the way the mixer names apps.
    pub fn exe(&self) -> String {
        self.path.rsplit('\\').next().unwrap_or_default().to_lowercase()
    }

    pub fn name(&self) -> String {
        let title = file_name(&self.title);
        if !title.is_empty() {
            return title;
        }
        let about = process::description(&self.path).map(|d| file_name(&d)).filter(|d| !d.is_empty());
        about.unwrap_or_else(|| self.exe().trim_end_matches(".exe").to_owned())
    }
}

/// What is left of a name once everything files can't have is gone.
pub fn file_name(name: &str) -> String {
    let ok = |c: &char| !c.is_control() && !r#"<>:"/\|?*™®©"#.contains(*c);
    let name: String = name.chars().filter(ok).take(100).collect();
    let name = name.split_whitespace().collect::<Vec<_>>().join(" ");
    let name = name.trim_end_matches(['.', ' ']).to_owned();
    // Windows keeps these for itself, with any ending.
    let stem = name.split('.').next().unwrap_or_default().trim().to_uppercase();
    let numbered = |p: &str| stem.strip_prefix(p).is_some_and(|n| n.len() == 1 && n.as_bytes()[0].is_ascii_digit());
    if ["CON", "PRN", "AUX", "NUL"].contains(&&*stem) || numbered("COM") || numbered("LPT") {
        return format!("_{name}");
    }
    name
}

#[cfg(test)]
mod tests {
    use super::file_name;

    #[test]
    fn names_are_safe_for_files() {
        assert_eq!(file_name("Tom Clancy's Rainbow Six® Siege"), "Tom Clancy's Rainbow Six Siege");
        assert_eq!(file_name("  NieR:  Automata.. "), "NieR Automata");
        assert_eq!(file_name(r"..\..\evil"), "....evil");
        assert_eq!(file_name("con"), "_con");
        assert_eq!(file_name("???"), "");
    }
}
