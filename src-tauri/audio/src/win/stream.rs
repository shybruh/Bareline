use super::devices;
use super::RATE;
use std::mem::ManuallyDrop;
use std::sync::mpsc;
use std::time::Duration;
use windows::Win32::Foundation::{CloseHandle, HANDLE, WAIT_OBJECT_0};
use windows::Win32::Media::Audio::*;
use windows::Win32::Media::KernelStreaming::WAVE_FORMAT_EXTENSIBLE;
use windows::Win32::Media::Multimedia::{KSDATAFORMAT_SUBTYPE_IEEE_FLOAT, WAVE_FORMAT_IEEE_FLOAT};
use windows::Win32::System::Com::StructuredStorage::{PROPVARIANT, PROPVARIANT_0, PROPVARIANT_0_0, PROPVARIANT_0_0_0};
use windows::Win32::System::Com::{CoTaskMemFree, StringFromIID, BLOB, CLSCTX_ALL};
use windows::Win32::System::Threading::{CreateEventW, WaitForSingleObject};
use windows::Win32::System::Variant::VT_BLOB;
use windows_core::{implement, Interface, Ref, Result, GUID, HRESULT, PCWSTR};

/// One stereo frame.
pub type Frame = [f32; 2];

fn format() -> WAVEFORMATEX {
    WAVEFORMATEX {
        wFormatTag: WAVE_FORMAT_IEEE_FLOAT as u16,
        nChannels: 2,
        nSamplesPerSec: RATE,
        nAvgBytesPerSec: RATE * 8,
        nBlockAlign: 8,
        wBitsPerSample: 32,
        cbSize: 0,
    }
}

/// 7.1, so surround games keep their full level. Windows' own fold-down to
/// stereo turns everything down by 13 dB, stereo sound included.
fn surround() -> WAVEFORMATEXTENSIBLE {
    WAVEFORMATEXTENSIBLE {
        Format: WAVEFORMATEX {
            wFormatTag: WAVE_FORMAT_EXTENSIBLE as u16,
            nChannels: 8,
            nAvgBytesPerSec: RATE * 32,
            nBlockAlign: 32,
            cbSize: 22,
            ..format()
        },
        Samples: WAVEFORMATEXTENSIBLE_0 { wValidBitsPerSample: 32 },
        dwChannelMask: 0x63F,
        SubFormat: KSDATAFORMAT_SUBTYPE_IEEE_FLOAT,
    }
}

/// Front, centre and side/back at -3 dB. Order: FL FR C LFE BL BR SL SR.
fn fold(s: &[f32; 8]) -> Frame {
    const K: f32 = std::f32::consts::FRAC_1_SQRT_2;
    let mid = (s[2] + s[3]) * K;
    [s[0] + mid + (s[4] + s[6]) * K, s[1] + mid + (s[5] + s[7]) * K]
}

const CONVERT: u32 = AUDCLNT_STREAMFLAGS_AUTOCONVERTPCM | AUDCLNT_STREAMFLAGS_SRC_DEFAULT_QUALITY;

struct Event(HANDLE);
// Event handles can be used from any thread.
unsafe impl Send for Event {}

impl Event {
    fn new() -> Result<Self> {
        unsafe { Ok(Self(CreateEventW(None, false, false, None)?)) }
    }
    fn wait(&self, ms: u32) -> bool {
        unsafe { WaitForSingleObject(self.0, ms) == WAIT_OBJECT_0 }
    }
}
impl Drop for Event {
    fn drop(&mut self) {
        unsafe {
            let _ = CloseHandle(self.0);
        }
    }
}

/// Reads audio from a microphone or from what one app is playing.
pub struct Capture {
    client: IAudioClient,
    reader: IAudioCaptureClient,
    event: Event,
    surround: bool,
}

impl Capture {
    /// Records the default microphone and moves along when that changes.
    pub fn follow_default() -> Result<Self> {
        Self::start(activate_default(&DEVINTERFACE_AUDIO_CAPTURE)?, CONVERT, false)
    }

    pub fn microphone(device: &str) -> Result<Self> {
        let client: IAudioClient = unsafe { devices::open(device)?.Activate(CLSCTX_ALL, None)? };
        Self::start(client, CONVERT, false)
    }

