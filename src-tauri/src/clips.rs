//! Watches for games, keeps a recording of the last moments, and looks after
//! the saved clips.

use crate::live::{self, Feed, News, Source};
use crate::session::Sessions;
use crate::{audio, card, chime, keys, kills, prefs, tray};
use bareline_audio::settings::ChannelId;
use bareline_audio::sort::Guesser;
use bareline_audio::tap::Listen;
use bareline_audio::win::init_thread;
use bareline_capture::encoder::{Codec, Format};
use bareline_capture::export::export;
use bareline_capture::game::{file_name, Window};
use bareline_capture::reader::Movie;
use bareline_capture::replay::{Clip, Options, Rate, Recorder};
use bareline_capture::screen::Target;
use bareline_capture::tape::{self, Desk};
use bareline_capture::watch::Game;
use bareline_capture::{now, Time, SECOND};
use prefs::Prefs;
use serde::Serialize;
use std::collections::HashMap;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering::Relaxed};
use std::sync::Mutex;
use std::thread;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};
use tauri::ipc::Channel;
use tauri::{AppHandle, Emitter, Manager, State};
use windows::core::{HSTRING, PCWSTR};
use windows::Win32::Foundation::HWND;
use windows::Win32::Storage::FileSystem::GetDiskFreeSpaceExW;
use windows::Win32::System::Com::*;
use windows::Win32::System::Ole::{OleInitialize, OleUninitialize, DROPEFFECT_COPY};
use windows::Win32::System::SystemInformation::GetLocalTime;
use windows::Win32::UI::Shell::*;
use windows::Win32::UI::WindowsAndMessaging::IsWindow;

struct Running {
    recorder: Recorder,
    game: Window,
    name: String,
    options: Options,
    /// How many failures were written down.
    told: u32,
    /// The video that was last written down.
    video: Option<Format>,
    /// What the game itself tells.
    feed: Option<Feed>,
}

/// What the window shows about recording.
#[derive(Clone, Debug, Default, PartialEq, Serialize)]
pub struct Status {
    /// The game being recorded.
    game: Option<String>,
    error: Option<String>,
    /// When the recording to disk began, in milliseconds since 1970.
    recording: Option<u64>,
    /// Hotkeys that another app already has.
    taken: Vec<String>,
    /// Counter-Strike 2 has sent something.
    cs2: bool,
}

#[derive(Default)]
pub struct Clips {
    running: Mutex<Option<Running>>,
    listen: Mutex<Option<Listen>>,
    status: Mutex<Status>,
    /// Record the game in front as soon as there is one.
    want: AtomicBool,
    /// The clip whose sound was read last.
    open: Mutex<Option<(PathBuf, SystemTime, Movie)>>,
    /// One save at a time.
    saving: Mutex<()>,
    /// The last few hours of kills.
    kills: Mutex<Vec<Time>>,
    /// Those that may still become a clip.
    streak: Mutex<Vec<Time>>,
    sessions: Mutex<Sessions>,
    /// The window should go to the clips.
    page: AtomicBool,
    stop: AtomicBool,
}

#[derive(Clone, Debug, Serialize)]
pub struct Saved {
    path: String,
    title: String,
    game: String,
    /// Seconds.
    length: f64,
    kills: Vec<f64>,
    /// Everything is in one track, as in small exports.
    mixed: bool,
    /// Milliseconds since 1970.
    time: u64,
    /// MB.
    size: u64,
}

pub fn start(app: &AppHandle) {
    app.manage(Clips { listen: Mutex::new(audio::listen(app)), ..Default::default() });
    let now = prefs::get(app);
    changed(app, &now);
    if now.cs2 {
        // Also puts the file back if Steam removed it.
        if let Err(e) = cs2(app, true) {
            eprintln!("no kills from Counter-Strike 2: {e}");
        }
    }
    if now.rocket_league {
        // An update of the game may have undone it.
        if let Err(e) = live::switch_rocket_league(true) {
            eprintln!("no goals from Rocket League: {e}");
        }
    }
    let app = app.clone();
    thread::spawn(move || {
        init_thread();
        recover(&app);
        watch(&app)
    });
}

