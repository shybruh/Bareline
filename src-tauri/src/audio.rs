//! Connects the UI to the audio backend.

use bareline_audio::settings::{ChannelId, State as Mixer};
use bareline_audio::tap::Listen;
use bareline_audio::vst::kind::{self, Kind, Kinds};
use bareline_audio::vst::scan::{self, Found};
use bareline_audio::win::process;
use bareline_audio::{Hub, World};
use std::os::windows::process::CommandExt;
use std::path::PathBuf;
use std::sync::atomic::Ordering::Relaxed;
use std::sync::mpsc::{self, RecvTimeoutError, Sender};
use std::sync::Mutex;
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};
use tauri::ipc::{Channel, InvokeResponseBody};
use tauri::{AppHandle, Emitter, Manager, State};

pub const GUARD: &str = "--guard";
pub const KIND: &str = "--plugin-kind";
const CREATE_NO_WINDOW: u32 = 0x0800_0000;
/// Just over a second, which is how long a full meter takes to fall.
const FALL: u32 = 60;
/// Switching away for a moment shouldn't close and open the mic.
const AWAY: Duration = Duration::from_secs(10);

pub struct Audio {
    hub: Mutex<Option<Hub>>,
    saver: Mutex<Option<Saver>>,
    frames: Mutex<Option<Channel<InvokeResponseBody>>>,
    /// The latest settings, for the window when it opens again.
    mixer: Mutex<Option<Mixer>>,
}

impl Audio {
    fn set(&self, state: Mixer) {
        *self.mixer.lock().unwrap() = Some(state.clone());
        if let Some(s) = self.saver.lock().unwrap().as_ref() {
            let _ = s.tx.send(state.clone());
        }
        if let Some(hub) = self.hub.lock().unwrap().as_ref() {
            hub.set(state);
        }
    }
}

/// Writes settings a moment after the last change, not on every knob step.
struct Saver {
    tx: Sender<Mixer>,
    thread: JoinHandle<()>,
}

impl Saver {
    fn new(file: PathBuf) -> Self {
        let (tx, rx) = mpsc::channel::<Mixer>();
        let thread = thread::spawn(move || {
            while let Ok(mut latest) = rx.recv() {
                let ended = loop {
                    match rx.recv_timeout(Duration::from_millis(400)) {
                        Ok(newer) => latest = newer,
                        Err(e) => break e == RecvTimeoutError::Disconnected,
                    }
                };
                // Never leaves half a file behind.
                let part = file.with_extension("part");
                let saved = serde_json::to_vec_pretty(&latest)
                    .map_err(std::io::Error::from)
                    .and_then(|json| std::fs::write(&part, json))
                    .and_then(|_| std::fs::rename(&part, &file));
                if let Err(e) = saved {
                    eprintln!("could not save settings: {e}");
                }
                if ended {
                    break;
                }
            }
        });
        Self { tx, thread }
    }
}

pub fn start(app: &AppHandle) {
    bareline_audio::watch_for_shutdown();
    // If we crash, this second process gives apps their volume back.
    if let Ok(exe) = std::env::current_exe() {
        let _ = std::process::Command::new(exe)
            .args([GUARD, &std::process::id().to_string()])
            .creation_flags(CREATE_NO_WINDOW)
            .spawn();
    }

    let folder = app.path().app_config_dir().unwrap_or_default();
    let _ = std::fs::create_dir_all(&folder);
    let file = folder.join("mixer.json");

    let handle = app.clone();
    let (hub, mut monitor) = Hub::start(folder.join("plugins"), move |world| {
        let _ = handle.emit("world", world);
        // Not left to the window, which sleeps behind a fullscreen game.
        sort(&handle, world);
    });
    let mixer = std::fs::read(&file).ok().and_then(|b| serde_json::from_slice::<Mixer>(&b).ok()).map(|mut m| {
        // These are for right now, not for next time.
        (m.solo, m.listening) = (None, false);
        m
    });
    app.manage(Audio {
        hub: Mutex::new(Some(hub)),
        saver: Mutex::new(Some(Saver::new(file))),
        frames: Mutex::new(None),
        mixer: Mutex::new(mixer),
    });

    // The window may stay closed, so don't wait for it.
    let audio = app.state::<Audio>();
    let saved = audio.mixer.lock().unwrap().clone();
    if let Some(m) = saved {
        audio.set(m);
    }

    let handle = app.clone();
    thread::spawn(move || {
        // Frames of silence left to send, so the meters fall before they rest.
        let mut fall = 0;
        let mut looked = Instant::now();
        loop {
            let audio = handle.state::<Audio>();
            let open = audio.frames.lock().unwrap().is_some();
            let active = open && process::in_front();
            if active {
                looked = Instant::now();
            }
            if let Some(hub) = audio.hub.lock().unwrap().as_ref() {
                hub.seen(open && looked.elapsed() < AWAY);
            }
            if active {
                fall = FALL;
            } else if fall == 0 || !open {
                thread::sleep(Duration::from_millis(100));
                continue;
            } else {
                fall -= 1;
            }
            thread::sleep(Duration::from_millis(20));
            let mut frame = monitor.frame();
            if !active {
                frame.fill(0.0);
            }
            let frames = audio.frames.lock().unwrap();
            if let Some(to) = frames.as_ref() {
                let bytes = frame.iter().flat_map(|v| v.to_le_bytes()).collect();
                let _ = to.send(InvokeResponseBody::Raw(bytes));
            }
        }
    });
}

