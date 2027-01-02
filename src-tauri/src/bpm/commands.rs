// IPC surface for the BPM panel.

use std::sync::Arc;

use serde::Serialize;
use tauri::{Emitter, State};

use crate::platform;
use crate::state::AppState;
use crate::store;

use super::model::RegionProfile;
use super::{capture, model, ocr, parse, resolve_width, AutoSnapshot, AutoState};

/// One preview read: the crop itself plus whatever OCR and the parser made of it.
#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PreviewResult {
    pub width: u32,
    pub height: u32,
    /// RGBA pixels, base64-encoded; the panel paints them into a canvas.
    pub image: String,
    pub text: String,
    pub bpm: Option<u32>,
    /// Width the model would apply for that tempo, so the panel can show the result
    /// of the mapping next to the raw read.
    pub shade: Option<u32>,
    pub error: Option<String>,
}

fn base64(input: &[u8]) -> String {
    const TABLE: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(input.len().div_ceil(3) * 4);
    for chunk in input.chunks(3) {
        let first = chunk[0];
        let second = chunk.get(1).copied().unwrap_or(0);
        let third = chunk.get(2).copied().unwrap_or(0);
        out.push(TABLE[(first >> 2) as usize] as char);
        out.push(TABLE[(((first & 0b11) << 4) | (second >> 4)) as usize] as char);
        out.push(if chunk.len() > 1 {
            TABLE[(((second & 0b1111) << 2) | (third >> 6)) as usize] as char
        } else {
            '='
        });
        out.push(if chunk.len() > 2 {
            TABLE[(third & 0b11_1111) as usize] as char
        } else {
            '='
        });
    }
    out
}

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CursorAndScreen {
    pub x: i32,
    pub y: i32,
    pub screen_width: u32,
    pub screen_height: u32,
    pub screen_left: i32,
    pub screen_top: i32,
    /// True when x/y are offsets inside the followed window's client area.
    pub relative: bool,
}

/// The window the shade follows; without one the strip is tied to the desktop.
fn followed_window(state: &State<'_, Arc<AppState>>) -> Option<isize> {
    state.target.lock().ok().and_then(|handle| *handle)
}

#[tauri::command]
pub fn auto_snapshot(state: State<'_, Arc<AppState>>) -> Result<AutoSnapshot, String> {
    let target = followed_window(&state);
    let mut guard = state.auto.lock().map_err(|error| error.to_string())?;
    Ok(guard.snapshot(target))
}

#[tauri::command]
pub fn auto_set_enabled(
    app: tauri::AppHandle,
    state: State<'_, Arc<AppState>>,
    enabled: bool,
) -> Result<AutoSnapshot, String> {
    let target = followed_window(&state);
    let mut guard = state.auto.lock().map_err(|error| error.to_string())?;
    // Automatic width leans on a tempo table: with neither enough presets nor the
    // built-in table most songs would fall back to the curve, so switching it on then
    // is refused rather than silently giving worse widths than the player's presets.
    if enabled
        && !super::enough_presets(&crate::store::preset_summary(&app), &guard.config.defaults)
    {
        return Err("need-presets".to_string());
    }
    guard.config.enabled = enabled;
    // Switching it on is the opt-in the next launch reads; switching it off keeps it.
    if enabled {
        guard.config.opt_in = true;
    }
    guard.runtime.applied_width = None;
    guard.runtime.failures = 0;
    guard.runtime.pending = None;
    guard.save(&app);
    let snapshot = guard.snapshot(target);
    drop(guard);
    // The panel, the toolbar and the tray all show this switch, and only one of them
    // was the one pressed: the new state goes out so none of them keeps a stale copy.
    if let Err(error) = app.emit(
        "auto-enabled",
        serde_json::json!({ "enabled": enabled }),
    ) {
        eprintln!("Failed to announce the automatic width switch: {error}");
    }
    Ok(snapshot)
}

/// Flip the automatic width from a hotkey, where there is no switch to read: the
/// current state is taken from the running configuration, then the same rules as
/// [`auto_set_enabled`] apply, refusal on a thin tempo table included.
#[tauri::command]
pub fn auto_toggle_enabled(
    app: tauri::AppHandle,
    state: State<'_, Arc<AppState>>,
) -> Result<AutoSnapshot, String> {
    let current = {
        let guard = state.auto.lock().map_err(|error| error.to_string())?;
        guard.config.enabled
    };
    auto_set_enabled(app, state, !current)
}

