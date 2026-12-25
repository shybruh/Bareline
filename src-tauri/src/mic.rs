//! Switches the mic effect on and off. Windows asks the user for permission.

use bareline_audio::win::devices::{self, Flow};
use bareline_audio::win::effect::{self, Outcome};
use bareline_audio::win::{init_thread, process};

const DLL: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/bareline_mic.dll"));
const ON: &str = "--mic-on";
const OFF: &str = "--mic-off";

/// Runs in the copy of Bareline that has admin rights.
pub fn elevated(args: &[String]) -> Option<i32> {
    let work: &dyn Fn() -> Outcome = match args {
        [_, flag, id] if flag == ON => &|| effect::install(id, DLL),
        [_, flag] if flag == OFF => &effect::remove,
        // The window needs a different kind of COM on this thread, so leave
        // it alone on a normal start.
        _ => return None,
    };
    init_thread();
    Some(work() as i32)
}

/// `device` is an input's id, or "default". Answers "done", "cancelled",
/// "refused" or "failed".
#[tauri::command]
pub async fn mic_effect(on: bool, device: String) -> &'static str {
    let work = tauri::async_runtime::spawn_blocking(move || {
        init_thread();
        let args = if on {
            let all = devices::list(Flow::Input).unwrap_or_default();
            let id = match all.into_iter().find(|d| d.plugged && d.id == device) {
                Some(d) => d.id,
                None => match devices::default_id(Flow::Input) {
                    Ok(id) => id,
                    Err(_) => return "failed",
                },
            };
            format!("{ON} {id}")
        } else {
            OFF.to_owned()
        };
        match process::run_as_admin(&args) {
            Ok(Some(code)) if code == Outcome::Done as i32 => "done",
            Ok(Some(code)) if code == Outcome::Refused as i32 => "refused",
            Ok(None) => "cancelled",
            _ => "failed",
        }
    });
    work.await.unwrap_or("failed")
}

#[cfg(test)]
mod tests {
    use windows::Win32::System::Ole::OleInitialize;

    /// The window library calls OleInitialize first, and gives up if it fails.
    #[test]
    fn a_normal_start_leaves_the_thread_free_for_the_window() {
        let window = |before: fn()| {
            let start = move || {
                before();
                unsafe { OleInitialize(None) }.is_ok()
            };
            std::thread::spawn(start).join().unwrap()
        };
        assert!(window(|| assert_eq!(super::elevated(&["bareline.exe".into()]), None)));
        // What used to happen.
        assert!(!window(super::init_thread));
    }
}
