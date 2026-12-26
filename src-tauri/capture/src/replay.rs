//! Keeps the last while of a game in memory, compressed, ready to be saved.

use crate::aac;
use crate::encoder::{self, Codec, Encoder, Format, Unit, Use};
use crate::gpu::{Gpu, Scaler, QUEUE, SCREEN};
use crate::screen::{Screen, Target};
use crate::sound::{Packet, Tracks, NAMES, TRACKS};
use crate::tape::{self, Desk};
use crate::watch::{Counter, Game, Seen, Watch};
use crate::{mp4, now, Time, SECOND};
use bareline_audio::tap::Listen;
use bareline_audio::win::init_thread;
use std::collections::VecDeque;
use std::fs::File;
use std::io::{self, BufWriter, Write};
use std::path::Path;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering::Relaxed};
use std::sync::mpsc::{sync_channel, Sender, SyncSender};
use std::sync::{Arc, Mutex};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};
use windows::Win32::Graphics::Direct3D11::ID3D11Texture2D;
use windows_core::Result;

#[derive(Clone, Debug, PartialEq)]
pub struct Options {
    pub codec: Codec,
    /// Lines, or None for as many as the game has.
    pub height: Option<u32>,
    pub fps: u32,
    pub rate: Rate,
    pub seconds: u32,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Rate {
    /// This many times what looks good.
    Times(f64),
    /// Bits per second.
    Fixed(u32),
}

/// As many bits per second as we ever ask for.
pub const MOST: u32 = 200_000_000;

impl Rate {
    pub fn bits(self, codec: Codec, size: (u32, u32), fps: u32) -> u32 {
        match self {
            Rate::Times(t) => (bitrate(codec, size, fps) as f64 * t) as u32,
            Rate::Fixed(bits) => bits,
        }
        .clamp(1_000_000, MOST)
    }
}

/// Bits per second that look good at this size.
pub fn bitrate(codec: Codec, size: (u32, u32), fps: u32) -> u32 {
    let per_pixel = if codec == Codec::H264 { 0.16 } else { 0.11 };
    (size.0 as f64 * size.1 as f64 * fps as f64 * per_pixel).clamp(4e6, 80e6) as u32
}

pub fn video_size(source: (u32, u32), height: Option<u32>) -> (u32, u32) {
    let (w, h) = (source.0.max(1) as f64, source.1.max(1) as f64);
    // Never larger than the game, or than H.264 can be.
    let fit = (height.map_or(1.0, |x| x as f64 / h)).min(4096.0 / w.max(h)).min(1.0);
    let even = |v: f64| ((v * fit / 2.0).round() as u32 * 2).max(128);
    (even(w), even(h))
}

#[derive(Default)]
struct Kept {
    format: Option<Format>,
    video: VecDeque<Unit>,
    sound: [VecDeque<Packet>; TRACKS],
    error: Option<String>,
    with: String,
    failures: u32,
    late: u32,
    busy: u32,
    tape: Option<Take>,
}

/// A recording to disk, next to what is kept in memory.
struct Take {
    to: Sender<tape::Item>,
    since: Instant,
    /// It starts at a full picture that has sound.
    going: bool,
}

impl Kept {
    /// Can a recording begin at this moment?
    fn heard(&self, at: Time) -> bool {
        let silent = self.sound.iter().all(|t| t.is_empty());
        let patient = self.tape.as_ref().is_some_and(|t| t.since.elapsed() < Duration::from_secs(3));
        self.sound.iter().all(|t| t.front().is_some_and(|p| p.at <= at)) || (silent && !patient)
    }

    /// Hands over the sound that goes with a first picture at `at`.
    fn lead_in(&self, at: Time) {
        let Some(t) = &self.tape else { return };
        let packet = aac::FRAME as i64 * SECOND / 48_000;
        for (i, track) in self.sound.iter().enumerate() {
            for p in track.iter().skip_while(|p| p.at + 2 * packet <= at) {
                let _ = t.to.send(tape::Item::Sound(i, p.clone()));
            }
        }
    }

    /// Also forgets what is older than this many seconds.
    fn add_video(&mut self, units: Vec<Unit>, seconds: u32) {
        let full = units.iter().any(|u| u.key);
        for u in units {
            let start = u.key && self.tape.as_ref().is_some_and(|t| !t.going) && self.heard(u.at);
            if start {
                self.lead_in(u.at);
            }
            if let (Some(t), Some(f)) = (&mut self.tape, self.format) {
                t.going |= start;
                if t.going {
                    let _ = t.to.send(tape::Item::Video(f, u.clone()));
                }
            }
            self.video.push_back(u);
        }
        if full {
            self.trim(seconds);
        }
    }