pub fn stop(app: &AppHandle) {
    let clips = app.state::<Clips>();
    clips.stop.store(true, Relaxed);
    // A clip that is being written gets finished first.
    let _saving = clips.saving.lock().unwrap();
    let running = clips.running.lock().unwrap().take();
    if let Some(r) = running {
        note(app, if r.recorder.recording() { "quit while recording" } else { "quit" });
        r.recorder.stop();
    }
}

fn folder(p: &Prefs, app: &AppHandle) -> PathBuf {
    if p.folder.is_empty() {
        app.path().video_dir().unwrap_or_default().join("Bareline")
    } else {
        PathBuf::from(&p.folder)
    }
}

/// Writes down what happened to recordings, to find out why one stopped.
fn note(app: &AppHandle, what: &str) {
    let Ok(folder) = app.path().app_config_dir() else { return };
    let file = folder.join("recording.log");
    if std::fs::metadata(&file).is_ok_and(|m| m.len() > 256 << 10) {
        let _ = std::fs::rename(&file, folder.join("recording-old.log"));
    }
    let t = unsafe { GetLocalTime() };
    if let Ok(mut f) = std::fs::OpenOptions::new().create(true).append(true).open(file) {
        let _ = writeln!(f, "{}-{:02}-{:02} {:02}:{:02}:{:02} {what}", t.wYear, t.wMonth, t.wDay, t.wHour, t.wMinute, t.wSecond);
    }
}

/// Called with new settings, and once at the start.
pub fn changed(app: &AppHandle, p: &Prefs) {
    let _ = app.asset_protocol_scope().allow_directory(folder(p, app), true);
    let taken = keys::changed(app, p);
    tell(app, |s| s.taken = taken);
}

fn tell(app: &AppHandle, change: impl FnOnce(&mut Status)) {
    let clips = app.state::<Clips>();
    let mut now = clips.status.lock().unwrap();
    let before = now.clone();
    change(&mut now);
    if *now != before {
        let _ = app.emit("clips-status", now.clone());
        drop(now);
        tray::changed(app);
    }
}

/// The game, and whether it is being recorded to disk.
pub fn now_playing(app: &AppHandle) -> (Option<String>, bool) {
    let clips = app.state::<Clips>();
    let now = clips.status.lock().unwrap();
    (now.game.clone(), now.recording.is_some())
}

fn options(p: &Prefs) -> Options {
    let least = if (p.cs2 || p.overwatch || p.valorant || p.league || p.rocket_league) && p.kill_clips > 0 { kills::KEEP } else { 5 };
    Options {
        codec: if p.codec == "hevc" { Codec::Hevc } else { Codec::H264 },
        height: (p.height > 0).then_some(p.height),
        fps: p.fps.clamp(10, 240),
        rate: match p.quality.as_str() {
            "high" => Rate::Times(1.75),
            "highest" => Rate::Times(3.0),
            "custom" => Rate::Fixed(p.bitrate.clamp(5, 200) * 1_000_000),
            _ => Rate::Times(1.0),
        },
        seconds: p.clip_seconds.clamp(least, 600),
    }
}

fn cs2(app: &AppHandle, on: bool) -> Result<(), String> {
    if !on {
        kills::turn_off();
        tell(app, |s| s.cs2 = false);
        return Ok(());
    }
    let app = app.clone();
    kills::turn_on(move |n| {
        tell(&app, |s| s.cs2 = true);
        killed(&app, n, now());
    })
}

fn killed(app: &AppHandle, n: u32, at: Time) {
    let clips = app.state::<Clips>();
    let new = std::iter::repeat_n(at, n as usize);
    clips.streak.lock().unwrap().extend(new.clone());
    let mut all = clips.kills.lock().unwrap();
    all.retain(|k| at - k < 12 * 3600 * SECOND);
    all.extend(new);
}

const ROCKET_LEAGUE: &str = "rocketleague.exe";

fn hear(app: &AppHandle, source: Source) -> Feed {
    let app = app.clone();
    Feed::start(source, move |news| match news {
        News::Connected => note(&app, &format!("connected to {source:?}")),
        News::Scored(n) => killed(&app, n, now()),
    })
}

