//! Windows says when an app opens sound or a device comes or goes, so nobody
//! has to keep asking.

use super::devices::{enumerator, id_of};
use super::sessions::{self, Session};
use super::Result;
use std::sync::atomic::{AtomicBool, Ordering::Relaxed};
use std::sync::mpsc::Sender;
use std::sync::Arc;
use windows::Win32::Foundation::PROPERTYKEY;
use windows::Win32::Media::Audio::*;
use windows::Win32::System::Com::CLSCTX_ALL;
use windows_core::{implement, Interface, Ref, PCWSTR};

#[implement(IAudioSessionNotification)]
struct Apps(Sender<()>);

impl IAudioSessionNotification_Impl for Apps_Impl {
    fn OnSessionCreated(&self, new: Ref<IAudioSessionControl>) -> Result<()> {
        // Merely looking at the list can give us a session of our own.
        let pid = unsafe { new.ok()?.cast::<IAudioSessionControl2>()?.GetProcessId()? };
        if pid != std::process::id() {
            let _ = self.0.send(());
        }
        Ok(())
    }
}

#[implement(IMMNotificationClient)]
struct Devices {
    changed: Arc<AtomicBool>,
    wake: Sender<()>,
}

impl Devices {
    fn tell(&self) -> Result<()> {
        self.changed.store(true, Relaxed);
        let _ = self.wake.send(());
        Ok(())
    }
}

impl IMMNotificationClient_Impl for Devices_Impl {
    fn OnDeviceStateChanged(&self, _: &PCWSTR, _: DEVICE_STATE) -> Result<()> {
        self.tell()
    }
    fn OnDeviceAdded(&self, _: &PCWSTR) -> Result<()> {
        self.tell()
    }
    fn OnDeviceRemoved(&self, _: &PCWSTR) -> Result<()> {
        self.tell()
    }
    fn OnDefaultDeviceChanged(&self, _: EDataFlow, _: ERole, _: &PCWSTR) -> Result<()> {
        self.tell()
    }
    fn OnPropertyValueChanged(&self, _: &PCWSTR, _: &PROPERTYKEY) -> Result<()> {
        Ok(())
    }
}

pub struct News {
    wake: Sender<()>,
    changed: Arc<AtomicBool>,
    devices: Option<(IMMDeviceEnumerator, IMMNotificationClient)>,
    apps: Vec<(IAudioSessionManager2, IAudioSessionNotification, String)>,
}

impl News {
    /// `wake` hears about everything.
    pub fn new(wake: Sender<()>) -> Self {
        let changed = Arc::new(AtomicBool::new(false));
        let client: IMMNotificationClient = Devices { changed: changed.clone(), wake: wake.clone() }.into();
        let devices = enumerator().ok().filter(|e| unsafe { e.RegisterEndpointNotificationCallback(&client).is_ok() });
        Self { wake, changed, devices: devices.map(|e| (e, client)), apps: Vec::new() }
    }

    /// Has a device come, gone or become the default since the last call?
    pub fn devices_changed(&self) -> bool {
        self.changed.swap(false, Relaxed)
    }

    /// Listens for apps on every output there is now.
    pub fn follow_outputs(&mut self) {
        self.drop_apps();
        let _ = self.follow();
    }

    /// Same as `sessions::list`, but without opening every device again.
    pub fn sessions(&self) -> Vec<Session> {
        let mut out = Vec::new();
        for (manager, _, device) in &self.apps {
            // A device can vanish halfway through; skip it and carry on.
            let _ = sessions::on_device(manager, device, &mut out);
        }
        out
    }

    fn follow(&mut self) -> Result<()> {
        unsafe {
            let all = enumerator()?.EnumAudioEndpoints(eRender, DEVICE_STATE_ACTIVE)?;
            for i in 0..all.GetCount()? {
                let open = |d: IMMDevice| Ok((d.Activate::<IAudioSessionManager2>(CLSCTX_ALL, None)?, id_of(&d)?));
                let Ok((manager, device)) = all.Item(i).and_then(open) else { continue };
                let client: IAudioSessionNotification = Apps(self.wake.clone()).into();
                // Windows stays silent until the sessions have been counted once.
                let counted = manager.GetSessionEnumerator().and_then(|s| s.GetCount());
                if manager.RegisterSessionNotification(&client).is_ok() && counted.is_ok() {
                    self.apps.push((manager, client, device));
                }
            }
        }
        Ok(())
    }

    fn drop_apps(&mut self) {
        for (manager, client, _) in self.apps.drain(..) {
            unsafe {
                let _ = manager.UnregisterSessionNotification(&client);
            }
        }
    }
}

impl Drop for News {
    fn drop(&mut self) {
        self.drop_apps();
        if let Some((all, client)) = self.devices.take() {
            unsafe {
                let _ = all.UnregisterEndpointNotificationCallback(&client);
            }
        }
    }
}
