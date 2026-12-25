//! Finds out which plugin took the app down, so it isn't loaded again next time.

use std::path::PathBuf;
use std::sync::{Mutex, Once};
use windows::Win32::Foundation::HMODULE;
use windows::Win32::System::Diagnostics::Debug::{SetUnhandledExceptionFilter, EXCEPTION_POINTERS};
use windows::Win32::System::LibraryLoader::*;
use windows_core::PCWSTR;

/// Module file name in lower case, and the note to leave if it crashes.
static WATCHED: Mutex<Vec<(String, PathBuf)>> = Mutex::new(Vec::new());

pub fn watch(binary: &str, note: PathBuf) {
    static ONCE: Once = Once::new();
    ONCE.call_once(|| unsafe {
        SetUnhandledExceptionFilter(Some(crashed));
    });
    if let Ok(mut all) = WATCHED.lock() {
        all.retain(|(_, n)| *n != note);
        all.push((binary.to_lowercase(), note));
    }
}

pub fn forget(note: &PathBuf) {
    if let Ok(mut all) = WATCHED.lock() {
        all.retain(|(_, n)| n != note);
    }
}

unsafe extern "system" fn crashed(e: *const EXCEPTION_POINTERS) -> i32 {
    let at = (*(*e).ExceptionRecord).ExceptionAddress;
    let mut module = HMODULE::default();
    let flags = GET_MODULE_HANDLE_EX_FLAG_FROM_ADDRESS | GET_MODULE_HANDLE_EX_FLAG_UNCHANGED_REFCOUNT;
    if GetModuleHandleExW(flags, PCWSTR(at as *const u16), &mut module).is_ok() {
        let mut name = [0u16; 1024];
        let len = GetModuleFileNameW(Some(module), &mut name) as usize;
        let name = String::from_utf16_lossy(&name[..len]).to_lowercase();
        // The thread that crashed may be holding this.
        if let Ok(all) = WATCHED.try_lock() {
            for (_, note) in all.iter().filter(|(m, _)| *m == name) {
                let _ = std::fs::write(note, b"");
            }
        }
    }
    0 // carry on crashing
}
