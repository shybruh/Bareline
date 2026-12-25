//! Keeps the running sound in line with what the user picked, as apps and
//! devices come and go.

use crate::detour::Detour;
use crate::io::{is_marked, marked, Engine, Msg, Sink, Source, QUIET};
use crate::link::{self, Link, MicSettings};
use crate::mixer::{Meters, Mixer, SCOPES};
use crate::monitor::Monitor;
use crate::settings::*;
use crate::sort;
use crate::tap::{self, Listen};
use crate::vst::{Plugins, Status, Want};
use crate::win::devices::{self, Device, Flow};
use crate::win::effect;
use crate::win::news::News;
use crate::win::process::{self, Tree};
use crate::win::saved;
use crate::win::sessions::{self, Session};
use crate::win::{init_thread, Result};
use rtrb::RingBuffer;
use serde::Serialize;
use std::collections::{BTreeMap, HashMap};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering::Relaxed};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender};
use std::sync::{Arc, Mutex};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct App {
    pub id: String,
    pub name: String,
    pub live: bool,
    /// The channel it most likely belongs on.
    pub guess: Option<ChannelId>,
}

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct DeviceInfo {
    pub id: String,
    pub name: String,
    pub missing: bool,
}

/// What is on this PC right now.
#[derive(Clone, Debug, Default, PartialEq, Serialize)]
pub struct World {
    pub apps: Vec<App>,
    pub outputs: Vec<DeviceInfo>,
    pub inputs: Vec<DeviceInfo>,
    pub mic: MicEffect,
    /// Channels whose apps we play ourselves. Whoever listens to such an app,
    /// as Discord does to stream it, hears nothing.
    pub replaced: Vec<ChannelId>,
    /// By key.
    pub plugins: BTreeMap<String, Status>,
}

/// The effect that makes other apps hear the processed mic.
#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum MicEffect {
    #[default]
    Off,
    On,
    /// Installed, but not by this version of Bareline.
    Old,
    /// Installed, but Windows isn't running it.
    Broken,
}

/// The effect's shared file, while the effect is running.
pub(crate) type Remote = Arc<Mutex<Option<Arc<Link>>>>;

/// Set once Windows is shutting down or we are closing: hands off from then on.
static CLOSING: AtomicBool = AtomicBool::new(false);

pub struct Hub {
    state: Arc<Mutex<Option<State>>>,
    world: Arc<Mutex<World>>,
    pub meters: Arc<Meters>,
    pub plugins: Arc<Plugins>,
    /// For whoever records. Taken once.
    pub listen: Mutex<Option<Listen>>,
    wake: Sender<()>,
    seen: Arc<AtomicBool>,
    stop: Arc<AtomicBool>,
    thread: Option<JoinHandle<()>>,
}

impl Hub {
    /// `changed` is called from a background thread whenever `World` changes.
    /// Settings of plugins are kept in `folder`.
    pub fn start(folder: PathBuf, changed: impl Fn(&World) + Send + 'static) -> (Self, Monitor) {
        let meters = Arc::new(Meters::default());
        let (tx, rx): (Vec<_>, Vec<_>) = (0..SCOPES).map(|_| RingBuffer::new(16_384)).unzip();
        let (tap, mut listen) = tap::tap();
        let mixer = Mixer::new(meters.clone(), tx.try_into().ok().expect("one per scope"), tap);
        let remote = Remote::default();
        let monitor = Monitor::new(meters.clone(), rx, remote.clone());

        let (wake, woken) = mpsc::channel();
        listen.wake = Some(wake.clone());
        let (seen, recording) = (Arc::new(AtomicBool::new(true)), listen.flag());
        let state = Arc::new(Mutex::new(None));
        let world = Arc::new(Mutex::new(World::default()));
        let stop = Arc::new(AtomicBool::new(false));
        let plugins = {
            let wake = wake.clone();
            Arc::new(Plugins::start(folder, move || {
                let _ = wake.send(());
            }))
        };
        let thread = {
            let (state, world, wake, stop) = (state.clone(), world.clone(), wake.clone(), stop.clone());
            let (plugins, seen) = (plugins.clone(), seen.clone());
            thread::spawn(move || {
                init_thread();
                Keeper::new(Engine::start(mixer), wake, remote, plugins, seen, recording).run(woken, &state, &world, &stop, changed)
            })
        };
        (Self { state, world, meters, plugins, listen: Mutex::new(Some(listen)), wake, seen, stop, thread: Some(thread) }, monitor)
    }

