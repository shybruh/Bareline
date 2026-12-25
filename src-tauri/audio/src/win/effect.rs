//! Puts the mic effect on a microphone, and takes it off again.
//!
//! Changing this needs admin rights, so it runs in a short-lived elevated copy
//! of Bareline. Everything it replaces is written down first.

use super::devices::{self, Flow};
use super::registry::{delete, Key, Value, HKEY_LOCAL_MACHINE};
use super::stream::Capture;
use crate::link::{self, Link};
use std::os::windows::process::CommandExt;
use std::path::PathBuf;
use std::process::Command;
use std::sync::atomic::Ordering::Relaxed;
use std::time::{Duration, Instant};
use windows_core::Result;

/// Same as `CLSID` in the mic crate.
pub const CLSID: &str = "{6b1f0c52-93d4-4c8e-a1b7-2f5e0d9ab731}";
const NAME: &str = "Bareline mic";

/// Our notes: which mic, and what was there before.
const NOTES: &str = r"SOFTWARE\Bareline\Mic";
const AUDIO: &str = r"SOFTWARE\Microsoft\Windows\CurrentVersion\Audio";
/// Windows normally only lets Microsoft-signed effects into its audio process.
const UNSIGNED: &str = "DisableProtectedAudioDG";

/// A step in Windows' processing that takes an effect.
struct Place {
    slot: &'static str,
    /// The same as a list. Windows prefers this one when a driver sets it.
    slots: &'static str,
    modes: &'static str,
    /// Also reaches apps that ask for the untouched mic, as Discord can.
    raw: bool,
}
/// Best first. Not every device has the first one.
const PLACES: [Place; 2] = [
    Place {
        slot: "{d04e05a6-594b-4fb6-a80d-01af5eed7d1d},7",
        slots: "{d04e05a6-594b-4fb6-a80d-01af5eed7d1d},15",
        modes: "{d3993a3f-99c2-4402-b5ec-a92a0367664b},7",
        raw: true,
    },
    Place {
        slot: "{d04e05a6-594b-4fb6-a80d-01af5eed7d1d},6",
        slots: "{d04e05a6-594b-4fb6-a80d-01af5eed7d1d},14",
        modes: "{d3993a3f-99c2-4402-b5ec-a92a0367664b},6",
        raw: false,
    },
];
/// Raise this when the mic effect changes: how it is installed, `link.rs`, or
/// how any built-in effect sounds. Users are then asked to update it.
const VERSION: u32 = 2;
const DEFAULT_MODE: &str = "{C18E2F7E-933D-4965-B7D1-1EEF228D2AF3}";
/// "Audio enhancements: off" in Windows' settings.
const EFFECTS_OFF: &str = "{1da5d803-d492-4edd-8c23-e0c0ffee7f0e},5";
/// What version 1 changed. Later ones write down their own list.
const TOUCHED_V1: [&str; 4] = [PLACES[1].slot, PLACES[1].slots, PLACES[1].modes, EFFECTS_OFF];

#[derive(Debug, PartialEq, Eq, Clone, Copy)]
#[repr(i32)]
pub enum Outcome {
    Done = 0,
    Failed = 1,
    /// Windows would not run it, so it was taken off again.
    Refused = 2,
}

fn dll() -> PathBuf {
    link::folder().join("bareline_mic.dll")
}

/// Id of the mic that has the effect.
pub fn installed_on() -> Option<String> {
    Key::read(HKEY_LOCAL_MACHINE, NOTES).ok()?.text("Endpoint")
}

/// Different after every install.
pub fn installed_at() -> Option<String> {
    Key::read(HKEY_LOCAL_MACHINE, NOTES).ok()?.text("Installed")
}

/// Is the installed effect as new as the one this Bareline comes with?
pub fn is_current() -> bool {
    Key::read(HKEY_LOCAL_MACHINE, NOTES).ok().and_then(|n| n.get("Version")?.as_number()) == Some(VERSION)
}

fn fx_path(endpoint: &str) -> Option<String> {
    let guid = endpoint.rsplit('.').next().filter(|g| g.starts_with('{') && g.ends_with('}') && !g.contains('\\'))?;
    Some(format!(r"SOFTWARE\Microsoft\Windows\CurrentVersion\MMDevices\Audio\Capture\{guid}\FxProperties"))
}

/// Needs admin rights.
pub fn install(endpoint: &str, bytes: &[u8]) -> Outcome {
    if installed_on().is_some() && remove() != Outcome::Done {
        return Outcome::Failed;
    }
    let known = devices::list(Flow::Input).is_ok_and(|all| all.iter().any(|d| d.id == endpoint));
    if !known || bytes.is_empty() {
        return Outcome::Failed;
    }
    for place in &PLACES {
        if put(endpoint, bytes, place).is_err() {
            remove();
            return Outcome::Failed;
        }
        restart_audio();
        if runs(endpoint, place.raw) {
            return Outcome::Done;
        }
        if remove() != Outcome::Done {
            return Outcome::Failed;
        }
    }
    Outcome::Refused
}

