//! VST2 plugins. Only the parts of the interface a host for effects needs.

use super::{Failure, Instance, Processor};
use crate::dsp::{Frame, BLOCK, RATE};
use std::ffi::{c_char, c_void, CStr};
use std::ptr::null_mut;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering::*};
use std::sync::Arc;
use windows::core::s;
use windows::Win32::Foundation::HWND;
use windows::Win32::System::LibraryLoader::{GetProcAddress, LoadLibraryExW, LOAD_WITH_ALTERED_SEARCH_PATH};
use windows_core::HSTRING;

type Dispatch = unsafe extern "C" fn(*mut Effect, i32, i32, isize, *mut c_void, f32) -> isize;
type Run = unsafe extern "C" fn(*mut Effect, *const *const f32, *const *mut f32, i32);
type Callback = unsafe extern "C" fn(*mut Effect, i32, i32, isize, *mut c_void, f32) -> isize;

#[repr(C)]
struct Effect {
    magic: i32,
    dispatch: Option<Dispatch>,
    process_old: *mut c_void,
    set: Option<unsafe extern "C" fn(*mut Effect, i32, f32)>,
    get: Option<unsafe extern "C" fn(*mut Effect, i32) -> f32>,
    programs: i32,
    params: i32,
    inputs: i32,
    outputs: i32,
    flags: i32,
    /// Reserved for the host: points at our `Shared`.
    ours: *const Shared,
    reserved: isize,
    delay: i32,
    old: [i32; 2],
    old_ratio: f32,
    object: *mut c_void,
    user: *mut c_void,
    id: i32,
    version: i32,
    process: Option<Run>,
    process_double: *mut c_void,
    future: [u8; 56],
}

const MAGIC: i32 = 0x5673_7450; // "VstP"
const HAS_EDITOR: i32 = 1;
const CAN_REPLACE: i32 = 1 << 4;
const CHUNKS: i32 = 1 << 5;
const IS_SYNTH: i32 = 1 << 8;

/// Requests to the plugin.
mod to {
    pub const OPEN: i32 = 0;
    pub const CLOSE: i32 = 1;
    pub const PARAM_NAME: i32 = 8;
    pub const SAMPLE_RATE: i32 = 10;
    pub const BLOCK_SIZE: i32 = 11;
    pub const ACTIVE: i32 = 12;
    pub const EDIT_RECT: i32 = 13;
    pub const EDIT_OPEN: i32 = 14;
    pub const EDIT_CLOSE: i32 = 15;
    pub const EDIT_IDLE: i32 = 19;
    pub const GET_CHUNK: i32 = 23;
    pub const SET_CHUNK: i32 = 24;
    pub const START: i32 = 71;
    pub const STOP: i32 = 72;
}

#[derive(Default)]
struct Shared {
    dirty: AtomicBool,
    /// Width and height the plugin asked for, or 0.
    size: AtomicU64,
}

#[repr(C)]
struct Rect {
    top: i16,
    left: i16,
    bottom: i16,
    right: i16,
}

/// Plugins that sync to a song need to hear that nothing is playing.
#[repr(C)]
struct Time {
    pos: f64,
    rate: f64,
    nanos: f64,
    beats: f64,
    tempo: f64,
    bar: f64,
    cycle: [f64; 2],
    signature: [i32; 2],
    smpte: [i32; 2],
    clock: i32,
    flags: i32,
}
/// Tempo and time signature are valid.
static TIME: Time = Time {
    pos: 0.0,
    rate: RATE as f64,
    nanos: 0.0,
    beats: 0.0,
    tempo: 120.0,
    bar: 0.0,
    cycle: [0.0; 2],
    signature: [4, 4],
    smpte: [0; 2],
    clock: 0,
    flags: 1 << 10 | 1 << 13,
};

/// Questions from the plugin. Can come from any thread.
unsafe extern "C" fn callback(fx: *mut Effect, what: i32, index: i32, value: isize, p: *mut c_void, _: f32) -> isize {
    let text = |s: &str| {
        if !p.is_null() {
            std::ptr::copy_nonoverlapping(s.as_ptr(), p as *mut u8, s.len());
            *(p as *mut u8).add(s.len()) = 0;
        }
        1
    };
    let shared = || if fx.is_null() { None } else { (*fx).ours.as_ref() };
    match what {
        // A knob moved, or the plugin says something changed.
        0 | 42 | 43 | 44 => {
            if let Some(s) = shared() {
                s.dirty.store(true, Relaxed);
            }
            1
        }
        1 => 2400,
        7 => &raw const TIME as isize,
        15 => {
            if let Some(s) = shared() {
                s.size.store((index as u32 as u64) << 32 | value as u32 as u64, Relaxed);
            }
            1
        }
        16 => RATE as isize,
        17 => BLOCK as isize,
        // Realtime
        23 => 2,
        32 | 33 => text("Bareline"),
        34 => 1,
        37 if !p.is_null() => {
            let can = CStr::from_ptr(p as *const c_char).to_bytes();
            [&b"sizeWindow"[..], b"sendVstTimeInfo", b"startStopProcess"].contains(&can) as isize
        }
        38 => 1,
        _ => 0,
    }
}

