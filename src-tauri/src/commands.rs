// Tauri commands: the surface the React windows talk to.

use crate::state::{
    AppState, TargetWindow, clear_selected_mask, notify_poller,
    set_overlay_visible as set_visibility, target_handle, touch_activity,
};
use crate::{compat, elevation, platform, shortcuts, store, tray};
use std::collections::HashMap;
use std::sync::{
    Arc, Mutex, OnceLock,
    atomic::{AtomicBool, Ordering},
};
use tauri::{Emitter, Manager, PhysicalPosition, State};

#[tauri::command]
pub fn load_settings(app: tauri::AppHandle) -> Result<Option<serde_json::Value>, String> {
    store::read_value(&app)
}

#[tauri::command]
pub fn save_settings(app: tauri::AppHandle, settings: serde_json::Value) -> Result<(), String> {
    // "system" is resolved by the window (it knows the OS language); the resolved
    // code rides along so the tray menu matches what the window is showing.
    let language = settings
        .get("languageResolved")
        .and_then(|value| value.as_str())
        .or_else(|| settings.get("language").and_then(|value| value.as_str()));
    if let Some(code) = language {
        tray::set_language(code);
    }
    store::write_value(&app, settings)?;
    tray::sync_presets(&app);
    Ok(())
}

#[tauri::command]
pub fn list_target_windows(state: State<'_, Arc<AppState>>) -> Vec<TargetWindow> {
    let selected = *state.target.lock().expect("target lock poisoned");
    platform::list_windows()
        .into_iter()
        .map(|mut window| {
            window.is_default = window.process_name.eq_ignore_ascii_case("audition.exe")
                || window.process_name.eq_ignore_ascii_case("BeatWorld.exe");
            window.selected = selected == Some(window.handle);
            window
        })
        .collect()
}

#[tauri::command]
pub fn set_interaction_settings(
    state: State<'_, Arc<AppState>>,
    width: u32,
    height: u32,
    position: f32,
    locked: bool,
    shortcuts_enabled: bool,
    auto_owns_width: Option<bool>,
) -> Result<(), String> {
    let mut interaction = state
        .interaction
        .lock()
        .map_err(|error| error.to_string())?;
    interaction.width = width;
    // While the tempo reader holds the shade, this command knows the player's own
    // width, not the one on screen, so it must leave the drawn width alone: the
    // overlay reports back the width it settles on, and that report is the only
    // thing allowed to move the value the mouse and the arrows work from. Trusting
    // a cached reader value here is what once left the hit area 5 px short of the
    // shade that was actually being drawn.
    if auto_owns_width != Some(true) {
        interaction.displayed_width = width;
        interaction.head_width = None;
    }
    interaction.height = height;
    interaction.position = position;
    interaction.locked = locked;
    interaction.shortcuts_enabled = shortcuts_enabled;
    if locked {
        state.mask_dragging.store(false, Ordering::SeqCst);
    }
    Ok(())
}

#[tauri::command]
pub fn set_overlay_scale_factor(
    state: State<'_, Arc<AppState>>,
    scale_factor: f32,
) -> Result<(), String> {
    if !scale_factor.is_finite() || scale_factor <= 0.0 {
        return Err("Invalid overlay scale factor".to_string());
    }
    state
        .interaction
        .lock()
        .map_err(|error| error.to_string())?
        .scale_factor = scale_factor;
    Ok(())
}

#[tauri::command]
pub fn set_mask_dragging(state: State<'_, Arc<AppState>>, dragging: bool) {
    state.mask_dragging.store(dragging, Ordering::SeqCst);
}

#[tauri::command]
pub fn start_window_picker(
    app: tauri::AppHandle,
    state: State<'_, Arc<AppState>>,
) -> Result<(), String> {
    clear_selected_mask(&state);
    app.emit("mask-selected", Option::<String>::None)
        .map_err(|error| error.to_string())?;
    state.mask_dragging.store(false, Ordering::SeqCst);
    state.picking_window.store(true, Ordering::SeqCst);
    notify_poller(&state);
    Ok(())
}

#[tauri::command]
pub fn set_selected_mask(
    app: tauri::AppHandle,
    state: State<'_, Arc<AppState>>,
    side: Option<String>,
) -> Result<(), String> {
    *state
        .selected_mask
        .lock()
        .map_err(|error| error.to_string())? = side.clone();
    if side.is_some() {
        touch_activity(&state);
    }
    app.emit("mask-selected", side)
        .map_err(|error| error.to_string())?;
    Ok(())
}

