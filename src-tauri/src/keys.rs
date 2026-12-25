//! Hotkeys that work anywhere.

use crate::prefs::Prefs;
use crate::{audio, chime, clips};
use std::sync::Mutex;
use std::thread;
use tauri::{AppHandle, Manager};
use tauri_plugin_global_shortcut::{GlobalShortcutExt, ShortcutState};
use windows::Win32::System::Diagnostics::Debug::MessageBeep;
use windows::Win32::UI::WindowsAndMessaging::MB_OK;

/// What we have now, or empty.
#[derive(Default)]
struct Keys(Mutex<[String; 3]>);

// The sounds are the only sign, in the middle of a game, that it worked.
const ACTIONS: [fn(&AppHandle); 3] = [
    |app| {
        if clips::save(app).is_ok() {
            let _ = unsafe { MessageBeep(MB_OK) };
        }
    },
    clips::record,
    |app| {
        if let Some(muted) = audio::toggle_mic(app) {
            chime::play(chime::MIC, !muted);
        }
    },
];

pub fn start(app: &AppHandle) {
    app.manage(Keys::default());
}

/// Returns those that couldn't be had.
pub fn changed(app: &AppHandle, p: &Prefs) -> Vec<String> {
    let state = app.state::<Keys>();
    let mut have = state.0.lock().unwrap();
    let want = [&p.clip_key, &p.record_key, &p.mic_key];
    let keys = app.global_shortcut();
    // All of them first, because two may have been swapped.
    for (have, want) in have.iter_mut().zip(want) {
        if have != want && !have.is_empty() {
            let _ = keys.unregister(have.as_str());
            have.clear();
        }
    }
    let mut taken = Vec::new();
    for ((have, want), action) in have.iter_mut().zip(want).zip(ACTIONS) {
        if have == want || want.is_empty() {
            continue;
        }
        let done = keys.on_shortcut(want.as_str(), move |app, _, e| {
            if e.state == ShortcutState::Pressed {
                let app = app.clone();
                thread::spawn(move || action(&app));
            }
        });
        match done {
            Ok(()) => *have = want.clone(),
            Err(_) => taken.push(want.clone()),
        }
    }
    taken
}
