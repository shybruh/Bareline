//! Bareline's mic effect: an audio processing object (APO) that Windows loads
//! for one microphone, so every app that records from it hears the result.
//!
//! The COM part is written out by hand because Windows wraps effects in an
//! object of its own ("aggregation"), which the usual macros don't support.
#![allow(non_snake_case)]
// The linker would like these exports marked private, which Rust cannot do.
#![allow(linker_messages)]

pub mod engine;

use bareline_audio::link;
use engine::Engine;
use std::cell::UnsafeCell;
use std::ffi::c_void;
use std::panic::{catch_unwind, AssertUnwindSafe};
use std::ptr::null_mut;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering::*};
use windows::Win32::Foundation::*;
use windows::Win32::Media::Audio::Apo::*;
use windows::Win32::System::Com::{CoTaskMemAlloc, IClassFactory, IClassFactory_Vtbl};
use windows_core::{IUnknown, IUnknown_Vtbl, Interface, BOOL, GUID, HRESULT};

pub const CLSID: GUID = GUID::from_u128(0x6b1f0c52_93d4_4c8e_a1b7_2f5e0d9ab731);
pub const NAME: &str = "Bareline mic";
pub const FLAGS: APO_FLAG = APO_FLAG(APO_FLAG_DEFAULT.0 | APO_FLAG_INPLACE.0);

/// Objects and locks that keep this DLL loaded.
static ALIVE: AtomicU32 = AtomicU32::new(0);

type This = *mut c_void;

/// Each interface is a pointer to a table; the pointer's place in the struct
/// tells the methods where the object starts.
#[repr(C)]
struct Mic {
    own: &'static IUnknown_Vtbl,
    apo: &'static IAudioProcessingObject_Vtbl,
    rt: &'static IAudioProcessingObjectRT_Vtbl,
    config: &'static IAudioProcessingObjectConfiguration_Vtbl,
    effects: &'static IAudioSystemEffects2_Vtbl,
    outer: This,
    refs: AtomicU32,
    ready: AtomicBool,
    locked: AtomicBool,
    broken: AtomicBool,
    engine: UnsafeCell<Option<Box<Engine>>>,
}

unsafe fn mic<const AT: usize>(this: This) -> &'static Mic {
    &*((this as *const usize).sub(AT) as *const Mic)
}

/// Runs `f`, and turns a panic into an error instead of taking Windows' audio
/// process down with it.
fn safely(f: impl FnOnce() -> HRESULT) -> HRESULT {
    catch_unwind(AssertUnwindSafe(f)).unwrap_or(E_FAIL)
}

// Our own identity, only used by whoever wraps us.

unsafe extern "system" fn own_query(this: This, iid: *const GUID, out: *mut *mut c_void) -> HRESULT {
    if iid.is_null() || out.is_null() {
        return E_POINTER;
    }
    let at = match *iid {
        IUnknown::IID => 0,
        IAudioProcessingObject::IID => 1,
        IAudioProcessingObjectRT::IID => 2,
        IAudioProcessingObjectConfiguration::IID => 3,
        IAudioSystemEffects::IID | IAudioSystemEffects2::IID => 4,
        _ => {
            *out = null_mut();
            return E_NOINTERFACE;
        }
    };
    let found = (this as *mut usize).add(at) as This;
    *out = found;
    // Counts on the wrapper for everything except our own identity.
    let table = *(found as *const *const IUnknown_Vtbl);
    ((*table).AddRef)(found);
    S_OK
}

unsafe extern "system" fn own_add(this: This) -> u32 {
    mic::<0>(this).refs.fetch_add(1, Relaxed) + 1
}

unsafe extern "system" fn own_release(this: This) -> u32 {
    let left = mic::<0>(this).refs.fetch_sub(1, AcqRel) - 1;
    if left == 0 {
        let _ = catch_unwind(AssertUnwindSafe(|| drop(Box::from_raw(this as *mut Mic))));
        ALIVE.fetch_sub(1, AcqRel);
    }
    left
}

// Everyone else goes through the wrapper.