/// Toggle the mini toolbar. `focus` is false for the shortcuts and the automatic
/// show paths: taking focus away from the game is exactly what the toolbar is
/// meant to avoid, while a click from the app or the tray may hand it focus.
pub fn toggle_mini_toolbar_impl(app: &tauri::AppHandle, focus: bool) -> Result<(), String> {
    let toolbar = app
        .get_webview_window("mini-toolbar")
        .ok_or_else(|| "找不到悬浮条窗口".to_string())?;
    if toolbar.is_visible().map_err(|error| error.to_string())? {
        // Remember where the bar was left before folding it away: a drag that ends
        // just before hiding must not lose the last few pixels of movement.
        if let Ok(position) = toolbar.outer_position() {
            if let Err(error) = store::save_mini_toolbar_position(app, position.x, position.y) {
                eprintln!("Failed to remember mini toolbar position: {error}");
            }
        }
        return toolbar.hide().map_err(|error| error.to_string());
    }

    let size = toolbar.outer_size().map_err(|error| error.to_string())?;
    let saved_position = match store::read_value(app) {
        Ok(Some(settings)) => settings.get("miniToolbarPosition").and_then(|position| {
            Some((
                i32::try_from(position.get("x")?.as_i64()?).ok()?,
                i32::try_from(position.get("y")?.as_i64()?).ok()?,
            ))
        }),
        Ok(None) => None,
        Err(error) => {
            eprintln!("Failed to read mini toolbar position: {error}");
            None
        }
    };

    // A saved position is a physical coordinate, so it can point at a display
    // that is no longer attached (or outside a shrunken resolution). Reusing it
    // there makes the toolbar open off screen, which looks like F12 doing
    // nothing, so the default spot is used instead.
    if let Some((x, y)) = saved_position.filter(|&(x, y)| toolbar_reachable(app, (x, y), size))
    {
        toolbar
            .set_position(PhysicalPosition::new(x, y))
            .map_err(|error| error.to_string())?;
    } else if let Some(monitor) = toolbar
        .primary_monitor()
        .map_err(|error| error.to_string())?
    {
        let work_area = monitor.work_area();
        let x = work_area.position.x + work_area.size.width.saturating_sub(size.width) as i32 / 2;
        let y = work_area.position.y + work_area.size.height.saturating_sub(size.height) as i32;
        toolbar
            .set_position(PhysicalPosition::new(x, y))
            .map_err(|error| error.to_string())?;
    }

    toolbar.show().map_err(|error| error.to_string())?;
    if focus {
        toolbar.set_focus().map_err(|error| error.to_string())?;
    }
    Ok(())
}

/// Whether a good part of the toolbar would still be on screen at `(x, y)`.
fn toolbar_reachable(
    app: &tauri::AppHandle,
    position: (i32, i32),
    size: tauri::PhysicalSize<u32>,
) -> bool {
    let monitors = app.available_monitors().unwrap_or_default();
    let width = i64::from(size.width);
    let height = i64::from(size.height);
    if width <= 0 || height <= 0 {
        return false;
    }
    let left_edge = i64::from(position.0);
    let top_edge = i64::from(position.1);
    monitors.iter().any(|monitor| {
        let area = monitor.work_area();
        let left = i64::from(area.position.x);
        let top = i64::from(area.position.y);
        let right = left + i64::from(area.size.width);
        let bottom = top + i64::from(area.size.height);
        // Intersection box; a third of the slab has to stay visible so the drag
        // handle and the presets row remain reachable.
        let visible_width = (left_edge + width).min(right) - left_edge.max(left);
        let visible_height = (top_edge + height).min(bottom) - top_edge.max(top);
        visible_width > 0
            && visible_height > 0
            && visible_width * visible_height * 3 >= width * height
    })
}

/// Persist the mini toolbar position on its own. The bar is the only writer of this
/// value, so it is patched into the settings file instead of saving the whole
/// document, which is what kept a moved bar from being remembered.
#[tauri::command]
pub fn save_mini_toolbar_position(app: tauri::AppHandle, x: i32, y: i32) -> Result<(), String> {
    store::save_mini_toolbar_position(&app, x, y)
}

#[tauri::command]
pub fn toggle_mini_toolbar(app: tauri::AppHandle) -> Result<(), String> {
    toggle_mini_toolbar_impl(&app, true)
}

