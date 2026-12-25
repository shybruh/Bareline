//! Windows' own AAC encoder, for one stereo track. Unlike others it adds no
//! silence in front, so packets start where their samples did.

use crate::encoder::Mf;
use std::mem::ManuallyDrop;
use windows::Win32::Media::MediaFoundation::*;
use windows::Win32::System::Com::{CoCreateInstance, CLSCTX_INPROC_SERVER};
use windows_core::{Result, GUID};

/// Samples in one packet.
pub const FRAME: usize = 1024;
/// Describes the stream to decoders: AAC-LC, 48 kHz, stereo.
pub const CONFIG: [u8; 2] = [0x11, 0x90];
pub const BITRATE: u32 = 192_000;

const ENCODER: GUID = GUID::from_u128(0x93af0c51_2275_45d2_a35b_f2ba21caed00);

pub struct Aac {
    mft: IMFTransform,
    fed: i64,
    _mf: Mf,
}

impl Aac {
    /// `rate` is 96, 128, 160 or 192 thousand bits per second.
    pub fn new(rate: u32) -> Result<Self> {
        unsafe {
            let mf = Mf::start()?;
            let mft: IMFTransform = CoCreateInstance(&ENCODER, None, CLSCTX_INPROC_SERVER)?;
            let kind = |sub: &GUID, bytes: u32| -> Result<IMFMediaType> {
                let t = MFCreateMediaType()?;
                t.SetGUID(&MF_MT_MAJOR_TYPE, &MFMediaType_Audio)?;
                t.SetGUID(&MF_MT_SUBTYPE, sub)?;
                t.SetUINT32(&MF_MT_AUDIO_BITS_PER_SAMPLE, 16)?;
                t.SetUINT32(&MF_MT_AUDIO_SAMPLES_PER_SECOND, 48_000)?;
                t.SetUINT32(&MF_MT_AUDIO_NUM_CHANNELS, 2)?;
                t.SetUINT32(&MF_MT_AUDIO_AVG_BYTES_PER_SECOND, bytes)?;
                Ok(t)
            };
            let pcm = kind(&MFAudioFormat_PCM, 192_000)?;
            pcm.SetUINT32(&MF_MT_AUDIO_BLOCK_ALIGNMENT, 4)?;
            mft.SetInputType(0, &pcm, 0)?;
            mft.SetOutputType(0, &kind(&MFAudioFormat_AAC, rate / 8)?, 0)?;
            mft.ProcessMessage(MFT_MESSAGE_NOTIFY_BEGIN_STREAMING, 0)?;
            Ok(Self { mft, fed: 0, _mf: mf })
        }
    }

    /// Takes one packet's worth of sound. Packets come out in order, later.
    pub fn put(&mut self, pcm: &[[i16; 2]; FRAME], mut sink: impl FnMut(Vec<u8>)) -> Result<()> {
        unsafe {
            let bytes = size_of_val(pcm);
            let buffer = MFCreateMemoryBuffer(bytes as u32)?;
            let mut p = std::ptr::null_mut();
            buffer.Lock(&mut p, None, None)?;
            std::ptr::copy_nonoverlapping(pcm.as_ptr() as *const u8, p, bytes);
            buffer.Unlock()?;
            buffer.SetCurrentLength(bytes as u32)?;
            let sample = MFCreateSample()?;
            sample.AddBuffer(&buffer)?;
            sample.SetSampleTime(self.fed * 10_000_000 / 48_000)?;
            sample.SetSampleDuration(FRAME as i64 * 10_000_000 / 48_000)?;
            self.fed += FRAME as i64;
            self.mft.ProcessInput(0, &sample, 0)?;
            loop {
                let sample = MFCreateSample()?;
                sample.AddBuffer(&MFCreateMemoryBuffer(8192)?)?;
                let mut out = [MFT_OUTPUT_DATA_BUFFER { pSample: ManuallyDrop::new(Some(sample)), ..Default::default() }];
                let mut status = 0;
                let done = self.mft.ProcessOutput(0, &mut out, &mut status);
                let sample = ManuallyDrop::take(&mut out[0].pSample);
                drop(ManuallyDrop::take(&mut out[0].pEvents));
                match done {
                    Err(e) if e.code() == MF_E_TRANSFORM_NEED_MORE_INPUT => return Ok(()),
                    r => r?,
                }
                let buffer = sample.expect("ours").ConvertToContiguousBuffer()?;
                let (mut p, mut len) = (std::ptr::null_mut(), 0);
                buffer.Lock(&mut p, None, Some(&mut len))?;
                let data = std::slice::from_raw_parts(p, len as usize).to_vec();
                buffer.Unlock()?;
                sink(data);
            }
        }
    }
}