/// Saves a clip once enough kills in a row are over.
fn save_streak(app: &AppHandle, p: &Prefs) {
    let clips = app.state::<Clips>();
    let (closing, goals) = {
        let running = clips.running.lock().unwrap();
        let r = running.as_ref();
        (r.is_none_or(|r| !r.game.open()), r.is_some_and(|r| r.game.exe() == ROCKET_LEAGUE))
    };
    let done = kills::finished(&mut clips.streak.lock().unwrap(), now(), closing);
    let Some(k) = done.filter(|k| p.kill_clips > 0 && (goals || k.len() >= p.kill_clips as usize)) else { return };
    let (from, until) = (k[0] - kills::BEFORE, k[k.len() - 1] + kills::AFTER);
    let what = if goals { "goal" } else { "kill" };
    let name = format!(" {} {what}{}", k.len(), if k.len() == 1 { "" } else { "s" });
    if let Err(e) = write(app, &name, |r| r.between(from, until)) {
        eprintln!("could not save a clip of kills: {e}");
    }
}

/// Finishes recordings that a crash or a power cut left behind.
fn recover(app: &AppHandle) {
    for p in inside(&folder(&prefs::get(app), app)).iter().filter(|p| p.is_dir()).flat_map(|p| inside(p)) {
        if p.extension().is_some_and(|e| e == tape::INDEX) {
            match tape::recover(&p) {
                Ok(path) => drop(app.emit("recording-saved", path.to_string_lossy())),
                Err(e) => eprintln!("could not finish {}: {e}", p.display()),
            }
        }
    }
}

/// Is there still room? A recording takes up to a few hundred MB per minute.
fn room(folder: &Path) -> bool {
    let mut free = 0;
    // The folder itself may not be there yet.
    let there = folder.ancestors().find(|f| f.is_dir()).unwrap_or(folder);
    let known = unsafe { GetDiskFreeSpaceExW(&HSTRING::from(there), Some(&mut free), None, None) };
    known.is_err() || free > 1 << 30
}

/// Starts or stops recording to disk.
pub fn record(app: &AppHandle) {
    let clips = app.state::<Clips>();
    // Quitting waits until the file is finished.
    let _one = clips.saving.lock().unwrap();
    let mut running = clips.running.lock().unwrap();
    match running.as_mut() {
        Some(r) if r.recorder.recording() => {
            let end = r.recorder.end();
            drop(running);
            note(app, "recording stopped by button or hotkey");
            tell(app, |s| s.recording = None);
            if let Some(t) = end {
                let _ = t.join();
            }
            chime::play(chime::RECORD_OFF);
        }
        Some(r) => begin(app, r),
        None => clips.want.store(true, Relaxed),
    }
}

fn begin(app: &AppHandle, r: &mut Running) {
    if !room(&folder(&prefs::get(app), app)) {
        tell(app, |s| s.error = Some(FULL.into()));
        return chime::play(chime::RECORD_OFF);
    }
    let (path, kills, done) = (app.clone(), app.clone(), app.clone());
    let (game, program) = (r.name.clone(), r.game.path.clone());
    r.recorder.begin(Desk {
        path: Box::new(move || place(&path, &game, "")),
        kills: Box::new(move || kills.state::<Clips>().kills.lock().unwrap().clone()),
        done: Box::new(move |file| match file {
            Ok(p) => {
                note(&done, &format!("saved {}", p.display()));
                done.state::<Clips>().sessions.lock().unwrap().saved(&program);
                let _ = done.emit("recording-saved", p.to_string_lossy());
            }
            Err(e) => {
                note(&done, &format!("could not write: {e}"));
                tell(&done, |s| (s.recording, s.error) = (None, Some(e.to_string())));
            }
        }),
    });
    note(app, &format!("recording {}", r.name));
    let time = SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or_default().as_millis() as u64;
    tell(app, |s| (s.recording, s.error) = (Some(time), None));
    chime::play(chime::RECORD_ON);
}