fn sort(app: &AppHandle, world: &World) {
    let Some(audio) = app.try_state::<Audio>() else { return };
    let Some(mut state) = audio.mixer.lock().unwrap().clone() else { return };
    if state.sort(&world.apps) {
        audio.set(state);
    }
}

/// Mutes or unmutes the mic, and says which it did.
pub fn toggle_mic(app: &AppHandle) -> Option<bool> {
    let audio = app.state::<Audio>();
    let mut state = audio.mixer.lock().unwrap().clone()?;
    let mic = state.channels.iter_mut().find(|c| c.id == ChannelId::Mic)?;
    mic.muted = !mic.muted;
    let muted = mic.muted;
    audio.set(state);
    let _ = app.emit("mic-muted", muted);
    Some(muted)
}

/// Is this app on the game channel, or somewhere else? None if the mixer
/// doesn't have it.
pub fn is_game(app: &AppHandle, exe: &str) -> Option<bool> {
    let audio = app.state::<Audio>();
    let mixer = audio.mixer.lock().unwrap();
    mixer.as_ref()?.apps.iter().find(|a| a.id == exe).map(|a| a.channel == ChannelId::Game)
}

/// The sound of every channel, for recording.
pub fn listen(app: &AppHandle) -> Option<Listen> {
    app.state::<Audio>().hub.lock().unwrap().as_ref()?.listen.lock().unwrap().take()
}

/// The window is gone, so there is nobody to draw for.
pub fn window_closed(app: &AppHandle) {
    *app.state::<Audio>().frames.lock().unwrap() = None;
}

pub fn stop(app: &AppHandle) {
    let audio = app.state::<Audio>();
    // Dropping the hub gives every app its own volume back. Its thread may be
    // waiting for the lock, so let go of that first.
    let hub = audio.hub.lock().unwrap().take();
    drop(hub);
    let saver = audio.saver.lock().unwrap().take();
    if let Some(Saver { tx, thread }) = saver {
        drop(tx);
        let _ = thread.join();
    }
}

/// Saved mixer, if there is one, and what is on this PC.
#[tauri::command]
pub fn audio_load(audio: State<Audio>) -> (Option<Mixer>, World) {
    let saved = audio.mixer.lock().unwrap().clone();
    let world = audio.hub.lock().unwrap().as_ref().map(Hub::world).unwrap_or_default();
    (saved, world)
}

#[tauri::command]
pub fn audio_set(audio: State<Audio>, mut state: Mixer) {
    // The window may not know yet about an app that just started.
    let world = audio.hub.lock().unwrap().as_ref().map(Hub::world);
    if let Some(world) = world {
        state.sort(&world.apps);
    }
    audio.set(state);
}

/// Which channel's effects are on screen.
#[tauri::command]
pub fn audio_watch(audio: State<Audio>, channel: ChannelId) {
    if let Some(hub) = audio.hub.lock().unwrap().as_ref() {
        hub.meters.watched.store(channel as usize, Relaxed);
    }
}

/// Live meters and graphs, about 50 times a second.
#[tauri::command]
pub fn audio_frames(audio: State<Audio>, to: Channel<InvokeResponseBody>) {
    *audio.frames.lock().unwrap() = Some(to);
}

/// Installed effects. New plugins are all listed at first; once it is known
/// which of them are instruments, the window gets a shorter list.
#[tauri::command]
pub async fn vst_scan(app: AppHandle, again: bool) -> Vec<Found> {
    tauri::async_runtime::spawn_blocking(move || {
        let all = scan::all();
        let file = app.path().app_config_dir().unwrap_or_default().join("plugin-kinds.json");
        let kinds = Kinds::open(file);
        let effects = kinds.effects(&all);
        let new: Vec<Found> = all
            .iter()
            .filter(|p| kinds.of(p).is_none_or(|k| again && k == Kind::Unknown))
            .cloned()
            .collect();
        if !new.is_empty() {
            thread::spawn(move || sort_out(&app, kinds, &all, &new));
        }
        effects
    })
    .await
    .unwrap_or_default()
}

fn sort_out(app: &AppHandle, mut kinds: Kinds, all: &[Found], new: &[Found]) {
    static BUSY: Mutex<()> = Mutex::new(());
    let (Ok(_busy), Ok(exe)) = (BUSY.try_lock(), std::env::current_exe()) else { return };
    kinds.learn(new, |path| kind::ask(&exe, KIND, path));
    if let Err(e) = kinds.save(all) {
        eprintln!("could not save plugin kinds: {e}");
    }
    let _ = app.emit("vsts", kinds.effects(all));
}

/// Shows a plugin's own window.
#[tauri::command]
pub fn vst_open(audio: State<Audio>, key: String) {
    if let Some(hub) = audio.hub.lock().unwrap().as_ref() {
        hub.plugins.open(&key);
    }
}

/// Loads a plugin again that crashed or failed before.
#[tauri::command]
pub fn vst_retry(audio: State<Audio>, key: String) {
    if let Some(hub) = audio.hub.lock().unwrap().as_ref() {
        hub.plugins.retry(&key);
    }
}
