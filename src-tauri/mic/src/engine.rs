//! The processing itself, without any Windows in it.

use bareline_audio::dsp::{Frame, Rack, RATE};
use bareline_audio::link::{self, Link, MicSettings, Shared, RING};
use bareline_audio::resample::Convert;
use bareline_audio::settings::Chain;
use rtrb::{Consumer, RingBuffer};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering::*};
use std::sync::{Arc, LazyLock};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

/// Windows can run several copies at once. Only one talks to Bareline: the one
/// that did so last, unless it has stopped.
static OWNER: AtomicU32 = AtomicU32::new(0);
static OWNER_AT: AtomicU64 = AtomicU64::new(0);
static COUNT: AtomicU32 = AtomicU32::new(0);
static START: LazyLock<Instant> = LazyLock::new(Instant::now);

struct Rates {
    up: Convert,
    down: Convert,
    /// Converted sound waiting to go out. A few frames of slack absorb the
    /// uneven count per block.
    ready: Vec<Frame>,
}

pub struct Engine {
    id: u32,
    channels: usize,
    rates: Option<Rates>,
    rack: Rack,
    on: bool,
    gain: f32,
    gain_now: f32,
    inbox: Consumer<(Chain, f32)>,
    link: Option<Arc<Link>>,
    stop: Arc<AtomicBool>,
    watcher: Option<JoinHandle<()>>,
    work: Vec<Frame>,
    most: usize,
    /// The same sound by way of Bareline, a little late.
    far: Vec<Frame>,
    lag: u32,
    /// Frames in a row that came back in time.
    good: usize,
    /// 0 is our own effects, 1 is Bareline's.
    mix: f32,
    /// Fades in after something went missing.
    fade: f32,
}

const SLACK: usize = 8;

impl Engine {
    /// `most` is the largest block Windows will ever send.
    pub fn new(path: PathBuf, rate: f32, channels: usize, most: usize) -> Self {
        let link = Link::open(&path).ok().map(Arc::new);
        let (mut tx, inbox) = RingBuffer::new(16);
        let stop = Arc::new(AtomicBool::new(false));
        let mut rack = Rack::default();
        let (mut on, mut gain) = (false, 1.0);
        let mut seen = None;
        if let Some((v, s)) = link.as_ref().and_then(|l| l.read()) {
            rack.set(&s.chain());
            (on, gain, seen) = (true, tidy(&s), Some(v));
        }
        let watcher = link.clone().and_then(|link| {
            let stop = stop.clone();
            thread::Builder::new()
                .name("bareline settings".into())
                .spawn(move || {
                    while !stop.load(Relaxed) {
                        thread::sleep(Duration::from_millis(30));
                        if seen == Some(link.version()) {
                            continue;
                        }
                        if let Some((v, s)) = link.read() {
                            if tx.push((s.chain(), tidy(&s))).is_ok() {
                                seen = Some(v);
                            }
                        }
                    }
                })
                .ok()
        });
        LazyLock::force(&START);
        let big = most * 7 + 64;
        let rates = (rate != RATE).then(|| Rates {
            up: Convert::new(rate as f64, RATE as f64),
            down: Convert::new(RATE as f64, rate as f64),
            ready: {
                let mut v = Vec::with_capacity(big);
                v.resize(SLACK, [0.0; 2]);
                v
            },
        });
        Self {
            id: COUNT.fetch_add(1, Relaxed) + 1,
            channels,
            rates,
            rack,
            on,
            gain,
            gain_now: gain,
            inbox,
            link,
            stop,
            watcher,
            work: Vec::with_capacity(big),
            most,
            far: Vec::with_capacity(big),
            // Bareline gets one block of time, and 5 ms on top.
            lag: (most as f32 * RATE / rate) as u32 + 241,
            good: 0,
            mix: 0.0,
            fade: 1.0,
        }
    }