fn put(endpoint: &str, bytes: &[u8], place: &Place) -> Result<()> {
    std::fs::create_dir_all(link::folder())?;
    // Windows may still hold an old copy open. That can be renamed, not replaced.
    if dll().exists() {
        let old = link::folder().join(format!("old-{}.dll", std::process::id()));
        std::fs::rename(dll(), old)?;
    }
    std::fs::write(dll(), bytes)?;
    drop(Link::create(&link::path())?);
    // Bareline runs as the user; the effect as a restricted service.
    let allow = ["*S-1-5-32-545:(R,W)", "*S-1-5-19:(R,W)", "*S-1-5-33:(R,W)"];
    let file = link::path();
    let done = system("icacls.exe").arg(&file).arg("/grant").args(allow).status()?;
    if !done.success() {
        return Err(std::io::Error::other("icacls").into());
    }

    let class = Key::create(HKEY_LOCAL_MACHINE, &format!(r"SOFTWARE\Classes\CLSID\{CLSID}"))?;
    class.set("", &Value::text(NAME))?;
    let server = Key::create(class.handle(), "InprocServer32")?;
    server.set("", &Value::text(&dll().to_string_lossy()))?;
    server.set("ThreadingModel", &Value::text("Both"))?;
    let apo = Key::create(HKEY_LOCAL_MACHINE, &format!(r"SOFTWARE\Classes\AudioEngine\AudioProcessingObjects\{CLSID}"))?;
    apo.set("FriendlyName", &Value::text(NAME))?;
    apo.set("Copyright", &Value::text(""))?;
    for (name, n) in [
        ("MajorVersion", 1),
        ("MinorVersion", 0),
        ("Flags", 15),
        ("MinInputConnections", 1),
        ("MaxInputConnections", 1),
        ("MinOutputConnections", 1),
        ("MaxOutputConnections", 1),
        ("MaxInstances", u32::MAX),
        ("NumAPOInterfaces", 1),
    ] {
        apo.set(name, &Value::number(n))?;
    }
    // IAudioSystemEffects
    apo.set("APOInterface0", &Value::text("{5FA00F27-ADD6-499A-8A9D-6B98521FA75B}"))?;

    let path = fx_path(endpoint).ok_or_else(windows_core::Error::empty)?;
    let fx = Key::create(HKEY_LOCAL_MACHINE, &path)?;
    // Write down what is there before touching any of it.
    let notes = Key::create(HKEY_LOCAL_MACHINE, NOTES)?;
    let before = Key::create(notes.handle(), "Before")?;
    let touched = [place.slot, place.slots, place.modes, EFFECTS_OFF];
    for name in touched {
        if let Some(v) = fx.get(name) {
            before.set(name, &v)?;
        }
    }
    let audio = Key::create(HKEY_LOCAL_MACHINE, AUDIO)?;
    let unsigned_ok = audio.get(UNSIGNED).and_then(|v| v.as_number()) == Some(1);
    notes.set("Unsigned", &Value::number(!unsigned_ok as u32))?;
    notes.set("Touched", &Value::list(&touched.map(String::from)))?;
    notes.set("Version", &Value::number(VERSION))?;
    let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap_or_default();
    notes.set("Installed", &Value::text(&now.as_millis().to_string()))?;
    notes.set("Endpoint", &Value::text(endpoint))?;

    if !unsigned_ok {
        audio.set(UNSIGNED, &Value::number(1))?;
    }
    match fx.get(place.slots).map(|v| v.as_list()).filter(|l| !l.is_empty()) {
        Some(mut all) => {
            all.push(CLSID.into());
            fx.set(place.slots, &Value::list(&all))?;
        }
        None => fx.set(place.slot, &Value::text(CLSID))?,
    }
    let mut modes = fx.get(place.modes).map(|v| v.as_list()).unwrap_or_default();
    if !modes.iter().any(|m| m.eq_ignore_ascii_case(DEFAULT_MODE)) {
        modes.push(DEFAULT_MODE.into());
        fx.set(place.modes, &Value::list(&modes))?;
    }
    if fx.get(EFFECTS_OFF).and_then(|v| v.as_number()).is_some_and(|n| n != 0) {
        fx.set(EFFECTS_OFF, &Value::number(0))?;
    }
    Ok(())
}