/// F12 pressed while one of the app's own windows holds the keyboard. The key is
/// deliberately window-local: it never reaches into the game, so it cannot collide
/// with a game binding, and the toolbar still opens without taking focus.
#[tauri::command]
pub fn toggle_mini_toolbar_from_key(app: tauri::AppHandle) -> Result<(), String> {
    toggle_mini_toolbar_impl(&app, false)
}

/// The preset the editor was last asked to open: `None` for the add / overwrite form,
/// `Some(index)` to edit that preset in place. It lives here rather than in the page
/// because opening the editor reloads it, which wipes any state the page was holding.
static PRESET_EDITOR_TARGET: OnceLock<Mutex<Option<usize>>> = OnceLock::new();

/// Whether the editor has been asked to open since the last time it was hidden.
///
/// The window exists from launch and its page loads immediately, so "the page is
/// running" cannot stand in for "the user asked for the editor": without this the
/// editor measured itself and showed up beside the main window on every start.
static PRESET_EDITOR_REQUESTED: AtomicBool = AtomicBool::new(false);

fn preset_editor_target_slot() -> &'static Mutex<Option<usize>> {
    PRESET_EDITOR_TARGET.get_or_init(|| Mutex::new(None))
}

#[tauri::command]
pub fn open_preset_editor(app: tauri::AppHandle, target: Option<usize>) -> Result<(), String> {
    let editor = app
        .get_webview_window("preset-editor")
        .ok_or_else(|| "找不到预设编辑器窗口".to_string())?;
    if let Ok(mut slot) = preset_editor_target_slot().lock() {
        *slot = target;
    }
    PRESET_EDITOR_REQUESTED.store(true, Ordering::SeqCst);
    // Hide first, then reload: the window shows the previous session's form for a
    // frame otherwise, and the jump from the old height to the new one is exactly
    // the flash this avoids. The page itself shows the window once it has laid out
    // and resized to its content (see show_preset_editor).
    let _ = editor.hide();
    if let Ok(size) = editor.inner_size() {
        let factor = editor.scale_factor().unwrap_or(1.0);
        let width = size.width as f64 / factor;
        let height = if target.is_some() { 336.0 } else { 420.0 };
        let _ = editor.set_size(tauri::LogicalSize::new(width, height));
    }
    let _ = editor.eval("location.reload()");
    Ok(())
}

/// Called by the editor once it is laid out at its final height, so the window is
/// never shown mid-resize.
#[tauri::command]
pub fn show_preset_editor(app: tauri::AppHandle) -> Result<(), String> {
    let editor = app
        .get_webview_window("preset-editor")
        .ok_or_else(|| "找不到预设编辑器窗口".to_string())?;
    editor.show().map_err(|error| error.to_string())?;
    editor.set_focus().map_err(|error| error.to_string())?;
    Ok(())
}

/// Read once by the editor on load, so a double-click on a toolbar preset can open
/// the form already filled in with that preset.
#[tauri::command]
pub fn preset_editor_target() -> Option<usize> {
    preset_editor_target_slot().lock().ok().and_then(|slot| *slot)
}

/// Read once by the editor on load: it only shows itself when this open was asked for,
/// not when the page merely came up with the rest of the app.
#[tauri::command]
pub fn preset_editor_requested() -> bool {
    PRESET_EDITOR_REQUESTED.load(Ordering::SeqCst)
}

#[tauri::command]
pub fn hide_preset_editor(app: tauri::AppHandle) -> Result<(), String> {
    PRESET_EDITOR_REQUESTED.store(false, Ordering::SeqCst);
    if let Some(editor) = app.get_webview_window("preset-editor") {
        editor.hide().map_err(|error| error.to_string())?;
    }
    Ok(())
}

#[tauri::command]
pub fn select_target_window(
    app: tauri::AppHandle,
    state: State<'_, Arc<AppState>>,
    handle: Option<isize>,
) -> Result<(), String> {
    if let Some(handle) = handle {
        if !platform::list_windows()
            .iter()
            .any(|window| window.handle == handle)
        {
            return Err("游戏窗口已关闭或不可用，请刷新窗口列表".to_string());
        }
    }

    *state.target.lock().map_err(|error| error.to_string())? = handle;
    state.mask_dragging.store(false, Ordering::SeqCst);
    clear_selected_mask(&state);
    let visible = handle.is_some();
    set_visibility(&state, visible);
    let overlay = app
        .get_webview_window("overlay")
        .ok_or_else(|| "找不到挡板窗口".to_string())?;
    if !visible {
        overlay.hide().map_err(|error| error.to_string())?;
    }
    Ok(())
}

