//! Gets new versions from GitHub. They are downloaded in the background and
//! installed when the user restarts.

use crate::{audio, clips, place, tray};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering::Relaxed};
use std::sync::Mutex;
use std::thread;
use std::time::Duration;
use tauri::{AppHandle, Emitter, Manager};
use tauri_plugin_updater::{Update, UpdaterExt};

const FIRST: Duration = Duration::from_secs(20);
const EVERY: Duration = Duration::from_secs(6 * 60 * 60);
/// In latest.json, next to the installer.
const PORTABLE: &str = "windows-x86_64-portable";

#[derive(Default)]
pub struct Updates {
    /// Downloaded, and waiting for a restart.
    ready: Mutex<Option<Update>>,
    /// Only one look at a time.
    looking: tauri::async_runtime::Mutex<()>,
    /// This is the first start of a new version.
    new: AtomicBool,
}

/// The installer leaves an uninstaller next to the app.
fn portable(exe: &Path) -> bool {
    !exe.with_file_name("uninstall.exe").exists()
}

fn package(app: &AppHandle) -> Result<PathBuf, String> {
    let folder = app.path().app_cache_dir().map_err(|e| e.to_string())?;
    std::fs::create_dir_all(&folder).map_err(|e| e.to_string())?;
    Ok(folder.join("update.bin"))
}

/// Is this another version than last time? Needed before there is an app.
pub fn is_new(identifier: &str, version: &str) -> bool {
    let file = place::folder(identifier).join("version.txt");
    let last = std::fs::read_to_string(&file).ok();
    if last.as_deref() != Some(version) {
        let _ = std::fs::create_dir_all(place::folder(identifier));
        let _ = std::fs::write(&file, version);
    }
    last.is_some_and(|l| l != version)
}

pub fn start(app: &AppHandle, new: bool) {
    app.manage(Updates { new: AtomicBool::new(new), ..Default::default() });
    if cfg!(debug_assertions) {
        return;
    }
    let app = app.clone();
    thread::spawn(move || {
        thread::sleep(FIRST);
        // The old version has closed by now.
        if let Ok(exe) = std::env::current_exe() {
            let _ = std::fs::remove_file(exe.with_extension("old"));
        }
        loop {
            if let Err(e) = tauri::async_runtime::block_on(look(&app)) {
                eprintln!("could not look for updates: {e}");
            }
            thread::sleep(EVERY);
        }
    });
}

/// Downloads the newest version unless it is already here or running.
async fn look(app: &AppHandle) -> Result<Option<String>, String> {
    let updates = app.state::<Updates>();
    let _one = updates.looking.lock().await;
    let exe = std::env::current_exe().map_err(|e| e.to_string())?;
    let handle = app.clone();
    let mut updater = app.updater_builder().on_before_exit(move || close(&handle));
    if portable(&exe) {
        updater = updater.target(PORTABLE);
    }
    let found = async { updater.build()?.check().await }.await.map_err(|e| e.to_string())?;
    let Some(update) = found else { return Ok(None) };
    let version = update.version.clone();
    if updates.ready.lock().unwrap().as_ref().is_some_and(|r| r.version == version) {
        return Ok(Some(version));
    }
    let bytes = update.download(|_, _| {}, || {}).await.map_err(|e| e.to_string())?;
    std::fs::write(package(app)?, bytes).map_err(|e| e.to_string())?;
    *updates.ready.lock().unwrap() = Some(update);
    let _ = app.emit("update", &version);
    Ok(Some(version))
}

/// The installer ends the app without the usual goodbye.
fn close(app: &AppHandle) {
    place::remember(app);
    clips::stop(app);
    audio::stop(app);
}

/// Puts `new` where `exe` is. A running program can be renamed, not replaced.
fn swap(exe: &Path, new: &[u8]) -> std::io::Result<()> {
    let (part, old) = (exe.with_extension("part"), exe.with_extension("old"));
    std::fs::write(&part, new)?;
    std::fs::rename(exe, &old)?;
    std::fs::rename(&part, exe).inspect_err(|_| {
        let _ = std::fs::rename(&old, exe);
    })
}

/// The version that is ready to install.
#[tauri::command]
pub fn update_ready(app: AppHandle) -> Option<String> {
    app.state::<Updates>().ready.lock().unwrap().as_ref().map(|u| u.version.clone())
}

#[tauri::command]
pub async fn update_look(app: AppHandle) -> Result<Option<String>, String> {
    look(&app).await
}

/// True once after an update.
#[tauri::command]
pub fn update_new(app: AppHandle) -> bool {
    app.state::<Updates>().new.swap(false, Relaxed)
}

#[tauri::command]
pub async fn update_install(app: AppHandle) -> Result<(), String> {
    if clips::now_playing(&app).1 {
        return Err("Stop the recording first".into());
    }
    let Some(update) = app.state::<Updates>().ready.lock().unwrap().clone() else { return Ok(()) };
    let work = tauri::async_runtime::spawn_blocking(move || {
        let bytes = std::fs::read(package(&app)?).map_err(|e| e.to_string())?;
        // The file may have changed since it was downloaded.
        update.verify(&bytes).map_err(|e| e.to_string())?;
        let exe = std::env::current_exe().map_err(|e| e.to_string())?;
        if portable(&exe) {
            swap(&exe, &bytes).map_err(|e| format!("Could not replace {}: {e}", exe.display()))?;
            if app.get_webview_window(tray::MAIN).is_some() {
                place::remember(&app);
            }
        } else if let Err(e) = update.install(bytes) {
            // Everything is closed by now, so start over.
            eprintln!("could not install the update: {e}");
        }
        app.request_restart();
        Ok(())
    });
    work.await.map_err(|e| e.to_string())?
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn takes_the_place_of_the_old_one() {
        let folder = std::env::temp_dir().join(format!("bareline-swap-{}", std::process::id()));
        std::fs::create_dir_all(&folder).unwrap();
        let exe = folder.join("My app.exe");
        // Something that can run while it is replaced.
        std::fs::copy(r"C:\Windows\System32\timeout.exe", &exe).unwrap();
        let mut running = std::process::Command::new(&exe).args(["/t", "5"]).stdin(std::process::Stdio::piped()).spawn().unwrap();
        swap(&exe, b"new").unwrap();
        assert_eq!(std::fs::read(&exe).unwrap(), b"new");
        assert!(exe.with_extension("old").exists() && !exe.with_extension("part").exists());
        assert!(portable(&exe));
        std::fs::write(folder.join("uninstall.exe"), b"").unwrap();
        assert!(!portable(&exe));
        let _ = running.kill();
        let _ = running.wait();
        std::fs::remove_dir_all(&folder).unwrap();
    }
}
