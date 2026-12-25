//! Tells effects from instruments. Only the plugin itself knows, so each one
//! is asked once, in a process of its own where a crash does no harm.

use super::scan::{self, Found};
use serde::{Deserialize, Serialize};
use std::collections::{HashMap, HashSet};
use std::os::windows::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicUsize, Ordering::Relaxed};
use std::sync::Mutex;
use std::time::{Duration, Instant, UNIX_EPOCH};
use windows::Win32::System::Diagnostics::Debug::{SetErrorMode, SEM_FAILCRITICALERRORS, SEM_NOGPFAULTERRORBOX};
use windows::Win32::Foundation::{LPARAM, LRESULT, WPARAM};
use windows::Win32::System::JobObjects::*;
use windows::Win32::System::Threading::{GetCurrentProcess, GetCurrentThreadId, TerminateProcess};
use windows::Win32::UI::WindowsAndMessaging::*;

/// `bareline.exe --plugin-kind <path>` answers with one of these.
const EFFECT: i32 = 20;
const INSTRUMENT: i32 = 21;
const CREATE_NO_WINDOW: u32 = 0x0800_0000;
const BELOW_NORMAL: u32 = 0x4000;
/// Some plugins hang.
const PATIENCE: Duration = Duration::from_secs(10);
const AT_ONCE: usize = 3;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Kind {
    Effect,
    Instrument,
    /// It crashed or took too long.
    Unknown,
}

/// What the plugins answered, with when their file was last changed.
pub struct Kinds {
    file: PathBuf,
    all: HashMap<String, (u64, Kind)>,
}

fn changed(path: &str) -> u64 {
    let time = scan::binary(Path::new(path)).and_then(|b| b.metadata().ok()?.modified().ok());
    time.and_then(|t| t.duration_since(UNIX_EPOCH).ok()).map_or(0, |d| d.as_secs())
}

impl Kinds {
    pub fn open(file: PathBuf) -> Self {
        let all = std::fs::read(&file).ok().and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or_default();
        Self { file, all }
    }

    /// None if it was never asked, or was updated since.
    pub fn of(&self, plugin: &Found) -> Option<Kind> {
        self.all.get(&plugin.path).filter(|(at, _)| *at == changed(&plugin.path)).map(|(_, k)| *k)
    }

    /// Leaves out instruments.
    pub fn effects(&self, plugins: &[Found]) -> Vec<Found> {
        plugins.iter().filter(|p| self.of(p) != Some(Kind::Instrument)).cloned().collect()
    }

    /// Asks these plugins and remembers what they say.
    pub fn learn(&mut self, plugins: &[Found], ask: impl Fn(&str) -> Kind + Sync) {
        let next = AtomicUsize::new(0);
        let answers = Mutex::new(Vec::new());
        std::thread::scope(|s| {
            for _ in 0..AT_ONCE {
                s.spawn(|| {
                    while let Some(p) = plugins.get(next.fetch_add(1, Relaxed)) {
                        let answer = (changed(&p.path), ask(&p.path));
                        answers.lock().unwrap().push((p.path.clone(), answer));
                    }
                });
            }
        });
        self.all.extend(answers.into_inner().unwrap());
    }

    /// Forgets plugins that are gone.
    pub fn save(&mut self, installed: &[Found]) -> std::io::Result<()> {
        let paths: HashSet<&str> = installed.iter().map(|p| p.path.as_str()).collect();
        self.all.retain(|path, _| paths.contains(path.as_str()));
        let part = self.file.with_extension("part");
        std::fs::write(&part, serde_json::to_vec(&self.all)?)?;
        std::fs::rename(&part, &self.file)
    }
}

/// jBridge's stand-ins for 32-bit plugins ask for admin rights when they start.
fn bridged(path: &str) -> bool {
    let path = Path::new(path);
    path.metadata().is_ok_and(|m| m.is_file() && m.len() < 64 << 10)
        && std::fs::read(path).is_ok_and(|b| b.windows(7).any(|w| w.eq_ignore_ascii_case(b"jbridge")))
}

/// `program` has to call `answer` when it gets `flag`.
pub fn ask(program: &Path, flag: &str, path: &str) -> Kind {
    if bridged(path) {
        return Kind::Unknown;
    }
    let child = Command::new(program).args([flag, path]).creation_flags(CREATE_NO_WINDOW | BELOW_NORMAL).spawn();
    let Ok(mut child) = child else { return Kind::Unknown };
    let since = Instant::now();
    loop {
        match child.try_wait() {
            Ok(Some(status)) => {
                return match status.code() {
                    Some(EFFECT) => Kind::Effect,
                    Some(INSTRUMENT) => Kind::Instrument,
                    _ => Kind::Unknown,
                }
            }
            Ok(None) if since.elapsed() < PATIENCE => std::thread::sleep(Duration::from_millis(15)),
            _ => {
                let _ = child.kill();
                let _ = child.wait();
                return Kind::Unknown;
            }
        }
    }
}

