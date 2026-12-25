//! Writes an MP4 with one video track and any number of sound tracks. The
//! index goes first, so a clip starts playing before it is fully read.

use crate::aac;
use crate::encoder::{Codec, Format, Unit};
use crate::sound::{Packet, NAMES};
use crate::{Time, SECOND};
use std::io::{self, Seek, SeekFrom, Write};

/// Ticks per second of the video track.
const CLOCK: i64 = 90_000;
/// Of the file as a whole.
const MOVIE: i64 = 1000;

/// The pieces between start codes.
pub fn pieces(data: &[u8]) -> impl Iterator<Item = &[u8]> {
    let next = move |from: usize| (from..data.len().saturating_sub(2)).find(|&i| data[i..i + 3] == [0, 0, 1]);
    let mut start = next(0).map(|i| i + 3);
    std::iter::from_fn(move || {
        let at = start?;
        let end = next(at);
        start = end.map(|i| i + 3);
        let mut piece = &data[at..end.unwrap_or(data.len())];
        // A longer start code leaves a zero behind, and pieces never end on one.
        while let [rest @ .., 0] = piece {
            piece = rest;
        }
        Some(piece)
    })
    .filter(|p| !p.is_empty())
}

#[derive(PartialEq)]
enum Piece {
    Vps,
    Sps,
    Pps,
    Delimiter,
    Other,
}

fn kind(codec: Codec, piece: &[u8]) -> Piece {
    match codec {
        Codec::H264 => match piece[0] & 31 {
            7 => Piece::Sps,
            8 => Piece::Pps,
            9 => Piece::Delimiter,
            _ => Piece::Other,
        },
        Codec::Hevc => match piece[0] >> 1 & 63 {
            32 => Piece::Vps,
            33 => Piece::Sps,
            34 => Piece::Pps,
            35 => Piece::Delimiter,
            _ => Piece::Other,
        },
    }
}

/// Does a decoder have all it needs to start here?
pub fn has_header(codec: Codec, data: &[u8]) -> bool {
    pieces(data).take(8).any(|p| kind(codec, p) == Piece::Sps)
}

/// The same picture with lengths instead of start codes, and without what
/// the index already holds.
pub fn packed(codec: Codec, data: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(data.len() + 16);
    for p in pieces(data).filter(|p| kind(codec, p) == Piece::Other) {
        out.extend((p.len() as u32).to_be_bytes());
        out.extend(p);
    }
    out
}

/// Marks our own block, with the seconds of all kills as JSON.
pub const KILLS: [u8; 16] = *b"bareline-kills-1";

struct Out(Vec<u8>);

impl Out {
    fn u8(&mut self, v: u8) -> &mut Self {
        self.0.push(v);
        self
    }
    fn u16(&mut self, v: u16) -> &mut Self {
        self.bytes(&v.to_be_bytes())
    }
    fn u32(&mut self, v: u32) -> &mut Self {
        self.bytes(&v.to_be_bytes())
    }
    fn bytes(&mut self, v: &[u8]) -> &mut Self {
        self.0.extend_from_slice(v);
        self
    }
    fn zeros(&mut self, n: usize) -> &mut Self {
        self.0.resize(self.0.len() + n, 0);
        self
    }
    fn block(&mut self, name: &[u8; 4], fill: impl FnOnce(&mut Self)) -> &mut Self {
        let at = self.0.len();
        self.u32(0).bytes(name);
        fill(self);
        let len = (self.0.len() - at) as u32;
        self.0[at..at + 4].copy_from_slice(&len.to_be_bytes());
        self
    }
    /// A block that starts with a version and flags.
    fn full(&mut self, name: &[u8; 4], version: u8, flags: u32, fill: impl FnOnce(&mut Self)) -> &mut Self {
        self.block(name, |o| {
            o.u32((version as u32) << 24 | flags);
            fill(o);
        })
    }
    fn matrix(&mut self) -> &mut Self {
        for v in [0x10000, 0, 0, 0, 0x10000, 0, 0, 0, 0x4000_0000] {
            self.u32(v);
        }
        self
    }
}

