//! Loads the finished DLL the way Windows does, wrapper object included.

use bareline_audio::link::{self, Link, MicSettings};
use bareline_audio::settings::Plugin;
use bareline_mic::CLSID;
use std::ffi::c_void;
use std::ptr::null_mut;
use std::sync::atomic::{AtomicU32, Ordering::*};
use windows::Win32::Foundation::{E_NOINTERFACE, S_OK};
use windows::Win32::Media::Audio::Apo::*;
use windows::Win32::Media::Audio::WAVEFORMATEX;
use windows::Win32::System::Com::IClassFactory;
use windows::core::*;

#[implement(IAudioMediaType)]
struct Format(UNCOMPRESSEDAUDIOFORMAT);
impl IAudioMediaType_Impl for Format_Impl {
    fn IsCompressedFormat(&self) -> Result<BOOL> {
        Ok(false.into())
    }
    fn IsEqual(&self, _: Ref<IAudioMediaType>) -> Result<u32> {
        Ok(0)
    }
    fn GetAudioFormat(&self) -> *mut WAVEFORMATEX {
        null_mut()
    }
    fn GetUncompressedAudioFormat(&self, out: *mut UNCOMPRESSEDAUDIOFORMAT) -> Result<()> {
        unsafe { *out = self.0 };
        Ok(())
    }
}

fn float(rate: f32, channels: u32) -> IAudioMediaType {
    Format(UNCOMPRESSEDAUDIOFORMAT {
        guidFormatType: GUID::from_u128(0x00000003_0000_0010_8000_00aa00389b71),
        dwSamplesPerFrame: channels,
        dwBytesPerSampleContainer: 4,
        dwValidBitsPerSample: 32,
        fFramesPerSecond: rate,
        dwChannelMask: 0,
    })
    .into()
}

/// Stands in for the object Windows wraps effects in.
#[repr(C)]
struct Wrapper {
    table: *const IUnknown_Vtbl,
    refs: AtomicU32,
    inner: *mut c_void,
}
unsafe extern "system" fn q(this: *mut c_void, iid: *const GUID, out: *mut *mut c_void) -> HRESULT {
    let w = &*(this as *const Wrapper);
    if *iid == IUnknown::IID {
        *out = this;
        a(this);
        return S_OK;
    }
    if w.inner.is_null() {
        return E_NOINTERFACE;
    }
    let t = &**(w.inner as *const *const IUnknown_Vtbl);
    (t.QueryInterface)(w.inner, iid, out)
}
unsafe extern "system" fn a(this: *mut c_void) -> u32 {
    (*(this as *const Wrapper)).refs.fetch_add(1, SeqCst) + 1
}
unsafe extern "system" fn r(this: *mut c_void) -> u32 {
    (*(this as *const Wrapper)).refs.fetch_sub(1, SeqCst) - 1
}
static TABLE: IUnknown_Vtbl = IUnknown_Vtbl { QueryInterface: q, AddRef: a, Release: r };

fn tone(rate: f32, channels: usize, frames: usize, from: usize) -> Vec<f32> {
    (0..frames * channels)
        .map(|i| (((from + i / channels) as f64 * 1000.0 / rate as f64).fract() * std::f64::consts::TAU).sin() as f32 * 0.1)
        .collect()
}

fn gain(db: f32) -> MicSettings {
    let values = [("ratio", 1.0), ("attack", 5.0), ("release", 50.0), ("makeup", db)];
    MicSettings {
        gain: 1.0,
        chain: vec![Plugin { kind: "comp".into(), on: true, values: values.map(|(k, v)| (k.to_string(), v)).into(), vst: None }],
        bands: vec![],
    }
}