    fn add_sound(&mut self, track: usize, p: Packet) {
        if let Some(t) = self.tape.as_ref().filter(|t| t.going) {
            let _ = t.to.send(tape::Item::Sound(track, p.clone()));
        }
        self.sound[track].push_back(p);
    }

    /// What comes next doesn't fit what we have.
    fn cut(&mut self) {
        if let Some(t) = &mut self.tape {
            t.going = false;
            let _ = t.to.send(tape::Item::Cut);
        }
    }

    /// Forgets what no clip can use any more.
    fn trim(&mut self, seconds: u32) {
        let Some(newest) = self.video.back() else {
            return;
        };
        let oldest = newest.at - seconds as i64 * SECOND;
        // A clip starts on a full picture, so keep the one before it too.
        while let Some(next) = self.video.iter().skip(1).position(|u| u.key) {
            if self.video[next + 1].at > oldest {
                break;
            }
            self.video.drain(..=next);
        }
        let from = self.video[0].at - SECOND / 10;
        for t in &mut self.sound {
            while t.front().is_some_and(|p| p.at < from) {
                t.pop_front();
            }
        }
    }
}

pub struct Recorder {
    kept: Arc<Mutex<Kept>>,
    seconds: Arc<AtomicU32>,
    stop: Arc<AtomicBool>,
    /// The game to look for kills in.
    look: Arc<Mutex<Option<Game>>>,
    tape: Option<JoinHandle<()>>,
    video: Option<JoinHandle<()>>,
    sound: Option<JoinHandle<Listen>>,
}

/// How a recording is doing.
#[derive(Clone, Debug, Default)]
pub struct Report {
    pub format: Option<Format>,
    pub seconds: f64,
    pub bytes: usize,
    pub error: Option<String>,
    /// The graphics card and its encoder.
    pub with: String,
    /// How often the video had to start again.
    pub failures: u32,
    /// Pictures left out because we were late, and because the encoder was busy.
    pub late: u32,
    pub busy: u32,
}

impl Recorder {
    /// `killed` is only called after `look`.
    pub fn start(target: Target, options: Options, listen: Listen, killed: impl Fn(Time) + Send + 'static) -> Self {
        let kept = Arc::new(Mutex::new(Kept::default()));
        let stop = Arc::new(AtomicBool::new(false));
        let seconds = Arc::new(AtomicU32::new(options.seconds));
        let look = Arc::new(Mutex::new(None));
        // Ends with the video, which has the other end.
        let (see, seen) = sync_channel::<Seen>(2);
        thread::spawn(move || {
            let mut counter = Counter::default();
            for picture in seen {
                for kill in counter.feed(picture) {
                    killed(kill);
                }
            }
        });
        let video = {
            let (kept, stop, seconds, look) = (kept.clone(), stop.clone(), seconds.clone(), look.clone());
            thread::spawn(move || {
                init_thread();
                let mut tries = 0;
                loop {
                    let since = Instant::now();
                    let Err(e) = film(&target, &options, &kept, &seconds, &stop, &look, &see) else { break };
                    let mut k = kept.lock().unwrap();
                    k.error = Some(e.to_string());
                    k.failures += 1;
                    // A recording carries on in a new file.
                    tries = if since.elapsed() > Duration::from_secs(10) { 1 } else { tries + 1 };
                    if tries > TRIES {
                        break;
                    }
                    k.cut();
                    k.video.clear();
                    k.format = None;
                    drop(k);
                    thread::sleep(Duration::from_millis(500));
                }
            })
        };
        let sound = {
            let (kept, stop) = (kept.clone(), stop.clone());
            thread::spawn(move || {
                init_thread();
                let mut listen = listen;
                while listen.rx.pop().is_ok() {}
                listen.listen(true);
                if let Err(e) = hear(&mut listen, &kept, &stop) {
                    // A clip without sound beats no clip.
                    eprintln!("no sound in clips: {e}");
                }
                listen.listen(false);
                listen
            })
        };
        Self { kept, seconds, stop, look, tape: None, video: Some(video), sound: Some(sound) }
    }

