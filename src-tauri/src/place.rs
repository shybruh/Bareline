//! The window opens where it was closed.

use crate::tray::MAIN;
use serde::{Deserialize, Serialize};
use std::path::PathBuf;
use tauri::utils::config::WindowConfig;
use tauri::{AppHandle, Manager};
use windows::Win32::Foundation::RECT;
use windows::Win32::Graphics::Gdi::{MonitorFromRect, MONITOR_DEFAULTTONULL};

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
struct Place {
    /// In pixels.
    x: i32,
    y: i32,
    width: u32,
    height: u32,
    /// Of the screen it was on.
    scale: f64,
    maximized: bool,
}

/// Where settings are. Also needed before there is an app to ask.
pub fn folder(identifier: &str) -> PathBuf {
    PathBuf::from(std::env::var_os("APPDATA").unwrap_or_default()).join(identifier)
}

fn file(identifier: &str) -> PathBuf {
    folder(identifier).join("window.json")
}

fn load(identifier: &str) -> Option<Place> {
    serde_json::from_slice(&std::fs::read(file(identifier)).ok()?).ok()
}

/// Call before the window is gone.
pub fn remember(app: &AppHandle) {
    let Some(w) = app.get_webview_window(MAIN) else { return };
    if w.is_minimized().unwrap_or(true) || w.is_fullscreen().unwrap_or(true) {
        return;
    }
    let id = &app.config().identifier;
    let place = if w.is_maximized().unwrap_or(false) {
        // Keeps the size it had before.
        Place { maximized: true, ..load(id).unwrap_or_default() }
    } else {
        let (Ok(at), Ok(size), Ok(scale)) = (w.outer_position(), w.inner_size(), w.scale_factor()) else { return };
        Place { x: at.x, y: at.y, width: size.width, height: size.height, scale, maximized: false }
    };
    let _ = serde_json::to_vec(&place).map(|json| std::fs::write(file(id), json));
}

pub fn restore(config: &mut WindowConfig, identifier: &str) {
    if let Some(p) = load(identifier) {
        apply(config, &p, |r| !unsafe { MonitorFromRect(r, MONITOR_DEFAULTTONULL) }.is_invalid());
    }
}

fn apply(config: &mut WindowConfig, p: &Place, on_screen: impl Fn(&RECT) -> bool) {
    config.maximized = p.maximized;
    if p.width == 0 || p.height == 0 || p.scale <= 0.0 {
        return;
    }
    config.width = p.width as f64 / p.scale;
    config.height = p.height as f64 / p.scale;
    // The top has to be somewhere it can be grabbed, as that screen may be gone.
    let top = RECT { left: p.x + 40, top: p.y + 10, right: p.x + p.width as i32 - 40, bottom: p.y + 40 };
    if on_screen(&top) {
        config.center = false;
        (config.x, config.y) = (Some(p.x as f64 / p.scale), Some(p.y as f64 / p.scale));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn opens_where_it_was_unless_that_screen_is_gone() {
        let p = Place { x: -1500, y: 90, width: 1950, height: 1200, scale: 1.5, maximized: false };
        let start = WindowConfig { center: true, width: 1280.0, height: 800.0, ..Default::default() };
        let mut c = start.clone();
        apply(&mut c, &p, |r| r.left == -1460);
        assert_eq!((c.x, c.y, c.width, c.height, c.center), (Some(-1000.0), Some(60.0), 1300.0, 800.0, false));
        let mut c = start.clone();
        apply(&mut c, &p, |_| false);
        assert_eq!((c.x, c.width, c.center), (None, 1300.0, true));
        // Maximized before it ever had another size.
        let mut c = start.clone();
        apply(&mut c, &Place { maximized: true, ..Default::default() }, |_| true);
        assert_eq!((c.width, c.center, c.maximized), (1280.0, true, true));
    }
}
