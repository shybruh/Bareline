// No console window behind the app in release builds.
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod audio;
mod card;
mod chime;
mod clips;
mod keys;
mod kills;
mod live;
mod mark;
mod mic;
mod place;
mod prefs;
mod session;
mod startup;
mod tray;
mod update;

use bareline_audio::vst::kind;
use tauri::{RunEvent, WindowEvent};

fn main() {
    let args: Vec<String> = std::env::args().collect();
    if let [_, flag, about] = &args[..] {
        if flag == audio::GUARD {
            return bareline_audio::guard(about.parse().unwrap_or_default());
        }
        if flag == audio::KIND {
            kind::answer(about);
        }
    }
    if let Some(code) = mic::elevated(&args) {
        std::process::exit(code);
    }
    let hidden = |args: &[String]| args.iter().any(|a| a == startup::HIDDEN);
    let mut context = tauri::generate_context!();
    let identifier = context.config().identifier.clone();
    context.config_mut().app.windows.iter_mut().for_each(|w| place::restore(w, &identifier));
    let new = update::is_new(&identifier, context.config().version.as_deref().unwrap_or_default());
    // Whoever just updated wants to see it again.
    if hidden(&args) && !new {
        // The tray icon makes it when it is wanted.
        context.config_mut().app.windows.iter_mut().for_each(|w| w.create = false);
    }
    tauri::Builder::default()
        .plugin(tauri_plugin_single_instance::init(move |app, args, _| {
            if !hidden(&args) {
                tray::show(app)
            }
        }))
        .plugin(tauri_plugin_global_shortcut::Builder::new().build())
        .plugin(tauri_plugin_updater::Builder::new().build())
        .invoke_handler(tauri::generate_handler![audio::audio_load, audio::audio_set, audio::audio_watch, audio::audio_frames, audio::vst_scan, audio::vst_open, audio::vst_retry, mic::mic_effect, prefs::prefs_load, prefs::prefs_save, clips::clips_status, clips::clips_wanted, clips::clips_save, clips::clips_record, startup::startup_get, startup::startup_set, clips::clips_list, clips::clips_rename, clips::clips_delete, clips::clips_show, clips::clips_sound, clips::clips_folder, clips::clips_pick, clips::clips_export, clips::clips_drag, clips::clips_cs2, clips::clips_rocket_league, update::update_ready, update::update_look, update::update_new, update::update_install])
        .setup(move |app| {
            audio::start(app.handle());
            prefs::start(app.handle());
            keys::start(app.handle());
            clips::start(app.handle());
            startup::start();
            tray::start(app.handle())?;
            update::start(app.handle(), new);
            Ok(())
        })
        .build(context)
        .expect("failed to start Bareline")
        .run(|app, event| {
            match event {
                RunEvent::WindowEvent { label, event: WindowEvent::CloseRequested { .. }, .. } if label == tray::MAIN => place::remember(app),
                RunEvent::WindowEvent { label, event: WindowEvent::Destroyed, .. } if label == tray::MAIN => audio::window_closed(app),
                // No code means the last window closed; Quit does give one.
                RunEvent::ExitRequested { code: None, api, .. } if prefs::get(app).close_to_tray => api.prevent_exit(),
                RunEvent::Exit => {
                    clips::stop(app);
                    audio::stop(app)
                }
                _ => {}
            }
        });
}