pub struct Vst2 {
    fx: *mut Effect,
    shared: Arc<Shared>,
    open: bool,
    taken: bool,
}

struct Sound {
    fx: *mut Effect,
    run: Run,
    ins: Vec<Vec<f32>>,
    outs: Vec<Vec<f32>>,
    in_ptrs: Vec<*const f32>,
    out_ptrs: Vec<*mut f32>,
}
unsafe impl Send for Sound {}

unsafe fn start(path: &str) -> Result<*mut Effect, Failure> {
    // Stays loaded for good: plugins often leave threads behind.
    let dll = LoadLibraryExW(&HSTRING::from(path), None, LOAD_WITH_ALTERED_SEARCH_PATH).map_err(|_| Failure::Missing)?;
    let entry = GetProcAddress(dll, s!("VSTPluginMain")).or_else(|| GetProcAddress(dll, s!("main"))).ok_or(Failure::Missing)?;
    let entry: unsafe extern "C" fn(Callback) -> *mut Effect = std::mem::transmute(entry);
    let fx = entry(callback);
    if fx.is_null() || (*fx).magic != MAGIC || (*fx).dispatch.is_none() {
        return Err(Failure::Refused);
    }
    Ok(fx)
}

/// Runs the plugin without opening it. Some only know their inputs once they
/// are open, so having none proves nothing yet.
pub unsafe fn is_instrument(path: &str) -> Option<bool> {
    let fx = &*start(path).ok()?;
    let synth = fx.flags & IS_SYNTH != 0;
    (synth || fx.inputs > 0).then_some(synth)
}

impl Vst2 {
    pub fn load(path: &str, state: Option<&[u8]>) -> Result<Self, Failure> {
        unsafe {
            let fx = start(path)?;
            let shared = Arc::new(Shared::default());
            (*fx).ours = Arc::as_ptr(&shared);
            // Closed again by `Drop` from here on.
            let me = Self { fx, shared, open: false, taken: false };
            me.ask(to::OPEN, 0, 0, null_mut(), 0.0);
            let f = &*fx;
            if f.flags & IS_SYNTH != 0 || f.inputs == 0 {
                return Err(Failure::Instrument);
            }
            if f.flags & CAN_REPLACE == 0 || f.process.is_none() || f.outputs == 0 || f.inputs > 64 || f.outputs > 64 {
                return Err(Failure::Refused);
            }
            me.ask(to::SAMPLE_RATE, 0, 0, null_mut(), RATE);
            me.ask(to::BLOCK_SIZE, 0, BLOCK as isize, null_mut(), 0.0);
            if let Some(state) = state {
                me.restore(state);
            }
            me.ask(to::ACTIVE, 0, 1, null_mut(), 0.0);
            me.ask(to::START, 0, 0, null_mut(), 0.0);
            me.shared.dirty.store(false, Relaxed);
            Ok(me)
        }
    }

    unsafe fn ask(&self, what: i32, index: i32, value: isize, p: *mut c_void, f: f32) -> isize {
        (*self.fx).dispatch.map_or(0, |d| d(self.fx, what, index, value, p, f))
    }

    pub fn restore(&self, state: &[u8]) {
        unsafe {
            if (*self.fx).flags & CHUNKS != 0 {
                self.ask(to::SET_CHUNK, 0, state.len() as isize, state.as_ptr() as *mut c_void, 0.0);
            } else if let Some(set) = (*self.fx).set {
                for (i, v) in state.chunks_exact(4).enumerate().take((*self.fx).params as usize) {
                    set(self.fx, i as i32, f32::from_le_bytes([v[0], v[1], v[2], v[3]]));
                }
            }
        }
    }