    pub fn set(&self, state: State) {
        *self.state.lock().unwrap() = Some(state);
        let _ = self.wake.send(());
    }

    /// Is anyone looking? If not, there is less to keep up to date.
    pub fn seen(&self, on: bool) {
        if self.seen.swap(on, Relaxed) != on {
            let _ = self.wake.send(());
        }
    }

    pub fn world(&self) -> World {
        self.world.lock().unwrap().clone()
    }
}

impl Drop for Hub {
    fn drop(&mut self) {
        self.stop.store(true, Relaxed);
        let _ = self.wake.send(());
        if let Some(t) = self.thread.take() {
            let _ = t.join();
        }
    }
}

/// An app that has sound open, whether or not we are processing it.
struct Known {
    session: Session,
    exe: String,
    gain: f32,
}

struct Running<T> {
    id: u64,
    device: Option<String>,
    io: T,
}

struct Keeper {
    engine: Engine,
    wake: Sender<()>,
    next_id: u64,
    known: HashMap<String, Known>,
    names: HashMap<u32, Name>,
    guess: sort::Guesser,
    captured: HashMap<u32, (usize, Running<Source>)>,
    mic: Option<Running<Source>>,
    sinks: HashMap<usize, Running<Sink>>,
    main: Option<Option<String>>,
    /// What Windows plays on unless told otherwise.
    default_output: Option<String>,
    /// How loud Windows should play the apps of a channel that needs nothing
    /// from us. None if we play them.
    direct: [Option<f32>; CHANNELS],
    /// Channels with an app that plays somewhere other than main.
    elsewhere: [bool; CHANNELS],
    outputs: Vec<Device>,
    inputs: Vec<Device>,
    effect: Effect,
    remote: Remote,
    plugins: Arc<Plugins>,
    detour: Option<Detour>,
    seen: Arc<AtomicBool>,
    recording: Arc<AtomicBool>,
}

#[derive(Clone)]
struct Name {
    exe: String,
    name: String,
    path: String,
    guess: Option<ChannelId>,
    guessed: Instant,
}

/// What we know about the mic effect.
#[derive(Default)]
struct Effect {
    /// Which install this is.
    at: Option<String>,
    link: Option<Arc<Link>>,
    current: bool,
    beat: u32,
    /// When it last did something.
    alive: Option<Instant>,
    since: Option<Instant>,
    sent: Option<MicSettings>,
}

const SCAN: Duration = Duration::from_millis(500);
const DEVICES: Duration = Duration::from_secs(2);
/// While nobody is looking, `News` says when to look. This is in case it misses
/// something.
const SCAN_UNSEEN: Duration = Duration::from_secs(15);
const DEVICES_UNSEEN: Duration = Duration::from_secs(30);
const GUESS_AGAIN: Duration = Duration::from_secs(10);
/// An app that just opened sound may take a moment to settle.
const BUSY: Duration = Duration::from_secs(2);

/// Windows' own mixer process, and Sonar's, which plays what others give it.
const NOT_APPS: [&str; 2] = ["audiodg.exe", "steelseriessonar.exe"];

impl Keeper {
    fn new(
        engine: Engine,
        wake: Sender<()>,
        remote: Remote,
        plugins: Arc<Plugins>,
        seen: Arc<AtomicBool>,
        recording: Arc<AtomicBool>,
    ) -> Self {
        Self {
            engine,
            wake,
            next_id: 1,
            known: HashMap::new(),
            names: HashMap::new(),
            guess: Default::default(),
            captured: HashMap::new(),
            mic: None,
            sinks: HashMap::new(),
            main: None,
            default_output: None,
            direct: [None; CHANNELS],
            elsewhere: [false; CHANNELS],
            outputs: Vec::new(),
            inputs: Vec::new(),
            effect: Effect::default(),
            remote,
            plugins,
            detour: None,
            seen,
            recording,
        }
    }

