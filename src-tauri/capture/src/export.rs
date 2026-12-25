//! Makes a new clip out of parts of another, with its tracks at other
//! volumes.

use crate::aac::{self, BITRATE, FRAME};
use crate::encoder::{Codec, Encoder, Format, Mf, Unit, Use};
use crate::gpu::{Gpu, Scaler, IN_FLIGHT, VIDEO as COLORS};
use crate::reader::Movie;
use crate::replay::{bitrate, video_size, Clip, MOST};
use crate::sound::{Packet, Tracks, NAMES, TRACKS};
use crate::tape::{Tape, INDEX};
use crate::{Time, SECOND};
use bareline_audio::settings::CHANNELS;
use bareline_audio::tap::Moment;
use bareline_audio::win::init_thread;
use std::mem::ManuallyDrop;
use std::path::Path;
use std::sync::mpsc;
use std::thread;
use windows::Win32::Graphics::Direct3D11::*;
use windows::Win32::Graphics::Dxgi::Common::*;
use windows::Win32::Media::MediaFoundation::*;
use windows::Win32::System::Com::StructuredStorage::PROPVARIANT;
use windows::Win32::System::Com::{CoCreateInstance, CLSCTX_INPROC_SERVER};
use windows_core::{Error, Interface, Result, GUID, HSTRING};

/// Anything longer goes to disk bit by bit, because it wouldn't fit in memory.
const LONG: Time = 300 * SECOND;
/// How much of it is in memory at a time.
const STRETCH: Time = 60 * SECOND;

/// Everything is moved this far from zero, so sound can start a little early.
const LEAD: Time = SECOND;
const RATE: i64 = 48_000;

/// Sorted, with parts that touch or overlap made one, and nothing outside the
/// clip.
fn tidy(parts: &[(f64, f64)], length: f64) -> Vec<(Time, Time)> {
    let time = |s: f64| (s.clamp(0.0, length) * SECOND as f64).round() as Time;
    let mut all: Vec<_> = parts.iter().map(|&(a, b)| (time(a), time(b))).filter(|(a, b)| b > a).collect();
    all.sort_unstable();
    let mut out: Vec<(Time, Time)> = Vec::new();
    for (a, b) in all {
        match out.last_mut() {
            Some(last) if a <= last.1 + SECOND / 1000 => last.1 = last.1.max(b),
            _ => out.push((a, b)),
        }
    }
    out
}

fn failed(why: impl ToString) -> Error {
    Error::new(windows::Win32::Foundation::E_FAIL, why.to_string())
}

/// `parts` are in seconds. `volumes` are game, chat, media and mic, where 1 is
/// as it was. The file gets no larger than `limit` bytes. `progress` goes from 0 to 1.
pub fn export(
    from: &Path,
    to: &Path,
    parts: &[(f64, f64)],
    volumes: [f32; CHANNELS],
    limit: Option<u64>,
    mut progress: impl FnMut(f64),
) -> Result<()> {
    let mut movie = Movie::open(from).map_err(failed)?;
    let parts = tidy(parts, movie.seconds);
    if parts.is_empty() {
        return Err(failed("Nothing to export"));
    }
    let kills = moved(&movie.kills, &parts);
    let source = Source { path: from, size: movie.size, fps: movie.fps };
    let Some(limit) = limit else {
        // No worse than it was recorded.
        let rate = bitrate(movie.codec, movie.size, movie.fps).max(movie.rate).min(MOST);
        let format = Format { codec: movie.codec, size: movie.size, fps: movie.fps, rate };
        if parts.iter().map(|p| p.1 - p.0).sum::<Time>() > LONG {
            let done = long(&mut movie, &source, format, &parts, volumes, &kills, to, &mut progress);
            if done.is_err() {
                let _ = std::fs::remove_file(to.with_extension("part"));
                let _ = std::fs::remove_file(to.with_extension(INDEX));
            }
            return done;
        }
        let (video, sound) = both(&mut movie, &source, format, false, &parts, volumes, (TRACKS, BITRATE), &mut progress)?;
        return Clip::new(format, video, sound, kills).save(to).map_err(failed);
    };
    let seconds = parts.iter().map(|p| p.1 - p.0).sum::<Time>() as f64 / SECOND as f64;
    // H.264 needs about half as much again as HEVC.
    let enough = if movie.codec == Codec::Hevc { movie.rate / 2 * 3 } else { movie.rate }.min(MOST);
    let (mut format, sound_rate) = squeeze(movie.size, movie.fps, seconds, limit, enough).ok_or_else(|| failed("Too long for this size"))?;
    // Other people only hear the first track anyway.
    let (mut video, sound) = both(&mut movie, &source, format, true, &parts, volumes, (1, sound_rate), &mut progress)?;
    for _ in 0..4 {
        let clip = Clip::new(format, video, sound.clone(), kills.clone());
        let bytes = clip.bytes().map_err(failed)?;
        if bytes <= limit {
            return clip.save(to).map_err(failed);
        }
        // Rare, since the rate gets corrected along the way.
        format.rate = (format.rate as f64 * limit as f64 / bytes as f64 * 0.96) as u32;
        video = self::video(&source, format, true, &parts, &mut |_| ())?;
    }
    Err(failed("Could not get the clip this small"))
}