#[tauri::command]
pub fn auto_set_region(
    app: tauri::AppHandle,
    state: State<'_, Arc<AppState>>,
    slot: u8,
    left: i32,
    top: i32,
    width: u32,
    height: u32,
) -> Result<AutoSnapshot, String> {
    if width < 8 || height < 8 {
        return Err("识别区域过小，至少 8 × 8 像素".to_string());
    }
    let target = followed_window(&state);
    let (client_width, client_height) = target
        .and_then(crate::platform::client_size)
        .ok_or_else(|| "请先在「控制台」选中游戏窗口，再框选识别区域".to_string())?;
    let mut guard = state.auto.lock().map_err(|error| error.to_string())?;
    guard.ensure_profiles();
    // The manual box is stored as fractions of the client area, exactly like a
    // located one, so it keeps working when the window is resized.
    let profile = RegionProfile::from_pixels(
        slot,
        left,
        top,
        width.min(2048),
        height.min(512),
        client_width as u32,
        client_height as u32,
    );
    match guard.config.profiles.iter_mut().find(|entry| entry.slot == slot) {
        Some(entry) => *entry = profile,
        None => guard.config.profiles.push(profile),
    }
    guard.dirty = true;
    guard.save(&app);
    Ok(guard.snapshot(target))
}

/// Find the boxes by scanning the game picture, so no resolution-specific framing
/// is ever needed.
#[tauri::command]
pub fn auto_calibrate(
    app: tauri::AppHandle,
    state: State<'_, Arc<AppState>>,
) -> Result<AutoSnapshot, String> {
    let shared = state.inner().clone();
    let found = crate::bpm::calibrate_once(&app, &shared);
    let target = followed_window(&state);
    let mut guard = state.auto.lock().map_err(|error| error.to_string())?;
    let snapshot = guard.snapshot(target);
    match found {
        Ok(_) => Ok(snapshot),
        Err(error) => Err(error),
    }
}

#[tauri::command]
pub fn auto_preview(
    app: tauri::AppHandle,
    state: State<'_, Arc<AppState>>,
    slot: u8,
) -> Result<PreviewResult, String> {
    ocr::ensure_com();
    let target = followed_window(&state);
    let profile = {
        let mut guard = state.auto.lock().map_err(|error| error.to_string())?;
        let regions = guard.ensure_profiles();
        regions.into_iter().find(|profile| profile.slot == slot)
    }
    .ok_or_else(|| "该区域槽位不可用，请重新保存一次".to_string())?;
    let strip = AutoState::resolve(&profile, target)
        .ok_or_else(|| "游戏窗口已最小化或不可见，暂时无法定位识别区域".to_string())?;

    let frame = capture::capture(strip.left, strip.top, strip.width, strip.height)?;
    let blank = frame.mean_luma() < 4.0;

    let presets = store::preset_summary(&app);
    // Preview the pixels the reader actually uses. The anchored read cuts the digits
    // out in front of the "bpm" unit and upscales them smoothly; showing the whole
    // region instead made a working read look broken, because the level token and the
    // marquee around the row are what the engine chokes on, not the tempo.
    let anchored = ocr::anchored_tempo(&frame);
    let shown = anchored.strip.as_ref().unwrap_or(&frame);
    let scale = (150usize / shown.width.max(1) as usize).max(2);
    let width = (shown.width as usize) * scale;
    let height = (shown.height as usize) * scale;
    let mut rgba = vec![0u8; width * height * 4];
    for y in 0..height {
        let source_y = y / scale;
        for x in 0..width {
            let source_x = x / scale;
            let from = (source_y * shown.width as usize + source_x) * 4;
            let to = (y * width + x) * 4;
            rgba[to] = shown.bgra[from + 2];
            rgba[to + 1] = shown.bgra[from + 1];
            rgba[to + 2] = shown.bgra[from];
            rgba[to + 3] = 255;
        }
    }

    if blank {
        return Ok(PreviewResult {
            width: width as u32,
            height: height as u32,
            image: base64(&rgba),
            text: String::new(),
            bpm: None,
            shade: None,
            error: Some(
                "截图全黑：游戏可能处于独占全屏，请改为窗口化或窗口化全屏后再试".to_string(),
            ),
        });
    }

    if let Some(bpm) = anchored.bpm {
        let mut shade = None;
        if let Ok(mut guard) = state.auto.lock() {
            guard.runtime.last_text = format!("{bpm} bpm");
            guard.runtime.bpm = Some(bpm);
            guard.runtime.last_error = None;
            let (resolved, source) = resolve_width(bpm, &presets, &guard.config.engine, &guard.config.defaults);
            shade = Some(resolved);
            guard.runtime.source = Some(source);
        }
        return Ok(PreviewResult {
            width: width as u32,
            height: height as u32,
            image: base64(&rgba),
            text: format!("{bpm} bpm"),
            bpm: Some(bpm),
            shade,
            error: None,
        });
    }

    match ocr::recognize(&frame, 3) {
        Ok(text) => {
            let bpm = parse::parse_bpm(&text);
            let mut shade = None;
            if let Ok(mut guard) = state.auto.lock() {
                guard.runtime.last_text = text.clone();
                if let Some(bpm) = bpm {
                    guard.runtime.bpm = Some(bpm);
                    // Same precedence as the worker: the player's preset, their
                    // hand-set width at this tempo, the nearest named tempo, then
                    // the learned curve.
                    let (width, source) = resolve_width(bpm, &presets, &guard.config.engine, &guard.config.defaults);
                    shade = Some(width);
                    guard.runtime.source = Some(source);
                }
            }
            Ok(PreviewResult {
                width: width as u32,
                height: height as u32,
                image: base64(&rgba),
                error: if bpm.is_none() {
                    Some(if anchored.label_seen {
                        "找到了曲速单位，但数字没能读全，已跳过本次读数".to_string()
                    } else {
                        "识别到了文字，但没有找到 60–220 之间的 BPM 数字".to_string()
                    })
                } else {
                    None
                },
                text,
                bpm,
                shade,
            })
        }
        Err(message) => Ok(PreviewResult {
            width: width as u32,
            height: height as u32,
            image: base64(&rgba),
            text: String::new(),
            bpm: None,
            shade: None,
            error: Some(message),
        }),
    }
}

