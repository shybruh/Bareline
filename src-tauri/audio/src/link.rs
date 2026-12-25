//! One small shared file between Bareline and the mic effect that runs inside
//! Windows. Settings go one way, meters and graphs come back. Because it is a
//! file, the effect keeps its settings when Bareline is closed.

use crate::dsp::{db_to_gain, Frame, Fx, Rack};
use crate::settings::{Chain, Plugin, UiBand, FX};
use serde::{Deserialize, Serialize};
use std::fs::File;
use std::os::windows::io::AsRawHandle;
use std::path::PathBuf;
use std::sync::atomic::{fence, AtomicU32, Ordering::*};
use windows::Win32::Foundation::{CloseHandle, HANDLE};
use windows::Win32::System::Memory::*;
use windows_core::Result;

const MAGIC: u32 = 0x3243_4d42; // "BMC2"
const TEXT: usize = 16 * 1024;
pub const SCOPE: usize = 16 * 1024;
/// Frames on their way to Bareline and back.
pub const RING: usize = 16 * 1024;

#[repr(C)]
pub struct Shared {
    magic: AtomicU32,
    /// Odd while the settings are being written.
    version: AtomicU32,
    len: AtomicU32,
    text: [AtomicU32; TEXT / 4],
    /// Counts up while the effect is running.
    pub beat: AtomicU32,
    pub fx_in: [AtomicU32; FX],
    pub fx_gain: [AtomicU32; FX],
    pub written: [AtomicU32; 3],
    pub scopes: [[AtomicU32; SCOPE]; 3],

    /// Plugins only run in Bareline, so while the mic has any, its sound takes
    /// a detour. Bareline sets this to ask for that.
    pub detour: AtomicU32,
    /// Counts 48 kHz frames put into `raw`.
    pub sent: AtomicU32,
    /// How far Bareline has got. `cooked` has the same positions as `raw`.
    pub done: AtomicU32,
    pub raw: [[AtomicU32; 2]; RING],
    pub cooked: [[AtomicU32; 2]; RING],
}

impl Shared {
    pub fn put(ring: &[[AtomicU32; 2]; RING], from: u32, block: &[Frame]) {
        for (i, f) in block.iter().enumerate() {
            let slot = &ring[from.wrapping_add(i as u32) as usize % RING];
            slot[0].store(f[0].to_bits(), Relaxed);
            slot[1].store(f[1].to_bits(), Relaxed);
        }
    }
    pub fn take(ring: &[[AtomicU32; 2]; RING], from: u32, block: &mut [Frame]) {
        for (i, f) in block.iter_mut().enumerate() {
            let slot = &ring[from.wrapping_add(i as u32) as usize % RING];
            *f = [0, 1].map(|c| {
                let v = f32::from_bits(slot[c].load(Relaxed));
                if v.is_finite() { v } else { 0.0 }
            });
        }
    }
}

/// Runs the effects and writes down what the screen needs, if anyone is
/// looking.
pub fn run(rack: &mut Rack, block: &mut [Frame], shared: Option<&Shared>) {
    rack.process(block, |fx, after, audio| {
        let scope = match (fx, after) {
            (Fx::Denoise, false) => 0,
            (Fx::Denoise, true) => 1,
            (Fx::Eq, true) => 2,
            _ => return,
        };
        let Some(m) = shared else { return };
        let mut at = m.written[scope].load(Relaxed);
        for f in audio {
            m.scopes[scope][at as usize % SCOPE].store(((f[0] + f[1]) / 2.0).to_bits(), Relaxed);
            at = at.wrapping_add(1);
        }
        m.written[scope].store(at, Release);
    });
    let Some(m) = shared else { return };
    for (k, tap) in rack.taps.iter().enumerate() {
        m.fx_in[k].fetch_max(db_to_gain(tap.input_db).to_bits(), Relaxed);
        m.fx_gain[k].store(tap.gain_db.to_bits(), Relaxed);
    }
}

pub const SIZE: usize = size_of::<Shared>();