/// Shows over the game that it is being recorded.
fn announce(app: &AppHandle, r: &Running, p: &Prefs) {
    let taken = app.state::<Clips>().status.lock().unwrap().taken.contains(&p.clip_key);
    let recording = r.recorder.recording();
    let about = match p.clip_key.as_str() {
        _ if recording => "Recording".into(),
        "" => "Replay on".into(),
        _ if taken => "Replay on".into(),
        key => format!("Replay on · {key} to clip"),
    };
    card::show(r.game.handle, r.name.clone(), about, recording);
}

/// Says what was saved, once a game is closed.
fn sum_up(app: &AppHandle, p: &Prefs) {
    let clips = app.state::<Clips>();
    // One that is still being written counts too.
    let Ok(_one) = clips.saving.try_lock() else { return };
    let over = clips.sessions.lock().unwrap().over(Instant::now(), |h| unsafe { IsWindow(Some(HWND(h as _))) }.as_bool());
    for s in over.into_iter().filter(|s| p.card && s.clips > 0) {
        let app = app.clone();
        card::ask(format!("{} clip{} captured", s.clips, if s.clips == 1 { "" } else { "s" }), s.name, move || {
            app.state::<Clips>().page.store(true, Relaxed);
            let _ = app.emit("clips-wanted", ());
            tray::show(&app);
        });
    }
}

const FULL: &str = "The disk is almost full";

/// Starts and stops the recording as games come and go.
fn watch(app: &AppHandle) {
    let clips = app.state::<Clips>();
    let mut guesser = Guesser::default();
    let mut seen: HashMap<String, (bool, Instant)> = HashMap::new();
    // Why the program in front was left alone, last time.
    let mut left: Option<String> = None;
    let mut retry: Option<Instant> = None;
    let mut replay = None;
    // The window that the last card was for.
    let mut announced = None;
    note(app, &format!("started {}", app.package_info().version));
    while !clips.stop.load(Relaxed) {
        thread::sleep(Duration::from_secs(1));
        let p = prefs::get(app);
        let wanted = options(&p);
        if replay.replace(p.replay) != Some(p.replay) {
            note(app, if p.replay { "replay on" } else { "replay off" });
        }
        save_streak(app, &p);
        sum_up(app, &p);

        // Is what we have still right?
        let mut running = clips.running.lock().unwrap();
        if let Some(r) = running.as_mut() {
            r.recorder.keep(wanted.seconds);
            r.recorder.look(match r.game.exe().as_str() {
                "overwatch.exe" if p.overwatch => Some(Game::Overwatch),
                "valorant-win64-shipping.exe" if p.valorant => Some(Game::Valorant),
                _ => None,
            });
            let source = match r.game.exe().as_str() {
                "league of legends.exe" if p.league => Some(Source::League),
                ROCKET_LEAGUE if p.rocket_league => Some(Source::RocketLeague),
                _ => None,
            };
            if r.feed.as_ref().map(|f| f.source) != source {
                r.feed = source.map(|s| hear(app, s));
            }
            r.options.seconds = wanted.seconds;
            let failed = !r.recorder.alive();
            let report = r.recorder.report();
            if report.failures != r.told {
                note(app, &format!("video failed: {} ({})", report.error.as_deref().unwrap_or_default(), report.with));
                r.told = report.failures;
            }
            if let Some(f) = report.format.filter(|_| report.format != r.video) {
                note(app, &format!("video is {} ({})", f.label(), report.with));
                r.video = Some(f);
            }
            // Only once there really are pictures, and the game is looked at.
            if failed {
                announced = None;
            } else if announced != Some(r.game.handle) && report.seconds > 0.0 && Window::in_front().is_some_and(|w| w.handle == r.game.handle) {
                announced = Some(r.game.handle);
                if p.card {
                    announce(app, r, &p);
                }
            }
            // New settings have to wait for the end of a recording.
            let recording = r.recorder.recording();
            if recording && !room(&folder(&p, app)) {
                r.recorder.end();
                note(app, "recording stopped, disk almost full");
                tell(app, |s| (s.recording, s.error) = (None, Some(FULL.into())));
            }
            let other = !recording && (!p.replay || r.options != wanted);
            if failed || other || !r.game.open() {
                let error = failed.then(|| r.recorder.report().error).flatten();
                if error.is_some() {
                    retry = Some(Instant::now() + Duration::from_secs(15));
                }
                let old = running.take().expect("just looked");
                let why = if failed { "video gave up" } else if other { "settings changed" } else { "window closed" };
                note(app, &format!("{}: {why}{}", old.name, if recording { ", while recording" } else { "" }));
                *clips.listen.lock().unwrap() = old.recorder.stop();
                tell(app, |s| (s.game, s.recording, s.error) = (None, None, error));
            }
        }
        let want = clips.want.load(Relaxed);
        if !(p.replay || want) || retry.is_some_and(|t| Instant::now() < t) {
            continue;
        }
        // From here on it either works or it doesn't.
        clips.want.store(false, Relaxed);
        if let Some(r) = running.as_mut().filter(|_| want) {
            begin(app, r);
            continue;
        }
        let Some(front) = Window::in_front() else { continue };
        if running.as_ref().is_some_and(|r| r.game.handle == front.handle || r.recorder.recording()) {
            continue;
        }
        // What the mixer says goes, because the user can change that.
        let set = audio::is_game(app, &front.exe());
        // Windows may only find out later that something is a game.
        seen.retain(|_, (game, at)| *game || at.elapsed() < Duration::from_secs(5));
        let (guess, _) = *seen
            .entry(front.path.clone())
            .or_insert_with(|| (guesser.channel(&front.path) == Some(ChannelId::Game), Instant::now()));
        let mut skip = |why: &str| {
            let what = format!("left {} alone: {why}", front.exe());
            if left.as_ref() != Some(&what) {
                note(app, &what);
                left = Some(what);
            }
        };
        if !set.unwrap_or(guess) {
            if guess {
                skip("not on the game channel");
            } else if front.fills_screen() {
                skip(if front.path.contains('\\') { "not known as a game" } else { "not known as a game, folder hidden" });
            }
            if want {
                chime::play(chime::RECORD_OFF);
            }
            continue;
        }
        if let Some(old) = running.take() {
            *clips.listen.lock().unwrap() = old.recorder.stop();
        }
        let Some(listen) = clips.listen.lock().unwrap().take() else {
            skip("lost the sound");
            continue;
        };
        let name = front.name();
        note(app, &format!("watching {name}"));
        clips.sessions.lock().unwrap().enter(&front, &name);
        let recorder = Recorder::start(Target::Window(front.handle), wanted.clone(), listen, {
            let app = app.clone();
            move |at| killed(&app, 1, at)
        });
        let r = running.insert(Running { recorder, game: front, name: name.clone(), options: wanted, told: 0, video: None, feed: None });
        tell(app, |s| (s.game, s.error) = (Some(name), None));
        if want {
            begin(app, r);
        }
    }
}