#[expect(clippy::too_many_arguments)]
fn long(
    movie: &mut Movie,
    source: &Source,
    format: Format,
    parts: &[(Time, Time)],
    volumes: [f32; CHANNELS],
    kills: &[f64],
    to: &Path,
    progress: &mut impl FnMut(f64),
) -> Result<()> {
    let total: Time = parts.iter().map(|p| p.1 - p.0).sum();
    let stretches = share(parts, total / STRETCH);
    thread::scope(|s| {
        // Stays one stretch ahead of the picture.
        let (tx, rx) = mpsc::sync_channel(1);
        let sound = s.spawn({
            let stretches = &stretches;
            move || -> Result<()> {
                init_thread();
                let mut mix = Mix::new(TRACKS, BITRATE, volumes)?;
                for (i, pieces) in stretches.iter().enumerate() {
                    for p in pieces {
                        let whole = parts.iter().find(|w| w.0 <= p.start && p.end <= w.1).expect("cut from one");
                        mix.add(movie, (p.start, p.end), *whole)?;
                    }
                    if i == stretches.len() - 1 {
                        mix.finish()?;
                    }
                    if tx.send(mix.take()).is_err() {
                        break;
                    }
                }
                Ok(())
            }
        });
        let mut tape: Option<Tape> = None;
        for pieces in &stretches {
            let base = pieces[0].to;
            let own: Vec<_> = pieces.iter().map(|p| (p.start, p.end)).collect();
            let length = own.iter().map(|p| p.1 - p.0).sum::<Time>() as f64;
            let video = video(source, format, false, &own, &mut |p| progress((base as f64 + p * length) / total as f64))?;
            let Ok(sound) = rx.recv() else { break };
            let mut sound = sound.map(|t| t.into_iter().peekable());
            for mut unit in video {
                unit.at += base;
                let at = unit.at;
                let tape = match &mut tape {
                    Some(t) => {
                        t.video(unit).map_err(failed)?;
                        t
                    }
                    None => tape.insert(Tape::new(to.to_owned(), format, unit).map_err(failed)?),
                };
                for (from, to) in sound.iter_mut().zip(&mut tape.sound) {
                    to.extend(std::iter::from_fn(|| from.next_if(|p| p.at <= at)));
                }
            }
            if let Some(tape) = &mut tape {
                for (from, to) in sound.into_iter().zip(&mut tape.sound) {
                    to.extend(from);
                }
            }
        }
        // Lets the sound go if we stopped early.
        drop(rx);
        sound.join().map_err(|_| failed("The sound failed"))??;
        let kills: Vec<Time> = kills.iter().map(|k| LEAD + (k * SECOND as f64) as Time).collect();
        tape.ok_or_else(|| failed("Nothing to export"))?.finish(&kills).map_err(failed)?;
        Ok(())
    })
}

