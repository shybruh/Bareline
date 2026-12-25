//! Reads back what `mp4` wrote. Other people's files may not work.

use crate::aac::FRAME;
use crate::encoder::Codec;
use crate::mp4::KILLS;
use crate::sound::NAMES;
use std::fs::File;
use std::io::{self, Read, Seek, SeekFrom};
use std::ops::Range;
use std::path::Path;

pub struct Track {
    pub name: String,
    /// Ticks to leave out at the start.
    pub skip: u32,
    /// Position and size of each packet.
    pub packets: Vec<(u64, u32)>,
}

pub struct Movie {
    file: File,
    pub seconds: f64,
    pub codec: Codec,
    pub size: (u32, u32),
    pub fps: u32,
    /// Bits per second of the video.
    pub rate: u32,
    pub sound: Vec<Track>,
    /// Seconds.
    pub kills: Vec<f64>,
}

fn bad() -> io::Error {
    io::Error::from(io::ErrorKind::InvalidData)
}

fn int(b: &[u8], at: usize) -> io::Result<u32> {
    let b = b.get(at..at + 4).ok_or_else(bad)?;
    Ok(u32::from_be_bytes(b.try_into().unwrap()))
}

/// The blocks directly inside this one.
fn blocks(b: &[u8]) -> impl Iterator<Item = (&[u8], &[u8])> {
    let mut rest = b;
    std::iter::from_fn(move || {
        let len = int(rest, 0).ok()? as usize;
        let block = rest.get(8..len)?;
        let name = &rest[4..8];
        rest = &rest[len..];
        Some((name, block))
    })
}

fn find<'a>(b: &'a [u8], path: &[&[u8; 4]]) -> io::Result<&'a [u8]> {
    path.iter().try_fold(b, |b, name| blocks(b).find(|x| x.0 == *name).map(|x| x.1).ok_or_else(bad))
}

impl Movie {
    pub fn open(path: &Path) -> io::Result<Self> {
        let mut file = File::open(path)?;
        let end = file.metadata()?.len();
        let mut at = 0;
        let mut kills = Vec::new();
        let index = loop {
            let mut head = [0; 8];
            file.seek(SeekFrom::Start(at))?;
            file.read_exact(&mut head)?;
            let mut len = int(&head, 0)? as u64;
            if len == 1 {
                // The pictures and sound of a recording can be huge.
                let mut long = [0; 8];
                file.read_exact(&mut long)?;
                len = u64::from_be_bytes(long);
                if len < 16 || len > end - at {
                    return Err(bad());
                }
                at += len;
                continue;
            }
            // A clip of an hour has an index of a few MB.
            if len < 8 || at + len > end || len > 256 << 20 {
                return Err(bad());
            }
            if &head[4..] == b"moov" {
                let mut index = vec![0; len as usize - 8];
                file.read_exact(&mut index)?;
                break index;
            }
            if &head[4..] == b"uuid" && len < 64 << 10 {
                let mut block = vec![0; len as usize - 8];
                file.read_exact(&mut block)?;
                if let Some(json) = block.strip_prefix(&KILLS) {
                    kills = serde_json::from_slice(json).unwrap_or_default();
                }
            }
            at += len;
        };
        let head = find(&index, &[b"mvhd"])?;
        let seconds = int(head, 16)? as f64 / int(head, 12)?.max(1) as f64;
        let mut sound = Vec::new();
        let mut video = None;
        for (_, t) in blocks(&index).filter(|b| b.0 == b"trak") {
            let about = find(t, &[b"mdia", b"hdlr"])?;
            if about.get(8..12) == Some(b"vide") {
                let table = find(t, &[b"mdia", b"minf", b"stbl"])?;
                let kind = find(table, &[b"stsd"])?;
                let codec = if kind.get(12..16) == Some(b"hvc1") { Codec::Hevc } else { Codec::H264 };
                let size = int(kind, 40)?;
                let pictures = int(find(table, &[b"stsz"])?, 8)?;
                let fps = (pictures as f64 / seconds.max(0.001)).round().clamp(1.0, 240.0) as u32;
                let bytes: u64 = packets(table)?.iter().map(|p| p.1 as u64).sum();
                let rate = (bytes as f64 * 8.0 / seconds.max(0.001)) as u32;
                video = Some((codec, (size >> 16, size & 0xffff), fps, rate));
            }
            if about.get(8..12) == Some(b"soun") {
                let name = String::from_utf8_lossy(about.get(24..).ok_or_else(bad)?).trim_end_matches('\0').to_owned();
                let skip = int(find(t, &[b"edts", b"elst"])?, 12)?;
                sound.push(Track { name, skip, packets: packets(find(t, &[b"mdia", b"minf", b"stbl"])?)? });
            }
        }
        let (codec, size, fps, rate) = video.ok_or_else(bad)?;
        Ok(Self { file, seconds, codec, size, fps, rate, sound, kills })
    }

