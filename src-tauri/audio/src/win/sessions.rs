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
    pub device: String,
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
    let mut out = Vec::new();
    unsafe {
        let all = devices::enumerator()?.EnumAudioEndpoints(eRender, DEVICE_STATE_ACTIVE)?;
        for i in 0..all.GetCount()? {
            // A device can vanish halfway through; skip it and carry on.
            let _ = all.Item(i).and_then(|d| on_device(&d.Activate(CLSCTX_ALL, None)?, &devices::id_of(&d)?, &mut out));
        }
    }
    Ok(out)
}

pub(super) fn on_device(manager: &IAudioSessionManager2, device: &str, out: &mut Vec<Session>) -> Result<()> {
    unsafe { collect(manager, device, out) }
}

unsafe fn collect(manager: &IAudioSessionManager2, device: &str, out: &mut Vec<Session>) -> Result<()> {
    let me = std::process::id();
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
        out.push(Session { pid, key, device: device.to_owned(), active: state == AudioSessionStateActive, channels: control.cast()? });
    }
    Ok(())
}