    fn run(
        mut self,
        woken: Receiver<()>,
        shared: &Mutex<Option<State>>,
        world: &Mutex<World>,
        stop: &AtomicBool,
        changed: impl Fn(&World),
    ) {
        // Left over from a power cut, perhaps.
        let _ = restore_all();
        let mut state: Option<State> = None;
        let mut scan_at = Instant::now();
        let mut devices_at = Instant::now();
        let mut busy_until = Instant::now() + BUSY;
        let mut was_seen = false;
        let mut news = News::new(self.wake.clone());
        while !stop.load(Relaxed) {
            let now = Instant::now();
            let fresh = shared.lock().unwrap().take();
            let has_fresh = fresh.is_some();
            if has_fresh {
                state = fresh;
            }
            let seen = self.seen.load(Relaxed);
            let quick = seen || now < busy_until;
            let opened = seen && !was_seen;
            was_seen = seen;
            if news.devices_changed() || opened || now >= devices_at {
                devices_at = now + if quick { DEVICES } else { DEVICES_UNSEEN };
                let outputs = devices::list(Flow::Output).unwrap_or_default();
                if outputs != self.outputs {
                    self.outputs = outputs;
                    news.follow_outputs();
                }
                self.inputs = devices::list(Flow::Input).unwrap_or_default();
                self.default_output = devices::default_id(Flow::Output).ok();
                self.find_effect(state.as_ref());
            }
            self.watch_effect();
            if let Some(s) = &state {
                self.connect(s);
            }
            if has_fresh || now >= scan_at {
                scan_at = Instant::now() + if quick { SCAN } else { SCAN_UNSEEN };
                if !CLOSING.load(Relaxed) {
                    let before = self.elsewhere;
                    let _ = self.scan(state.as_ref(), news.sessions());
                    if self.elsewhere != before {
                        scan_at = Instant::now();
                    }
                }
            }

            let latest = self.world(state.as_ref());
            let differs = *world.lock().unwrap() != latest;
            if differs {
                *world.lock().unwrap() = latest.clone();
                changed(&latest);
            }

            match woken.recv_timeout(scan_at.saturating_duration_since(Instant::now()).min(SCAN)) {
                Ok(()) => {
                    // Dragging a knob sends plenty of these; take them in one go.
                    // A leak also lands here and must not wait for the next scan.
                    while woken.try_recv().is_ok() {}
                    if shared.lock().unwrap().is_none() {
                        scan_at = Instant::now();
                        busy_until = scan_at + BUSY;
                    }
                }
                Err(RecvTimeoutError::Timeout) => {}
                Err(RecvTimeoutError::Disconnected) => break,
            }
        }
        // Give apps their own volume back before letting go of the devices.
        let _ = restore_all();
    }

    fn id(&mut self) -> u64 {
        self.next_id += 1;
        self.next_id
    }

    fn plugged(list: &[Device], id: &str) -> bool {
        list.iter().any(|d| d.plugged && d.id == id)
    }