unsafe fn outer<const AT: usize>(this: This) -> (This, &'static IUnknown_Vtbl) {
    let o = mic::<AT>(this).outer;
    (o, &**(o as *const *const IUnknown_Vtbl))
}
unsafe extern "system" fn query<const AT: usize>(this: This, iid: *const GUID, out: *mut *mut c_void) -> HRESULT {
    let (o, t) = outer::<AT>(this);
    (t.QueryInterface)(o, iid, out)
}
unsafe extern "system" fn add<const AT: usize>(this: This) -> u32 {
    let (o, t) = outer::<AT>(this);
    (t.AddRef)(o)
}
unsafe extern "system" fn release<const AT: usize>(this: This) -> u32 {
    let (o, t) = outer::<AT>(this);
    (t.Release)(o)
}
const fn unknown<const AT: usize>() -> IUnknown_Vtbl {
    IUnknown_Vtbl { QueryInterface: query::<AT>, AddRef: add::<AT>, Release: release::<AT> }
}

static OWN: IUnknown_Vtbl = IUnknown_Vtbl { QueryInterface: own_query, AddRef: own_add, Release: own_release };

// IAudioProcessingObject

static APO: IAudioProcessingObject_Vtbl = IAudioProcessingObject_Vtbl {
    base__: unknown::<1>(),
    Reset: reset,
    GetLatency: latency,
    GetRegistrationProperties: properties,
    Initialize: initialize,
    IsInputFormatSupported: supports,
    IsOutputFormatSupported: supports,
    GetInputChannelCount: channel_count,
};

unsafe extern "system" fn reset(_: This) -> HRESULT {
    S_OK
}

unsafe extern "system" fn latency(this: This, out: *mut i64) -> HRESULT {
    if out.is_null() {
        return E_POINTER;
    }
    let m = mic::<1>(this);
    *out = if m.locked.load(Acquire) { (*m.engine.get()).as_ref().map_or(0, |e| e.latency()) } else { 0 };
    S_OK
}

unsafe extern "system" fn properties(_: This, out: *mut *mut APO_REG_PROPERTIES) -> HRESULT {
    if out.is_null() {
        return E_POINTER;
    }
    let p = CoTaskMemAlloc(size_of::<APO_REG_PROPERTIES>()) as *mut APO_REG_PROPERTIES;
    *out = p;
    if p.is_null() {
        return E_OUTOFMEMORY;
    }
    let mut v = APO_REG_PROPERTIES {
        clsid: CLSID,
        Flags: FLAGS,
        u32MajorVersion: 1,
        u32MinInputConnections: 1,
        u32MaxInputConnections: 1,
        u32MinOutputConnections: 1,
        u32MaxOutputConnections: 1,
        u32MaxInstances: u32::MAX,
        u32NumAPOInterfaces: 1,
        iidAPOInterfaceList: [IAudioSystemEffects::IID],
        ..Default::default()
    };
    for (slot, c) in v.szFriendlyName.iter_mut().zip(NAME.encode_utf16()) {
        *slot = c;
    }
    p.write(v);
    S_OK
}

unsafe extern "system" fn initialize(this: This, _: u32, _: *const u8) -> HRESULT {
    if mic::<1>(this).ready.swap(true, AcqRel) { APOERR_ALREADY_INITIALIZED } else { S_OK }
}

/// IEEE float, which is what Windows mixes in.
const FLOAT: GUID = GUID::from_u128(0x00000003_0000_0010_8000_00aa00389b71);

unsafe fn format(of: This) -> Option<UNCOMPRESSEDAUDIOFORMAT> {
    let t = IAudioMediaType::from_raw_borrowed(&of)?;
    let mut f = UNCOMPRESSEDAUDIOFORMAT::default();
    t.GetUncompressedAudioFormat(&mut f).ok()?;
    Some(f)
}

fn usable(f: &UNCOMPRESSEDAUDIOFORMAT) -> bool {
    let (kind, bytes, bits) = (f.guidFormatType, f.dwBytesPerSampleContainer, f.dwValidBitsPerSample);
    let (rate, channels) = (f.fFramesPerSecond, f.dwSamplesPerFrame);
    kind == FLOAT && bytes == 4 && bits == 32 && (8000.0..=192_000.0).contains(&rate) && (1..=8).contains(&channels)
}

unsafe extern "system" fn supports(_: This, opposite: This, wanted: This, out: *mut *mut c_void) -> HRESULT {
    if wanted.is_null() || out.is_null() {
        return E_POINTER;
    }
    *out = null_mut();
    let Some(want) = format(wanted) else { return APOERR_FORMAT_NOT_SUPPORTED };
    // Both sides have to be the same, so suggest the other side's format.
    let other = if opposite.is_null() { None } else { format(opposite) };
    if let Some(o) = other.filter(usable) {
        let same = { o.dwSamplesPerFrame } == { want.dwSamplesPerFrame } && { o.fFramesPerSecond } == { want.fFramesPerSecond };
        if !same || !usable(&want) {
            add_ref(opposite);
            *out = opposite;
            return S_FALSE;
        }
    }
    if !usable(&want) {
        return APOERR_FORMAT_NOT_SUPPORTED;
    }
    add_ref(wanted);
    *out = wanted;
    S_OK
}

