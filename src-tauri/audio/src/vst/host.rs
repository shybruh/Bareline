//! Loads the plugins the user picked, on a thread of their own.

use super::window::{self, Event, Window};
use super::{crash, load, plug_in, unplug, Failure, Instance};
use serde::Serialize;
use std::collections::{BTreeMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::{Arc, Mutex};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};
use windows::Win32::Foundation::{LPARAM, WPARAM};
use windows::Win32::System::Ole::OleInitialize;
use windows::Win32::System::Threading::GetCurrentThreadId;
use windows::Win32::UI::WindowsAndMessaging::*;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Status {
    Loading,
    Ready,
    Missing,
    Instrument,
    Refused,
    /// Took Bareline down last time, so it was left out.
    Crashed,
}

#[derive(Clone, Copy, Debug)]
pub struct Info {
    /// Where the audio threads find it, or 0.
    pub slot: u8,
    pub status: Status,
}

/// One plugin in someone's chain. `key` is made up by the UI and stays the
/// same for as long as the plugin is there.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct Want {
    pub key: String,
    pub path: String,
    pub title: String,
}

enum Order {
    Want(Vec<Want>),
    Open(String),
    Retry(String),
    Stop,
}

pub struct Plugins {
    orders: Sender<Order>,
    infos: Arc<Mutex<BTreeMap<String, Info>>>,
    thread_id: u32,
    thread: Option<JoinHandle<()>>,
    last: Mutex<Option<Vec<Want>>>,
}

/// Keys become file names.
fn safe(key: &str) -> bool {
    (1..=64).contains(&key.len()) && key.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-')
}

impl Plugins {
    /// Settings are kept in `folder`. `changed` is called after a plugin has
    /// loaded or gone.
    pub fn start(folder: PathBuf, changed: impl Fn() + Send + 'static) -> Self {
        let (orders, inbox) = mpsc::channel();
        let infos = Arc::new(Mutex::new(BTreeMap::new()));
        let (tell, id) = mpsc::channel();
        let shared = infos.clone();
        let thread = thread::Builder::new()
            .name("plugins".into())
            .spawn(move || unsafe {
                // Dragging and dropping onto plugins needs this kind of COM.
                let _ = OleInitialize(None);
                // Creates the message queue, so nothing posted gets lost.
                let mut msg = MSG::default();
                let _ = PeekMessageW(&mut msg, None, 0, 0, PM_NOREMOVE);
                let _ = tell.send(GetCurrentThreadId());
                Host { folder, infos: shared, plugins: Vec::new(), cleaned: false, changed: Box::new(changed) }.run(inbox);
            })
            .ok();
        Self { orders, infos, thread_id: id.recv().unwrap_or(0), thread, last: Mutex::new(None) }
    }

    fn order(&self, o: Order) {
        let _ = self.orders.send(o);
        unsafe {
            let _ = PostThreadMessageW(self.thread_id, WM_APP, WPARAM(0), LPARAM(0));
        }
    }

    /// Exactly these should be loaded.
    pub fn want(&self, all: Vec<Want>) {
        let mut last = self.last.lock().unwrap();
        if last.as_ref() != Some(&all) {
            *last = Some(all.clone());
            self.order(Order::Want(all));
        }
    }

    pub fn open(&self, key: &str) {
        self.order(Order::Open(key.into()));
    }

    pub fn retry(&self, key: &str) {
        self.order(Order::Retry(key.into()));
    }

    pub fn slot(&self, key: &str) -> u8 {
        self.infos.lock().unwrap().get(key).map_or(0, |i| i.slot)
    }

    pub fn status(&self) -> BTreeMap<String, Status> {
        self.infos.lock().unwrap().iter().map(|(k, i)| (k.clone(), i.status)).collect()
    }
}

impl Drop for Plugins {
    fn drop(&mut self) {
        self.order(Order::Stop);
        // A plugin that hangs must not keep Bareline open.
        if let Some(t) = self.thread.take() {
            let end = Instant::now() + Duration::from_secs(4);
            while !t.is_finished() && Instant::now() < end {
                thread::sleep(Duration::from_millis(10));
            }
        }
    }
}

