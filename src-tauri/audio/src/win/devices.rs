use windows::Win32::Devices::FunctionDiscovery::PKEY_Device_FriendlyName;
use windows::Win32::Media::Audio::*;
use windows::Win32::System::Com::{CoCreateInstance, CLSCTX_ALL, STGM_READ};
use windows_core::{Result, HSTRING};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Flow {
    Output,
    Input,
}

impl Flow {
    fn raw(self) -> EDataFlow {
        match self {
            Flow::Output => eRender,
            Flow::Input => eCapture,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Device {
    pub id: String,
    pub name: String,
    pub plugged: bool,
}

pub(crate) fn enumerator() -> Result<IMMDeviceEnumerator> {
    unsafe { CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL) }
}

pub(crate) fn id_of(device: &IMMDevice) -> Result<String> {
    unsafe {
        let raw = device.GetId()?;
        let id = raw.to_string().unwrap_or_default();
        windows::Win32::System::Com::CoTaskMemFree(Some(raw.0 as _));
        Ok(id)
    }
}

fn name_of(device: &IMMDevice) -> Result<String> {
    unsafe {
        let store = device.OpenPropertyStore(STGM_READ)?;
        Ok(store.GetValue(&PKEY_Device_FriendlyName)?.to_string())
    }
}

/// Plugged-in and unplugged devices. Disabled ones are left out.
pub fn list(flow: Flow) -> Result<Vec<Device>> {
    unsafe {
        let mask = DEVICE_STATE(DEVICE_STATE_ACTIVE.0 | DEVICE_STATE_UNPLUGGED.0);
        let all = enumerator()?.EnumAudioEndpoints(flow.raw(), mask)?;
        let mut out = Vec::new();
        for i in 0..all.GetCount()? {
            let d = all.Item(i)?;
            out.push(Device {
                id: id_of(&d)?,
                name: name_of(&d).unwrap_or_default(),
                plugged: d.GetState()? == DEVICE_STATE_ACTIVE,
            });
        }
        Ok(out)
    }
}

pub fn default_id(flow: Flow) -> Result<String> {
    unsafe { id_of(&enumerator()?.GetDefaultAudioEndpoint(flow.raw(), eConsole)?) }
}

pub(crate) fn open(id: &str) -> Result<IMMDevice> {
    unsafe { enumerator()?.GetDevice(&HSTRING::from(id)) }
}