    /// Which packets this stretch of the clip needs, and how many samples of
    /// them come before it. Both are counted in samples.
    pub fn range(&self, track: usize, from: usize, length: usize) -> io::Result<(Range<usize>, usize)> {
        let t = self.sound.get(track).ok_or_else(bad)?;
        let from = from + t.skip as usize;
        // Each packet needs the one before it.
        let first = (from / FRAME).saturating_sub(2).min(t.packets.len());
        let last = ((from + length).div_ceil(FRAME) + 1).min(t.packets.len());
        Ok((first..last.max(first), from - first * FRAME))
    }

    /// Some seconds of a sound track as a bare AAC file, and how many samples
    /// to skip.
    pub fn aac(&mut self, track: usize, from: f64, length: f64) -> io::Result<(u32, Vec<u8>)> {
        let samples = |s: f64| (s.clamp(0.0, 1e6) * 48_000.0).round() as usize;
        let (range, skip) = self.range(track, samples(from), samples(length))?;
        let mut out = Vec::new();
        for (at, size) in self.sound[track].packets[range].to_vec() {
            let n = size + 7;
            if n >= 1 << 13 {
                return Err(bad());
            }
            // AAC-LC, 48 kHz, stereo.
            out.extend([0xff, 0xf1, 0x4c, 0x80 | (n >> 11) as u8, (n >> 3) as u8, (n << 5) as u8 | 0x1f, 0xfc]);
            self.read(at, size, &mut out)?;
        }
        Ok((skip as u32, out))
    }

    /// Small exports have one track with everything, which counts as the game.
    pub fn track(&self, name: &str) -> Option<usize> {
        let alone = self.sound.len() == 1 && name == NAMES[1];
        self.sound.iter().position(|t| t.name == name).or(alone.then_some(0))
    }

    pub fn packet(&mut self, track: usize, packet: usize) -> io::Result<Vec<u8>> {
        let &(at, size) = self.sound.get(track).and_then(|t| t.packets.get(packet)).ok_or_else(bad)?;
        let mut out = Vec::new();
        self.read(at, size, &mut out)?;
        Ok(out)
    }

    fn read(&mut self, at: u64, size: u32, out: &mut Vec<u8>) -> io::Result<()> {
        self.file.seek(SeekFrom::Start(at))?;
        let got = (&mut self.file).take(size as u64).read_to_end(out)?;
        if got == size as usize {
            Ok(())
        } else {
            Err(bad())
        }
    }
}

fn packets(b: &[u8]) -> io::Result<Vec<(u64, u32)>> {
    let sizes = find(b, &[b"stsz"])?;
    let groups = find(b, &[b"stsc"])?;
    let chunks: Vec<u64> = match find(b, &[b"stco"]) {
        Ok(c) => c.get(8..).ok_or_else(bad)?.chunks_exact(4).map(|c| u32::from_be_bytes(c.try_into().unwrap()) as u64).collect(),
        _ => find(b, &[b"co64"])?.get(8..).ok_or_else(bad)?.chunks_exact(8).map(|c| u64::from_be_bytes(c.try_into().unwrap())).collect(),
    };
    let mut out = Vec::new();
    let mut n = 0;
    let mut group = 0;
    for (i, &start) in chunks.iter().enumerate() {
        let next = 8 + (group + 1) * 12;
        if next < groups.len() && int(groups, next)? as usize == i + 1 {
            group += 1;
        }
        let mut at = start;
        for _ in 0..int(groups, 8 + group * 12 + 4)? {
            let size = int(sizes, 12 + n * 4)?;
            out.push((at, size));
            at += size as u64;
            n += 1;
        }
    }
    Ok(out)
}