fn avc_config(o: &mut Out, sps: &[u8], pps: &[u8]) {
    o.block(b"avcC", |o| {
        o.u8(1).bytes(&sps[1..4]).u8(0xff);
        o.u8(0xe1).u16(sps.len() as u16).bytes(sps);
        o.u8(1).u16(pps.len() as u16).bytes(pps);
        if matches!(sps[1], 100 | 110 | 122 | 144) {
            // 4:2:0, 8 bits.
            o.bytes(&[0xfd, 0xf8, 0xf8, 0]);
        }
    });
}

fn hevc_config(o: &mut Out, vps: &[u8], sps: &[u8], pps: &[u8]) {
    // Undo the escaping, to read the profile.
    let mut plain = Vec::new();
    for &b in sps.iter().take(40) {
        if !(b == 3 && plain.ends_with(&[0, 0])) {
            plain.push(b);
        }
    }
    o.block(b"hvcC", |o| {
        o.u8(1).bytes(&plain[3..15]);
        o.u16(0xf000).u8(0xfc).u8(0xfd).u8(0xf8).u8(0xf8).u16(0);
        // One temporal layer, lengths of four bytes.
        o.u8(0x0f).u8(3);
        for (t, p) in [(32, vps), (33, sps), (34, pps)] {
            o.u8(0x80 | t).u16(1).u16(p.len() as u16).bytes(p);
        }
    });
}

fn descriptor(o: &mut Out, tag: u8, body: &[u8]) {
    o.u8(tag).u8(body.len() as u8).bytes(body);
}

fn aac_config(o: &mut Out) {
    let mut c = Out(Vec::new());
    c.bytes(&[0x40, 0x15, 0, 0, 0]).u32(aac::BITRATE).u32(aac::BITRATE);
    descriptor(&mut c, 5, &aac::CONFIG);
    let mut es = Out(Vec::new());
    es.u16(0).u8(0);
    descriptor(&mut es, 4, &c.0);
    descriptor(&mut es, 6, &[2]);
    o.full(b"esds", 0, 0, |o| descriptor(o, 3, &es.0));
}

#[derive(Clone)]
struct Track {
    name: &'static str,
    clock: i64,
    video: bool,
    /// Which track players pick by themselves.
    first: bool,
    /// How far into the track the clip starts, in its own ticks.
    skip: i64,
    sizes: Vec<u32>,
    durations: Vec<u32>,
    /// Numbers of the full pictures, from 1.
    keys: Vec<u32>,
    /// Samples and position of each chunk.
    chunks: Vec<(u32, u64)>,
}

/// Runs of the same value.
fn runs(v: &[u32]) -> Vec<(u32, u32)> {
    let mut out: Vec<(u32, u32)> = Vec::new();
    for &x in v {
        match out.last_mut() {
            Some((n, y)) if *y == x => *n += 1,
            _ => out.push((1, x)),
        }
    }
    out
}

fn index(tracks: &[Track], format: Format, sets: &[Vec<u8>; 3], length: i64, base: u64) -> Vec<u8> {
    let mut o = Out(Vec::new());
    let (w, h) = format.size;
    let big = tracks.iter().any(|t| t.chunks.iter().any(|c| c.1 > u32::MAX as u64 / 2));
    let movie_length = (length * MOVIE / SECOND) as u32;
    o.block(b"moov", |o| {
        o.full(b"mvhd", 0, 0, |o| {
            o.zeros(8).u32(MOVIE as u32).u32(movie_length);
            o.u32(0x10000).u16(0x100).zeros(10).matrix().zeros(24).u32(tracks.len() as u32 + 1);
        });
        for (i, t) in tracks.iter().enumerate() {
            let own: i64 = t.durations.iter().map(|&d| d as i64).sum();
            o.block(b"trak", |o| {
                o.full(b"tkhd", 0, if t.video || t.first { 7 } else { 6 }, |o| {
                    o.zeros(8).u32(i as u32 + 1).zeros(4).u32(movie_length).zeros(8);
                    o.u16(0).u16(if t.video { 0 } else { 1 }).u16(if t.video { 0 } else { 0x100 }).u16(0).matrix();
                    let (w, h) = if t.video { (w, h) } else { (0, 0) };
                    o.u32(w << 16).u32(h << 16);
                });
                o.block(b"edts", |o| {
                    o.full(b"elst", 0, 0, |o| {
                        o.u32(1).u32(movie_length).u32(t.skip as u32).u32(0x10000);
                    });
                });
                o.block(b"mdia", |o| {
                    o.full(b"mdhd", 0, 0, |o| {
                        o.zeros(8).u32(t.clock as u32).u32(own as u32).u16(0x55c4).u16(0);
                    });
                    o.full(b"hdlr", 0, 0, |o| {
                        o.u32(0).bytes(if t.video { b"vide" } else { b"soun" }).zeros(12).bytes(t.name.as_bytes()).u8(0);
                    });
                    o.block(b"minf", |o| {
                        if t.video {
                            o.full(b"vmhd", 0, 1, |o| {
                                o.zeros(8);
                            });
                        } else {
                            o.full(b"smhd", 0, 0, |o| {
                                o.zeros(4);
                            });
                        }
                        o.block(b"dinf", |o| {
                            o.full(b"dref", 0, 0, |o| {
                                o.u32(1).full(b"url ", 0, 1, |_| {});
                            });
                        });
                        o.block(b"stbl", |o| tables(o, t, format, sets, base, big));
                    });
                });
            });
        }
    });
    o.0
}