/// Picture and sound at the same time.
#[expect(clippy::too_many_arguments)]
fn both(
    movie: &mut Movie,
    source: &Source,
    format: Format,
    small: bool,
    parts: &[(Time, Time)],
    volumes: [f32; CHANNELS],
    (tracks, rate): (usize, u32),
    progress: &mut impl FnMut(f64),
) -> Result<(Vec<Unit>, Vec<(&'static str, Vec<Packet>)>)> {
    thread::scope(|s| {
        let sound = s.spawn(|| {
            init_thread();
            sound(movie, parts, volumes, tracks, rate)
        });
        let video = video(source, format, small, parts, progress)?;
        Ok((video, sound.join().map_err(|_| failed("The sound failed"))??))
    })
}

/// The picture that looks best in this many bytes, and the rate for the sound.
/// None if it would be too bad to watch. More than `enough` would be a waste.
fn squeeze(size: (u32, u32), fps: u32, seconds: f64, limit: u64, enough: u32) -> Option<(Format, u32)> {
    let all = limit as f64 * 8.0 / seconds * 0.985;
    let sound = [192_000, 160_000, 128_000].into_iter().find(|r| *r as f64 <= all / 10.0).unwrap_or(96_000);
    let rate = all - sound as f64;
    if rate < 150_000.0 {
        return None;
    }
    let slow = fps.min(30);
    let tries = [(size.1, fps), (1080, fps), (720, fps), (720, slow), (540, slow), (480, slow), (360, slow)];
    let shapes = tries.map(|(h, fps)| (video_size(size, Some(h)), fps));
    let fits = |&((w, h), fps): &((u32, u32), u32)| rate / (w as f64 * h as f64 * fps as f64) >= 0.045;
    let (size, fps) = shapes.into_iter().find(fits).unwrap_or(shapes[shapes.len() - 1]);
    // H.264, because that plays everywhere.
    let rate = (rate as u32).min(bitrate(Codec::H264, size, fps).max(enough));
    Some((Format { codec: Codec::H264, size, fps, rate }, sound))
}

struct Source<'a> {
    path: &'a Path,
    size: (u32, u32),
    fps: u32,
}

/// Where the kills end up once everything else is cut out.
fn moved(kills: &[f64], parts: &[(Time, Time)]) -> Vec<f64> {
    let mut out = Vec::new();
    let mut base = 0;
    for &(start, end) in parts {
        let inside = kills.iter().map(|k| (k * SECOND as f64) as Time).filter(|k| (start..end).contains(k));
        out.extend(inside.map(|k| (base + k - start) as f64 / SECOND as f64));
        base += end - start;
    }
    out
}

/// Encoders take one picture at a time and mostly wait, so a few side by side
/// are much faster.
const TOGETHER: i64 = 3;

/// Part of the clip, and where it goes in the new one.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Piece {
    start: Time,
    end: Time,
    to: Time,
}

/// Splits the work evenly, at whole seconds.
fn share(parts: &[(Time, Time)], among: i64) -> Vec<Vec<Piece>> {
    let total: Time = parts.iter().map(|p| p.1 - p.0).sum();
    let each = (total / among / SECOND).max(4) * SECOND;
    let mut out: Vec<Vec<Piece>> = Vec::new();
    let mut to = 0;
    for &(mut start, end) in parts {
        while start < end {
            let i = (to / each).min(among - 1);
            let room = if i == among - 1 { Time::MAX } else { (i + 1) * each - to };
            let stop = start + room.min(end - start);
            if out.len() as i64 <= i {
                out.push(Vec::new());
            }
            out[i as usize].push(Piece { start, end: stop, to });
            to += stop - start;
            start = stop;
        }
    }
    out
}

fn video(source: &Source, format: Format, small: bool, parts: &[(Time, Time)], progress: &mut impl FnMut(f64)) -> Result<Vec<Unit>> {
    let shares = share(parts, TOGETHER);
    let total = parts.iter().map(|p| p.1 - p.0).sum::<Time>() as f64;
    let mut done: Vec<Option<Vec<Unit>>> = thread::scope(|s| {
        let (tell, told) = mpsc::channel();
        let all: Vec<_> = shares
            .iter()
            .enumerate()
            .map(|(i, pieces)| {
                let tell = tell.clone();
                s.spawn(move || {
                    init_thread();
                    encode(source, format, small, pieces, |t| {
                        let _ = tell.send((i, t));
                    })
                })
            })
            .collect();
        drop(tell);
        let mut at = vec![0; shares.len()];
        for (i, t) in told {
            at[i] = t;
            progress((at.iter().sum::<Time>() as f64 / total).clamp(0.0, 1.0));
        }
        all.into_iter().map(|t| t.join().ok().and_then(Result::ok)).collect()
    });
    // Some graphics cards don't allow this many at once.
    for (pieces, done) in shares.iter().zip(&mut done).filter(|(_, d)| d.is_none()) {
        *done = Some(encode(source, format, small, pieces, |_| ())?);
    }
    let out: Vec<Unit> = done.into_iter().flatten().flatten().collect();
    if out.is_empty() {
        return Err(failed("No picture in this part of the clip"));
    }
    Ok(out)
}

