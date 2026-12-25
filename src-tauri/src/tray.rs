//! Closing the window takes the whole browser part with it. The audio carries
//! on, and the tray icon brings the window back.

use crate::{clips, mark, place};
use std::thread;
use tauri::menu::{Menu, MenuItem, PredefinedMenuItem};
use tauri::tray::{MouseButton, MouseButtonState, TrayIconBuilder, TrayIconEvent};
use tauri::{AppHandle, Manager, WebviewWindowBuilder, Wry};

pub const MAIN: &str = "main";
const ID: &str = "bareline";

/// Entries that change while a game is open.
struct Entries {
    clip: MenuItem<Wry>,
    record: MenuItem<Wry>,
}

pub fn start(app: &AppHandle) -> tauri::Result<()> {
    let open = MenuItem::with_id(app, "open", "Open", true, None::<&str>)?;
    let clip = MenuItem::with_id(app, "clip", "Save clip", false, None::<&str>)?;
    let record = MenuItem::with_id(app, "record", "Start recording", false, None::<&str>)?;
    let line = PredefinedMenuItem::separator(app)?;
    let quit = MenuItem::with_id(app, "quit", "Quit", true, None::<&str>)?;
    let tray = TrayIconBuilder::with_id(ID)
        .icon(mark::now(mark::small(), false))
        .tooltip("Bareline")
        .menu(&Menu::with_items(app, &[&open, &clip, &record, &line, &quit])?)
        .show_menu_on_left_click(false)
        .on_menu_event(|app, e| match e.id.as_ref() {
            "open" => show(app),
            // Both can take a while.
            "clip" => {
                let app = app.clone();
                thread::spawn(move || clips::save(&app));
            }
            "record" => {
                let app = app.clone();
                thread::spawn(move || clips::record(&app));
            }
            "quit" => {
                place::remember(app);
                app.exit(0)
            }
            _ => {}
        })
        .on_tray_icon_event(|tray, e| {
            if let TrayIconEvent::Click { button: MouseButton::Left, button_state: MouseButtonState::Up, .. } = e {
                show(tray.app_handle());
            }
        });
    tray.build(app)?;
    app.manage(Entries { clip, record });
    changed(app);
    Ok(())
}

/// Shows what is being recorded. Never waits, because the caller may have
/// locked something that the main thread wants.
pub fn changed(app: &AppHandle) {
    let handle = app.clone();
    let _ = app.run_on_main_thread(move || {
        let app = &handle;
        let (Some(entries), Some(tray)) = (app.try_state::<Entries>(), app.tray_by_id(ID)) else { return };
        let (game, recording) = clips::now_playing(app);
        let _ = entries.clip.set_enabled(game.is_some());
        let _ = entries.record.set_enabled(game.is_some());
        let _ = entries.record.set_text(if recording { "Stop recording" } else { "Start recording" });
        let _ = tray.set_tooltip(Some(match &game {
            Some(g) if recording => format!("Recording {g}"),
            _ => "Bareline".into(),
        }));
        let _ = tray.set_icon(Some(mark::now(mark::small(), recording)));
        if let Some(w) = app.get_webview_window(MAIN) {
            // The taskbar shows it half as big again.
            let _ = w.set_icon(mark::now(mark::small() * 3 / 2, false));
        }
    });
}

/// Brings the window to the front, or makes a new one.
pub fn show(app: &AppHandle) {
    let app = app.clone();
    // Creating a window from inside an event handler would hang.
    thread::spawn(move || {
        if app.get_webview_window(MAIN).is_none() {
            let config = app.config().app.windows.iter().find(|w| w.label == MAIN);
            // Fails harmlessly if a second click got there first.
            let made = config.cloned().map(|mut c| {
                place::restore(&mut c, &app.config().identifier);
                WebviewWindowBuilder::from_config(&app, &c).and_then(|b| b.build())
            });
            if let Some(Err(e)) = made {
                eprintln!("could not open the window: {e}");
            }
        }
        if let Some(w) = app.get_webview_window(MAIN) {
            let _ = w.unminimize();
            let _ = w.show();
            let _ = w.set_focus();
            changed(&app);
        }
    });
}