fn tables(o: &mut Out, t: &Track, format: Format, sets: &[Vec<u8>; 3], base: u64, big: bool) {
    o.full(b"stsd", 0, 0, |o| {
        o.u32(1);
        if t.video {
            let name = if format.codec == Codec::H264 { b"avc1" } else { b"hvc1" };
            o.block(name, |o| {
                o.zeros(6).u16(1).zeros(16).u16(format.size.0 as u16).u16(format.size.1 as u16);
                o.u32(0x48_0000).u32(0x48_0000).u32(0).u16(1).zeros(32).u16(24).u16(0xffff);
                match format.codec {
                    Codec::H264 => avc_config(o, &sets[1], &sets[2]),
                    Codec::Hevc => hevc_config(o, &sets[0], &sets[1], &sets[2]),
                }
                // BT.709, not full range.
                o.block(b"colr", |o| {
                    o.bytes(b"nclx").u16(1).u16(1).u16(1).u8(0);
                });
            });
        } else {
            o.block(b"mp4a", |o| {
                o.zeros(6).u16(1).zeros(8).u16(2).u16(16).zeros(4).u32(48_000 << 16);
                aac_config(o);
            });
        }
    });
    o.full(b"stts", 0, 0, |o| {
        let r = runs(&t.durations);
        o.u32(r.len() as u32);
        for (n, d) in r {
            o.u32(n).u32(d);
        }
    });
    if t.video {
        o.full(b"stss", 0, 0, |o| {
            o.u32(t.keys.len() as u32);
            for &k in &t.keys {
                o.u32(k);
            }
        });
    }
    o.full(b"stsc", 0, 0, |o| {
        let mut starts: Vec<(u32, u32)> = Vec::new();
        for (i, c) in t.chunks.iter().enumerate() {
            if starts.last().is_none_or(|s| s.1 != c.0) {
                starts.push((i as u32 + 1, c.0));
            }
        }
        o.u32(starts.len() as u32);
        for (chunk, n) in starts {
            o.u32(chunk).u32(n).u32(1);
        }
    });
    o.full(b"stsz", 0, 0, |o| {
        o.u32(0).u32(t.sizes.len() as u32);
        for &s in &t.sizes {
            o.u32(s);
        }
    });
    o.full(if big { b"co64" } else { b"stco" }, 0, 0, |o| {
        o.u32(t.chunks.len() as u32);
        for c in &t.chunks {
            if big {
                o.bytes(&(base + c.1).to_be_bytes());
            } else {
                o.u32((base + c.1) as u32);
            }
        }
    });
}

/// What a decoder needs, from the first picture.
pub fn settings(codec: Codec, data: &[u8]) -> io::Result<[Vec<u8>; 3]> {
    let mut sets: [Vec<u8>; 3] = Default::default();
    for p in pieces(data) {
        let i = match kind(codec, p) {
            Piece::Vps => 0,
            Piece::Sps => 1,
            Piece::Pps => 2,
            _ => continue,
        };
        if sets[i].is_empty() {
            sets[i] = p.to_vec();
        }
    }
    let shortest = if codec == Codec::H264 { 4 } else { 15 };
    if sets[1].len() < shortest || sets[2].is_empty() || (codec == Codec::Hevc && sets[0].is_empty()) {
        return Err(io::Error::other("the encoder left out its settings"));
    }
    Ok(sets)
}