fn encode(source: &Source, format: Format, small: bool, pieces: &[Piece], tell: impl Fn(Time)) -> Result<Vec<Unit>> {
    let gpu = Gpu::new(false)?;
    let reader = Pictures::open(&gpu, source.path)?;
    // Few bits need more care, and fewer full pictures.
    let mut encoder = Encoder::new(&gpu, format, if small { 4 } else { 1 }, Use { steer: small, fast: format.rate > 5_000_000 })?;
    let mut ring = Ring::new(&gpu, source.size)?;
    let mut scaler = (format.size != source.size).then(|| Scaler::new(&gpu, source.size, format.size, format.fps, COLORS)).transpose()?;
    let mut out: Vec<Unit> = Vec::new();
    let half = SECOND / source.fps as i64 / 2;
    let mut shown = -1;
    let (first, length) = (pieces[0].to, pieces.iter().map(|p| p.end - p.start).sum::<Time>());
    let mut steered = 0;
    for &Piece { start, end, to } in pieces {
        reader.seek(start)?;
        while let Some((at, picture)) = reader.next()? {
            // Whichever pictures are closest to the edges.
            if at < start - half {
                continue;
            }
            if at >= end - half {
                break;
            }
            let time = to + at - start;
            // Leaves some out if there should be fewer.
            let n = (time.max(0) + half / 2) * format.fps as i64 / SECOND;
            if format.fps < source.fps && n == shown {
                continue;
            }
            shown = n;
            encoder.wait(|u| out.push(u))?;
            let mut picture = ring.copy(&gpu, &picture)?;
            if let Some(s) = &mut scaler {
                picture = s.run(&picture)?;
            }
            encoder.put(&picture, LEAD + time)?;
            tell(time - first);
            // Encoders don't keep to their rate exactly, so correct it as we go.
            if small && time - first - steered >= SECOND / 2 {
                steered = time - first;
                let spent = out.iter().map(|u| u.data.len()).sum::<usize>() as f64 * 8.0;
                encoder.steer(correct(format.rate, spent, steered, length));
            }
        }
    }
    encoder.finish(|u| out.push(u))?;
    Ok(out)
}

/// The rate for the rest, after spending this many bits up to `at`.
fn correct(rate: u32, spent: f64, at: Time, length: Time) -> u32 {
    let seconds = |t: Time| t as f64 / SECOND as f64;
    let left = rate as f64 * seconds(length) - spent;
    // Spread over a few seconds at the end, or it would swing too much.
    (left / seconds(length - at).max(2.0)).clamp(rate as f64 * 0.4, rate as f64 * 1.4) as u32
}

/// Textures of our own, because the decoder wants its back soon.
struct Ring {
    size: (u32, u32),
    textures: Vec<ID3D11Texture2D>,
    next: usize,
}

impl Ring {
    fn new(gpu: &Gpu, size: (u32, u32)) -> Result<Self> {
        let desc = D3D11_TEXTURE2D_DESC {
            Width: size.0,
            Height: size.1,
            MipLevels: 1,
            ArraySize: 1,
            Format: DXGI_FORMAT_NV12,
            SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
            Usage: D3D11_USAGE_DEFAULT,
            BindFlags: (D3D11_BIND_RENDER_TARGET.0 | D3D11_BIND_VIDEO_ENCODER.0) as u32,
            ..Default::default()
        };
        let make = |_| unsafe {
            let mut t = None;
            gpu.device.CreateTexture2D(&desc, None, Some(&mut t))?;
            Ok(t.unwrap())
        };
        Ok(Self { size, textures: (0..IN_FLIGHT + 1).map(make).collect::<Result<_>>()?, next: 0 })
    }

    fn copy(&mut self, gpu: &Gpu, sample: &IMFSample) -> Result<ID3D11Texture2D> {
        self.next = (self.next + 1) % self.textures.len();
        let to = &self.textures[self.next];
        unsafe {
            let buffer: IMFDXGIBuffer = sample.GetBufferByIndex(0)?.cast()?;
            let mut from = std::ptr::null_mut();
            buffer.GetResource(&ID3D11Texture2D::IID, &mut from)?;
            let from = ID3D11Texture2D::from_raw(from);
            // Decoders round sizes up, so take only the part that counts.
            let part = D3D11_BOX { left: 0, top: 0, front: 0, right: self.size.0, bottom: self.size.1, back: 1 };
            gpu.context.CopySubresourceRegion(to, 0, 0, 0, 0, &from, buffer.GetSubresourceIndex()?, Some(&part));
        }
        Ok(to.clone())
    }
}

