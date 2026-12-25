//! The threads that talk to sound devices.

use crate::dsp::{peak, Frame};
use crate::mixer::{Feed, Mixer, Route};
use crate::resample::Rate;
use crate::settings::Settings;
use crate::win::process::audio_priority;
use crate::win::stream::{Capture, Playback};
use crate::win::{init_thread, Result, RATE};
use rtrb::{Consumer, Producer, RingBuffer};
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering::Relaxed};
use std::sync::mpsc::Sender;
use std::sync::Arc;
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

/// How far apps are turned down in Windows when we play them instead: 80 dB,
/// which nobody can hear. What we capture is turned up by the same amount.
pub const QUIET: f32 = 1.0407e-4;

/// The last bits of `QUIET`. Every volume we set ends in these, so we can tell
/// our own changes from anyone else's.
const MARK: u32 = 0xffff;

/// The nearest volume to `gain` that we would set.
pub fn marked(gain: f32) -> f32 {
    if gain >= 1.0 {
        return 1.0;
    }
    if gain <= QUIET {
        return QUIET;
    }
    f32::from_bits(gain.to_bits() & !MARK | QUIET.to_bits() & MARK)
}

pub fn is_marked(gain: f32) -> bool {
    (QUIET..1.0).contains(&gain) && gain.to_bits() & MARK == QUIET.to_bits() & MARK
}

/// How far to turn a capture back up. When an app is turned down, what comes in
/// is still the louder sound for a moment, and turning that up would hurt.
struct Level {
    now: f32,
    /// Frames until a lower one counts.
    wait: usize,
}

impl Level {
    const HOLD: usize = RATE as usize / 16;

    fn next(&mut self, want: f32, frames: usize) -> f32 {
        if want >= self.now {
            (self.now, self.wait) = (want, Self::HOLD);
        } else if self.wait == 0 {
            (self.now, self.wait) = (want, Self::HOLD);
        } else {
            self.wait = self.wait.saturating_sub(frames);
        }
        self.now
    }
}

/// Louder than this after turning up means something that was not turned down
/// got into the capture, such as a game the captured launcher just started.
const LEAK: f32 = 2.0;

const QUEUE: usize = 9600;
/// Windows hands over 10 ms (480) at a time; the rest is slack for late ones.
const FEED_TARGET: usize = 720;

/// A thread that stops when this is dropped.
struct Worker {
    stop: Arc<AtomicBool>,
    thread: Option<JoinHandle<()>>,
}

impl Worker {
    fn spawn(name: &str, run: impl FnOnce(&AtomicBool) + Send + 'static) -> Self {
        let stop = Arc::new(AtomicBool::new(false));
        let flag = stop.clone();
        let thread = thread::Builder::new()
            .name(name.into())
            .spawn(move || {
                init_thread();
                audio_priority();
                run(&flag);
            })
            .ok();
        Self { stop, thread }
    }
    fn alive(&self) -> bool {
        self.thread.as_ref().is_some_and(|t| !t.is_finished())
    }
}

impl Drop for Worker {
    fn drop(&mut self) {
        self.stop.store(true, Relaxed);
        if let Some(t) = self.thread.take() {
            let _ = t.join();
        }
    }
}

/// Something being recorded: an app or a microphone.
pub struct Source {
    worker: Worker,
    /// How loud Windows plays the app.
    level: Arc<AtomicU32>,
}

impl Source {
    pub fn app(id: u64, channel: usize, pid: u32, level: f32, wake: Sender<()>) -> (Self, Feed) {
        let level = Arc::new(AtomicU32::new(level.to_bits()));
        let want = level.clone();
        Self::start(id, channel, level, move |tx, stop| {
            let cap = Capture::app(pid)?;
            let mut deaf = 0usize;
            let mut level = Level { now: 0.0, wait: 0 };
            while !stop.load(Relaxed) {
                cap.read(100, |frames| {
                    let level = level.next(f32::from_bits(want.load(Relaxed)), frames.len());
                    if peak(frames) > LEAK * level {
                        if deaf == 0 {
                            let _ = wake.send(());
                        }
                        deaf = RATE as usize / 20;
                    }
                    for f in frames {
                        let f = if deaf > 0 { [0.0; 2] } else { f.map(|s| s / level) };
                        let _ = tx.push(f);
                    }
                    deaf = deaf.saturating_sub(frames.len());
                })?;
            }
            Ok(())
        })
    }

