// BeatVisor — Tauri entry point.
//
// The original single-file backend is split by responsibility:
//   state      runtime state shared by the commands and the follower thread
//   store      settings.json (and config import / export)
//   commands   the IPC surface the React windows call
//   platform   Win32 window enumeration, hooks and the follow loop
//   shortcuts  user-rebindable global shortcuts
//   tray       tray icon and its right-click menu
//   compat     the compatibility self-check shown in the console page
//   elevation  on-demand "run as administrator"
//   instance   single-instance arbitration across integrity levels

mod bpm;
mod commands;
mod compat;
mod elevation;
mod instance;
mod platform;
mod shortcuts;
mod state;
mod store;
mod tray;

use state::{AppState, ELEVATED_RELAUNCH};
use std::sync::{Arc, atomic::Ordering};
use tauri::{Emitter, Manager, WindowEvent};
use tauri_plugin_global_shortcut::ShortcutState;

/// Read one boolean flag out of the persisted settings document. Missing file,
/// missing key or a non-boolean value all read as `false`.
fn setting_flag(app: &tauri::AppHandle, key: &str) -> bool {
    store::read_value(app)
        .ok()
        .flatten()
        .and_then(|settings| settings.get(key).and_then(|value| value.as_bool()))
        .unwrap_or(false)
}

/// `setting_flag` for an option that is on unless the user turned it off: with no
/// settings file yet, the first launch must still start from the shipped default.
fn setting_flag_default_on(app: &tauri::AppHandle, key: &str) -> bool {
    store::read_value(app)
        .ok()
        .flatten()
        .and_then(|settings| settings.get(key).and_then(|value| value.as_bool()))
        .unwrap_or(true)
}