fn free(folder: &Path, name: &str) -> PathBuf {
    let mut path = folder.join(format!("{name}.mp4"));
    let mut n = 2;
    while path.exists() {
        path = folder.join(format!("{name} ({n}).mp4"));
        n += 1;
    }
    path
}

/// A new file for this game. `about` goes behind the time in the name.
fn place(app: &AppHandle, game: &str, about: &str) -> std::io::Result<PathBuf> {
    let folder = folder(&prefs::get(app), app).join(game);
    std::fs::create_dir_all(&folder)?;
    let t = unsafe { GetLocalTime() };
    let name = format!("{}-{:02}-{:02} {:02}.{:02}.{:02}{about}", t.wYear, t.wMonth, t.wDay, t.wHour, t.wMinute, t.wSecond);
    Ok(free(&folder, &name))
}

pub fn save(app: &AppHandle) -> Result<String, String> {
    let seconds = prefs::get(app).clip_seconds;
    write(app, "", |r| r.snapshot(seconds))
}

fn write(app: &AppHandle, about: &str, pick: impl FnOnce(&Recorder) -> Option<Clip>) -> Result<String, String> {
    let clips = app.state::<Clips>();
    let _one = clips.saving.lock().unwrap();
    let (mut clip, game, program) = {
        let running = clips.running.lock().unwrap();
        let r = running.as_ref().ok_or("No game is being recorded")?;
        let clip = pick(&r.recorder).ok_or("Nothing recorded yet")?;
        // To find out why a recording stutters.
        let log = app.path().app_config_dir().unwrap_or_default().join("last-recording.txt");
        let _ = std::fs::write(log, format!("{:?}", r.recorder.report()));
        (clip, r.name.clone(), r.game.path.clone())
    };
    clip.mark(&clips.kills.lock().unwrap());
    let path = place(app, &game, about).map_err(|e| e.to_string())?;
    clip.save(&path).map_err(|e| e.to_string())?;
    let path = path.to_string_lossy().into_owned();
    clips.sessions.lock().unwrap().saved(&program);
    let _ = app.emit("clip-saved", &path);
    Ok(path)
}

