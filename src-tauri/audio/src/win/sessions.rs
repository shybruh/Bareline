//! Which apps are playing sound, and control over how loud Windows plays them.

use super::devices;
use windows::Win32::Media::Audio::*;
use windows::Win32::System::Com::{CoTaskMemFree, CLSCTX_ALL};
use windows_core::{Interface, Result};

/// One app's sound on one device.
pub struct Session {
    pub pid: u32,
    /// Unique to this session; a restarted app gets a new one.
    pub key: String,
    /// Playing right now, not just open.
    pub active: bool,
    channels: IChannelAudioVolume,
}

// Session objects are free-threaded.
unsafe impl Send for Session {}

impl Session {
    /// Scales what Windows plays, on top of the volume the user has set.
    pub fn set_gain(&self, gain: f32) -> Result<()> {
        unsafe {
            let n = self.channels.GetChannelCount()?;
            self.channels.SetAllVolumes(&vec![gain; n as usize], std::ptr::null())
        }
    }

    pub fn gain(&self) -> Result<f32> {
        unsafe { self.channels.GetChannelVolume(0) }
    }
}

/// Every app session on every plugged-in output, except our own.
pub fn list() -> Result<Vec<Session>> {
    let me = std::process::id();
    let mut out = Vec::new();
    unsafe {
        let all = devices::enumerator()?.EnumAudioEndpoints(eRender, DEVICE_STATE_ACTIVE)?;
        for i in 0..all.GetCount()? {
            // A device can vanish halfway through; skip it and carry on.
            if let Ok(device) = all.Item(i) {
                let _ = on_device(&device, me, &mut out);
            }
        }
    }
    Ok(out)
}

unsafe fn on_device(device: &IMMDevice, me: u32, out: &mut Vec<Session>) -> Result<()> {
    let manager: IAudioSessionManager2 = device.Activate(CLSCTX_ALL, None)?;
    let all = manager.GetSessionEnumerator()?;
    for i in 0..all.GetCount()? {
        let Ok(control) = all.GetSession(i).and_then(|s| s.cast::<IAudioSessionControl2>()) else { continue };
        let pid = control.GetProcessId().unwrap_or(0);
        let state = control.GetState()?;
        let system = control.IsSystemSoundsSession().0 == 0;
        if pid == 0 || pid == me || system || state == AudioSessionStateExpired {
            continue;
        }
        let raw = control.GetSessionInstanceIdentifier()?;
        let key = raw.to_string().unwrap_or_default();
        CoTaskMemFree(Some(raw.0 as _));
        out.push(Session { pid, key, active: state == AudioSessionStateActive, channels: control.cast()? });
    }
    Ok(())
}
