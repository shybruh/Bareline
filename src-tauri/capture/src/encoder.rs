//! The video encoder on the graphics card, whichever brand it is.

use crate::gpu::{Gpu, IN_FLIGHT};
use crate::Time;
use std::mem::ManuallyDrop;
use std::sync::Arc;
use std::thread;
use std::time::{Duration, Instant};
use windows::Win32::Graphics::Direct3D11::ID3D11Texture2D;
use windows::Win32::Media::MediaFoundation::*;
use windows::Win32::System::Com::CoTaskMemFree;
use windows::Win32::System::Variant::VARIANT;
use windows_core::{Error, Interface, Result, GUID};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Codec {
    H264,
    Hevc,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Format {
    pub codec: Codec,
    pub size: (u32, u32),
    pub fps: u32,
    /// Bits per second.
    pub rate: u32,
}

impl Format {
    pub fn label(&self) -> String {
        let codec = if self.codec == Codec::H264 { "H.264" } else { "HEVC" };
        format!("{}x{} {codec}, {} fps, {} Mbps", self.size.0, self.size.1, self.fps, self.rate / 1_000_000)
    }
}

/// How an encoder will be used.
#[derive(Clone, Copy, Debug, Default)]
pub struct Use {
    /// The rate will change along the way.
    pub steer: bool,
    /// Speed over looks.
    pub fast: bool,
}

/// One compressed picture.
#[derive(Clone)]
pub struct Unit {
    pub at: Time,
    /// A clip can start here.
    pub key: bool,
    /// Pieces with start codes between them ("Annex B").
    pub data: Arc<[u8]>,
}

/// Media Foundation, for as long as something needs it.
pub struct Mf;
impl Mf {
    pub fn start() -> Result<Self> {
        unsafe { MFStartup(MF_VERSION, MFSTARTUP_LITE)? };
        Ok(Self)
    }
}
impl Drop for Mf {
    fn drop(&mut self) {
        unsafe {
            let _ = MFShutdown();
        }
    }
}

pub struct Encoder {
    mft: IMFTransform,
    events: IMFMediaEventGenerator,
    api: Option<ICodecAPI>,
    format: Format,
    wants: u32,
    inside: usize,
    drained: bool,
    last: Time,
    /// Parameter sets, for encoders that don't repeat them.
    header: Vec<u8>,
    pub name: String,
    _manager: IMFDXGIDeviceManager,
    _mf: Mf,
}

fn pair(a: u32, b: u32) -> u64 {
    (a as u64) << 32 | b as u64
}

fn kind(codec: Codec) -> GUID {
    match codec {
        Codec::H264 => MFVideoFormat_H264,
        Codec::Hevc => MFVideoFormat_HEVC,
    }
}

/// Every encoder on a graphics card that makes this kind of video.
unsafe fn find(kind: GUID) -> Result<Vec<IMFActivate>> {
    let input = MFT_REGISTER_TYPE_INFO { guidMajorType: MFMediaType_Video, guidSubtype: MFVideoFormat_NV12 };
    let output = MFT_REGISTER_TYPE_INFO { guidMajorType: MFMediaType_Video, guidSubtype: kind };
    let (mut found, mut count) = (std::ptr::null_mut(), 0);
    MFTEnumEx(
        MFT_CATEGORY_VIDEO_ENCODER,
        MFT_ENUM_FLAG_HARDWARE | MFT_ENUM_FLAG_SORTANDFILTER,
        Some(&input),
        Some(&output),
        &mut found,
        &mut count,
    )?;
    let all: Vec<IMFActivate> = std::slice::from_raw_parts_mut(found, count as usize).iter_mut().filter_map(|a| a.take()).collect();
    CoTaskMemFree(Some(found as _));
    Ok(all)
}

unsafe fn name(a: &IMFActivate) -> String {
    let mut name = [0u16; 128];
    let mut len = 0;
    let _ = a.GetString(&MFT_FRIENDLY_NAME_Attribute, &mut name, Some(&mut len));
    String::from_utf16_lossy(&name[..len as usize])
}

/// Names of all encoders for this codec, whether they work or not.
pub fn names(codec: Codec) -> Vec<String> {
    let look = || unsafe {
        let _mf = Mf::start()?;
        Result::Ok(find(kind(codec))?.iter().map(|a| name(a)).collect())
    };
    look().unwrap_or_default()
}

impl Encoder {
    /// With a full picture every `gap` seconds.
    pub fn new(gpu: &Gpu, format: Format, gap: u32, how: Use) -> Result<Self> {
        unsafe {
            let mf = Mf::start()?;
            let kind = kind(format.codec);
            let all = find(kind)?;

            let (mut token, mut manager) = (0, None);
            MFCreateDXGIDeviceManager(&mut token, &mut manager)?;
            let manager = manager.unwrap();
            manager.ResetDevice(&gpu.device, token)?;

            // With two graphics cards, only one of them accepts our device.
            let mut error = Error::from(MF_E_TOPO_CODEC_NOT_FOUND);
            for a in all {
                match Self::set_up(&a, &manager, format, gap, how, kind) {
                    Ok(mft) => {
                        return Ok(Self {
                            events: mft.cast()?,
                            api: mft.cast().ok(),
                            mft,
                            format,
                            wants: 0,
                            inside: 0,
                            drained: false,
                            last: 0,
                            header: Vec::new(),
                            name: name(&a),
                            _manager: manager,
                            _mf: mf,
                        });
                    }
                    Err(e) => {
                        let _ = a.ShutdownObject();
                        error = e;
                    }
                }
            }
            Err(error)
        }
    }

    unsafe fn set_up(a: &IMFActivate, manager: &IMFDXGIDeviceManager, f: Format, gap: u32, how: Use, kind: GUID) -> Result<IMFTransform> {
        let mft: IMFTransform = a.ActivateObject()?;
        mft.GetAttributes()?.SetUINT32(&MF_TRANSFORM_ASYNC_UNLOCK, 1)?;
        mft.ProcessMessage(MFT_MESSAGE_SET_D3D_MANAGER, manager.as_raw() as usize)?;
        let api: Option<ICodecAPI> = mft.cast().ok();
        let tell = |what: &GUID, v: VARIANT| {
            if let Some(api) = &api {
                let _ = api.SetValue(what, &v);
            }
        };
        // NVIDIA's ignores changes to the rate in the other mode, but says that
        // they worked.
        let mode = if how.steer { eAVEncCommonRateControlMode_CBR } else { eAVEncCommonRateControlMode_PeakConstrainedVBR };
        tell(&CODECAPI_AVEncCommonRateControlMode, VARIANT::from(mode.0 as u32));
        tell(&CODECAPI_AVEncCommonMeanBitRate, VARIANT::from(f.rate));
        tell(&CODECAPI_AVEncCommonMaxBitRate, VARIANT::from(f.rate / 2 * 3));
        tell(&CODECAPI_AVEncMPVGOPSize, VARIANT::from(f.fps * gap));
        if how.fast {
            tell(&CODECAPI_AVEncCommonQualityVsSpeed, VARIANT::from(0u32));
        }
        // These would come out of order.
        tell(&CODECAPI_AVEncMPVDefaultBPictureCount, VARIANT::from(0u32));

        let kinds = |sub: &GUID| -> Result<IMFMediaType> {
            let t = MFCreateMediaType()?;
            t.SetGUID(&MF_MT_MAJOR_TYPE, &MFMediaType_Video)?;
            t.SetGUID(&MF_MT_SUBTYPE, sub)?;
            t.SetUINT64(&MF_MT_FRAME_SIZE, pair(f.size.0, f.size.1))?;
            t.SetUINT64(&MF_MT_FRAME_RATE, pair(f.fps, 1))?;
            t.SetUINT64(&MF_MT_PIXEL_ASPECT_RATIO, pair(1, 1))?;
            t.SetUINT32(&MF_MT_INTERLACE_MODE, MFVideoInterlace_Progressive.0 as u32)?;
            t.SetUINT32(&MF_MT_VIDEO_NOMINAL_RANGE, MFNominalRange_16_235.0 as u32)?;
            t.SetUINT32(&MF_MT_YUV_MATRIX, MFVideoTransferMatrix_BT709.0 as u32)?;
            t.SetUINT32(&MF_MT_VIDEO_PRIMARIES, MFVideoPrimaries_BT709.0 as u32)?;
            t.SetUINT32(&MF_MT_TRANSFER_FUNCTION, MFVideoTransFunc_709.0 as u32)?;
            Ok(t)
        };
        let out = kinds(&kind)?;
        out.SetUINT32(&MF_MT_AVG_BITRATE, f.rate)?;
        let profile = if f.codec == Codec::H264 { eAVEncH264VProfile_High.0 } else { eAVEncH265VProfile_Main_420_8.0 };
        out.SetUINT32(&MF_MT_MPEG2_PROFILE, profile as u32)?;
        mft.SetOutputType(0, &out, 0)?;
        mft.SetInputType(0, &kinds(&MFVideoFormat_NV12)?, 0)?;
        mft.ProcessMessage(MFT_MESSAGE_NOTIFY_BEGIN_STREAMING, 0)?;
        mft.ProcessMessage(MFT_MESSAGE_NOTIFY_START_OF_STREAM, 0)?;
        Ok(mft)
    }

    pub fn format(&self) -> Format {
        self.format
    }

    /// Changes the bits per second from here on. Needs `Use::steer`.
    pub fn steer(&self, rate: u32) {
        if let Some(api) = &self.api {
            unsafe {
                let _ = api.SetValue(&CODECAPI_AVEncCommonMaxBitRate, &VARIANT::from(rate / 2 * 3));
                let _ = api.SetValue(&CODECAPI_AVEncCommonMeanBitRate, &VARIANT::from(rate));
            }
        }
    }

    pub fn ready(&self) -> bool {
        self.wants > 0 && self.inside < IN_FLIGHT
    }

    /// Only when `ready`.
    pub fn put(&mut self, picture: &ID3D11Texture2D, at: Time) -> Result<()> {
        unsafe {
            let buffer = MFCreateDXGISurfaceBuffer(&ID3D11Texture2D::IID, picture, 0, false)?;
            let len = buffer.cast::<IMF2DBuffer>()?.GetContiguousLength()?;
            buffer.SetCurrentLength(len)?;
            let sample = MFCreateSample()?;
            sample.AddBuffer(&buffer)?;
            // Time always moves forward, or encoders get upset.
            self.last = at.max(self.last + 1);
            sample.SetSampleTime(self.last)?;
            sample.SetSampleDuration(crate::SECOND / self.format.fps as i64)?;
            self.mft.ProcessInput(0, &sample, 0)?;
            self.wants -= 1;
            self.inside += 1;
            Ok(())
        }
    }

    /// Collects whatever is finished.
    pub fn take(&mut self, mut sink: impl FnMut(Unit)) -> Result<()> {
        unsafe {
            loop {
                let event = match self.events.GetEvent(MF_EVENT_FLAG_NO_WAIT) {
                    Ok(e) => e,
                    Err(e) if e.code() == MF_E_NO_EVENTS_AVAILABLE => return Ok(()),
                    Err(e) => return Err(e),
                };
                self.handle(event, &mut sink)?;
            }
        }
    }

    /// Collects whatever finishes until there is room for another picture.
    pub fn wait(&mut self, mut sink: impl FnMut(Unit)) -> Result<()> {
        while !self.ready() {
            let event = unsafe { self.events.GetEvent(MEDIA_EVENT_GENERATOR_GET_EVENT_FLAGS(0))? };
            self.handle(event, &mut sink)?;
        }
        Ok(())
    }

    fn handle(&mut self, event: IMFMediaEvent, sink: &mut impl FnMut(Unit)) -> Result<()> {
        unsafe {
            event.GetStatus()?.ok()?;
            let kind = MF_EVENT_TYPE(event.GetType()? as i32);
            if kind == METransformNeedInput {
                self.wants += 1;
            } else if kind == METransformHaveOutput {
                if let Some(unit) = self.output()? {
                    sink(unit);
                }
            } else if kind == METransformDrainComplete {
                self.drained = true;
            }
            Ok(())
        }
    }

    unsafe fn output(&mut self) -> Result<Option<Unit>> {
        let mut out = [MFT_OUTPUT_DATA_BUFFER::default()];
        let mut status = 0;
        let done = self.mft.ProcessOutput(0, &mut out, &mut status);
        let sample = ManuallyDrop::take(&mut out[0].pSample);
        drop(ManuallyDrop::take(&mut out[0].pEvents));
        if let Err(e) = done {
            if e.code() == MF_E_TRANSFORM_STREAM_CHANGE {
                let kind = self.mft.GetOutputAvailableType(0, 0)?;
                self.mft.SetOutputType(0, &kind, 0)?;
                return Ok(None);
            }
            return Err(e);
        }
        self.inside = self.inside.saturating_sub(1);
        let Some(sample) = sample else {
            return Ok(None);
        };
        let key = sample.GetUINT32(&MFSampleExtension_CleanPoint).unwrap_or(0) != 0;
        let buffer = sample.ConvertToContiguousBuffer()?;
        let (mut p, mut len) = (std::ptr::null_mut(), 0);
        buffer.Lock(&mut p, None, Some(&mut len))?;
        let mut data = std::slice::from_raw_parts(p, len as usize).to_vec();
        buffer.Unlock()?;
        if key && !crate::mp4::has_header(self.format.codec, &data) {
            if self.header.is_empty() {
                let kind = self.mft.GetOutputCurrentType(0)?;
                let mut header = vec![0; kind.GetBlobSize(&MF_MT_MPEG_SEQUENCE_HEADER)? as usize];
                kind.GetBlob(&MF_MT_MPEG_SEQUENCE_HEADER, &mut header, None)?;
                self.header = header;
            }
            data = [&self.header[..], &data].concat();
        }
        Ok(Some(Unit { at: sample.GetSampleTime()?, key, data: data.into() }))
    }

    /// Waits for everything that is still inside. Nothing can be added after.
    pub fn finish(&mut self, mut sink: impl FnMut(Unit)) -> Result<()> {
        if self.drained {
            return Ok(());
        }
        unsafe {
            self.mft.ProcessMessage(MFT_MESSAGE_NOTIFY_END_OF_STREAM, 0)?;
            self.mft.ProcessMessage(MFT_MESSAGE_COMMAND_DRAIN, 0)?;
        }
        let since = Instant::now();
        while !self.drained && since.elapsed() < Duration::from_secs(1) {
            self.take(&mut sink)?;
            thread::sleep(Duration::from_millis(2));
        }
        self.drained = true;
        Ok(())
    }
}

impl Drop for Encoder {
    fn drop(&mut self) {
        // NVIDIA's encoder crashes if it is let go with work still queued, so
        // have it finish, and give its threads a moment to leave.
        let _ = self.finish(drop);
        unsafe {
            let _ = self.mft.ProcessMessage(MFT_MESSAGE_NOTIFY_END_STREAMING, 0);
            thread::sleep(Duration::from_millis(50));
            if let Ok(s) = self.mft.cast::<IMFShutdown>() {
                let _ = s.Shutdown();
            }
        }
    }
}