    /// Settings, microphone and outputs.
    fn connect(&mut self, state: &State) {
        // Unplugged devices fall back to the nearest thing that works.
        let mut s = state.clone();
        for c in &mut s.channels {
            if c.output != TO_MAIN && c.output != NONE && !Self::plugged(&self.outputs, &c.output) {
                c.output = if c.id == ChannelId::Mic { NONE } else { TO_MAIN }.into();
            }
        }
        self.plugins.want(
            s.channels
                .iter()
                .flat_map(|c| c.chain.iter().filter_map(|p| p.vst.as_ref()).take(VSTS).map(move |v| (c, v)))
                .map(|(c, v)| Want { key: v.key.clone(), path: v.path.clone(), title: format!("{} - {}", v.name, c.name) })
                .collect(),
        );
        let mut settings = s.settings(|key| self.plugins.slot(key));
        self.send_to_effect(&s, settings.strips[MIC].gain);
        let remote = self.remote.lock().unwrap().clone();
        match remote.as_ref().filter(|_| settings.strips[MIC].chain.uses_vst()) {
            Some(link) => match &mut self.detour {
                Some(d) => d.set(&settings.strips[MIC].chain),
                None => self.detour = Some(Detour::start(link.clone(), &settings.strips[MIC].chain)),
            },
            None => self.detour = None,
        }
        if remote.is_some() {
            // What we record has already been through the effect.
            settings.strips[MIC].chain = Chain::default();
            settings.strips[MIC].gain = 1.0;
        }
        for (i, strip) in settings.strips.iter_mut().enumerate() {
            strip.direct = i != MIC && strip.to_main && !self.elsewhere[i] && !strip.chain.changes_sound();
            self.direct[i] = strip.direct.then(|| marked(strip.gain * settings.main_gain));
        }
        self.engine.send(Msg::Settings(settings));

        let main = Some(s.main.output.clone()).filter(|d| Self::plugged(&self.outputs, d));
        if self.main.as_ref() != Some(&main) {
            self.main = Some(main.clone());
            self.engine.send(Msg::Main(main));
        }

        for c in &s.channels {
            let i = c.id as usize;
            let want = Some(&c.output).filter(|o| *o != TO_MAIN && *o != NONE);
            let good = self.sinks.get(&i).is_some_and(|r| r.device.as_ref() == want && r.io.alive());
            if good {
                continue;
            }
            if let Some(old) = self.sinks.remove(&i) {
                self.engine.send(Msg::DropRoute(old.id));
            }
            if let Some(device) = want {
                let id = self.id();
                let (io, route) = Sink::new(id, i, device.clone());
                self.engine.send(Msg::AddRoute(route));
                self.sinks.insert(i, Running { id, device: Some(device.clone()), io });
            }
        }

        let input = s.channel(ChannelId::Mic).and_then(|c| c.input.clone()).unwrap_or(NONE.into());
        let device = Some(input.clone()).filter(|d| Self::plugged(&self.inputs, d));
        // Other apps get the mic from Windows, so ours can stay closed until
        // someone here wants to hear or see it.
        let used = self.seen.load(Relaxed) || self.recording.load(Relaxed) || s.listening || self.sinks.contains_key(&MIC);
        let want = used && input != NONE && self.inputs.iter().any(|d| d.plugged);
        let good = match &self.mic {
            Some(m) => want && m.device == device && m.io.alive(),
            None => !want,
        };
        if !good {
            if let Some(old) = self.mic.take() {
                self.engine.send(Msg::DropFeed(old.id));
            }
            if want {
                let id = self.id();
                let (io, feed) = Source::mic(id, MIC, device.clone());
                self.engine.send(Msg::AddFeed(feed));
                self.mic = Some(Running { id, device, io });
                // Windows only runs the effect while a mic is open.
                self.effect.since = self.effect.since.map(|_| Instant::now());
            }
        }
    }

    /// Is the effect on the mic we are using?
    fn find_effect(&mut self, state: Option<&State>) {
        let on = effect::installed_on();
        let using = state.and_then(|s| s.channel(ChannelId::Mic)).and_then(|c| match c.input.as_deref() {
            Some(d) if Self::plugged(&self.inputs, d) => Some(d.to_owned()),
            Some(NONE) | None => None,
            Some(_) => devices::default_id(Flow::Input).ok(),
        });
        if on.is_none() || on != using {
            self.effect = Effect::default();
            return;
        }
        let at = effect::installed_at();
        if self.effect.link.is_none() || self.effect.at != at {
            self.effect = Effect {
                at,
                link: Link::open(&link::path()).ok().map(Arc::new),
                current: effect::is_current(),
                since: Some(Instant::now()),
                ..Default::default()
            };
        }
    }

    fn watch_effect(&mut self) {
        let e = &mut self.effect;
        if let Some(link) = &e.link {
            let beat = link.shared().beat.load(Relaxed);
            if beat != e.beat {
                e.beat = beat;
                e.alive = Some(Instant::now());
            }
        }
        let running = e.alive.is_some_and(|t| t.elapsed() < Duration::from_millis(1500));
        *self.remote.lock().unwrap() = e.link.clone().filter(|_| running);
    }