    /// Like apps that ask Windows to leave the sound alone, or to treat it as
    /// a call.
    pub fn microphone_as(device: &str, raw: bool, call: bool) -> Result<Self> {
        let client: IAudioClient2 = unsafe { devices::open(device)?.Activate(CLSCTX_ALL, None)? };
        let wish = AudioClientProperties {
            cbSize: size_of::<AudioClientProperties>() as u32,
            bIsOffload: false.into(),
            eCategory: if call { AudioCategory_Communications } else { AudioCategory_Other },
            Options: if raw { AUDCLNT_STREAMOPTIONS_RAW } else { AUDCLNT_STREAMOPTIONS_NONE },
        };
        unsafe { client.SetClientProperties(&wish)? };
        Self::start(client.cast()?, CONVERT, false)
    }

    /// Everything a process and its children play, on any device.
    pub fn app(pid: u32) -> Result<Self> {
        Self::start(activate_process_loopback(pid)?, AUDCLNT_STREAMFLAGS_LOOPBACK | CONVERT, true)
    }

    fn start(client: IAudioClient, flags: u32, surround: bool) -> Result<Self> {
        unsafe {
            let format = if surround { self::surround() } else { WAVEFORMATEXTENSIBLE { Format: format(), ..Default::default() } };
            let event = Event::new()?;
            client.Initialize(
                AUDCLNT_SHAREMODE_SHARED,
                flags | AUDCLNT_STREAMFLAGS_EVENTCALLBACK,
                200_000, // 20 ms, in 100 ns units
                0,
                &format as *const _ as *const WAVEFORMATEX,
                None,
            )?;
            client.SetEventHandle(event.0)?;
            let reader = client.GetService()?;
            client.Start()?;
            Ok(Self { client, reader, event, surround })
        }
    }

    /// Waits for audio and hands over whatever arrived. Silence may send nothing.
    pub fn read(&self, timeout_ms: u32, mut sink: impl FnMut(&[Frame])) -> Result<()> {
        const QUIET: [Frame; 480] = [[0.0; 2]; 480];
        self.event.wait(timeout_ms);
        unsafe {
            while self.reader.GetNextPacketSize()? > 0 {
                let (mut data, mut frames, mut flags) = (std::ptr::null_mut(), 0, 0);
                self.reader.GetBuffer(&mut data, &mut frames, &mut flags, None, None)?;
                if flags & AUDCLNT_BUFFERFLAGS_SILENT.0 as u32 != 0 || data.is_null() {
                    let mut left = frames as usize;
                    while left > 0 {
                        let n = left.min(QUIET.len());
                        sink(&QUIET[..n]);
                        left -= n;
                    }
                } else if self.surround {
                    let all = std::slice::from_raw_parts(data as *const [f32; 8], frames as usize);
                    let mut out = [[0.0; 2]; 480];
                    for part in all.chunks(out.len()) {
                        for (o, s) in out.iter_mut().zip(part) {
                            *o = fold(s);
                        }
                        sink(&out[..part.len()]);
                    }
                } else {
                    sink(std::slice::from_raw_parts(data as *const Frame, frames as usize));
                }
                self.reader.ReleaseBuffer(frames)?;
            }
        }
        Ok(())
    }
}

impl Drop for Capture {
    fn drop(&mut self) {
        unsafe {
            let _ = self.client.Stop();
        }
    }
}

/// Plays audio to a device.
pub struct Playback {
    client: IAudioClient,
    writer: IAudioRenderClient,
    event: Event,
    size: u32,
}

impl Playback {
    pub fn open(device: &str) -> Result<Self> {
        Self::start(unsafe { devices::open(device)?.Activate(CLSCTX_ALL, None)? })
    }

    /// Plays to the default device and lets Windows move it when that changes.
    pub fn follow_default() -> Result<Self> {
        Self::start(activate_default(&DEVINTERFACE_AUDIO_RENDER)?)
    }

    fn start(client: IAudioClient) -> Result<Self> {
        unsafe {
            let event = Event::new()?;
            client.Initialize(
                AUDCLNT_SHAREMODE_SHARED,
                CONVERT | AUDCLNT_STREAMFLAGS_EVENTCALLBACK,
                0, // smallest buffer the device allows
                0,
                &format(),
                None,
            )?;
            client.SetEventHandle(event.0)?;
            let size = client.GetBufferSize()?;
            let writer = client.GetService()?;
            let out = Self { client, writer, event, size };
            out.resume()?;
            Ok(out)
        }
    }