    /// Every knob's name and position from 0 to 1.
    pub fn params(&self) -> Vec<(String, f32)> {
        unsafe {
            (0..(*self.fx).params)
                .map(|i| {
                    // Supposed to be 8 letters. Hardly anyone sticks to that.
                    let mut name = [0u8; 256];
                    self.ask(to::PARAM_NAME, i, 0, name.as_mut_ptr() as *mut c_void, 0.0);
                    let name = CStr::from_bytes_until_nul(&name).unwrap_or_default().to_string_lossy().into_owned();
                    (name, (*self.fx).get.map_or(0.0, |g| g(self.fx, i)))
                })
                .collect()
        }
    }

    pub fn set_param(&self, i: usize, v: f32) {
        unsafe {
            if let Some(set) = (*self.fx).set {
                set(self.fx, i as i32, v);
            }
        }
    }

    unsafe fn rect(&self) -> Option<(i32, i32)> {
        let mut r: *const Rect = null_mut();
        self.ask(to::EDIT_RECT, 0, 0, &mut r as *mut _ as *mut c_void, 0.0);
        let r = r.as_ref()?;
        let size = (r.right as i32 - r.left as i32, r.bottom as i32 - r.top as i32);
        (size.0 > 0 && size.1 > 0).then_some(size)
    }
}

impl Instance for Vst2 {
    fn processor(&mut self) -> Option<Box<dyn Processor>> {
        if std::mem::replace(&mut self.taken, true) {
            return None;
        }
        let fx = unsafe { &*self.fx };
        let ins = vec![vec![0.0; BLOCK]; fx.inputs as usize];
        let mut outs = vec![vec![0.0; BLOCK]; fx.outputs as usize];
        Some(Box::new(Sound {
            fx: self.fx,
            run: fx.process?,
            in_ptrs: ins.iter().map(|v| v.as_ptr()).collect(),
            out_ptrs: outs.iter_mut().map(|v| v.as_mut_ptr()).collect(),
            ins,
            outs,
        }))
    }

    fn state(&self) -> Vec<u8> {
        unsafe {
            if (*self.fx).flags & CHUNKS != 0 {
                let mut p: *const u8 = null_mut();
                let len = self.ask(to::GET_CHUNK, 0, 0, &mut p as *mut _ as *mut c_void, 0.0);
                if p.is_null() || len <= 0 { Vec::new() } else { std::slice::from_raw_parts(p, len as usize).to_vec() }
            } else {
                (0..(*self.fx).params).flat_map(|i| (*self.fx).get.map_or(0.0, |g| g(self.fx, i)).to_le_bytes()).collect()
            }
        }
    }

    fn open(&mut self, parent: HWND) -> Option<(i32, i32)> {
        unsafe {
            if (*self.fx).flags & HAS_EDITOR == 0 {
                return None;
            }
            // Some only know their size afterwards.
            let before = self.rect();
            self.ask(to::EDIT_OPEN, 0, 0, parent.0, 0.0);
            self.open = true;
            Some(self.rect().or(before).unwrap_or((600, 400)))
        }
    }

    fn close(&mut self) {
        if std::mem::take(&mut self.open) {
            unsafe { self.ask(to::EDIT_CLOSE, 0, 0, null_mut(), 0.0) };
        }
    }

    fn idle(&mut self) {
        if self.open {
            unsafe { self.ask(to::EDIT_IDLE, 0, 0, null_mut(), 0.0) };
        }
    }

    fn wanted_size(&self) -> Option<(i32, i32)> {
        let v = self.shared.size.swap(0, Relaxed);
        (v != 0).then_some(((v >> 32) as i32, v as u32 as i32))
    }

    fn take_dirty(&self) -> bool {
        self.shared.dirty.swap(false, Relaxed)
    }
}

impl Drop for Vst2 {
    fn drop(&mut self) {
        self.close();
        unsafe {
            self.ask(to::STOP, 0, 0, null_mut(), 0.0);
            self.ask(to::ACTIVE, 0, 0, null_mut(), 0.0);
            self.ask(to::CLOSE, 0, 0, null_mut(), 0.0);
        }
    }
}

impl Processor for Sound {
    fn process(&mut self, block: &mut [Frame]) {
        let mono = self.ins.len() == 1;
        for (i, f) in block.iter().enumerate() {
            if mono {
                self.ins[0][i] = (f[0] + f[1]) / 2.0;
            } else {
                self.ins[0][i] = f[0];
                self.ins[1][i] = f[1];
            }
        }
        unsafe { (self.run)(self.fx, self.in_ptrs.as_ptr(), self.out_ptrs.as_ptr(), block.len() as i32) };
        let right = 1.min(self.outs.len() - 1);
        for (i, f) in block.iter_mut().enumerate() {
            *f = [self.outs[0][i], self.outs[right][i]];
        }
    }
}