struct Loaded {
    want: Want,
    /// None if it could not be loaded.
    plugin: Option<Box<dyn Instance>>,
    slot: u8,
    window: Option<Window>,
    dirty: Option<Instant>,
    /// The note that says loading it may crash, until it has proven itself.
    risky: Option<Instant>,
    saved: Vec<u8>,
    checked: Instant,
}

struct Host {
    folder: PathBuf,
    infos: Arc<Mutex<BTreeMap<String, Info>>>,
    plugins: Vec<Loaded>,
    cleaned: bool,
    changed: Box<dyn Fn()>,
}

const PROVEN: Duration = Duration::from_secs(5);

impl Host {
    fn run(mut self, inbox: Receiver<Order>) {
        unsafe {
            SetTimer(None, 0, 33, None);
            let mut msg = MSG::default();
            let mut idle_at = Instant::now();
            while GetMessageW(&mut msg, None, 0, 0).as_bool() {
                let _ = TranslateMessage(&msg);
                DispatchMessageW(&msg);
                while let Ok(order) = inbox.try_recv() {
                    match order {
                        Order::Want(all) => self.want(all),
                        Order::Open(key) => self.open(&key),
                        Order::Retry(key) => {
                            let _ = std::fs::remove_file(self.file(&key, "crash"));
                            if let Some(i) = self.plugins.iter().position(|p| p.want.key == key && p.plugin.is_none()) {
                                let want = self.plugins.remove(i).want;
                                self.add(want);
                            }
                        }
                        Order::Stop => {
                            while let Some(p) = self.plugins.pop() {
                                self.unload(p);
                            }
                            return;
                        }
                    }
                }
                for (id, event) in window::take_events() {
                    self.event(id, event);
                }
                if idle_at.elapsed() > Duration::from_millis(28) {
                    idle_at = Instant::now();
                    self.idle();
                }
            }
        }
    }

    fn file(&self, key: &str, kind: &str) -> PathBuf {
        self.folder.join(format!("{key}.{kind}"))
    }

    fn tell(&self, key: &str, info: Option<Info>) {
        {
            let mut all = self.infos.lock().unwrap();
            match info {
                Some(i) => all.insert(key.into(), i),
                None => all.remove(key),
            };
        }
        (self.changed)();
    }

    fn want(&mut self, all: Vec<Want>) {
        let keys: HashSet<&str> = all.iter().map(|w| w.key.as_str()).collect();
        if !std::mem::replace(&mut self.cleaned, true) {
            self.clean(&keys);
        }
        let (keep, gone) = std::mem::take(&mut self.plugins)
            .into_iter()
            .partition(|p| all.iter().any(|w| w.key == p.want.key && w.path == p.want.path));
        self.plugins = keep;
        for p in gone {
            let key = p.want.key.clone();
            self.unload(p);
            self.tell(&key, None);
        }
        for w in all {
            if safe(&w.key) && !self.plugins.iter().any(|p| p.want.key == w.key) {
                self.add(w);
            }
        }
    }

    /// Forgets settings of plugins that were removed in an earlier session.
    fn clean(&self, keys: &HashSet<&str>) {
        for f in std::fs::read_dir(&self.folder).into_iter().flatten().flatten() {
            let path = f.path();
            let ours = path.extension().is_some_and(|e| e == "vst" || e == "crash");
            let key = path.file_stem().unwrap_or_default().to_string_lossy().into_owned();
            if ours && safe(&key) && !keys.contains(key.as_str()) {
                let _ = std::fs::remove_file(path);
            }
        }
    }

