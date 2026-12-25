//! Just enough registry.

use windows::Win32::System::Registry::*;
use windows_core::{Result, HSTRING, PCWSTR, PWSTR};

pub use windows::Win32::System::Registry::{HKEY, HKEY_CURRENT_USER, HKEY_LOCAL_MACHINE};

pub struct Key(HKEY);

#[derive(Clone, Debug, PartialEq)]
pub struct Value {
    pub kind: u32,
    pub data: Vec<u8>,
}

impl Value {
    pub fn text(s: &str) -> Self {
        Self { kind: REG_SZ.0, data: wide(s) }
    }
    /// Several texts in one value.
    pub fn list(items: &[String]) -> Self {
        let mut data: Vec<u8> = items.iter().flat_map(|s| wide(s)).collect();
        data.extend([0, 0]);
        Self { kind: REG_MULTI_SZ.0, data }
    }
    pub fn number(n: u32) -> Self {
        Self { kind: REG_DWORD.0, data: n.to_le_bytes().into() }
    }
    pub fn as_list(&self) -> Vec<String> {
        let wide: Vec<u16> = self.data.chunks_exact(2).map(|b| u16::from_le_bytes([b[0], b[1]])).collect();
        wide.split(|c| *c == 0).filter(|s| !s.is_empty()).map(String::from_utf16_lossy).collect()
    }
    pub fn as_number(&self) -> Option<u32> {
        Some(u32::from_le_bytes(self.data.get(..4)?.try_into().ok()?))
    }
}

fn wide(s: &str) -> Vec<u8> {
    s.encode_utf16().chain([0]).flat_map(u16::to_le_bytes).collect()
}

impl Key {
    pub fn read(parent: HKEY, path: &str) -> Result<Self> {
        Self::open(parent, path, KEY_READ)
    }

    pub fn edit(parent: HKEY, path: &str) -> Result<Self> {
        Self::open(parent, path, KEY_READ | KEY_SET_VALUE)
    }

    pub fn create(parent: HKEY, path: &str) -> Result<Self> {
        let mut key = HKEY::default();
        let access = KEY_READ | KEY_SET_VALUE;
        unsafe { RegCreateKeyExW(parent, &HSTRING::from(path), None, None, REG_OPTION_NON_VOLATILE, access, None, &mut key, None).ok()? };
        Ok(Self(key))
    }

    fn open(parent: HKEY, path: &str, access: REG_SAM_FLAGS) -> Result<Self> {
        let mut key = HKEY::default();
        unsafe { RegOpenKeyExW(parent, &HSTRING::from(path), None, access, &mut key).ok()? };
        Ok(Self(key))
    }

    pub fn handle(&self) -> HKEY {
        self.0
    }

    pub fn children(&self) -> Vec<String> {
        let mut out = Vec::new();
        for i in 0.. {
            let mut name = [0u16; 256];
            let mut len = name.len() as u32;
            let done = unsafe { RegEnumKeyExW(self.0, i, Some(PWSTR(name.as_mut_ptr())), &mut len, None, None, None, None) };
            if done.is_err() {
                break;
            }
            out.push(String::from_utf16_lossy(&name[..len as usize]));
        }
        out
    }

    pub fn get(&self, name: &str) -> Option<Value> {
        let name = HSTRING::from(name);
        let mut data = vec![0u8; 4096];
        let mut len = data.len() as u32;
        let mut kind = REG_VALUE_TYPE::default();
        unsafe {
            RegQueryValueExW(self.0, PCWSTR(name.as_ptr()), None, Some(&mut kind), Some(data.as_mut_ptr()), Some(&mut len)).ok().ok()?;
        }
        data.truncate(len as usize);
        Some(Value { kind: kind.0, data })
    }

    pub fn text(&self, name: &str) -> Option<String> {
        self.get(name)?.as_list().into_iter().next()
    }

    pub fn set(&self, name: &str, v: &Value) -> Result<()> {
        unsafe { RegSetValueExW(self.0, &HSTRING::from(name), None, REG_VALUE_TYPE(v.kind), Some(&v.data)).ok() }
    }

    pub fn remove(&self, name: &str) -> Result<()> {
        unsafe { RegDeleteValueW(self.0, &HSTRING::from(name)).ok() }
    }
}

/// Deletes a key and everything in it.
pub fn delete(parent: HKEY, path: &str) -> Result<()> {
    unsafe { RegDeleteTreeW(parent, &HSTRING::from(path)).ok() }
}

impl Drop for Key {
    fn drop(&mut self) {
        unsafe {
            let _ = RegCloseKey(self.0);
        }
    }
}