    fn send_to_effect(&mut self, s: &State, gain: f32) {
        let (Some(link), Some(c)) = (&self.effect.link, s.channel(ChannelId::Mic)) else { return };
        let settings = MicSettings { gain, chain: c.chain.clone(), bands: c.bands.clone() };
        if self.effect.sent.as_ref() != Some(&settings) {
            link.write(&settings);
            self.effect.sent = Some(settings);
        }
    }

    fn mic_effect(&self) -> MicEffect {
        let e = &self.effect;
        let Some(since) = e.since else { return MicEffect::Off };
        if self.remote.lock().unwrap().is_some() {
            if e.current { MicEffect::On } else { MicEffect::Old }
        } else if self.mic.is_some() && since.elapsed() > Duration::from_secs(5) {
            MicEffect::Broken
        } else {
            MicEffect::On
        }
    }

    fn name(&mut self, pid: u32) -> &Name {
        let guess = &mut self.guess;
        let name = self.names.entry(pid).or_insert_with(|| {
            let path = process::program(pid).unwrap_or_default();
            let file = path.rsplit('\\').next().unwrap_or_default().to_owned();
            let name = process::description(&path)
                .unwrap_or_else(|| file.rsplit_once('.').map_or(file.clone(), |(n, _)| n.to_owned()));
            Name { guess: guess.channel(&path), guessed: Instant::now(), exe: file.to_lowercase(), name, path }
        });
        // Windows may only find out later that something is a game.
        if name.guess.is_none() && name.guessed.elapsed() > GUESS_AGAIN {
            name.guess = guess.channel(&name.path);
            name.guessed = Instant::now();
        }
        name
    }

    /// Takes over the apps the user picked and lets go of all others.
    fn scan(&mut self, state: Option<&State>, sessions: Vec<Session>) -> Result<()> {
        // An app that closes while quiet leaves our volume behind in Windows.
        // Fine while we run; `restore_all` puts it right when we stop.
        self.known.clear();
        for session in sessions {
            let exe = self.name(session.pid).exe.clone();
            if exe.is_empty() || NOT_APPS.contains(&exe.as_str()) {
                continue;
            }
            // Our own window, playing a clip.
            if exe == "msedgewebview2.exe" && Tree::now()?.is_inside(session.pid, std::process::id()) {
                continue;
            }
            let gain = session.gain().unwrap_or(1.0);
            self.known.insert(session.key.clone(), Known { session, exe, gain });
        }
        let running: Vec<u32> = self.known.values().map(|k| k.session.pid).collect();
        self.names.retain(|pid, _| running.contains(pid));

        let channel_of = |exe: &str| {
            let a = state?.apps.iter().find(|a| a.id == exe && a.channel != ChannelId::Mic)?;
            Some(a.channel as usize)
        };
        let main = self.main.clone().flatten().or_else(|| self.default_output.clone());
        self.elsewhere = [false; CHANNELS];
        for k in self.known.values() {
            let Some(ch) = channel_of(&k.exe) else { continue };
            // One that is playing says more than those that are only open.
            let of_app = || self.known.values().filter(|o| o.exe == k.exe);
            let playing = of_app().any(|o| o.session.active);
            let here = |o: &Known| Some(&o.session.device) == main.as_ref();
            self.elsewhere[ch] |= if playing { k.session.active && !here(k) } else { !of_app().any(here) };
        }

        let mut want: HashMap<u32, usize> =
            self.known.values().filter_map(|k| Some((k.session.pid, channel_of(&k.exe)?))).collect();
        if !want.is_empty() {
            // Capturing a program includes everything it started. If one of
            // those makes sound itself, capture that one and leave this alone.
            let tree = Tree::now()?;
            let me = std::process::id();
            want.retain(|&pid, _| {
                !tree.is_inside(me, pid) && !running.iter().any(|&other| other != pid && tree.is_inside(other, pid))
            });
        }

        // Sound that Windows plays itself only matters to a recording or a meter.
        let listening = self.seen.load(Relaxed) || self.recording.load(Relaxed);
        let level = |ch: usize| self.direct[ch].unwrap_or(QUIET);
        for k in self.known.values_mut() {
            let gain = match channel_of(&k.exe) {
                Some(ch) if self.direct[ch].is_some() || want.contains_key(&k.session.pid) => level(ch),
                _ => 1.0,
            };
            if let Some((_, r)) = self.captured.get(&k.session.pid) {
                r.io.set_level(gain);
            }
            // At full volume there is nothing to do but undo our own.
            let differs = if gain == 1.0 { is_marked(k.gain) } else { k.gain != gain };
            if differs && k.session.set_gain(gain).is_ok() {
                k.gain = gain;
            }
        }
        want.retain(|_, ch| listening || self.direct[*ch].is_none());

        // Let go before taking over, so nothing is heard twice.
        let old: Vec<u32> = self
            .captured
            .iter()
            .filter(|(pid, (ch, r))| want.get(pid) != Some(ch) || !r.io.alive())
            .map(|(pid, _)| *pid)
            .collect();
        for pid in old {
            if let Some((_, r)) = self.captured.remove(&pid) {
                self.engine.send(Msg::DropFeed(r.id));
            }
        }
        for (pid, channel) in want {
            if !self.captured.contains_key(&pid) {
                let id = self.id();
                let (io, feed) = Source::app(id, channel, pid, self.direct[channel].unwrap_or(QUIET), self.wake.clone());
                self.engine.send(Msg::AddFeed(feed));
                self.captured.insert(pid, (channel, Running { id, device: None, io }));
            }
        }
        Ok(())
    }