fn inside(folder: &Path) -> Vec<PathBuf> {
    std::fs::read_dir(folder).into_iter().flatten().flatten().map(|e| e.path()).collect()
}

/// All clips, which are in one folder per game. Exports are further down.
fn files(root: &Path) -> Vec<PathBuf> {
    let games = inside(root).into_iter().filter(|p| p.is_dir());
    games.flat_map(|p| inside(&p)).filter(|p| p.is_file() && p.extension().is_some_and(|e| e.eq_ignore_ascii_case("mp4"))).collect()
}

fn describe(path: &Path) -> Option<Saved> {
    let about = path.metadata().ok()?;
    let movie = Movie::open(path).ok()?;
    Some(Saved {
        title: path.file_stem()?.to_string_lossy().into_owned(),
        game: path.parent()?.file_name()?.to_string_lossy().into_owned(),
        length: movie.seconds,
        mixed: movie.sound.len() == 1,
        kills: movie.kills,
        time: about.modified().ok()?.duration_since(UNIX_EPOCH).ok()?.as_millis() as u64,
        size: about.len() >> 20,
        path: path.to_string_lossy().into_owned(),
    })
}

/// Nothing outside the clips folder may be touched from the window.
fn ours(app: &AppHandle, path: &str) -> Result<PathBuf, String> {
    let root = folder(&prefs::get(app), app).canonicalize().map_err(|e| e.to_string())?;
    let real = Path::new(path).canonicalize().map_err(|e| e.to_string())?;
    let clip = real.starts_with(&root) && real.extension().is_some_and(|e| e.eq_ignore_ascii_case("mp4"));
    clip.then(|| PathBuf::from(path)).ok_or_else(|| "Not a clip".into())
}

#[tauri::command]
pub fn clips_status(clips: State<Clips>) -> Status {
    clips.status.lock().unwrap().clone()
}

/// Whether the user asked for the clips from outside the window. Only says so once.
#[tauri::command]
pub fn clips_wanted(clips: State<Clips>) -> bool {
    clips.page.swap(false, Relaxed)
}

#[tauri::command]
pub async fn clips_save(app: AppHandle) -> Result<String, String> {
    tauri::async_runtime::spawn_blocking(move || save(&app)).await.map_err(|e| e.to_string())?
}

#[tauri::command]
pub async fn clips_record(app: AppHandle) {
    let _ = tauri::async_runtime::spawn_blocking(move || record(&app)).await;
}

/// Newest first.
#[tauri::command]
pub async fn clips_list(app: AppHandle) -> Vec<Saved> {
    let root = folder(&prefs::get(&app), &app);
    let mut all: Vec<Saved> = files(&root).iter().filter_map(|p| describe(p)).collect();
    all.sort_by_key(|c| std::cmp::Reverse(c.time));
    all
}

#[tauri::command]
pub fn clips_rename(app: AppHandle, path: String, title: String) -> Result<Saved, String> {
    let from = ours(&app, &path)?;
    let title = file_name(&title);
    let same = from.file_stem().is_some_and(|s| *s == *title);
    if !title.is_empty() && !same {
        let to = free(from.parent().ok_or("Not a clip")?, &title);
        std::fs::rename(&from, &to).map_err(|e| e.to_string())?;
        return describe(&to).ok_or_else(|| "Could not read the clip".into());
    }
    describe(&from).ok_or_else(|| "Could not read the clip".into())
}