fn brand(head: &mut Out) {
    head.block(b"ftyp", |o| {
        o.bytes(b"isom").u32(0x200).bytes(b"isomiso2mp41");
    });
}

fn mark(head: &mut Out, kills: &[f64]) -> io::Result<()> {
    if !kills.is_empty() {
        // Players skip blocks like this one.
        let json = serde_json::to_vec(kills)?;
        head.block(b"uuid", |o| {
            o.bytes(&KILLS).bytes(&json);
        });
    }
    Ok(())
}

/// Begins a file whose index comes last, and says where the first sample goes.
pub fn open(to: &mut impl Write) -> io::Result<u64> {
    let mut head = Out(Vec::new());
    brand(&mut head);
    head.u32(1).bytes(b"mdat").zeros(8);
    to.write_all(&head.0)?;
    Ok(head.0.len() as u64)
}

/// Fills in what `open` could not know. Samples end at `end`.
pub fn close(to: &mut (impl Write + Seek), end: u64) -> io::Result<()> {
    let mut head = Out(Vec::new());
    brand(&mut head);
    let start = head.0.len() as u64;
    to.seek(SeekFrom::Start(start + 8))?;
    to.write_all(&(end - start).to_be_bytes())
}

/// Time, whether it is a full picture, and size.
pub type Entry = (Time, bool, u32);

/// Where everything is in a file that is still being written.
pub struct Layout {
    pub format: Format,
    pub start: Time,
    sets: [Vec<u8>; 3],
    end: Time,
    /// Start of the first sample of each track.
    firsts: Vec<Option<Time>>,
    times: Vec<Time>,
    tracks: Vec<Track>,
}

impl Layout {
    pub fn new(format: Format, sets: [Vec<u8>; 3], start: Time) -> Self {
        let track = |i: usize| Track {
            name: if i == 0 { "Video" } else { NAMES[i - 1] },
            clock: if i == 0 { CLOCK } else { 48_000 },
            video: i == 0,
            first: i < 2,
            skip: 0,
            sizes: Vec::new(),
            durations: Vec::new(),
            keys: Vec::new(),
            chunks: Vec::new(),
        };
        let tracks: Vec<_> = (0..=NAMES.len()).map(track).collect();
        Self { format, start, sets, end: start, firsts: vec![None; tracks.len()], times: Vec::new(), tracks }
    }

    /// Samples in a row at this position. Track 0 is the video.
    pub fn add(&mut self, track: usize, at: u64, samples: &[Entry]) {
        let t = &mut self.tracks[track];
        self.firsts[track] = self.firsts[track].or(samples.first().map(|s| s.0));
        t.chunks.push((samples.len() as u32, at));
        for &(time, key, size) in samples {
            t.sizes.push(size);
            if t.video {
                self.times.push(time);
                self.end = time + SECOND / self.format.fps as i64;
                if key {
                    t.keys.push(t.sizes.len() as u32);
                }
            } else {
                t.durations.push(aac::FRAME as u32);
            }
        }
    }

    /// What goes after the samples.
    pub fn tail(&self, kills: &[Time]) -> Vec<u8> {
        let tick = |at: Time| ((at - self.start) as i128 * CLOCK as i128 / SECOND as i128) as i64;
        let mut tracks = Vec::new();
        for (t, first) in self.tracks.iter().zip(&self.firsts) {
            // Sound that began after the picture would be out of step.
            let Some(first) = first.filter(|f| *f <= self.start) else { continue };
            let mut t = t.clone();
            if t.video {
                let ends = self.times[1..].iter().chain([&self.end]);
                t.durations = self.times.iter().zip(ends).map(|(a, b)| (tick(*b) - tick(*a)) as u32).collect();
            } else {
                t.skip = (self.start - first) * t.clock / SECOND;
            }
            tracks.push(t);
        }
        let seconds: Vec<f64> =
            kills.iter().filter(|k| (self.start..self.end).contains(*k)).map(|k| (k - self.start) as f64 / SECOND as f64).collect();
        let mut out = Out(Vec::new());
        let _ = mark(&mut out, &seconds);
        out.0.extend(index(&tracks, self.format, &self.sets, self.end - self.start, 0));
        out.0
    }
}