    fn world(&self, state: Option<&State>) -> World {
        let mut apps: HashMap<&str, App> = HashMap::new();
        for a in state.iter().flat_map(|s| &s.apps) {
            apps.insert(&a.id, App { id: a.id.clone(), name: a.name.clone(), live: false, guess: None });
        }
        for k in self.known.values() {
            let Some(Name { name, guess, .. }) = self.names.get(&k.session.pid) else { continue };
            let app = apps.entry(&k.exe).or_insert_with(|| App { id: k.exe.clone(), name: name.clone(), live: false, guess: *guess });
            app.guess = *guess;
            app.live |= k.session.active;
        }
        let mut apps: Vec<App> = apps.into_values().collect();
        apps.sort_by_key(|a| (a.name.to_lowercase(), a.id.clone()));
        let info = |list: &[Device]| {
            list.iter().map(|d| DeviceInfo { id: d.id.clone(), name: d.name.clone(), missing: !d.plugged }).collect()
        };
        let has_apps = |id| state.is_some_and(|s| s.apps.iter().any(|a| a.channel == id));
        let replaced = [ChannelId::Game, ChannelId::Chat, ChannelId::Media]
            .into_iter()
            .filter(|&id| self.direct[id as usize].is_none() && has_apps(id))
            .collect();
        World {
            apps,
            outputs: info(&self.outputs),
            inputs: info(&self.inputs),
            mic: self.mic_effect(),
            replaced,
            plugins: self.plugins.status(),
        }
    }
}

fn is_ours(s: &Session) -> bool {
    s.gain().is_ok_and(is_marked)
}

/// Undoes the volume change on every app that still has it, open or closed.
/// Says how many closed ones there were.
pub fn restore_all() -> Result<usize> {
    for s in sessions::list()?.iter().filter(|s| is_ours(s)) {
        let _ = s.set_gain(1.0);
    }
    saved::reset()
}

/// Windows is about to close everything: put volumes back while there is time.
pub(crate) fn shutting_down() {
    CLOSING.store(true, Relaxed);
    let _ = restore_all();
}

/// Runs in a second process. If Bareline crashes or is killed, this puts the
/// volumes back so no app is left silent.
pub fn guard(parent: u32) {
    init_thread();
    if process::wait_for_exit(parent).is_ok() {
        for _ in 0..3 {
            let _ = restore_all();
            thread::sleep(Duration::from_millis(300));
        }
    }
}