/// The decoded pictures of a file, on the graphics card.
struct Pictures {
    reader: IMFSourceReader,
    _manager: IMFDXGIDeviceManager,
    _mf: Mf,
}

const VIDEO: u32 = MF_SOURCE_READER_FIRST_VIDEO_STREAM.0 as u32;

impl Pictures {
    fn open(gpu: &Gpu, path: &Path) -> Result<Self> {
        unsafe {
            let mf = Mf::start()?;
            let (mut token, mut manager) = (0, None);
            MFCreateDXGIDeviceManager(&mut token, &mut manager)?;
            let manager = manager.unwrap();
            manager.ResetDevice(&gpu.device, token)?;
            let mut a = None;
            MFCreateAttributes(&mut a, 2)?;
            let a = a.unwrap();
            a.SetUnknown(&MF_SOURCE_READER_D3D_MANAGER, &manager)?;
            a.SetUINT32(&MF_READWRITE_ENABLE_HARDWARE_TRANSFORMS, 1)?;
            let reader = MFCreateSourceReaderFromURL(&HSTRING::from(path), &a)?;
            reader.SetStreamSelection(MF_SOURCE_READER_ALL_STREAMS.0 as u32, false)?;
            reader.SetStreamSelection(VIDEO, true)?;
            let kind = MFCreateMediaType()?;
            kind.SetGUID(&MF_MT_MAJOR_TYPE, &MFMediaType_Video)?;
            kind.SetGUID(&MF_MT_SUBTYPE, &MFVideoFormat_NV12)?;
            reader.SetCurrentMediaType(VIDEO, None, &kind)?;
            Ok(Self { reader, _manager: manager, _mf: mf })
        }
    }

    /// Goes to the full picture at or before this time.
    fn seek(&self, at: Time) -> Result<()> {
        unsafe { self.reader.SetCurrentPosition(&GUID::zeroed(), &PROPVARIANT::from(at)) }
    }

    fn next(&self) -> Result<Option<(Time, IMFSample)>> {
        loop {
            let (mut flags, mut at, mut sample) = (0, 0, None);
            unsafe { self.reader.ReadSample(VIDEO, 0, None, Some(&mut flags), Some(&mut at), Some(&mut sample))? };
            if let Some(s) = sample {
                return Ok(Some((at, s)));
            }
            if flags & MF_SOURCE_READERF_ENDOFSTREAM.0 as u32 != 0 {
                return Ok(None);
            }
        }
    }
}

/// About 3 ms, so joins don't click.
const FADE: usize = 144;

fn sound(
    movie: &mut Movie,
    parts: &[(Time, Time)],
    volumes: [f32; CHANNELS],
    count: usize,
    rate: u32,
) -> Result<Vec<(&'static str, Vec<Packet>)>> {
    let mut mix = Mix::new(count, rate, volumes)?;
    for &part in parts {
        mix.add(movie, part, part)?;
    }
    mix.finish()?;
    Ok(NAMES.into_iter().zip(mix.take()).take(count).collect())
}

/// Samples of each track in memory at a time.
const CHUNK: usize = 30 * RATE as usize;

/// The new sound tracks, one part after the other.
struct Mix {
    tracks: Tracks,
    out: [Vec<Packet>; TRACKS],
    volumes: [f32; CHANNELS],
    /// Samples so far.
    n: i64,
    /// Length of the parts so far, in time and in samples.
    base: Time,
    done: usize,
}

impl Mix {
    fn new(count: usize, rate: u32, volumes: [f32; CHANNELS]) -> Result<Self> {
        let mut new = Self { tracks: Tracks::some(count, rate)?, out: Default::default(), volumes, n: 0, base: 0, done: 0 };
        // Silence first, up to where the picture starts.
        new.silence(RATE as usize / 10)?;
        Ok(new)
    }

    fn put(&mut self, sound: [[f32; 2]; CHANNELS]) -> Result<()> {
        let at = LEAD - SECOND / 10 + self.n * SECOND / RATE;
        self.n += 1;
        self.tracks.put(Moment { at, sound }, &mut |i, p| self.out[i].push(p)).map(drop)
    }

    fn silence(&mut self, samples: usize) -> Result<()> {
        (0..samples).try_for_each(|_| self.put([[0.0; 2]; CHANNELS]))
    }