    /// Records to disk from the last second on, until `end`.
    pub fn begin(&mut self, desk: Desk) {
        let (to, thread) = tape::start(desk);
        self.tape = Some(thread);
        let mut k = self.kept.lock().unwrap();
        k.tape = Some(Take { to, since: Instant::now(), going: false });
        let Some(i) = (0..k.video.len()).rev().find(|&i| k.video[i].key).filter(|&i| k.heard(k.video[i].at)) else { return };
        let Some(f) = k.format else { return };
        k.lead_in(k.video[i].at);
        let units: Vec<Unit> = k.video.range(i..).cloned().collect();
        if let Some(t) = &mut k.tape {
            t.going = true;
            for u in units {
                let _ = t.to.send(tape::Item::Video(f, u));
            }
        }
    }

    pub fn recording(&self) -> bool {
        self.tape.is_some()
    }

    /// The file is ready once the thread is done.
    pub fn end(&mut self) -> Option<JoinHandle<()>> {
        self.kept.lock().unwrap().tape = None;
        self.tape.take()
    }

    pub fn alive(&self) -> bool {
        self.video.as_ref().is_some_and(|v| !v.is_finished())
    }

    pub fn keep(&self, seconds: u32) {
        self.seconds.store(seconds, Relaxed);
    }

    /// Which game to look for kills in.
    pub fn look(&self, game: Option<Game>) {
        *self.look.lock().unwrap() = game;
    }

    pub fn report(&self) -> Report {
        let k = self.kept.lock().unwrap();
        let length = match (k.video.front(), k.video.back()) {
            (Some(a), Some(b)) => (b.at - a.at) as f64 / SECOND as f64,
            _ => 0.0,
        };
        let bytes = k.video.iter().map(|u| u.data.len()).sum::<usize>() + k.sound.iter().flatten().map(|p| p.data.len()).sum::<usize>();
        Report { format: k.format, seconds: length, bytes, error: k.error.clone(), with: k.with.clone(), failures: k.failures, late: k.late, busy: k.busy }
    }

    /// Everything up to this moment, or None before the first picture.
    pub fn snapshot(&self, seconds: u32) -> Option<Clip> {
        let until = now();
        self.between(until - seconds as i64 * SECOND, until)
    }

    /// As much of this time as there is.
    pub fn between(&self, from: Time, until: Time) -> Option<Clip> {
        let until = until.min(now());
        let waited = Instant::now();
        // The last few pictures are still in the encoder.
        while self.alive() && waited.elapsed() < Duration::from_millis(700) {
            let k = self.kept.lock().unwrap();
            let sound = k.sound[0].back().is_none_or(|p| p.at >= until);
            if sound && k.video.back().is_some_and(|u| u.at >= until) {
                break;
            }
            drop(k);
            thread::sleep(Duration::from_millis(10));
        }
        let k = self.kept.lock().unwrap();
        let end = k.video.partition_point(|u| u.at <= until);
        let from = (0..end).rev().find(|&i| k.video[i].key && k.video[i].at <= from).or_else(|| (0..end).find(|&i| k.video[i].key))?;
        Some(Clip {
            format: k.format?,
            video: k.video.range(from..end).cloned().collect(),
            sound: k.sound.iter().zip(NAMES).map(|(t, name)| (name, t.iter().cloned().collect())).collect(),
            kills: Vec::new(),
        })
    }