unsafe fn add_ref(of: This) {
    let table = *(of as *const *const IUnknown_Vtbl);
    ((*table).AddRef)(of);
}

unsafe extern "system" fn channel_count(this: This, out: *mut u32) -> HRESULT {
    if out.is_null() {
        return E_POINTER;
    }
    let m = mic::<1>(this);
    if !m.locked.load(Acquire) {
        *out = 0;
        return APOERR_ALREADY_UNLOCKED;
    }
    *out = (*m.engine.get()).as_ref().map_or(0, |e| e.channels() as u32);
    S_OK
}

// IAudioProcessingObjectConfiguration

static CONFIG: IAudioProcessingObjectConfiguration_Vtbl =
    IAudioProcessingObjectConfiguration_Vtbl { base__: unknown::<3>(), LockForProcess: lock, UnlockForProcess: unlock };

unsafe extern "system" fn lock(
    this: This,
    inputs: u32,
    input: *const *const APO_CONNECTION_DESCRIPTOR,
    outputs: u32,
    output: *const *const APO_CONNECTION_DESCRIPTOR,
) -> HRESULT {
    if inputs != 1 || outputs != 1 || input.is_null() || output.is_null() || (*input).is_null() || (*output).is_null() {
        return APOERR_NUM_CONNECTIONS_INVALID;
    }
    let m = mic::<3>(this);
    if m.locked.load(Acquire) {
        return APOERR_APO_LOCKED;
    }
    let (i, o) = (&**input, &**output);
    let raw = |d: &APO_CONNECTION_DESCRIPTOR| d.pFormat.as_ref().map_or(null_mut(), |f| f.as_raw());
    let (Some(a), Some(b)) = (format(raw(i)), format(raw(o))) else { return APOERR_INVALID_CONNECTION_FORMAT };
    let same = { a.dwSamplesPerFrame } == { b.dwSamplesPerFrame } && { a.fFramesPerSecond } == { b.fFramesPerSecond };
    if !same || !usable(&a) || !usable(&b) {
        return APOERR_INVALID_CONNECTION_FORMAT;
    }
    if o.u32MaxFrameCount < i.u32MaxFrameCount {
        return APOERR_INVALID_OUTPUT_MAXFRAMECOUNT;
    }
    safely(|| {
        let engine = Engine::new(link::path(), a.fFramesPerSecond, a.dwSamplesPerFrame as usize, i.u32MaxFrameCount as usize);
        *m.engine.get() = Some(Box::new(engine));
        m.broken.store(false, Relaxed);
        m.locked.store(true, Release);
        S_OK
    })
}

unsafe extern "system" fn unlock(this: This) -> HRESULT {
    let m = mic::<3>(this);
    if !m.locked.swap(false, AcqRel) {
        return APOERR_ALREADY_UNLOCKED;
    }
    safely(|| {
        *m.engine.get() = None;
        S_OK
    })
}

// IAudioProcessingObjectRT

static RT: IAudioProcessingObjectRT_Vtbl =
    IAudioProcessingObjectRT_Vtbl { base__: unknown::<2>(), APOProcess: process, CalcInputFrames: frames, CalcOutputFrames: frames };

unsafe extern "system" fn frames(_: This, n: u32) -> u32 {
    n
}

unsafe extern "system" fn process(
    this: This,
    inputs: u32,
    input: *const *const APO_CONNECTION_PROPERTY,
    outputs: u32,
    output: *mut *mut APO_CONNECTION_PROPERTY,
) {
    if inputs != 1 || outputs != 1 {
        return;
    }
    let m = mic::<2>(this);
    let (i, o) = (&**input, &mut **output);
    let n = i.u32ValidFrameCount as usize;
    let (from, to) = (i.pBuffer as *const f32, o.pBuffer as *mut f32);
    let engine = &mut *m.engine.get();
    let Some(engine) = engine.as_mut().filter(|_| m.locked.load(Acquire)) else { return };
    let total = n * engine.channels();
    if i.u32BufferFlags == BUFFER_SILENT {
        // The buffer may hold anything, but it means silence. The effects
        // still get it, so tails and gates carry on.
        std::ptr::write_bytes(from as *mut f32, 0, total);
    }
    if !m.broken.load(Relaxed) {
        let done = with_fast_floats(|| catch_unwind(AssertUnwindSafe(|| engine.process(from, to, n))).is_ok());
        if !done {
            m.broken.store(true, Relaxed);
        }
    }
    if m.broken.load(Relaxed) && from != to {
        std::ptr::copy(from, to, total);
    }
    o.u32ValidFrameCount = i.u32ValidFrameCount;
    o.u32BufferFlags = BUFFER_VALID;
}