    /// None follows the Windows default.
    pub fn mic(id: u64, channel: usize, device: Option<String>) -> (Self, Feed) {
        Self::start(id, channel, Default::default(), move |tx, stop| {
            let cap = match &device {
                Some(d) => Capture::microphone(d)?,
                None => Capture::follow_default()?,
            };
            while !stop.load(Relaxed) {
                cap.read(100, |frames| {
                    for f in frames {
                        let _ = tx.push(*f);
                    }
                })?;
            }
            Ok(())
        })
    }

    fn start(
        id: u64,
        channel: usize,
        level: Arc<AtomicU32>,
        run: impl FnOnce(&mut Producer<Frame>, &AtomicBool) -> Result<()> + Send + 'static,
    ) -> (Self, Feed) {
        let (mut tx, rx) = RingBuffer::new(QUEUE);
        let worker = Worker::spawn("capture", move |stop| {
            // On an error the thread ends and the hub starts a new one.
            let _ = run(&mut tx, stop);
        });
        (Self { worker, level }, Feed { id, channel, rate: Rate::new(rx, FEED_TARGET) })
    }

    pub fn set_level(&self, level: f32) {
        self.level.store(level.to_bits(), Relaxed);
    }

    pub fn alive(&self) -> bool {
        self.worker.alive()
    }
}

/// Plays one channel on a device of its own.
pub struct Sink(Worker);

impl Sink {
    pub fn new(id: u64, channel: usize, device: String) -> (Self, Route) {
        let (tx, rx) = RingBuffer::new(QUEUE);
        let worker = Worker::spawn("output", move |stop| {
            let mut rate = Rate::new(rx, FEED_TARGET);
            let _ = (|| -> Result<()> {
                let out = Playback::open(&device)?;
                while !stop.load(Relaxed) {
                    out.write(100, |buf| {
                        buf.fill([0.0; 2]);
                        rate.add_to(buf);
                    })?;
                }
                Ok(())
            })();
        });
        (Self(worker), Route { id, channel, tx })
    }

    pub fn alive(&self) -> bool {
        self.0.alive()
    }
}

pub enum Msg {
    Settings(Settings),
    AddFeed(Feed),
    DropFeed(u64),
    AddRoute(Route),
    DropRoute(u64),
    /// None follows the Windows default.
    Main(Option<String>),
}

/// Things the audio thread is done with. Freeing memory can stall, so someone
/// else does it.
#[expect(dead_code, reason = "only here to be dropped")]
pub enum Trash {
    Feed(Feed),
    Route(Route),
}

pub struct Engine {
    tx: Producer<Msg>,
    trash: Consumer<Trash>,
    worker: Worker,
}

impl Engine {
    pub fn start(mixer: Mixer) -> Self {
        let (tx, rx) = RingBuffer::new(256);
        let (bin, trash) = RingBuffer::new(256);
        let worker = Worker::spawn("mixer", move |stop| run(mixer, rx, bin, stop));
        Self { tx, trash, worker }
    }

    pub fn send(&mut self, mut msg: Msg) {
        while self.trash.pop().is_ok() {}
        while let Err(rtrb::PushError::Full(back)) = self.tx.push(msg) {
            msg = back;
            thread::sleep(Duration::from_millis(5));
        }
        if let Some(t) = &self.worker.thread {
            t.thread().unpark();
        }
    }
}

/// After this long without sound the device is stopped, so the PC can sleep.
const IDLE: usize = RATE as usize * 10;

