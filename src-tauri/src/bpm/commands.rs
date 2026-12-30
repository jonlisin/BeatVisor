// IPC surface for the BPM panel.

use std::sync::Arc;

use serde::Serialize;
use tauri::State;

use crate::platform;
use crate::state::AppState;
use crate::store;

use super::{capture, model, ocr, parse, preset_width, AutoSnapshot, AutoState};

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
    guard.config.enabled = enabled;
    guard.runtime.applied_width = None;
    guard.runtime.failures = 0;
    guard.runtime.pending = None;
    guard.save(&app);
    Ok(guard.snapshot(target))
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
    let mut guard = state.auto.lock().map_err(|error| error.to_string())?;
    guard.ensure_profiles();
    let id = guard
        .active_regions()
        .iter()
        .find(|profile| profile.slot == slot)
        .map(|profile| profile.id.clone())
        .ok_or_else(|| "该区域槽位不可用".to_string())?;
    if let Some(entry) = guard.config.profiles.iter_mut().find(|entry| entry.id == id) {
        entry.left = left;
        entry.top = top;
        entry.width = width.min(2048);
        entry.height = height.min(512);
    }
    guard.config.active = Some(id);
    guard.dirty = true;
    guard.save(&app);
    Ok(guard.snapshot(target))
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

    // Fail early with a precise reason: a strip that hangs outside the game
    // picture would otherwise be silently filled with desktop pixels.
    if strip.relative {
        if let Some((client_width, client_height)) = target.and_then(crate::platform::client_size) {
            if profile.left + profile.width as i32 > client_width
                || profile.top + profile.height as i32 > client_height
            {
                return Err("识别区域超出游戏窗口范围，请在游戏内重新框选左上角".to_string());
            }
        }
    }

    let frame = capture::capture(strip.left, strip.top, strip.width, strip.height)?;
    let blank = frame.mean_luma() < 4.0;

    // Swap BGRA to RGBA and upscale 2× so the preview is legible at panel size.
    let scale = 2usize;
    let width = (frame.width as usize) * scale;
    let height = (frame.height as usize) * scale;
    let mut rgba = vec![0u8; width * height * 4];
    for y in 0..height {
        let source_y = y / scale;
        for x in 0..width {
            let source_x = x / scale;
            let from = (source_y * frame.width as usize + source_x) * 4;
            let to = (y * width + x) * 4;
            rgba[to] = frame.bgra[from + 2];
            rgba[to + 1] = frame.bgra[from + 1];
            rgba[to + 2] = frame.bgra[from];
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

    let presets = store::preset_summary(&app);
    match ocr::recognize(&frame, 3) {
        Ok(text) => {
            let bpm = parse::parse_bpm(&text);
            let mut shade = None;
            if let Ok(mut guard) = state.auto.lock() {
                guard.runtime.last_text = text.clone();
                if let Some(bpm) = bpm {
                    guard.runtime.bpm = Some(bpm);
                    // Same precedence as the worker: presets first, curve as fallback.
                    let (width, source) = match preset_width(bpm, &presets) {
                        Some(width) => (width, "preset"),
                        None => (guard.config.engine.width_for(bpm), "curve"),
                    };
                    shade = Some(width);
                    guard.runtime.source = Some(source);
                }
            }
            Ok(PreviewResult {
                width: width as u32,
                height: height as u32,
                image: base64(&rgba),
                error: if bpm.is_none() {
                    Some("识别到了文字，但没有找到 60–220 之间的 BPM 数字".to_string())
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