/// Goes to the recycle bin.
#[tauri::command]
pub async fn clips_delete(app: AppHandle, path: String) -> Result<(), String> {
    let path = ours(&app, &path)?;
    let list: Vec<u16> = path.to_string_lossy().encode_utf16().chain([0, 0]).collect();
    let mut op = SHFILEOPSTRUCTW {
        wFunc: FO_DELETE,
        pFrom: PCWSTR(list.as_ptr()),
        fFlags: (FOF_ALLOWUNDO | FOF_NOCONFIRMATION | FOF_NOERRORUI | FOF_SILENT).0 as u16,
        ..Default::default()
    };
    let code = unsafe { SHFileOperationW(&mut op) };
    if code == 0 {
        Ok(())
    } else {
        Err("Could not delete the clip".into())
    }
}

#[tauri::command]
pub async fn clips_show(app: AppHandle, path: String) -> Result<(), String> {
    let path = ours(&app, &path)?;
    init_thread();
    unsafe {
        let item = ILCreateFromPathW(&HSTRING::from(path.as_path()));
        let done = SHOpenFolderAndSelectItems(item, None, 0);
        ILFree(Some(item));
        done.map_err(|e| e.message())
    }
}

/// What Explorer hands over when this file is dragged out of it.
fn handed(path: &Path) -> windows::core::Result<IDataObject> {
    unsafe {
        let item: IShellItem = SHCreateItemFromParsingName(&HSTRING::from(path), None)?;
        item.BindToHandler(None, &BHID_DataObject)
    }
}

/// Lets the user drop a clip on another app, such as Discord. Call while the
/// mouse button is down.
#[tauri::command]
pub async fn clips_drag(app: AppHandle, path: String) -> Result<(), String> {
    let path = ours(&app, &path)?;
    let window = app.get_webview_window(crate::tray::MAIN).ok_or("No window")?;
    let owner = window.hwnd().map_err(|e| e.to_string())?.0 as isize;
    // Only the window's own thread can do this. It returns after the drop.
    app.run_on_main_thread(move || unsafe {
        let _ = OleInitialize(None);
        let done = handed(&path).and_then(|d| SHDoDragDrop(Some(HWND(owner as _)), &d, None, DROPEFFECT_COPY));
        if let Err(e) = done {
            eprintln!("could not drag the clip: {e}");
        }
        OleUninitialize();
    })
    .map_err(|e| e.to_string())
}

/// A stretch of one sound track, in seconds. The first four bytes say how many
/// samples to skip.
#[tauri::command]
pub async fn clips_sound(app: AppHandle, path: String, name: String, from: f64, length: f64) -> Result<tauri::ipc::Response, String> {
    let path = ours(&app, &path)?;
    let clips = app.state::<Clips>();
    let mut open = clips.open.lock().unwrap();
    let time = path.metadata().and_then(|m| m.modified()).map_err(|e| e.to_string())?;
    if open.as_ref().is_none_or(|o| (&o.0, o.1) != (&path, time)) {
        let movie = Movie::open(&path).map_err(|e| e.to_string())?;
        *open = Some((path, time, movie));
    }
    let movie = &mut open.as_mut().expect("just opened").2;
    let i = movie.track(&name).ok_or("No such track")?;
    let (skip, sound) = movie.aac(i, from, length).map_err(|e| e.to_string())?;
    let mut out = skip.to_le_bytes().to_vec();
    out.extend(sound);
    Ok(tauri::ipc::Response::new(out))
}

