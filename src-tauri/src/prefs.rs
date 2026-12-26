//! Settings that are not about sound.

use crate::clips;
use serde::{Deserialize, Serialize};
use std::path::PathBuf;
use std::sync::Mutex;
use tauri::{AppHandle, Manager, State};

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct Prefs {
    pub theme: String,
    /// "Compact" or "Standard", which has more room.
    pub layout: String,
    /// "Audio" or "Clips".
    pub first_tab: String,
    pub close_to_tray: bool,
    /// Keep the last moments of a game ready to be saved.
    pub replay: bool,
    pub clip_seconds: u32,
    /// Lines, or 0 for the same as the game.
    pub height: u32,
    pub fps: u32,
    /// "h264" or "hevc".
    pub codec: String,
    /// "standard", "high", "highest" or "custom".
    pub quality: String,
    /// Megabits per second, for "custom".
    pub bitrate: u32,
    /// Say when a game is being recorded, and what was saved at the end.
    pub card: bool,
    /// Where clips go, or empty for the usual place.
    pub folder: String,
    pub clip_key: String,
    /// Starts or stops a recording.
    pub record_key: String,
    pub mic_key: String,
    /// Look for kills in Counter-Strike 2.
    pub cs2: bool,
    /// Look for kills in the picture of Overwatch.
    pub overwatch: bool,
    /// The same for Valorant.
    pub valorant: bool,
    /// Listen to League of Legends.
    pub league: bool,
    /// Listen to Rocket League, which marks goals.
    pub rocket_league: bool,
    /// Kills in a row that save a clip by themselves, or 0 to only mark them.
    pub kill_clips: u32,
}

impl Default for Prefs {
    fn default() -> Self {
        Self {
            theme: "Dark".into(),
            layout: "Compact".into(),
            first_tab: "Audio".into(),
            close_to_tray: true,
            replay: true,
            clip_seconds: 60,
            height: 0,
            fps: 60,
            codec: "h264".into(),
            quality: "standard".into(),
            bitrate: 50,
            card: true,
            folder: String::new(),
            clip_key: "Alt+F10".into(),
            record_key: "Alt+F9".into(),
            mic_key: "Alt+M".into(),
            cs2: false,
            overwatch: true,
            valorant: true,
            league: true,
            rocket_league: false,
            kill_clips: 3,
        }
    }
}

pub struct Saved {
    file: PathBuf,
    now: Mutex<Prefs>,
}

pub fn start(app: &AppHandle) {
    let file = app.path().app_config_dir().unwrap_or_default().join("settings.json");
    let now = std::fs::read(&file).ok().and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or_default();
    app.manage(Saved { file, now: Mutex::new(now) });
}

pub fn get(app: &AppHandle) -> Prefs {
    app.state::<Saved>().now.lock().unwrap().clone()
}

#[tauri::command]
pub fn prefs_load(app: AppHandle) -> Prefs {
    get(&app)
}

#[tauri::command]
pub fn prefs_save(app: AppHandle, saved: State<Saved>, prefs: Prefs) -> Result<(), String> {
    clips::changed(&app, &prefs);
    let mut now = saved.now.lock().unwrap();
    *now = prefs;
    // Never leaves half a file behind.
    let part = saved.file.with_extension("part");
    serde_json::to_vec_pretty(&*now)
        .map_err(std::io::Error::from)
        .and_then(|json| std::fs::write(&part, json))
        .and_then(|_| std::fs::rename(&part, &saved.file))
        .map_err(|e| e.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fills_in_what_an_older_file_lacks() {
        let p: Prefs = serde_json::from_str(r#"{"theme":"Light"}"#).unwrap();
        assert_eq!(p, Prefs { theme: "Light".into(), ..Default::default() });
        assert!(serde_json::to_string(&p).unwrap().contains("closeToTray"));
    }
}