/// `video` starts with a full picture. Sound starts and ends with the video.
pub fn write(to: &mut impl Write, format: Format, video: &[Unit], sound: &[(&'static str, Vec<Packet>)], kills: &[f64]) -> io::Result<()> {
    let bad = |why: &str| io::Error::other(why.to_owned());
    let (Some(first), Some(last)) = (video.first(), video.last()) else {
        return Err(bad("nothing recorded yet"));
    };
    let start = first.at;
    let frame = SECOND / format.fps as i64;
    let end = last.at + frame;

    let sets = settings(format.codec, &first.data)?;

    let tick = |at: Time| ((at - start) as i128 * CLOCK as i128 / SECOND as i128) as i64;
    let mut tracks = vec![Track {
        name: "Video",
        clock: CLOCK,
        video: true,
        first: true,
        skip: 0,
        sizes: Vec::new(),
        durations: (0..video.len()).map(|i| (tick(video.get(i + 1).map_or(end, |u| u.at)) - tick(video[i].at)) as u32).collect(),
        keys: video.iter().enumerate().filter(|(_, u)| u.key).map(|(i, _)| i as u32 + 1).collect(),
        chunks: Vec::new(),
    }];
    let packet = aac::FRAME as i64 * SECOND / 48_000;
    let mut kept: Vec<&[Packet]> = Vec::new();
    for (name, all) in sound {
        // One packet early, because each needs the one before to decode.
        let from = all.partition_point(|p| p.at + packet <= start).saturating_sub(1);
        let to = all.partition_point(|p| p.at < end);
        let Some(p) = all.get(from..to).filter(|p| !p.is_empty()) else {
            continue;
        };
        if p[0].at > start {
            // Sound began after the picture, which happens once per game.
            // Leave the track out rather than have it out of step.
            continue;
        }
        tracks.push(Track {
            name,
            clock: 48_000,
            video: false,
            first: kept.is_empty(),
            skip: (start - p[0].at) * 48_000 / SECOND,
            sizes: p.iter().map(|p| p.data.len() as u32).collect(),
            durations: vec![aac::FRAME as u32; p.len()],
            keys: Vec::new(),
            chunks: Vec::new(),
        });
        kept.push(p);
    }

    // Half a second of each at a time, so players don't have to jump around.
    let frames: Vec<Vec<u8>> = video.iter().map(|u| packed(format.codec, &u.data)).collect();
    tracks[0].sizes = frames.iter().map(|f| f.len() as u32).collect();
    let mut order: Vec<&[u8]> = Vec::new();
    let mut at = 0u64;
    let mut done = vec![0; tracks.len()];
    let mut until = start;
    while until < end {
        until += SECOND / 2;
        let last = until >= end;
        for t in 0..tracks.len() {
            let from = done[t];
            let to = match t {
                0 if last => video.len(),
                0 => video.partition_point(|u| u.at < until),
                _ if last => kept[t - 1].len(),
                _ => kept[t - 1].partition_point(|p| p.at < until),
            };
            if to == from {
                continue;
            }
            tracks[t].chunks.push(((to - from) as u32, at));
            for i in from..to {
                let data: &[u8] = if t == 0 { &frames[i] } else { &kept[t - 1][i].data };
                at += data.len() as u64;
                order.push(data);
            }
            done[t] = to;
        }
    }

    let mut head = Out(Vec::new());
    brand(&mut head);
    mark(&mut head, kills)?;
    let size = index(&tracks, format, &sets, end - start, 0).len();
    let base = (head.0.len() + size + 16) as u64;
    to.write_all(&head.0)?;
    to.write_all(&index(&tracks, format, &sets, end - start, base))?;
    to.write_all(&1u32.to_be_bytes())?;
    to.write_all(b"mdat")?;
    to.write_all(&(at + 16).to_be_bytes())?;
    for data in order {
        to.write_all(data)?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn splits_at_every_kind_of_start_code() {
        let data = [0, 0, 0, 1, 0x67, 1, 2, 0, 0, 1, 0x68, 9, 0, 0, 0, 1, 0x65, 7];
        let all: Vec<&[u8]> = pieces(&data).collect();
        assert_eq!(all, [&[0x67, 1, 2][..], &[0x68, 9], &[0x65, 7]]);
        assert_eq!(packed(Codec::H264, &data), [0, 0, 0, 2, 0x65, 7]);
        assert!(has_header(Codec::H264, &data) && !has_header(Codec::H264, &data[12..]));
        assert_eq!(pieces(&[0, 0]).count(), 0);
    }

    #[test]
    fn index_points_at_the_right_bytes() {
        let f = Format { codec: Codec::H264, size: (64, 64), fps: 60, rate: 1 };
        let key = [0, 0, 0, 1, 0x67, 100, 0, 40, 1, 0, 0, 1, 0x68, 9, 0, 0, 1, 0x65, 0xaa];
        let video: Vec<Unit> = (0..90i64)
            .map(|i| Unit {
                at: 50_000_000 + i * SECOND / 60,
                key: i % 60 == 0,
                data: if i % 60 == 0 { key[..].into() } else { [0, 0, 1, 0x41, i as u8][..].into() },
            })
            .collect();
        let packets: Vec<Packet> = (0..200i64).map(|i| Packet { at: 49_000_000 + i * 213_333, data: [0xbb, i as u8][..].into() }).collect();
        let mut out = Vec::new();
        write(&mut out, f, &video, &[("All", packets)], &[]).unwrap();
        let find = |from: usize, name: &[u8]| from + out[from..].windows(4).position(|w| w == name).unwrap();
        let int = |at: usize| u32::from_be_bytes(out[at..at + 4].try_into().unwrap()) as usize;
        let video_at = find(0, b"stco");
        assert_eq!(out[int(video_at + 12)..][..6], [0, 0, 0, 2, 0x65, 0xaa]);
        let sound_at = find(video_at + 4, b"stco");
        // 100 ms is 4.7 packets, and one more to warm up.
        assert_eq!(out[int(sound_at + 12)..][..2], [0xbb, 3]);
        assert_eq!(int(find(find(0, b"edts") + 200, b"elst") + 16), 4800 - 3 * 1024);
    }

    #[test]
    fn reads_back_its_own_sound() {
        let f = Format { codec: Codec::H264, size: (64, 64), fps: 60, rate: 1 };
        let key = [0, 0, 0, 1, 0x67, 100, 0, 40, 1, 0, 0, 1, 0x68, 9, 0, 0, 1, 0x65, 0xaa];
        let video: Vec<Unit> = (0..200i64).map(|i| Unit { at: 50_000_000 + i * SECOND / 60, key: true, data: key[..].into() }).collect();
        let packets = |b: u8| -> Vec<Packet> {
            (0..400i64).map(|i| Packet { at: 49_000_000 + i * 213_333, data: vec![b; 1 + i as usize % 9].into() }).collect()
        };
        let path = std::env::temp_dir().join(format!("bareline-reader-{}.mp4", std::process::id()));
        let mut file = std::fs::File::create(&path).unwrap();
        write(&mut file, f, &video, &[("All", packets(1)), ("Mic", packets(2))], &[0.5, 2.25]).unwrap();
        drop(file);
        let mut m = crate::reader::Movie::open(&path).unwrap();
        assert!((m.seconds - 200.0 / 60.0).abs() < 0.002);
        assert_eq!((m.codec, m.size, m.fps), (Codec::H264, (64, 64), 60));
        assert_eq!(m.kills, [0.5, 2.25]);
        assert_eq!((m.sound.len(), &*m.sound[1].name, m.sound[1].skip), (2, "Mic", 4800 - 3 * 1024));
        let aac = m.aac(1, 0.0, 99.0).unwrap().1;
        // Packets 3 to 203 or so, each behind seven bytes, all of this track.
        let mut at = 0;
        for i in 0..m.sound[1].packets.len() {
            let len = (aac[at + 3] as usize & 3) << 11 | (aac[at + 4] as usize) << 3 | aac[at + 5] as usize >> 5;
            assert_eq!(len, 7 + 1 + (i + 3) % 9);
            assert!(aac[at + 7..at + len].iter().all(|b| *b == 2));
            at += len;
        }
        assert_eq!(at, aac.len());
        drop(m);
        std::fs::remove_file(path).unwrap();
    }
}