/// Like `flush_denormals`, but gives Windows its thread back as it was.
unsafe fn with_fast_floats<T>(f: impl FnOnce() -> T) -> T {
    #[cfg(target_arch = "x86_64")]
    {
        let mut before: u32 = 0;
        std::arch::asm!("stmxcsr [{}]", in(reg) &mut before);
        bareline_audio::flush_denormals();
        let out = f();
        std::arch::asm!("ldmxcsr [{}]", in(reg) &before);
        out
    }
    #[cfg(not(target_arch = "x86_64"))]
    f()
}

// IAudioSystemEffects2

static EFFECTS: IAudioSystemEffects2_Vtbl =
    IAudioSystemEffects2_Vtbl { base__: IAudioSystemEffects_Vtbl { base__: unknown::<4>() }, GetEffectsList: list };

unsafe extern "system" fn list(_: This, ids: *mut *mut GUID, count: *mut u32, _: HANDLE) -> HRESULT {
    if ids.is_null() || count.is_null() {
        return E_POINTER;
    }
    *ids = null_mut();
    *count = 0;
    S_OK
}

// Class factory

#[repr(C)]
struct Factory(&'static IClassFactory_Vtbl);

static FACTORY: Factory = Factory(&IClassFactory_Vtbl {
    base__: IUnknown_Vtbl { QueryInterface: factory_query, AddRef: factory_add, Release: factory_release },
    CreateInstance: create,
    LockServer: keep,
});

unsafe extern "system" fn factory_query(this: This, iid: *const GUID, out: *mut *mut c_void) -> HRESULT {
    if iid.is_null() || out.is_null() {
        return E_POINTER;
    }
    let ours = *iid == IUnknown::IID || *iid == IClassFactory::IID;
    *out = if ours { this } else { null_mut() };
    if !ours {
        return E_NOINTERFACE;
    }
    factory_add(this);
    S_OK
}
unsafe extern "system" fn factory_add(_: This) -> u32 {
    ALIVE.fetch_add(1, AcqRel) + 1
}
unsafe extern "system" fn factory_release(_: This) -> u32 {
    ALIVE.fetch_sub(1, AcqRel) - 1
}

unsafe extern "system" fn create(_: This, wrapper: This, iid: *const GUID, out: *mut *mut c_void) -> HRESULT {
    if iid.is_null() || out.is_null() {
        return E_POINTER;
    }
    *out = null_mut();
    // Whoever wraps us has to start with our own identity.
    if !wrapper.is_null() && *iid != IUnknown::IID {
        return E_NOINTERFACE;
    }
    let m = Box::into_raw(Box::new(Mic {
        own: &OWN,
        apo: &APO,
        rt: &RT,
        config: &CONFIG,
        effects: &EFFECTS,
        outer: wrapper,
        refs: AtomicU32::new(1),
        ready: AtomicBool::new(false),
        locked: AtomicBool::new(false),
        broken: AtomicBool::new(false),
        engine: UnsafeCell::new(None),
    }));
    if wrapper.is_null() {
        (*m).outer = m as This;
    }
    ALIVE.fetch_add(1, AcqRel);
    let found = own_query(m as This, iid, out);
    own_release(m as This);
    found
}

unsafe extern "system" fn keep(_: This, on: BOOL) -> HRESULT {
    if on.as_bool() { ALIVE.fetch_add(1, AcqRel) } else { ALIVE.fetch_sub(1, AcqRel) };
    S_OK
}

/// # Safety
/// Called by COM.
#[no_mangle]
pub unsafe extern "system" fn DllGetClassObject(class: *const GUID, iid: *const GUID, out: *mut *mut c_void) -> HRESULT {
    if class.is_null() || out.is_null() {
        return E_POINTER;
    }
    *out = null_mut();
    if *class != CLSID {
        return CLASS_E_CLASSNOTAVAILABLE;
    }
    factory_query(&FACTORY as *const _ as This, iid, out)
}

#[no_mangle]
pub extern "system" fn DllCanUnloadNow() -> HRESULT {
    if ALIVE.load(Acquire) == 0 { S_OK } else { S_FALSE }
}