/// What the effect should do to the mic.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct MicSettings {
    pub gain: f32,
    pub chain: Vec<Plugin>,
    pub bands: Vec<UiBand>,
}

impl MicSettings {
    /// Without plugins: Windows' audio process never loads any.
    pub fn chain(&self) -> Chain {
        Chain::new(&self.chain, &self.bands, |_| 0)
    }
}

pub struct Link {
    at: *const Shared,
}

// Everything in there is atomic.
unsafe impl Send for Link {}
unsafe impl Sync for Link {}

/// Where the effect is installed. Normal programs can't replace files here,
/// which matters because Windows' audio service loads the DLL.
pub fn folder() -> PathBuf {
    let base = std::env::var_os("ProgramFiles").unwrap_or_else(|| r"C:\Program Files".into());
    PathBuf::from(base).join("Bareline")
}

pub fn path() -> PathBuf {
    folder().join("mic.bin")
}

impl Link {
    pub fn open(path: &std::path::Path) -> Result<Self> {
        let file = File::options().read(true).write(true).open(path)?;
        if file.metadata()?.len() < SIZE as u64 {
            return Err(std::io::Error::from(std::io::ErrorKind::InvalidData).into());
        }
        Self::map(&file)
    }

    /// Makes the file if needed. Needs to be allowed to write there.
    pub fn create(path: &std::path::Path) -> Result<Self> {
        let file = File::options().read(true).write(true).create(true).truncate(false).open(path)?;
        file.set_len(SIZE as u64)?;
        Self::map(&file)
    }

    fn map(file: &File) -> Result<Self> {
        unsafe {
            let map = CreateFileMappingW(HANDLE(file.as_raw_handle()), None, PAGE_READWRITE, 0, SIZE as u32, None)?;
            let view = MapViewOfFile(map, FILE_MAP_READ | FILE_MAP_WRITE, 0, 0, SIZE);
            let error = windows_core::Error::from_thread();
            let _ = CloseHandle(map);
            if view.Value.is_null() {
                return Err(error);
            }
            // The audio thread must not wait for the disk.
            let _ = VirtualLock(view.Value, SIZE);
            Ok(Self { at: view.Value as *const Shared })
        }
    }

    pub fn shared(&self) -> &Shared {
        unsafe { &*self.at }
    }

    pub fn version(&self) -> u32 {
        self.shared().version.load(Acquire)
    }

    pub fn write(&self, s: &MicSettings) {
        let Ok(json) = serde_json::to_vec(s) else { return };
        if json.len() > TEXT {
            return;
        }
        let m = self.shared();
        let v = m.version.load(Relaxed) | 1;
        m.version.store(v, Relaxed);
        fence(Release);
        m.len.store(json.len() as u32, Relaxed);
        for (slot, b) in m.text.iter().zip(json.chunks(4)) {
            let mut word = [0; 4];
            word[..b.len()].copy_from_slice(b);
            slot.store(u32::from_le_bytes(word), Relaxed);
        }
        m.magic.store(MAGIC, Relaxed);
        m.version.store(v.wrapping_add(1), Release);
    }

    /// None if nothing valid is there, or it is being written right now.
    pub fn read(&self) -> Option<(u32, MicSettings)> {
        let m = self.shared();
        let v = m.version.load(Acquire);
        if v & 1 == 1 || m.magic.load(Relaxed) != MAGIC {
            return None;
        }
        let len = (m.len.load(Relaxed) as usize).min(TEXT);
        let mut json: Vec<u8> = m.text[..len.div_ceil(4)].iter().flat_map(|w| w.load(Relaxed).to_le_bytes()).collect();
        json.truncate(len);
        fence(Acquire);
        if m.version.load(Relaxed) != v {
            return None;
        }
        Some((v, serde_json::from_slice(&json).ok()?))
    }
}

impl Drop for Link {
    fn drop(&mut self) {
        unsafe {
            let _ = UnmapViewOfFile(MEMORY_MAPPED_VIEW_ADDRESS { Value: self.at as _ });
        }
    }
}