    /// Fades only at the ends of the whole part.
    fn add(&mut self, movie: &mut Movie, (start, end): (Time, Time), whole: (Time, Time)) -> Result<()> {
        let sample = |t: Time| (t * RATE / SECOND) as usize;
        self.base += end - start;
        // Counted from the beginning, so rounding never adds up.
        let len = sample(self.base) - self.done;
        self.done += len;
        let (from, first, last) = (sample(start), sample(whole.0), sample(whole.1));
        for at in (from..from + len).step_by(CHUNK) {
            let size = CHUNK.min(from + len - at);
            let mut channels: [Vec<[i16; 2]>; CHANNELS] = Default::default();
            for (i, name) in NAMES[1..].iter().enumerate() {
                if let Some(t) = movie.track(name).filter(|_| self.volumes[i] > 0.0) {
                    channels[i] = decode(movie, t, at, size)?;
                }
            }
            for i in 0..size {
                let edge = (at + i - first).min(last.saturating_sub(at + i + 1));
                let fade = (edge as f32 / FADE as f32).min(1.0);
                let volumes = self.volumes;
                self.put(std::array::from_fn(|c| {
                    let s = channels[c].get(i).copied().unwrap_or_default();
                    s.map(|v| v as f32 / 32_768.0 * volumes[c] * fade)
                }))?;
            }
        }
        Ok(())
    }

    /// Pushes the last of it through the encoders.
    fn finish(&mut self) -> Result<()> {
        self.silence(FRAME * 6)
    }

    /// What is ready by now.
    fn take(&mut self) -> [Vec<Packet>; TRACKS] {
        std::mem::take(&mut self.out)
    }
}

const DECODER: GUID = GUID::from_u128(0x32d186a7_218f_4c75_8876_dd77273a8999);

/// Some samples of one track, counted from exactly where the clip starts.
fn decode(movie: &mut Movie, track: usize, from: usize, length: usize) -> Result<Vec<[i16; 2]>> {
    let (packets, skip) = movie.range(track, from, length).map_err(failed)?;
    let mut out: Vec<[i16; 2]> = Vec::with_capacity(packets.len() * FRAME);
    unsafe {
        let _mf = Mf::start()?;
        let mft: IMFTransform = CoCreateInstance(&DECODER, None, CLSCTX_INPROC_SERVER)?;
        let kind = |sub: &GUID| -> Result<IMFMediaType> {
            let t = MFCreateMediaType()?;
            t.SetGUID(&MF_MT_MAJOR_TYPE, &MFMediaType_Audio)?;
            t.SetGUID(&MF_MT_SUBTYPE, sub)?;
            t.SetUINT32(&MF_MT_AUDIO_SAMPLES_PER_SECOND, RATE as u32)?;
            t.SetUINT32(&MF_MT_AUDIO_NUM_CHANNELS, 2)?;
            t.SetUINT32(&MF_MT_AUDIO_BITS_PER_SAMPLE, 16)?;
            Ok(t)
        };
        let input = kind(&MFAudioFormat_AAC)?;
        // Bare packets, then what the file's index says about them.
        let mut about = [0; 14];
        about[12..].copy_from_slice(&aac::CONFIG);
        input.SetBlob(&MF_MT_USER_DATA, &about)?;
        mft.SetInputType(0, &input, 0)?;
        let pcm = kind(&MFAudioFormat_PCM)?;
        pcm.SetUINT32(&MF_MT_AUDIO_BLOCK_ALIGNMENT, 4)?;
        pcm.SetUINT32(&MF_MT_AUDIO_AVG_BYTES_PER_SECOND, 4 * RATE as u32)?;
        mft.SetOutputType(0, &pcm, 0)?;
        mft.ProcessMessage(MFT_MESSAGE_NOTIFY_BEGIN_STREAMING, 0)?;
        for i in 0..=packets.len() {
            if i < packets.len() {
                let data = movie.packet(track, packets.start + i).map_err(failed)?;
                let sample = sample_of(&data)?;
                sample.SetSampleTime(i as i64 * FRAME as i64 * SECOND / RATE)?;
                mft.ProcessInput(0, &sample, 0)?;
            } else {
                mft.ProcessMessage(MFT_MESSAGE_COMMAND_DRAIN, 0)?;
            }
            loop {
                let sample = MFCreateSample()?;
                sample.AddBuffer(&MFCreateMemoryBuffer(1 << 16)?)?;
                let mut o = [MFT_OUTPUT_DATA_BUFFER { pSample: ManuallyDrop::new(Some(sample)), ..Default::default() }];
                let mut status = 0;
                let done = mft.ProcessOutput(0, &mut o, &mut status);
                let sample = ManuallyDrop::take(&mut o[0].pSample);
                drop(ManuallyDrop::take(&mut o[0].pEvents));
                match done {
                    Err(e) if e.code() == MF_E_TRANSFORM_NEED_MORE_INPUT => break,
                    r => r?,
                }
                let buffer = sample.expect("ours").ConvertToContiguousBuffer()?;
                let (mut p, mut len) = (std::ptr::null_mut(), 0);
                buffer.Lock(&mut p, None, Some(&mut len))?;
                let bytes = std::slice::from_raw_parts(p, len as usize);
                out.extend(bytes.chunks_exact(4).map(|b| [i16::from_le_bytes([b[0], b[1]]), i16::from_le_bytes([b[2], b[3]])]));
                buffer.Unlock()?;
            }
        }
    }
    out.drain(..skip.min(out.len()));
    out.truncate(length);
    Ok(out)
}