    fn add(&mut self, want: Want) {
        let key = want.key.clone();
        let note = self.file(&key, "crash");
        let saved = std::fs::read(self.file(&key, "vst")).unwrap_or_default();
        let mut p = Loaded {
            want,
            plugin: None,
            slot: 0,
            window: None,
            dirty: None,
            risky: None,
            saved,
            checked: Instant::now(),
        };
        let status = if note.exists() {
            Status::Crashed
        } else {
            self.tell(&key, Some(Info { slot: 0, status: Status::Loading }));
            let _ = std::fs::create_dir_all(&self.folder);
            let _ = std::fs::write(&note, b"");
            let binary = super::scan::binary(Path::new(&p.want.path)).unwrap_or_default();
            crash::watch(&binary.to_string_lossy(), note.clone());
            let loaded = if binary.as_os_str().is_empty() {
                Err(Failure::Missing)
            } else {
                load(&p.want.path, Some(&p.saved[..]).filter(|s| !s.is_empty()))
            };
            match loaded {
                Ok(mut plugin) => {
                    p.slot = plugin.processor().map_or(0, plug_in);
                    p.plugin = Some(plugin);
                    p.risky = Some(Instant::now());
                    Status::Ready
                }
                Err(e) => {
                    let _ = std::fs::remove_file(&note);
                    crash::forget(&note);
                    match e {
                        Failure::Missing => Status::Missing,
                        Failure::Instrument => Status::Instrument,
                        Failure::Refused => Status::Refused,
                    }
                }
            }
        };
        let info = Info { slot: p.slot, status };
        self.plugins.push(p);
        self.tell(&key, Some(info));
    }

    fn unload(&self, mut p: Loaded) {
        self.save(&mut p);
        // The audio threads let go first, then the window, then the plugin.
        if p.slot != 0 {
            unplug(p.slot);
        }
        if let Some(plugin) = &mut p.plugin {
            plugin.close();
        }
        p.window = None;
        let had = p.plugin.take().is_some();
        if had {
            let note = self.file(&p.want.key, "crash");
            crash::forget(&note);
            let _ = std::fs::remove_file(note);
        }
    }

    fn save(&self, p: &mut Loaded) {
        p.dirty = None;
        p.checked = Instant::now();
        let Some(plugin) = &p.plugin else { return };
        let state = plugin.state();
        if state.is_empty() || state == p.saved {
            return;
        }
        let part = self.file(&p.want.key, "part");
        if std::fs::write(&part, &state).and_then(|_| std::fs::rename(&part, self.file(&p.want.key, "vst"))).is_ok() {
            p.saved = state;
        }
    }

    fn open(&mut self, key: &str) {
        let Some(p) = self.plugins.iter_mut().find(|p| p.want.key == key) else { return };
        let Some(plugin) = &mut p.plugin else { return };
        if let Some(w) = &p.window {
            return w.show(plugin.can_resize());
        }
        let Some(window) = Window::new(&p.want.title) else { return };
        if let Some((w, h)) = plugin.open(window.0) {
            window::fit(window.0, w, h);
            window.show(plugin.can_resize());
            // The frame got thicker if it can be resized.
            window::fit(window.0, w, h);
            p.window = Some(window);
        }
    }

    fn event(&mut self, id: isize, event: Event) {
        let Some(i) = self.plugins.iter().position(|p| p.window.as_ref().is_some_and(|w| w.id() == id)) else { return };
        let mut p = self.plugins.remove(i);
        if let Some(plugin) = &mut p.plugin {
            match event {
                Event::Close => {
                    plugin.close();
                    p.window = None;
                    self.save(&mut p);
                }
                Event::Size(w, h) => {
                    if plugin.can_resize() {
                        let got = plugin.resize(w, h);
                        if let Some(window) = p.window.as_ref().filter(|_| got != (w, h)) {
                            window::fit(window.0, got.0, got.1);
                        }
                    }
                }
            }
        }
        self.plugins.insert(i, p);
    }

    fn idle(&mut self) {
        for i in 0..self.plugins.len() {
            let mut p = self.plugins.remove(i);
            if let Some(plugin) = &mut p.plugin {
                plugin.idle();
                if let (Some((w, h)), Some(window)) = (plugin.wanted_size(), &p.window) {
                    window::fit(window.0, w, h);
                }
                if plugin.take_dirty() {
                    p.dirty = Some(Instant::now());
                }
                if p.risky.is_some_and(|t| t.elapsed() > PROVEN) {
                    p.risky = None;
                    let _ = std::fs::remove_file(self.file(&p.want.key, "crash"));
                }
                // Not every plugin says when something changes.
                let look = p.window.is_some() && p.checked.elapsed() > Duration::from_secs(5);
                if look || p.dirty.is_some_and(|t| t.elapsed() > Duration::from_millis(800)) {
                    self.save(&mut p);
                }
            }
            self.plugins.insert(i, p);
        }
    }
}