/// Puts everything back. Needs admin rights.
pub fn remove() -> Outcome {
    if undo().is_err() {
        // Still registered, so the files have to stay.
        return Outcome::Failed;
    }
    restart_audio();
    // Windows has let go of the DLL now.
    let folder = link::folder();
    for f in std::fs::read_dir(&folder).into_iter().flatten().flatten() {
        let name = f.file_name().to_string_lossy().into_owned();
        if name == "bareline_mic.dll" || name == "mic.bin" || (name.starts_with("old-") && name.ends_with(".dll")) {
            let _ = std::fs::remove_file(f.path());
        }
    }
    let _ = std::fs::remove_dir(folder);
    Outcome::Done
}

fn undo() -> Result<()> {
    if let Ok(notes) = Key::edit(HKEY_LOCAL_MACHINE, NOTES) {
        let before = Key::read(notes.handle(), "Before");
        if let Some(path) = notes.text("Endpoint").as_deref().and_then(fx_path) {
            if let Ok(fx) = Key::edit(HKEY_LOCAL_MACHINE, &path) {
                let touched = notes.get("Touched").map(|v| v.as_list()).unwrap_or_else(|| TOUCHED_V1.map(String::from).into());
                let ours = PLACES
                    .iter()
                    .flat_map(|p| [p.slot, p.slots])
                    .any(|n| fx.get(n).is_some_and(|v| v.as_list().iter().any(|c| c.eq_ignore_ascii_case(CLSID))));
                // If a driver update already replaced it, leave that alone.
                if ours {
                    for name in touched.iter().map(String::as_str) {
                        match before.as_ref().ok().and_then(|b| b.get(name)) {
                            Some(v) => fx.set(name, &v)?,
                            None if fx.get(name).is_some() => fx.remove(name)?,
                            None => {}
                        }
                    }
                }
            }
        }
        if notes.get("Unsigned").and_then(|v| v.as_number()) == Some(1) {
            if let Ok(audio) = Key::edit(HKEY_LOCAL_MACHINE, AUDIO) {
                let _ = audio.remove(UNSIGNED);
            }
        }
        drop((before, notes));
        delete(HKEY_LOCAL_MACHINE, NOTES)?;
    }
    let _ = delete(HKEY_LOCAL_MACHINE, &format!(r"SOFTWARE\Classes\AudioEngine\AudioProcessingObjects\{CLSID}"));
    let _ = delete(HKEY_LOCAL_MACHINE, &format!(r"SOFTWARE\Classes\CLSID\{CLSID}"));
    Ok(())
}

fn system(program: &str) -> Command {
    let root = std::env::var_os("SystemRoot").unwrap_or_else(|| r"C:\Windows".into());
    let mut c = Command::new(PathBuf::from(root).join("System32").join(program));
    c.creation_flags(0x0800_0000); // no console window
    c
}

/// Windows only looks for effects when its audio service starts.
fn restart_audio() {
    let _ = system("net.exe").args(["stop", "audiosrv", "/y"]).status();
    let _ = system("net.exe").args(["start", "audiosrv"]).status();
}

/// Records from the mic for a moment to see that it works with the effect on.
fn runs(endpoint: &str, raw: bool) -> bool {
    let Ok(link) = Link::open(&link::path()) else { return false };
    let start = link.shared().beat.load(Relaxed);
    let end = Instant::now() + Duration::from_secs(8);
    while Instant::now() < end {
        let mut frames = 0;
        // Some devices have no raw sound, and then there is nothing to miss.
        let mic = if raw { Capture::microphone_as(endpoint, true, true) } else { Capture::microphone(endpoint) };
        if let Ok(mic) = mic.or_else(|_| Capture::microphone(endpoint)) {
            let stop = Instant::now() + Duration::from_millis(1200);
            while Instant::now() < stop && mic.read(100, |f| frames += f.len()).is_ok() {}
        }
        let beats = link.shared().beat.load(Relaxed).wrapping_sub(start);
        if frames > 24_000 && beats > 20 {
            return true;
        }
        std::thread::sleep(Duration::from_millis(300));
    }
    false
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn values_survive_the_trip() {
        let list = vec!["{a}".to_string(), "{b}".into()];
        assert_eq!(Value::list(&list).as_list(), list);
        assert_eq!(Value::text("{a}").as_list(), ["{a}"]);
        assert_eq!(Value::number(7).as_number(), Some(7));
        assert!(fx_path("{0.0.1.00000000}.{341d480b-e7da-47ae-962c-9a847f544340}").unwrap().ends_with(r"{341d480b-e7da-47ae-962c-9a847f544340}\FxProperties"));
        assert_eq!(fx_path(r"x.{..\evil}"), None);
    }
}
