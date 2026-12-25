//! Facts about running programs.

use std::collections::HashMap;
use windows::core::w;
use windows::Win32::Foundation::{CloseHandle, ERROR_CANCELLED, HANDLE};
use windows::Win32::Storage::FileSystem::{GetFileVersionInfoSizeW, GetFileVersionInfoW, VerQueryValueW};
use windows::Win32::System::Diagnostics::ToolHelp::*;
use windows::Win32::System::Threading::*;
use windows::Win32::UI::Shell::{ShellExecuteExW, SEE_MASK_NOASYNC, SEE_MASK_NOCLOSEPROCESS, SHELLEXECUTEINFOW};
use windows_core::{Result, HSTRING, PCWSTR, PWSTR};

/// Full path of a running program.
pub fn path(pid: u32) -> Result<String> {
    unsafe {
        let process = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid)?;
        let mut buf = [0u16; 1024];
        let mut len = buf.len() as u32;
        let done = QueryFullProcessImageNameW(process, PROCESS_NAME_WIN32, PWSTR(buf.as_mut_ptr()), &mut len);
        let _ = CloseHandle(process);
        done?;
        Ok(String::from_utf16_lossy(&buf[..len as usize]))
    }
}

/// The path, or only the file name if the program doesn't let others look, as
/// some anti-cheats do.
pub fn program(pid: u32) -> Option<String> {
    path(pid).ok().or_else(|| file(pid))
}

/// File name of a running program, which nothing can hide.
fn file(pid: u32) -> Option<String> {
    unsafe {
        let snap = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0).ok()?;
        let mut e = PROCESSENTRY32W { dwSize: size_of::<PROCESSENTRY32W>() as u32, ..Default::default() };
        let mut more = Process32FirstW(snap, &mut e).is_ok();
        while more && e.th32ProcessID != pid {
            more = Process32NextW(snap, &mut e).is_ok();
        }
        let _ = CloseHandle(snap);
        let len = e.szExeFile.iter().position(|c| *c == 0).unwrap_or(e.szExeFile.len());
        more.then(|| String::from_utf16_lossy(&e.szExeFile[..len])).filter(|f| !f.is_empty())
    }
}

/// The name Task Manager shows, such as "Google Chrome" for chrome.exe.
pub fn description(path: &str) -> Option<String> {
    let file = HSTRING::from(path);
    unsafe {
        let size = GetFileVersionInfoSizeW(&file, None);
        if size == 0 {
            return None;
        }
        let mut data = vec![0u8; size as usize];
        GetFileVersionInfoW(&file, None, size, data.as_mut_ptr() as _).ok()?;
        let query = |key: &HSTRING| -> Option<(*const u16, usize)> {
            let (mut at, mut len) = (std::ptr::null_mut(), 0);
            let found = VerQueryValueW(data.as_ptr() as _, key, &mut at, &mut len).as_bool();
            (found && len > 0).then_some((at as *const u16, len as usize))
        };
        let (lang, _) = query(&HSTRING::from(r"\VarFileInfo\Translation"))?;
        let key = format!(r"\StringFileInfo\{:04x}{:04x}\FileDescription", *lang, *lang.add(1));
        let (text, len) = query(&HSTRING::from(key))?;
        let text = String::from_utf16_lossy(std::slice::from_raw_parts(text, len));
        let text = text.trim_matches(|c: char| c == '\0' || c.is_whitespace());
        (!text.is_empty()).then(|| text.to_owned())
    }
}

/// Which process started which.
pub struct Tree(HashMap<u32, u32>);

impl Tree {
    pub fn now() -> Result<Self> {
        let mut parents = HashMap::new();
        unsafe {
            let snap = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0)?;
            let mut e = PROCESSENTRY32W { dwSize: size_of::<PROCESSENTRY32W>() as u32, ..Default::default() };
            let mut more = Process32FirstW(snap, &mut e);
            while more.is_ok() {
                parents.insert(e.th32ProcessID, e.th32ParentProcessID);
                more = Process32NextW(snap, &mut e);
            }
            let _ = CloseHandle(snap);
        }
        Ok(Self(parents))
    }

    pub fn is_inside(&self, pid: u32, ancestor: u32) -> bool {
        let mut at = pid;
        // Reused ids can form a loop, so don't walk forever.
        for _ in 0..32 {
            match self.0.get(&at) {
                Some(&p) if p == ancestor => return true,
                Some(&p) if p != 0 && p != at => at = p,
                _ => return false,
            }
        }
        false
    }
}

/// Tells Windows this thread must not be late.
pub fn audio_priority() {
    let mut task = 0;
    unsafe {
        let _: Result<HANDLE> = AvSetMmThreadCharacteristicsW(w!("Pro Audio"), &mut task);
    }
}

/// Is the user in one of our windows, a plugin's included?
pub fn in_front() -> bool {
    use windows::Win32::UI::WindowsAndMessaging::{GetForegroundWindow, GetWindowThreadProcessId};
    unsafe {
        let mut pid = 0;
        GetWindowThreadProcessId(GetForegroundWindow(), Some(&mut pid));
        pid == GetCurrentProcessId()
    }
}

/// Blocks until a process has ended.
pub fn wait_for_exit(pid: u32) -> Result<()> {
    unsafe {
        let process = OpenProcess(PROCESS_SYNCHRONIZE, false, pid)?;
        WaitForSingleObject(process, INFINITE);
        CloseHandle(process)
    }
}

/// Starts this same program with admin rights and waits for its exit code.
/// None if the user said no.
pub fn run_as_admin(args: &str) -> Result<Option<i32>> {
    let exe = HSTRING::from(std::env::current_exe()?.as_path());
    let args = HSTRING::from(args);
    unsafe {
        let mut info = SHELLEXECUTEINFOW {
            cbSize: size_of::<SHELLEXECUTEINFOW>() as u32,
            fMask: SEE_MASK_NOCLOSEPROCESS | SEE_MASK_NOASYNC,
            lpVerb: w!("runas"),
            lpFile: PCWSTR(exe.as_ptr()),
            lpParameters: PCWSTR(args.as_ptr()),
            ..Default::default()
        };
        if let Err(e) = ShellExecuteExW(&mut info) {
            return if e.code() == ERROR_CANCELLED.to_hresult() { Ok(None) } else { Err(e) };
        }
        WaitForSingleObject(info.hProcess, INFINITE);
        let mut code = 1;
        let done = GetExitCodeProcess(info.hProcess, &mut code);
        let _ = CloseHandle(info.hProcess);
        done?;
        Ok(Some(code as i32))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn both_ways_find_the_same_program() {
        let me = std::process::id();
        let path = path(me).unwrap();
        assert_eq!(path.rsplit('\\').next(), file(me).as_deref());
        assert_eq!(program(me), Some(path));
        assert_eq!(file(u32::MAX), None);
    }
}