/// Cursor position for framing the strip with the mouse.
///
/// When a game window is followed the position is reported inside its client area,
/// which is exactly the coordinate space the stored offsets use.
#[tauri::command]
pub fn auto_cursor_and_screen(state: State<'_, Arc<AppState>>) -> Result<CursorAndScreen, String> {
    let (x, y) = capture::cursor_position().ok_or_else(|| "读取光标位置失败".to_string())?;
    let (left, top, screen_width, screen_height) = capture::virtual_screen();
    let origin = followed_window(&state).and_then(platform::client_origin);
    let relative = origin.is_some();
    let (x, y) = match origin {
        Some((origin_x, origin_y)) => (x - origin_x, y - origin_y),
        None => (x - left, y - top),
    };
    Ok(CursorAndScreen {
        x,
        y,
        screen_width,
        screen_height,
        screen_left: left,
        screen_top: top,
        relative,
    })
}

#[tauri::command]
pub fn auto_add_anchor(
    app: tauri::AppHandle,
    state: State<'_, Arc<AppState>>,
    bpm: u32,
    width: u32,
) -> Result<AutoSnapshot, String> {
    if !(model::BPM_MIN..=model::BPM_MAX).contains(&bpm) {
        return Err("BPM 需在 60–220 之间".to_string());
    }
    let target = followed_window(&state);
    let mut guard = state.auto.lock().map_err(|error| error.to_string())?;
    guard.config.engine.add_anchor(bpm, width);
    guard.dirty = true;
    guard.save(&app);
    Ok(guard.snapshot(target))
}

#[tauri::command]
pub fn auto_remove_anchor(
    app: tauri::AppHandle,
    state: State<'_, Arc<AppState>>,
    bpm: u32,
) -> Result<AutoSnapshot, String> {
    let target = followed_window(&state);
    let mut guard = state.auto.lock().map_err(|error| error.to_string())?;
    guard.config.engine.remove_anchor(bpm);
    guard.dirty = true;
    guard.save(&app);
    Ok(guard.snapshot(target))
}

/// Called by the window whenever the player changes the width by hand.
#[tauri::command]
pub fn auto_note_manual(state: State<'_, Arc<AppState>>, width: u32) -> Result<(), String> {
    let mut guard = state.auto.lock().map_err(|error| error.to_string())?;
    if !guard.config.enabled {
        return Ok(());
    }
    guard.note_manual(width);
    Ok(())
}