/// Saves the kept parts, at these volumes, as a new file. The clip stays as it is.
/// `limit` is in MB.
#[tauri::command]
pub async fn clips_export(app: AppHandle, path: String, parts: Vec<(f64, f64)>, volumes: [f32; 4], limit: Option<u32>, to: Channel<f64>) -> Result<String, String> {
    let from = ours(&app, &path)?;
    tauri::async_runtime::spawn_blocking(move || {
        init_thread();
        let about = limit.map_or("edit".into(), |mb| format!("{mb} MB"));
        let name = format!("{} {about}", from.file_stem().unwrap_or_default().to_string_lossy());
        // One folder further down, where the list of clips doesn't look.
        let folder = from.parent().ok_or("Not a clip")?.join("Exports");
        std::fs::create_dir_all(&folder).map_err(|e| e.to_string())?;
        let out = free(&folder, &name);
        let mut last = 0.0;
        let tell = |p: f64| {
            // Goes back to the start if it has to try again.
            if (p - last).abs() >= 0.01 {
                last = p;
                let _ = to.send(p);
            }
        };
        export(&from, &out, &parts, volumes.map(|v| v.clamp(0.0, 4.0)), limit.map(|mb| mb as u64 * 1_000_000), tell).map_err(|e| {
            note(&app, &format!("export failed: {e}"));
            e.message()
        })?;
        Ok(out.to_string_lossy().into_owned())
    })
    .await
    .map_err(|e| e.to_string())?
}

/// Starts or stops looking for kills in Counter-Strike 2.
#[tauri::command]
pub fn clips_cs2(app: AppHandle, on: bool) -> Result<(), String> {
    cs2(&app, on)
}

/// Starts or stops listening for goals in Rocket League.
#[tauri::command]
pub fn clips_rocket_league(on: bool) -> Result<(), String> {
    live::switch_rocket_league(on)
}

/// The folder clips go to.
#[tauri::command]
pub fn clips_folder(app: AppHandle) -> String {
    folder(&prefs::get(&app), &app).to_string_lossy().into_owned()
}

/// Lets the user pick another folder. None if they changed their mind.
#[tauri::command]
pub async fn clips_pick(app: AppHandle) -> Option<String> {
    let owner = app.get_webview_window(crate::tray::MAIN)?.hwnd().ok()?.0 as isize;
    // The dialog needs a thread set up its own way.
    thread::spawn(move || unsafe {
        CoInitializeEx(None, COINIT_APARTMENTTHREADED).ok().ok()?;
        let pick = || -> windows::core::Result<String> {
            let dialog: IFileOpenDialog = CoCreateInstance(&FileOpenDialog, None, CLSCTX_INPROC_SERVER)?;
            dialog.SetOptions(dialog.GetOptions()? | FOS_PICKFOLDERS | FOS_FORCEFILESYSTEM)?;
            dialog.Show(Some(HWND(owner as _)))?;
            let name = dialog.GetResult()?.GetDisplayName(SIGDN_FILESYSPATH)?;
            let text = name.to_string();
            CoTaskMemFree(Some(name.0 as _));
            Ok(text?)
        };
        let picked = pick().ok();
        CoUninitialize();
        picked
    })
    .join()
    .ok()?
}

#[cfg(test)]
mod tests {
    use super::*;
    use windows::Win32::System::Ole::CF_HDROP;

    #[test]
    fn exports_are_not_clips() {
        let root = std::env::temp_dir().join(format!("bareline-list-{}", std::process::id()));
        std::fs::create_dir_all(root.join("Game/Exports")).unwrap();
        for f in ["Game/a.mp4", "Game/Exports/a 10 MB.mp4", "Game/b.part"] {
            std::fs::write(root.join(f), b"").unwrap();
        }
        assert_eq!(files(&root), [root.join("Game").join("a.mp4")]);
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn hands_over_a_real_file() {
        let file = std::env::temp_dir().join(format!("bareline drag {}.mp4", std::process::id()));
        std::fs::write(&file, b"clip").unwrap();
        thread::spawn({
            let file = file.clone();
            move || unsafe {
                OleInitialize(None).unwrap();
                let data = handed(&file).unwrap();
                let want = FORMATETC { cfFormat: CF_HDROP.0, ptd: std::ptr::null_mut(), dwAspect: DVASPECT_CONTENT.0, lindex: -1, tymed: TYMED_HGLOBAL.0 as u32 };
                let got = data.GetData(&want).unwrap();
                let mut name = [0; 512];
                let len = DragQueryFileW(HDROP(got.u.hGlobal.0), 0, Some(&mut name)) as usize;
                assert_eq!(PathBuf::from(String::from_utf16_lossy(&name[..len])).file_name(), file.file_name());
            }
        })
        .join()
        .unwrap();
        std::fs::remove_file(&file).unwrap();
    }
}