    /// Gives the sound back for the next recording.
    pub fn stop(mut self) -> Option<Listen> {
        self.stop.store(true, Relaxed);
        if let Some(v) = self.video.take() {
            let _ = v.join();
        }
        let listen = self.sound.take()?.join().ok();
        if let Some(t) = self.end() {
            let _ = t.join();
        }
        listen
    }
}

/// Part of a recording, ready to be written.
pub struct Clip {
    format: Format,
    video: Vec<Unit>,
    sound: Vec<(&'static str, Vec<Packet>)>,
    /// Seconds from the start.
    kills: Vec<f64>,
}

impl Clip {
    /// `video` must not be empty.
    pub fn new(format: Format, video: Vec<Unit>, sound: Vec<(&'static str, Vec<Packet>)>, kills: Vec<f64>) -> Self {
        Self { format, video, sound, kills }
    }

    /// Remembers the kills that happened during the clip.
    pub fn mark(&mut self, kills: &[Time]) {
        let start = self.video[0].at;
        let length = self.seconds();
        self.kills = kills.iter().map(|k| (k - start) as f64 / SECOND as f64).filter(|k| (0.0..length).contains(k)).collect();
    }

    pub fn seconds(&self) -> f64 {
        (self.video[self.video.len() - 1].at - self.video[0].at) as f64 / SECOND as f64 + 1.0 / self.format.fps as f64
    }

    /// How many bytes the file will have.
    pub fn bytes(&self) -> io::Result<u64> {
        struct Count(u64);
        impl Write for Count {
            fn write(&mut self, b: &[u8]) -> io::Result<usize> {
                self.0 += b.len() as u64;
                Ok(b.len())
            }
            fn flush(&mut self) -> io::Result<()> {
                Ok(())
            }
        }
        let mut n = Count(0);
        mp4::write(&mut n, self.format, &self.video, &self.sound, &self.kills)?;
        Ok(n.0)
    }

    pub fn save(&self, path: &Path) -> io::Result<()> {
        // Never leaves half a clip behind.
        let part = path.with_extension("part");
        let done = (|| {
            let mut file = BufWriter::with_capacity(1 << 20, File::create(&part)?);
            mp4::write(&mut file, self.format, &self.video, &self.sound, &self.kills)?;
            file.flush()?;
            drop(file);
            std::fs::rename(&part, path)
        })();
        if done.is_err() {
            let _ = std::fs::remove_file(&part);
        }
        done
    }
}

fn hear(listen: &mut Listen, kept: &Mutex<Kept>, stop: &AtomicBool) -> Result<()> {
    let mut tracks = Tracks::new()?;
    while !stop.load(Relaxed) {
        thread::sleep(Duration::from_millis(40));
        let mut new = Vec::new();
        while let Ok(m) = listen.rx.pop() {
            if tracks.put(m, &mut |i, p| new.push((i, p)))? {
                new.clear();
                let mut k = kept.lock().unwrap();
                k.cut();
                k.sound = Default::default();
            }
        }
        let mut k = kept.lock().unwrap();
        for (i, p) in new {
            k.add_sound(i, p);
        }
    }
    Ok(())
}

const MILLISECOND: Time = SECOND / 1000;

/// How long a window has to keep its new size before the video follows.
const SETTLE: Duration = Duration::from_millis(700);

/// How often to start again when something fails right away.
const TRIES: u32 = 5;

/// Games shrink their window for a moment when the user switches to another
/// one, and encoders can't take such sizes.
fn too_small(size: (u32, u32)) -> bool {
    size.0 < 320 || size.1 < 200
}

fn film(
    target: &Target,
    options: &Options,
    kept: &Mutex<Kept>,
    seconds: &AtomicU32,
    stop: &AtomicBool,
    look: &Mutex<Option<Game>>,
    see: &SyncSender<Seen>,
) -> Result<()> {
    bareline_audio::win::process::audio_priority();
    let gpu = Gpu::new(true)?;
    let card = gpu.name();
    {
        // After a failure, what failed says more.
        let mut k = kept.lock().unwrap();
        if k.with.is_empty() {
            k.with = card.clone();
        }
    }
    let mut screen = Screen::open(&gpu, target, options.fps)?;
    let format_for = |source: (u32, u32)| {
        let size = video_size(source, options.height);
        Format { codec: options.codec, size, fps: options.fps, rate: options.rate.bits(options.codec, size, options.fps) }
    };
    let mut parts: Option<(Encoder, Scaler)> = None;
    let mut shown = None;
    let mut watch = Watch::default();
    // Pictures that came while the encoder was busy, as it is next to a
    // demanding game.
    let mut waiting: VecDeque<(ID3D11Texture2D, Time)> = VecDeque::new();
    let mut changed: Option<((u32, u32), Instant)> = None;
    let frame = SECOND / options.fps as i64;
    let start = now();
    let mut n = 0i64;

    while !stop.load(Relaxed) {
        // Pictures are evenly spaced. Late means skipping some.
        let due = (now() - start) / frame;
        if due > n + 1 && n > 0 {
            kept.lock().unwrap().late += (due - n - 1) as u32;
        }
        n = (n + 1).max(due);
        let at: Time = start + n * frame;
        loop {
            let Some((encoder, _)) = &mut parts else { break };
            let mut done = Vec::new();
            encoder.take(|u| done.push(u))?;
            while encoder.ready() {
                let Some((picture, at)) = waiting.pop_front() else { break };
                encoder.put(&picture, at)?;
            }
            if !done.is_empty() {
                kept.lock().unwrap().add_video(done, seconds.load(Relaxed));
            }
            if waiting.is_empty() || at - now() < 2 * MILLISECOND {
                break;
            }
            thread::sleep(Duration::from_millis(1));
        }
        if let Some(wait) = u64::try_from(at - now()).ok().filter(|w| *w > 0) {
            thread::sleep(Duration::from_nanos(wait * 100));
        }

        if let Some(picture) = screen.newest()?.filter(|p| !too_small(p.size)) {
            let wanted = format_for(picture.size);
            // A recording stays one file, with black bars if need be.
            let recording = kept.lock().unwrap().tape.is_some();
            let fits = parts.as_ref().is_some_and(|(e, _)| recording || e.format() == wanted);
            let settled = match changed {
                _ if fits || parts.is_none() => true,
                Some((size, since)) if size == picture.size => since.elapsed() > SETTLE,
                _ => {
                    changed = Some((picture.size, Instant::now()));
                    false
                }
            };
            if fits {
                changed = None;
            }
            if !fits && settled {
                // One video has one size, so older pictures have to go.
                waiting.clear();
                drop(parts.take());
                changed = None;
                // Clips can only start on a full picture, so have many.
                let encoder = Encoder::new(&gpu, wanted, 1, Use::default()).inspect_err(|_| {
                    let tried = encoder::names(wanted.codec).join(" and ");
                    let tried = if tried.is_empty() { "no encoder".into() } else { format!("tried {tried}") };
                    kept.lock().unwrap().with = format!("{card}, {tried} for {}", wanted.label());
                })?;
                let with = format!("{card}, {}", encoder.name);
                parts = Some((encoder, Scaler::new(&gpu, picture.size, wanted.size, options.fps, SCREEN)?));
                let mut k = kept.lock().unwrap();
                k.cut();
                k.video.clear();
                k.format = Some(wanted);
                k.with = with;
            }
            let (encoder, scaler) = parts.as_mut().expect("made above");
            if scaler.source() != picture.size {
                *scaler = Scaler::new(&gpu, picture.size, encoder.format().size, options.fps, SCREEN)?;
            }
            if let Some(game) = *look.lock().unwrap() {
                // No reason to stop recording.
                let _ = watch.picture(&gpu, game, &picture.texture, picture.size, at);
            }
            shown = Some(scaler.run(&picture.texture)?);
        }
        if let Some(seen) = watch.take(&gpu) {
            let _ = see.try_send(seen);
        }
        // Nothing new on screen means the same picture again, which costs
        // next to nothing.
        if let (Some((encoder, _)), Some(picture)) = (&mut parts, &shown) {
            let mut done = Vec::new();
            encoder.take(|u| done.push(u))?;
            kept.lock().unwrap().add_video(done, seconds.load(Relaxed));
            if waiting.is_empty() && encoder.ready() {
                encoder.put(picture, at)?;
            } else if waiting.len() < QUEUE {
                waiting.push_back((picture.clone(), at));
            } else {
                kept.lock().unwrap().busy += 1;
            }
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn picks_a_size() {
        assert_eq!(video_size((1920, 1080), None), (1920, 1080));
        assert_eq!(video_size((2560, 1440), Some(1080)), (1920, 1080));
        assert_eq!(video_size((1280, 960), Some(1080)), (1280, 960));
        assert_eq!(video_size((3440, 1440), Some(720)), (1720, 720));
        assert_eq!(video_size((1366, 769), None), (1366, 770));
    }

    #[test]
    fn picks_a_rate() {
        let full = (Codec::H264, (1920, 1080), 60);
        let bits = |r: Rate| r.bits(full.0, full.1, full.2);
        assert_eq!(bits(Rate::Times(1.0)), bitrate(full.0, full.1, full.2));
        assert!((59_000_000..60_000_000).contains(&bits(Rate::Times(3.0))));
        assert_eq!(bits(Rate::Fixed(50_000_000)), 50_000_000);
        assert_eq!(bits(Rate::Fixed(u32::MAX)), MOST);
    }

    #[test]
    fn keeps_enough_and_no_more() {
        let mut k = Kept::default();
        for i in 0..600i64 {
            k.sound[0].push_back(Packet { at: i * SECOND / 60, data: [][..].into() });
            k.add_video(vec![Unit { at: i * SECOND / 60, key: i % 60 == 0, data: [][..].into() }], 5);
        }
        // Newest is at 9.98 s, so a clip starts at 4.98 and needs the one at 4.
        assert_eq!(k.video[0].at, 4 * SECOND);
        assert!(k.video[0].key && k.sound[0][0].at >= 39 * SECOND / 10);
    }
}