/// Some plugins greet with a message, about a missing file for example. Nobody
/// asked for those here, so nothing that would be seen ever opens.
unsafe extern "system" fn no_windows(code: i32, w: WPARAM, l: LPARAM) -> LRESULT {
    const DIALOG: usize = 0x8002; // the class "#32770"
    if code == HCBT_CREATEWND as i32 {
        let window = &*(*(l.0 as *const CBT_CREATEWNDW)).lpcs;
        let class = window.lpszClass;
        let style = WINDOW_STYLE(window.style as u32);
        let inside = style.contains(WS_CHILD) && !window.hwndParent.is_invalid() && window.hwndParent != GetDesktopWindow();
        let shown = style.contains(WS_VISIBLE) && !inside;
        let dialog = match class.0 as usize {
            0..=0xFFFF => class.0 as usize == DIALOG,
            _ => class.to_string().is_ok_and(|c| c == "#32770"),
        };
        if dialog || shown {
            return LRESULT(1);
        }
    }
    CallNextHookEx(None, code, w, l)
}

/// Whatever the plugin starts ends with us.
unsafe fn take_all_along() -> windows_core::Result<()> {
    let job = CreateJobObjectW(None, None)?;
    let mut limits = JOBOBJECT_EXTENDED_LIMIT_INFORMATION::default();
    limits.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE;
    let size = size_of_val(&limits) as u32;
    SetInformationJobObject(job, JobObjectExtendedLimitInformation, &limits as *const _ as _, size)?;
    // Never closed by hand: Windows does that when this process is gone.
    AssignProcessToJobObject(job, GetCurrentProcess())
}

/// The other end of `ask`.
pub fn answer(path: &str) -> ! {
    unsafe {
        SetErrorMode(SEM_FAILCRITICALERRORS | SEM_NOGPFAULTERRORBOX);
        let _ = take_all_along();
        let _ = SetWindowsHookExW(WH_CBT, Some(no_windows), None, GetCurrentThreadId());
        let _ = windows::Win32::System::Ole::OleInitialize(None);
        let instrument = if path.to_lowercase().ends_with(".vst3") {
            super::vst3::is_instrument(path)
        } else {
            super::vst2::is_instrument(path)
        };
        let code = instrument.map_or(1, |yes| if yes { INSTRUMENT } else { EFFECT });
        // Leaving politely lets plugins hang or crash on the way out.
        let _ = TerminateProcess(GetCurrentProcess(), code as u32);
    }
    std::process::exit(1)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn knows_bridges() {
        let file = std::env::temp_dir().join(format!("bareline-bridge-{}.dll", std::process::id()));
        let is = |bytes: &[u8]| {
            std::fs::write(&file, bytes).unwrap();
            bridged(&file.to_string_lossy())
        };
        assert!(is(b"MZ Software\\JBridge\0"));
        assert!(!is(b"MZ something else"));
        std::fs::remove_file(&file).unwrap();
    }

    #[test]
    fn remembers_instruments() {
        let folder = std::env::temp_dir().join(format!("bareline-kinds-{}", std::process::id()));
        std::fs::create_dir_all(&folder).unwrap();
        let make = |name: &str| {
            let path = folder.join(name);
            std::fs::write(&path, b"").unwrap();
            Found { path: path.to_string_lossy().into_owned(), name: name.into(), format: 2 }
        };
        let all = [make("synth.dll"), make("eq.dll"), make("odd.dll")];
        let file = folder.join("kinds.json");
        let mut kinds = Kinds::open(file.clone());
        assert_eq!(kinds.effects(&all).len(), 3);
        kinds.learn(&all, |p| match p {
            p if p.ends_with("synth.dll") => Kind::Instrument,
            p if p.ends_with("eq.dll") => Kind::Effect,
            _ => Kind::Unknown,
        });
        kinds.save(&all[..2]).unwrap();

        let kinds = Kinds::open(file);
        let names: Vec<String> = kinds.effects(&all).into_iter().map(|f| f.name).collect();
        assert_eq!(names, ["eq.dll", "odd.dll"]);
        assert_eq!((kinds.of(&all[1]), kinds.of(&all[2])), (Some(Kind::Effect), None));
        std::fs::remove_dir_all(&folder).unwrap();
    }
}