#[test]
fn works_like_windows_uses_it() {
    // Keep clear of a real installation.
    let folder = std::env::temp_dir().join(format!("bareline-test-{}", std::process::id()));
    std::fs::create_dir_all(folder.join("Bareline")).unwrap();
    std::env::set_var("ProgramFiles", &folder);
    let shared = Link::create(&link::path()).unwrap();

    unsafe {
        let mut p = null_mut();
        bareline_mic::DllGetClassObject(&CLSID, &IClassFactory::IID, &mut p).ok().unwrap();
        let factory = IClassFactory::from_raw(p);
        let table = &**(factory.as_raw() as *const *const windows::Win32::System::Com::IClassFactory_Vtbl);

        for (rate, channels, block, wrapped) in
            [(44_100.0, 1, 441, true), (48_000.0, 2, 480, false), (96_000.0, 2, 960, true), (16_000.0, 1, 160, false), (44_100.0, 2, 448, true)]
        {
            shared.write(&gain(6.0));
            let mut w = Wrapper { table: &TABLE, refs: AtomicU32::new(1), inner: null_mut() };
            let outside = if wrapped { &mut w as *mut _ as *mut c_void } else { null_mut() };
            let mut inner = null_mut();
            (table.CreateInstance)(factory.as_raw(), outside, &IUnknown::IID, &mut inner).ok().unwrap();
            w.inner = inner;
            let entry = IUnknown::from_raw_borrowed(if wrapped { &outside } else { &inner }).unwrap();

            let apo: IAudioProcessingObject = entry.cast().unwrap();
            let config: IAudioProcessingObjectConfiguration = apo.cast().unwrap();
            let rt: IAudioProcessingObjectRT = config.cast().unwrap();
            let _: IAudioSystemEffects2 = rt.cast().unwrap();
            assert_eq!(apo.cast::<IUnknown>().unwrap(), rt.cast::<IUnknown>().unwrap());

            apo.Initialize(&[]).unwrap();
            let f = float(rate, channels);
            assert_eq!(apo.IsInputFormatSupported(None, &f).unwrap(), f);
            let d = APO_CONNECTION_DESCRIPTOR { u32MaxFrameCount: block, pFormat: std::mem::ManuallyDrop::new(Some(f.clone())), ..Default::default() };
            config.LockForProcess(&[&d], &[&d]).unwrap();

            let (n, c) = (block as usize, channels as usize);
            let mut heard: Vec<f32> = Vec::new();
            let mut run = |blocks: usize, at: &mut usize| {
                heard.clear();
                for _ in 0..blocks {
                    // In place, as Windows does it.
                    let mut buf = tone(rate, c, n, *at);
                    *at += n;
                    let i = APO_CONNECTION_PROPERTY { pBuffer: buf.as_mut_ptr() as usize, u32ValidFrameCount: block, u32BufferFlags: BUFFER_VALID, u32Signature: 0 };
                    let mut o = APO_CONNECTION_PROPERTY { u32ValidFrameCount: 0, ..i };
                    rt.APOProcess(1, &(&i as *const _), 1, &mut (&mut o as *mut _));
                    assert_eq!((o.u32ValidFrameCount, o.u32BufferFlags), (block, BUFFER_VALID));
                    heard.extend(buf.iter().step_by(c));
                }
                let tail = &heard[heard.len() / 2..];
                let peak = tail.iter().fold(0.0f32, |m, s| m.max(s.abs()));
                // A clean sine: every sample follows from the two before.
                let k = 2.0 * (std::f64::consts::TAU * 1000.0 / rate as f64).cos();
                let rough = tail.windows(3).map(|w| (w[2] as f64 - k * w[1] as f64 + w[0] as f64).abs()).fold(0.0, f64::max);
                (peak, rough)
            };
            let mut at = 0;
            let (peak, rough) = run(100, &mut at);
            assert!((peak - 0.2).abs() < 0.004, "{rate} Hz: {peak}");
            assert!(rough < 1e-3, "{rate} Hz: {rough}");

            // Settings change while it is running.
            shared.write(&gain(0.0));
            std::thread::sleep(std::time::Duration::from_millis(150));
            let (peak, _) = run(100, &mut at);
            assert!((peak - 0.1).abs() < 0.002, "{rate} Hz after a change: {peak}");
            assert!(shared.shared().beat.load(Relaxed) > 0);

            config.UnlockForProcess().unwrap();
            assert!(config.UnlockForProcess().is_err());
            drop((apo, config, rt, d, f));
            let t = &**(inner as *const *const IUnknown_Vtbl);
            assert_eq!((t.Release)(inner), 0, "leaked a reference");
            assert_eq!(w.refs.load(SeqCst), 1);
        }
        drop(factory);
        assert_eq!(bareline_mic::DllCanUnloadNow(), S_OK);
    }
    drop(shared);
    let _ = std::fs::remove_dir_all(folder);
}

/// With Bareline running plugins for it, and when Bareline then disappears.
#[test]
fn takes_the_detour_and_comes_back() {
    use bareline_audio::detour::Detour;
    use bareline_audio::dsp::Frame;
    use bareline_audio::settings::{Chain, Vst};
    use bareline_audio::vst::{plug_in, Processor};
    use bareline_mic::engine::Engine;
    struct Double;
    impl Processor for Double {
        fn process(&mut self, block: &mut [Frame]) {
            block.iter_mut().for_each(|f| *f = f.map(|s| s * 2.0));
        }
    }
    let file = std::env::temp_dir().join(format!("bareline-detour-{}.bin", std::process::id()));
    let link = std::sync::Arc::new(Link::create(&file).unwrap());
    let vst = Plugin {
        kind: "vst".into(),
        on: true,
        values: Default::default(),
        vst: Some(Vst { key: "a".into(), path: String::new(), name: String::new() }),
    };
    link.write(&MicSettings { gain: 1.0, chain: vec![vst.clone()], bands: vec![] });
    let slot = plug_in(Box::new(Double));
    let mut engine = Engine::new(file.clone(), 44_100.0, 1, 441);
    let mut at = 0;
    let mut late = std::time::Instant::now();
    let mut run = |blocks: usize| {
        let (mut peak, mut step, mut last) = (0.0f32, 0.0f32, None);
        for b in 0..blocks {
            // At the speed of a real microphone.
            late += std::time::Duration::from_millis(10);
            std::thread::sleep(late.saturating_duration_since(std::time::Instant::now()));
            let mut buf = tone(44_100.0, 1, 441, at);
            at += 441;
            unsafe { engine.process(buf.as_ptr(), buf.as_mut_ptr(), 441) };
            for s in buf {
                step = step.max(last.map_or(0.0, |l: f32| (s - l).abs()));
                last = Some(s);
                if b > blocks / 2 {
                    peak = peak.max(s.abs());
                }
            }
        }
        (peak, step)
    };
    let (peak, _) = run(20);
    assert!((peak - 0.1).abs() < 0.002, "alone: {peak}");
    let detour = Detour::start(link.clone(), &Chain::new(&[vst], &[], |_| slot));
    let (peak, step) = run(100);
    assert!((peak - 0.2).abs() < 0.004, "with plugins: {peak}");
    // Doubled, a clean 1 kHz moves 0.0285 per sample at most.
    assert!(step < 0.03, "clicked by {step}");
    drop(detour);
    let (peak, step) = run(40);
    assert!((peak - 0.1).abs() < 0.002, "alone again: {peak}");
    assert!(step < 0.25, "jumped by {step}");
    drop(engine);
    drop(link);
    let _ = std::fs::remove_file(file);
}