fn run(mut mixer: Mixer, mut rx: Consumer<Msg>, mut bin: Producer<Trash>, stop: &AtomicBool) {
    flush_denormals();
    let mut device: Option<String> = None;
    let mut out: Option<Playback> = None;
    let mut playing = false;
    let mut retry = Instant::now();
    let mut clock = Instant::now();
    let mut nowhere = [[0.0; 2]; 480];
    const TICK: Duration = Duration::from_millis(10);

    while !stop.load(Relaxed) {
        while let Ok(msg) = rx.pop() {
            match msg {
                Msg::Settings(s) => mixer.set(s),
                Msg::AddFeed(f) => mixer.feeds.push(f),
                Msg::AddRoute(r) => mixer.routes.push(r),
                Msg::DropFeed(id) => {
                    if let Some(i) = mixer.feeds.iter().position(|f| f.id == id) {
                        let _ = bin.push(Trash::Feed(mixer.feeds.swap_remove(i)));
                    }
                }
                Msg::DropRoute(id) => {
                    if let Some(i) = mixer.routes.iter().position(|r| r.id == id) {
                        let _ = bin.push(Trash::Route(mixer.routes.swap_remove(i)));
                    }
                }
                Msg::Main(d) => {
                    if d != device || out.is_none() {
                        device = d;
                        out = None;
                        retry = Instant::now();
                    }
                }
            }
        }

        let idle = mixer.main_silent >= IDLE;
        if idle && playing {
            playing = false;
            if out.as_ref().is_some_and(|o| o.pause().is_err()) {
                out = None;
            }
        }
        if !idle && !(playing && out.is_some()) && Instant::now() >= retry {
            playing = match &out {
                Some(o) => o.resume().is_ok(),
                None => {
                    out = match &device {
                        Some(d) => Playback::open(d),
                        None => Playback::follow_default(),
                    }
                    .ok();
                    out.is_some()
                }
            };
            if !playing {
                out = None;
                retry = Instant::now() + Duration::from_millis(500);
            }
        }

        match &out {
            // The device decides when it wants more.
            Some(o) if playing => {
                if o.write(100, |buf| mixer.process(buf)).is_err() {
                    out = None;
                    playing = false;
                }
                clock = Instant::now();
            }
            // `Engine::send` ends this early.
            _ if mixer.asleep() => {
                thread::park_timeout(Duration::from_millis(100));
                clock = Instant::now();
            }
            // Nothing to play on, but meters and the mic still need to run.
            _ => {
                clock += TICK;
                match clock.checked_duration_since(Instant::now()) {
                    Some(wait) => thread::sleep(wait),
                    None if clock.elapsed() > TICK * 5 => clock = Instant::now(),
                    None => {}
                }
                mixer.process(&mut nowhere);
            }
        }
    }
}

/// Fading filters end up with numbers so small that the CPU handles them very
/// slowly. Treat those as zero on this thread.
pub fn flush_denormals() {
    #[cfg(target_arch = "x86_64")]
    unsafe {
        let mut csr: u32 = 0;
        std::arch::asm!("stmxcsr [{}]", in(reg) &mut csr);
        csr |= 0x8040;
        std::arch::asm!("ldmxcsr [{}]", in(reg) &csr);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn our_volumes_are_marked() {
        assert!(is_marked(QUIET) && marked(0.0) == QUIET && marked(1.0) == 1.0);
        for i in 1..1000 {
            let g = i as f32 / 1000.0;
            assert!(is_marked(marked(g)) && (marked(g) / g - 1.0).abs() < 0.01, "{g}");
            assert!(!is_marked(g), "{g}");
        }
        assert!(!is_marked(0.0) && !is_marked(1.0));
    }

    #[test]
    fn never_turns_up_too_early() {
        let mut l = Level { now: 0.0, wait: 0 };
        assert_eq!(l.next(1.0, 480), 1.0);
        assert_eq!(l.next(QUIET, 480), 1.0);
        for _ in 0..10 {
            l.next(QUIET, 480);
        }
        assert_eq!(l.next(QUIET, 480), QUIET);
        assert_eq!(l.next(0.5, 480), 0.5);
    }
}
