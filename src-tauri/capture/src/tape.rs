//! Records straight to disk, for as long as wanted. The index goes last, and
//! until then a second file has what it takes to make one after a crash.

use crate::encoder::{Codec, Format, Unit};
use crate::mp4::{self, Entry, Layout};
use crate::sound::{Packet, TRACKS};
use crate::{Time, SECOND};
use serde::{Deserialize, Serialize};
use std::fs::{File, OpenOptions};
use std::io::{self, BufRead, BufReader, BufWriter, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::sync::mpsc::{self, Receiver, Sender};
use std::thread::{self, JoinHandle};

pub const INDEX: &str = "part-index";
/// Times in the index would not fit much beyond this.
const LONGEST: Time = 10 * 3600 * SECOND;

/// What the recording needs from the app.
pub struct Desk {
    /// Where the next file goes.
    pub path: Box<dyn FnMut() -> io::Result<PathBuf> + Send>,
    pub kills: Box<dyn Fn() -> Vec<Time> + Send>,
    pub done: Box<dyn Fn(io::Result<PathBuf>) + Send>,
}

pub enum Item {
    Video(Format, Unit),
    Sound(usize, Packet),
    /// What follows doesn't fit what came before.
    Cut,
}

/// A thread that writes. Let go of the sender to finish.
pub fn start(mut desk: Desk) -> (Sender<Item>, JoinHandle<()>) {
    let (tx, rx) = mpsc::channel();
    let thread = thread::spawn(move || {
        while let Some(done) = one(&rx, &mut desk).transpose() {
            let failed = done.is_err();
            (desk.done)(done);
            if failed {
                break;
            }
        }
    });
    (tx, thread)
}

/// Writes one file. None if nothing came.
fn one(rx: &Receiver<Item>, desk: &mut Desk) -> io::Result<Option<PathBuf>> {
    let mut early = Vec::new();
    let mut tape = loop {
        match rx.recv() {
            Ok(Item::Video(format, unit)) => break Tape::new((desk.path)()?, format, unit)?,
            // Sound comes a little before the first picture.
            Ok(Item::Sound(i, p)) => early.push((i, p)),
            Ok(Item::Cut) => early.clear(),
            Err(_) => return Ok(None),
        }
    };
    for (i, p) in early {
        tape.sound[i].push(p);
    }
    while let Ok(item) = rx.recv() {
        match item {
            Item::Video(_, unit) => {
                let split = unit.key && unit.at - tape.layout.start > LONGEST;
                tape.video(unit)?;
                if split {
                    break;
                }
            }
            Item::Sound(i, p) => tape.sound[i].push(p),
            Item::Cut => break,
        }
    }
    let kills = (desk.kills)();
    tape.finish(&kills).map(Some)
}

#[derive(Serialize, Deserialize)]
struct Head {
    hevc: bool,
    size: (u32, u32),
    fps: u32,
    sets: [Vec<u8>; 3],
    start: Time,
}

/// Samples of one track that are next to each other in the file.
#[derive(Serialize, Deserialize)]
struct Run {
    track: usize,
    at: u64,
    samples: Vec<Entry>,
}

pub(crate) struct Tape {
    path: PathBuf,
    file: BufWriter<File>,
    index: BufWriter<File>,
    layout: Layout,
    position: u64,
    flushed: Time,
    video: Vec<Unit>,
    pub(crate) sound: [Vec<Packet>; TRACKS],
}

impl Tape {
    pub(crate) fn new(path: PathBuf, format: Format, first: Unit) -> io::Result<Self> {
        let sets = mp4::settings(format.codec, &first.data)?;
        let mut file = BufWriter::with_capacity(1 << 20, File::create(path.with_extension("part"))?);
        let mut index = BufWriter::new(File::create(path.with_extension(INDEX))?);
        let position = mp4::open(&mut file)?;
        let head = Head { hevc: format.codec == Codec::Hevc, size: format.size, fps: format.fps, sets: sets.clone(), start: first.at };
        line(&mut index, &head)?;
        let layout = Layout::new(format, sets, first.at);
        let flushed = first.at;
        Ok(Self { path, file, index, layout, position, flushed, video: vec![first], sound: Default::default() })
    }

    pub(crate) fn video(&mut self, unit: Unit) -> io::Result<()> {
        let due = unit.at - self.flushed >= SECOND / 2;
        if due {
            self.flush()?;
            self.flushed = unit.at;
        }
        self.video.push(unit);
        Ok(())
    }

    fn flush(&mut self) -> io::Result<()> {
        let codec = self.layout.format.codec;
        let video: Vec<_> = self.video.drain(..).map(|u| (u.at, u.key, mp4::packed(codec, &u.data).into())).collect();
        let sound = self.sound.each_mut().map(|t| t.drain(..).map(|p| (p.at, true, p.data)).collect::<Vec<_>>());
        for (track, samples) in std::iter::once(video).chain(sound).enumerate() {
            if samples.is_empty() {
                continue;
            }
            let run = Run { track, at: self.position, samples: samples.iter().map(|(at, key, d)| (*at, *key, d.len() as u32)).collect() };
            for (_, _, data) in &samples {
                self.file.write_all(data)?;
                self.position += data.len() as u64;
            }
            line(&mut self.index, &run)?;
            self.layout.add(run.track, run.at, &run.samples);
        }
        self.file.flush()?;
        self.index.flush()
    }

    pub(crate) fn finish(mut self, kills: &[Time]) -> io::Result<PathBuf> {
        self.flush()?;
        let file = self.file.into_inner().map_err(|e| e.into_error())?;
        drop(self.index);
        close(file, &self.path, &self.layout, self.position, kills)?;
        Ok(self.path)
    }
}

fn line(to: &mut impl Write, what: &impl Serialize) -> io::Result<()> {
    serde_json::to_writer(&mut *to, what)?;
    to.write_all(b"\n")
}

fn close(mut file: File, path: &Path, layout: &Layout, position: u64, kills: &[Time]) -> io::Result<()> {
    file.set_len(position)?;
    file.seek(SeekFrom::Start(position))?;
    file.write_all(&layout.tail(kills))?;
    mp4::close(&mut file, position)?;
    file.sync_all()?;
    drop(file);
    std::fs::rename(path.with_extension("part"), path)?;
    std::fs::remove_file(path.with_extension(INDEX))
}

/// Finishes a recording that was cut off, given its index file.
pub fn recover(index: &Path) -> io::Result<PathBuf> {
    let bad = || io::Error::from(io::ErrorKind::InvalidData);
    let path = index.with_extension("mp4");
    let file = OpenOptions::new().read(true).write(true).open(index.with_extension("part"))?;
    let length = file.metadata()?.len();
    let mut lines = BufReader::new(File::open(index)?).split(b'\n');
    let head: Head = serde_json::from_slice(&lines.next().ok_or_else(bad)??)?;
    let codec = if head.hevc { Codec::Hevc } else { Codec::H264 };
    let mut layout = Layout::new(Format { codec, size: head.size, fps: head.fps, rate: 0 }, head.sets, head.start);
    let mut position = 0;
    for l in lines {
        // The last line may be cut off, or be ahead of the pictures.
        let Ok(run) = serde_json::from_slice::<Run>(&l?) else { break };
        let end = run.at + run.samples.iter().map(|s| s.2 as u64).sum::<u64>();
        if end > length || run.track > TRACKS {
            break;
        }
        layout.add(run.track, run.at, &run.samples);
        position = end;
    }
    if position == 0 {
        return Err(bad());
    }
    close(file, &path, &layout, position, &[])?;
    Ok(path)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::reader::Movie;

    fn feed(tx: &Sender<Item>, seconds: i64) {
        let f = Format { codec: Codec::H264, size: (64, 64), fps: 60, rate: 1 };
        let key = [0, 0, 0, 1, 0x67, 100, 0, 40, 1, 0, 0, 1, 0x68, 9, 0, 0, 1, 0x65, 0xaa];
        let packet = |n: i64| Packet { at: 90_000_000 + n * 1024 * SECOND / 48_000, data: [0xbb, n as u8][..].into() };
        let mut n = 0;
        for i in 0..seconds * 60 {
            let at = 100_000_000 + i * SECOND / 60;
            while packet(n).at < at {
                (0..TRACKS).for_each(|t| tx.send(Item::Sound(t, packet(n))).unwrap());
                n += 1;
            }
            let data = if i % 60 == 0 { key[..].into() } else { [0, 0, 1, 0x41, i as u8][..].into() };
            tx.send(Item::Video(f, Unit { at, key: i % 60 == 0, data })).unwrap();
        }
    }

    fn check(path: &Path, seconds: f64, kills: &[f64]) {
        let mut m = Movie::open(path).unwrap();
        assert!((m.seconds - seconds).abs() < 0.02, "{}", m.seconds);
        assert_eq!((m.fps, m.size, m.sound.len()), (60, (64, 64), TRACKS));
        assert_eq!(m.kills, kills);
        assert_eq!(m.sound[2].skip, 48_000);
        for n in [0, 50, 120] {
            assert_eq!(m.packet(2, n).unwrap(), [0xbb, n as u8]);
        }
    }

    fn folder(name: &str) -> PathBuf {
        let f = std::env::temp_dir().join(format!("bareline-tape-{name}-{}", std::process::id()));
        std::fs::create_dir_all(&f).unwrap();
        f
    }

    fn desk(folder: &Path) -> (Desk, Receiver<io::Result<PathBuf>>) {
        let (tx, rx) = mpsc::channel();
        let (folder, mut n) = (folder.to_owned(), 0);
        let path = move || {
            n += 1;
            Ok(folder.join(format!("a {n}.mp4")))
        };
        let desk = Desk { path: Box::new(path), kills: Box::new(|| vec![110_000_000, 1]), done: Box::new(move |r| tx.send(r).unwrap()) };
        (desk, rx)
    }

    #[test]
    fn writes_until_stopped() {
        let f = folder("whole");
        let (desk, done) = desk(&f);
        let (tx, thread) = start(desk);
        feed(&tx, 3);
        tx.send(Item::Cut).unwrap();
        feed(&tx, 2);
        drop(tx);
        thread.join().unwrap();
        check(&done.recv().unwrap().unwrap(), 3.0, &[1.0]);
        check(&done.recv().unwrap().unwrap(), 2.0, &[1.0]);
        assert_eq!(std::fs::read_dir(&f).unwrap().count(), 2);
        std::fs::remove_dir_all(f).unwrap();
    }

    #[test]
    fn survives_a_crash() {
        let f = folder("crash");
        let (desk, _done) = desk(&f);
        let (tx, _thread) = start(desk);
        feed(&tx, 5);
        let index = f.join(format!("a 1.{INDEX}"));
        // Still writing, so take copies, as a crash would leave them.
        let since = std::time::Instant::now();
        while std::fs::read(&index).map_or(0, |b| b.len()) < 20_000 && since.elapsed().as_secs() < 3 {
            thread::sleep(std::time::Duration::from_millis(20));
        }
        thread::sleep(std::time::Duration::from_millis(100));
        let mut text = std::fs::read(&index).unwrap();
        text.truncate(text.len() - 9);
        std::fs::write(f.join(format!("b.{INDEX}")), text).unwrap();
        std::fs::copy(f.join("a 1.part"), f.join("b.part")).unwrap();
        let path = recover(&f.join(format!("b.{INDEX}"))).unwrap();
        check(&path, 4.5, &[]);
        assert!(!f.join("b.part").exists());
        drop(tx);
        _thread.join().unwrap();
        std::fs::remove_dir_all(f).unwrap();
    }
}