/// Read one string value out of the persisted settings document.
fn setting_text(app: &tauri::AppHandle, key: &str) -> Option<String> {
    store::read_value(app)
        .ok()
        .flatten()
        .and_then(|settings| {
            settings
                .get(key)
                .and_then(|value| value.as_str())
                .map(str::to_owned)
        })
}

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    // The manifest is asInvoker: double-clicking starts with the standard user
    // token, and "Run as administrator" elevates on demand. We deliberately do
    // NOT ShellExecute `runas` here: when UAC is declined or the elevated
    // relaunch cannot start, the single-instance arbitration can otherwise pair
    // a standard and an elevated instance into a launch/exit loop.

    // The relaunched elevated instance passes an explicit marker argument so the
    // arbitration knows it is replacing a copy that is still tearing down rather
    // than competing with it.
    let launched_via_relaunch = std::env::args().any(|arg| arg == "--elevated-relaunch");
    ELEVATED_RELAUNCH.store(launched_via_relaunch, Ordering::Relaxed);

    // Arbitrate before any window, tray icon or hotkey registration happens: a
    // duplicate launch must cost nothing. The file lock replaces the named-mutex
    // plugin, which could not arbitrate between a standard and an elevated copy.
    match instance::claim(elevation::is_elevated(), launched_via_relaunch) {
        instance::Instance::Primary(lock) => instance::keep_lock(lock),
        instance::Instance::Duplicate => return,
        instance::Instance::Blocked(message) => {
            eprintln!("{message}");
            return;
        }
    }

    let builder = tauri::Builder::default();

    builder
        .plugin(tauri_plugin_opener::init())
        .plugin(tauri_plugin_updater::Builder::new().build())
        .plugin(tauri_plugin_process::init())
        .plugin(tauri_plugin_dialog::init())
        .plugin(
            tauri_plugin_global_shortcut::Builder::new()
                .with_handler(|app, shortcut, event| {
                    if event.state() != ShortcutState::Pressed {
                        return;
                    }
                    let Some(action) = shortcuts::action_for(app, shortcut) else {
                        return;
                    };
                    if let Err(error) = app.emit("shortcut-action", action) {
                        eprintln!("Failed to emit shortcut action: {error}");
                    }
                })
                .build(),
        )
        .setup(|app| {
            let selected = platform::default_target();
            let state = Arc::new(AppState::new(selected));
            // The BPM reader keeps its own document next to settings.json: it is
            // written by the backend alone, so it must not race the window's saves.
            if let Ok(mut auto) = state.auto.lock() {
                *auto = bpm::AutoState::load(app.handle());
            }
            app.manage(state.clone());

            if let Some(overlay) = app.get_webview_window("overlay") {
                overlay.set_ignore_cursor_events(true)?;
                overlay.set_always_on_top(true)?;
                overlay.set_focusable(false)?;
            }

            platform::track_window(app.handle().clone(), state.clone());
            bpm::worker::spawn(app.handle().clone(), state.clone());
            instance::spawn_watchdog(app.handle().clone());
            commands::restore_shortcuts(app.handle());

            // A missing tray icon must not stop the app from working.
            if let Err(error) = tray::setup(app.handle()) {
                eprintln!("Failed to create the tray icon: {error}");
            }

            // Optional: bring the mini toolbar up together with the app.
            if setting_flag_default_on(app.handle(), "miniToolbarAutoShowOnLaunch") {
                if let Err(error) = commands::toggle_mini_toolbar_impl(app.handle(), false) {
                    eprintln!("Failed to show the mini toolbar at launch: {error}");
                }
            }
            Ok(())
        })
        .on_window_event(|window, event| {
            // Keep the preset editor alive: hide instead of destroying it, so it can
            // be reopened by Ctrl+N / the add button without recreating the window.
            if window.label() == "preset-editor" {
                if let WindowEvent::CloseRequested { api, .. } = event {
                    let _ = window.hide();
                    api.prevent_close();
                }
                return;
            }
            if window.label() == "mini-toolbar" {
                // The window itself persists its position (debounced in the
                // toolbar UI), and hiding it saves one last time, so nothing to
                // do here: writing the settings file on every `Moved` event
                // during a drag both stuttered and raced the UI's own save.
                return;
            }
            if window.label() != "main" {
                return;
            }

            // The main console is a fixed 552×552 card. `resizable` has to stay on so
            // the title-bar drag (startDragging) works, but the window must not be
            // stretched by its edges: clamp any Resized event back to the fixed size.
            if let WindowEvent::Resized(_) = event {
                let size = window.inner_size().unwrap_or_default();
                if size.width != 552 || size.height != 552 {
                    let _ = window.set_size(tauri::LogicalSize::new(552.0, 552.0));
                }
                if window.is_minimized().unwrap_or(false)
                    && setting_flag(window.app_handle(), "miniToolbarAutoShowOnMinimize")
                {
                    if let Some(toolbar) = window.app_handle().get_webview_window("mini-toolbar") {
                        if !toolbar.is_visible().unwrap_or(false) {
                            let _ = commands::toggle_mini_toolbar_impl(window.app_handle(), false);
                        }
                    }
                }
                return;
            }

            let WindowEvent::CloseRequested { api, .. } = event else {
                return;
            };

            // "Close to tray": keep the process (and the shades) alive and only
            // hide the window, so the tray icon and the global shortcuts stay live.
            if setting_text(window.app_handle(), "closeBehavior").as_deref() == Some("tray") {
                api.prevent_close();
                let _ = window.hide();
                return;
            }

            if let Some(state) = window.try_state::<Arc<AppState>>() {
                state.overlay_visible.store(false, Ordering::SeqCst);
                if let Ok(mut selected_mask) = state.selected_mask.lock() {
                    *selected_mask = None;
                }
                state::notify_poller(&state);
            }
            for label in ["overlay", "mini-toolbar", "preset-editor"] {
                if let Some(child) = window.app_handle().get_webview_window(label) {
                    if let Err(error) = child.close() {
                        eprintln!("Failed to close {label} while closing main window: {error}");
                    }
                }
            }
            // Close the whole process tree: the main window is the last thing the
            // user closes, so leaving behind hidden overlay / toolbar / editor
            // webviews or worker threads would orphan the app.
            window.app_handle().exit(0);
        })
        .invoke_handler(tauri::generate_handler![
            commands::list_target_windows,
            commands::select_target_window,
            commands::set_overlay_visible,
            commands::set_interaction_settings,
            commands::set_overlay_scale_factor,
            commands::set_mask_dragging,
            commands::set_selected_mask,
            commands::start_window_picker,
            commands::toggle_mini_toolbar,
            commands::toggle_mini_toolbar_from_key,
            commands::save_mini_toolbar_position,
            commands::open_preset_editor,
            commands::show_preset_editor,
            commands::preset_editor_target,
            commands::preset_editor_requested,
            commands::hide_preset_editor,
            commands::load_settings,
            commands::save_settings,
            commands::relaunch_as_admin,
            commands::is_running_as_admin,
            commands::sync_shortcuts,
            commands::run_compat_check,
            commands::export_settings,
            commands::import_settings,
            commands::pick_settings_path,
            bpm::commands::auto_snapshot,
            bpm::commands::auto_set_enabled,
            bpm::commands::auto_toggle_enabled,
            bpm::commands::auto_set_region,
            bpm::commands::auto_calibrate,
            bpm::commands::auto_preview,
            bpm::commands::auto_cursor_and_screen,
            bpm::commands::auto_add_anchor,
            bpm::commands::auto_remove_anchor,
            bpm::commands::auto_note_manual,
            bpm::commands::auto_note_shade,
            bpm::commands::auto_settle_width,
            bpm::commands::auto_head_width,
            bpm::commands::auto_delete_sample,
            bpm::commands::auto_reset_learning,
    bpm::commands::auto_set_defaults,
    bpm::commands::auto_reset_defaults
        ])
        .run(tauri::generate_context!())
        .expect("error while running tauri application");
}