    /// Reads interleaved `input` and writes `output`, which may be the same
    /// memory. Never allocates.
    ///
    /// # Safety
    /// Both must hold `frames` frames of this engine's channel count.
    pub unsafe fn process(&mut self, input: *const f32, output: *mut f32, frames: usize) {
        while let Ok((chain, gain)) = self.inbox.pop() {
            self.rack.set(&chain);
            self.gain = gain;
            self.on = true;
        }
        let n = self.channels;
        if !self.on || frames > self.most || n == 0 {
            std::ptr::copy(input, output, frames * n);
            return;
        }

        self.work.clear();
        for i in 0..frames {
            let l = clean(*input.add(i * n));
            let r = if n > 1 { clean(*input.add(i * n + 1)) } else { l };
            match &mut self.rates {
                Some(c) => {
                    let work = &mut self.work;
                    c.up.push([l, r], |f| work.push(f));
                }
                None => self.work.push([l, r]),
            }
        }

        let shared = self.link.clone();
        let shared = shared.as_deref().map(Link::shared).filter(|_| self.owns());
        let far = shared.is_some_and(|m| self.fetch(m));
        if !far && self.mix > 0.0 {
            // Bareline is gone. Nothing to fade from, so fade in ours.
            self.mix = 0.0;
            self.fade = 0.0;
        }
        let to = if far && self.good > 4800 { 1.0 } else { 0.0 };
        if self.mix < 1.0 {
            // While Bareline does the work, it also feeds the graphs.
            link::run(&mut self.rack, &mut self.work, shared.filter(|_| !far));
        }
        for (i, f) in self.work.iter_mut().enumerate() {
            if self.mix != to {
                self.mix = if to > self.mix { (self.mix + 1.0 / 480.0).min(to) } else { (self.mix - 1.0 / 480.0).max(to) };
            }
            if self.mix > 0.0 {
                let other = self.far[i];
                *f = [0, 1].map(|c| f[c] + (other[c] - f[c]) * self.mix);
            }
            self.fade = (self.fade + 1.0 / 240.0).min(1.0);
            self.gain_now += (self.gain - self.gain_now) * 0.004;
            *f = f.map(|s| clean(s * self.gain_now * self.fade).clamp(-1.0, 1.0));
        }
        if let Some(m) = shared {
            m.beat.fetch_add(1, Relaxed);
        }

        let source = match &mut self.rates {
            Some(c) => {
                for f in &self.work {
                    let ready = &mut c.ready;
                    c.down.push(*f, |f| ready.push(f));
                }
                &mut c.ready
            }
            None => &mut self.work,
        };
        for i in 0..frames {
            let f = source.get(i).copied().unwrap_or_default();
            if n == 1 {
                *output.add(i) = (f[0] + f[1]) / 2.0;
            } else {
                for c in 0..n {
                    // Beyond stereo there is nothing sensible to put there.
                    *output.add(i * n + c) = if c < 2 { f[c] } else { 0.0 };
                }
            }
        }
        source.drain(..frames.min(source.len()));
    }

    fn owns(&self) -> bool {
        let now = START.elapsed().as_millis() as u64;
        if OWNER.load(Relaxed) != self.id {
            if OWNER.load(Relaxed) != 0 && now.saturating_sub(OWNER_AT.load(Relaxed)) < 200 {
                return false;
            }
            OWNER.store(self.id, Relaxed);
        }
        OWNER_AT.store(now, Relaxed);
        true
    }

    /// Sends this block to Bareline and collects an earlier one into `far`.
    /// False if there is none.
    fn fetch(&mut self, m: &Shared) -> bool {
        let n = self.work.len();
        let sent = m.sent.load(Relaxed);
        Shared::put(&m.raw, sent, &self.work);
        let sent = sent.wrapping_add(n as u32);
        m.sent.store(sent, Release);
        let end = sent.wrapping_sub(self.lag);
        let late = (m.done.load(Acquire).wrapping_sub(end) as i32) < 0;
        if m.detour.load(Relaxed) == 0 || late || n + self.lag as usize > RING / 2 {
            self.good = 0;
            return false;
        }
        self.far.clear();
        self.far.resize(n, [0.0; 2]);
        Shared::take(&m.cooked, end.wrapping_sub(n as u32), &mut self.far);
        self.good += n;
        true
    }

    pub fn channels(&self) -> usize {
        self.channels
    }

    /// Delay in 100 ns units.
    pub fn latency(&self) -> i64 {
        if self.rates.is_some() { 20_000 } else { 0 }
    }
}

fn clean(x: f32) -> f32 {
    if x.is_finite() { x } else { 0.0 }
}

fn tidy(s: &MicSettings) -> f32 {
    clean(s.gain).clamp(0.0, 4.0)
}

impl Drop for Engine {
    fn drop(&mut self) {
        let _ = OWNER.compare_exchange(self.id, 0, Relaxed, Relaxed);
        self.stop.store(true, Relaxed);
        if let Some(t) = self.watcher.take() {
            let _ = t.join();
        }
    }
}