    /// Stops the device, so it doesn't keep the PC awake.
    pub fn pause(&self) -> Result<()> {
        unsafe {
            self.client.Stop()?;
            self.client.Reset()
        }
    }

    /// Starts from a full buffer of silence, so the first wake-up isn't late.
    pub fn resume(&self) -> Result<()> {
        unsafe {
            self.writer.GetBuffer(self.size)?;
            self.writer.ReleaseBuffer(self.size, AUDCLNT_BUFFERFLAGS_SILENT.0 as u32)?;
            self.client.Start()
        }
    }

    /// Waits until the device wants audio, then lets `fill` write it.
    pub fn write(&self, timeout_ms: u32, fill: impl FnOnce(&mut [Frame])) -> Result<()> {
        self.event.wait(timeout_ms);
        unsafe {
            let free = self.size - self.client.GetCurrentPadding()?;
            if free > 0 {
                let data = self.writer.GetBuffer(free)?;
                fill(std::slice::from_raw_parts_mut(data as *mut Frame, free as usize));
                self.writer.ReleaseBuffer(free, 0)?;
            }
        }
        Ok(())
    }

    pub fn buffer_frames(&self) -> u32 {
        self.size
    }
}

impl Drop for Playback {
    fn drop(&mut self) {
        unsafe {
            let _ = self.client.Stop();
        }
    }
}

#[implement(IActivateAudioInterfaceCompletionHandler)]
struct Done(mpsc::Sender<()>);

impl IActivateAudioInterfaceCompletionHandler_Impl for Done_Impl {
    fn ActivateCompleted(&self, _: Ref<IActivateAudioInterfaceAsyncOperation>) -> Result<()> {
        let _ = self.0.send(());
        Ok(())
    }
}

fn activate_default(kind: &GUID) -> Result<IAudioClient> {
    unsafe {
        let path = StringFromIID(kind)?;
        let client = activate(PCWSTR(path.0), None);
        CoTaskMemFree(Some(path.0 as _));
        client
    }
}

fn activate_process_loopback(pid: u32) -> Result<IAudioClient> {
    let mut params = AUDIOCLIENT_ACTIVATION_PARAMS {
        ActivationType: AUDIOCLIENT_ACTIVATION_TYPE_PROCESS_LOOPBACK,
        Anonymous: AUDIOCLIENT_ACTIVATION_PARAMS_0 {
            ProcessLoopbackParams: AUDIOCLIENT_PROCESS_LOOPBACK_PARAMS {
                TargetProcessId: pid,
                ProcessLoopbackMode: PROCESS_LOOPBACK_MODE_INCLUDE_TARGET_PROCESS_TREE,
            },
        },
    };
    // The blob borrows `params`, so it must never be freed as if it were owned.
    let prop = ManuallyDrop::new(PROPVARIANT {
        Anonymous: PROPVARIANT_0 {
            Anonymous: ManuallyDrop::new(PROPVARIANT_0_0 {
                vt: VT_BLOB,
                wReserved1: 0,
                wReserved2: 0,
                wReserved3: 0,
                Anonymous: PROPVARIANT_0_0_0 {
                    blob: BLOB {
                        cbSize: std::mem::size_of_val(&params) as u32,
                        pBlobData: &mut params as *mut _ as *mut u8,
                    },
                },
            }),
        },
    });
    // Waits for completion, so `params` outlives every read of it.
    activate(VIRTUAL_AUDIO_DEVICE_PROCESS_LOOPBACK, Some(&prop))
}

fn activate(path: PCWSTR, params: Option<&PROPVARIANT>) -> Result<IAudioClient> {
    let (tx, rx) = mpsc::channel();
    let handler: IActivateAudioInterfaceCompletionHandler = Done(tx).into();
    unsafe {
        let op = ActivateAudioInterfaceAsync(
            path,
            &IAudioClient::IID,
            params.map(|p| p as *const _),
            &handler,
        )?;
        while rx.recv_timeout(Duration::from_secs(1)) == Err(mpsc::RecvTimeoutError::Timeout) {}
        let (mut status, mut client) = (HRESULT(0), None);
        op.GetActivateResult(&mut status, &mut client)?;
        status.ok()?;
        client.ok_or_else(windows_core::Error::empty)?.cast()
    }
}