unsafe fn sample_of(data: &[u8]) -> Result<IMFSample> {
    let buffer = MFCreateMemoryBuffer(data.len() as u32)?;
    let mut p = std::ptr::null_mut();
    buffer.Lock(&mut p, None, None)?;
    std::ptr::copy_nonoverlapping(data.as_ptr(), p, data.len());
    buffer.Unlock()?;
    buffer.SetCurrentLength(data.len() as u32)?;
    let sample = MFCreateSample()?;
    sample.AddBuffer(&buffer)?;
    Ok(sample)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn shares_the_work() {
        let s = |v: i64| v * SECOND;
        let shares = share(&[(s(10), s(20)), (s(30), s(50))], 3);
        assert_eq!(shares.len(), 3);
        assert_eq!(shares[1], [Piece { start: s(30), end: s(40), to: s(10) }]);
        // Cut in the middle of a share.
        let shares = share(&[(0, s(7)), (s(20), s(37))], 3);
        assert_eq!(shares[0], [Piece { start: 0, end: s(7), to: 0 }, Piece { start: s(20), end: s(21), to: s(7) }]);
        assert_eq!(shares.iter().flatten().map(|p| p.end - p.start).sum::<Time>(), s(24));
        // Not worth splitting.
        assert_eq!(share(&[(0, s(3))], 3).len(), 1);
    }

    #[test]
    fn spends_what_is_left() {
        // On track, too much so far, and nearly nothing so far.
        assert_eq!(correct(1000, 5000.0, 5 * SECOND, 10 * SECOND), 1000);
        assert_eq!(correct(1000, 7000.0, 5 * SECOND, 10 * SECOND), 600);
        assert_eq!(correct(1000, 100.0, 5 * SECOND, 10 * SECOND), 1400);
    }

    #[test]
    fn squeezes_into_a_size() {
        let shape = |seconds, mb: u64| squeeze((1920, 1080), 60, seconds, mb * 1_000_000, 0).map(|(f, s)| (f.size.1, f.fps, f.rate + s));
        assert_eq!(shape(10.0, 10).unwrap().0, 1080);
        assert_eq!(shape(60.0, 100).unwrap().0, 1080);
        let (h, fps, rate) = shape(60.0, 10).unwrap();
        assert!((h, fps) == (720, 30) || (h, fps) == (540, 30), "{h} {fps}");
        assert!(rate as f64 * 60.0 / 8.0 < 10e6);
        assert!(shape(3600.0, 10).is_none());
    }

    #[test]
    fn tidies_parts() {
        let s = |v: f64| (v * SECOND as f64) as Time;
        assert_eq!(tidy(&[(5.0, 7.0), (0.0, 2.0), (2.0, 3.0), (6.0, 99.0)], 10.0), [(0, s(3.0)), (s(5.0), s(10.0))]);
        assert!(tidy(&[(3.0, 3.0), (20.0, 30.0), (f64::NAN, 1.0)], 10.0).iter().all(|p| p.1 > p.0));
        assert!(tidy(&[], 10.0).is_empty());
        assert_eq!(moved(&[1.0, 4.0, 6.0], &[(0, s(3.0)), (s(5.0), s(10.0))]), [1.0, 4.0]);
    }
}