/// Called when a window starts, so the reader knows which width the shade is
/// showing before its first reading.
///
/// Unlike a manual change this is neither a preference nor does it take the width
/// away from the reader: it only says where the shade currently sits.
#[tauri::command]
pub fn auto_note_shade(state: State<'_, Arc<AppState>>, width: u32) -> Result<(), String> {
    let mut guard = state.auto.lock().map_err(|error| error.to_string())?;
    guard.note_shade(width);
    Ok(())
}

/// The width the overlay has finished drawing.
///
/// The reader asks for a width, then the shade glides there over a few frames, so
/// the request is not yet what the player sees. The overlay reports the settled
/// width here, and that is the single value the click-through test and the arrow
/// step are allowed to use: a step taken from anything else — the request, a cached
/// reader value, a frame mid-ease — lands the shade off by however far those
/// numbers disagree.
#[tauri::command]
pub fn auto_settle_width(state: State<'_, Arc<AppState>>, width: u32) -> Result<(), String> {
    let settled = super::model::clamp_width(f64::from(width)) as u32;
    let mut interaction = state.interaction.lock().map_err(|error| error.to_string())?;
    interaction.displayed_width = settled;
    interaction.head_width = None;
    Ok(())
}

/// The width the overlay is easing towards.
///
/// Only the arrow step reads this. It lets a press that lands mid-glide step from the
/// width the shade is about to reach instead of from the one it is leaving.
#[tauri::command]
pub fn auto_head_width(state: State<'_, Arc<AppState>>, width: u32) -> Result<(), String> {
    let heading = super::model::clamp_width(f64::from(width)) as u32;
    let mut interaction = state.interaction.lock().map_err(|error| error.to_string())?;
    interaction.head_width = Some(heading);
    Ok(())
}

#[tauri::command]
pub fn auto_delete_sample(
    app: tauri::AppHandle,
    state: State<'_, Arc<AppState>>,
    index: usize,
) -> Result<AutoSnapshot, String> {
    let target = followed_window(&state);
    let mut guard = state.auto.lock().map_err(|error| error.to_string())?;
    guard.config.engine.remove_sample(index);
    guard.dirty = true;
    guard.save(&app);
    Ok(guard.snapshot(target))
}

#[tauri::command]
pub fn auto_reset_learning(
    app: tauri::AppHandle,
    state: State<'_, Arc<AppState>>,
) -> Result<AutoSnapshot, String> {
    let target = followed_window(&state);
    let mut guard = state.auto.lock().map_err(|error| error.to_string())?;
    guard.config.engine.clear_samples();
    guard.runtime.pending = None;
    guard.dirty = true;
    guard.save(&app);
    Ok(guard.snapshot(target))
}

/// Switch the built-in width table on or off, and optionally replace its rows.
///
/// An empty row list is the shipped table, which is also what clearing the rows by
/// hand falls back to, so a file that has never been edited follows the program.
#[tauri::command]
pub fn auto_set_defaults(
    app: tauri::AppHandle,
    state: State<'_, Arc<AppState>>,
    enabled: bool,
    entries: Option<Vec<super::DefaultEntry>>,
) -> Result<AutoSnapshot, String> {
    let target = followed_window(&state);
    let mut guard = state.auto.lock().map_err(|error| error.to_string())?;
    guard.config.defaults.enabled = enabled;
    if let Some(mut rows) = entries {
        rows.retain(|row| {
            (super::model::BPM_MIN..=super::model::BPM_MAX).contains(&row.bpm)
                && (super::model::WIDTH_MIN..=super::model::WIDTH_MAX).contains(&row.width)
        });
        rows.sort_by_key(|row| row.bpm);
        rows.dedup_by_key(|row| row.bpm);
        // Saving the table untouched must not freeze today's numbers into the file:
        // an identical copy keeps entries empty so later program updates still land.
        if rows == super::builtin_defaults() {
            rows.clear();
        }
        guard.config.defaults.entries = rows;
    }
    // The table answers ahead of the presets, so a width already on screen may have to
    // follow the new numbers on the next reading rather than waiting for a new song.
    guard.runtime.source = None;
    guard.dirty = true;
    guard.save(&app);
    Ok(guard.snapshot(target))
}

/// Put the built-in table back to the rows the program ships.
#[tauri::command]
pub fn auto_reset_defaults(
    app: tauri::AppHandle,
    state: State<'_, Arc<AppState>>,
) -> Result<AutoSnapshot, String> {
    let target = followed_window(&state);
    let mut guard = state.auto.lock().map_err(|error| error.to_string())?;
    guard.config.defaults.entries.clear();
    guard.dirty = true;
    guard.save(&app);
    Ok(guard.snapshot(target))
}