#[tauri::command]
pub fn set_overlay_visible(
    app: tauri::AppHandle,
    state: State<'_, Arc<AppState>>,
    visible: bool,
) -> Result<(), String> {
    if visible && target_handle(&state).is_none() {
        return Err("请先选择游戏窗口".to_string());
    }
    if !visible {
        clear_selected_mask(&state);
    }
    set_visibility(&state, visible);
    let overlay = app
        .get_webview_window("overlay")
        .ok_or_else(|| "找不到挡板窗口".to_string())?;
    if !visible {
        overlay.hide().map_err(|error| error.to_string())?;
    }
    Ok(())
}

#[tauri::command]
pub fn is_running_as_admin() -> bool {
    elevation::is_admin()
}

#[tauri::command]
pub fn relaunch_as_admin(app: tauri::AppHandle) -> Result<bool, String> {
    match elevation::relaunch_elevated() {
        Ok(true) => {
            // Give the elevated instance a head start before this standard
            // instance exits, so the mutex can be released cleanly.
            let handle = app.clone();
            std::thread::spawn(move || {
                std::thread::sleep(std::time::Duration::from_millis(350));
                handle.exit(0);
            });
            Ok(true)
        }
        Ok(false) => Ok(false),
        Err(error) => Err(error),
    }
}

#[tauri::command]
pub fn sync_shortcuts(
    app: tauri::AppHandle,
    bindings: HashMap<String, String>,
    enabled: Option<bool>,
) -> Result<Vec<String>, String> {
    shortcuts::apply(&app, &bindings, enabled.unwrap_or(true))
}

#[tauri::command]
pub fn run_compat_check(
    app: tauri::AppHandle,
    state: State<'_, Arc<AppState>>,
) -> Result<compat::CompatReport, String> {
    Ok(compat::run(&app, &state))
}

#[tauri::command]
pub fn export_settings(app: tauri::AppHandle, path: String) -> Result<(), String> {
    store::export_to(&app, &path)
}

#[tauri::command]
pub fn import_settings(app: tauri::AppHandle, path: String) -> Result<serde_json::Value, String> {
    let value = store::import_from(&app, &path)?;
    tray::sync_presets(&app);
    Ok(value)
}

/// Show the native JSON file dialog and return the chosen path.
///
/// `mode` is `"open"` (import) or `"save"` (export). The dialog runs on a
/// blocking worker thread, mirroring the dialog plugin's own command, so the
/// Windows open/save dialog never blocks the UI thread.
#[tauri::command]
pub async fn pick_settings_path(
    app: tauri::AppHandle,
    mode: String,
) -> Result<Option<String>, String> {
    use tauri_plugin_dialog::DialogExt;
    let save = mode == "save";
    tauri::async_runtime::spawn_blocking(move || {
        let builder = app
            .dialog()
            .file()
            .set_title(if save {
                "导出 BeatVisor 配置"
            } else {
                "导入 BeatVisor 配置"
            })
            .add_filter("JSON 配置文件", &["json"]);
        let builder = if save {
            builder.set_file_name("BeatVisor-settings.json")
        } else {
            builder
        };
        let picked = if save {
            builder.blocking_save_file()
        } else {
            builder.blocking_pick_file()
        };
        picked
            .and_then(|path| path.into_path().ok())
            .map(|path| path.to_string_lossy().into_owned())
    })
    .await
    .map_err(|error| error.to_string())
}

/// Register the shortcuts saved in the settings document at startup.
pub fn restore_shortcuts(app: &tauri::AppHandle) {
    let settings = match store::read_value(app) {
        Ok(Some(settings)) => settings,
        Ok(None) => serde_json::json!({}),
        Err(error) => {
            eprintln!("Failed to read shortcuts from settings: {error}");
            serde_json::json!({})
        }
    };
    let bindings = shortcuts::bindings_from_settings(&settings);
    let enabled = shortcuts::enabled_from_settings(&settings);
    if let Err(error) = shortcuts::apply(app, &bindings, enabled) {
        eprintln!("Failed to register shortcuts at startup: {error}");
    }
}
