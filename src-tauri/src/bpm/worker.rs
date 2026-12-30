// The background reader: every tick it captures the framed strips, reads the BPM
// and decides whether the shade width should follow.
//
// The loop sleeps between reads instead of running a timer thread per frame:
// 400 ms is fast enough to react to a song change before the first beat, and an
// idle machine stays at effectively zero cost.
//
// The game prints the tempo in more than one place — the song-select row, the
// countdown banner and the in-game corner — so each tick reads every framed slot
// and takes the first that yields a number.

use std::sync::Arc;
use std::thread;
use std::time::Duration;

use tauri::{AppHandle, Emitter};

use crate::state::AppState;
use crate::store;

use super::{capture, ocr, parse, preset_width, AutoState, Reading};

const TICK: Duration = Duration::from_millis(400);
/// Differences below this are noise and must not move the shade.
const MIN_DELTA_PX: u32 = 2;

pub fn spawn(app: AppHandle, state: Arc<AppState>) {
    thread::spawn(move || {
        // WinRT needs an apartment on this thread before the first OCR call.
        ocr::ensure_com();
        let mut last_error: Option<String> = None;

        loop {
            thread::sleep(TICK);

            // A manual width becomes a training sample once it has stood still.
            if let Ok(mut guard) = state.auto.lock() {
                if guard.commit_pending() {
                    guard.save(&app);
                    if let Err(error) = app.emit("auto-learned", ()) {
                        eprintln!("Failed to announce a learned sample: {error}");
                    }
                }
            }

            let target = state.target.lock().ok().and_then(|handle| *handle);
            let (enabled, regions) = match state.auto.lock() {
                Ok(guard) => (guard.config.enabled, guard.active_regions()),
                Err(_) => continue,
            };
            if !enabled || regions.is_empty() {
                continue;
            }

            let mut resolved_any = false;
            let mut read: Result<(u32, String), String> =
                Err("游戏窗口已最小化或不可见，暂停读取".to_string());
            let mut seen: Vec<(i32, i32, u32, u32)> = Vec::new();
            for profile in &regions {
                // The framed strips live inside the game picture, so they are
                // re-resolved every tick: moving the window must not leave the
                // reader looking at the old desktop pixels.
                let Some(strip) = AutoState::resolve(profile, target) else {
                    continue;
                };
                resolved_any = true;
                // A strip framed on a larger picture (or before the game was
                // switched to windowed mode) would make the reader grab pixels
                // outside the picture and report "no BPM found" forever; say what
                // is actually wrong instead.
                if strip.relative {
                    if let Some((client_width, client_height)) = target.and_then(crate::platform::client_size) {
                        let outside = profile.left + profile.width as i32 > client_width
                            || profile.top + profile.height as i32 > client_height;
                        if outside {
                            read = Err("识别区域超出游戏窗口范围，请在游戏内重新框选左上角".to_string());
                            continue;
                        }
                    }
                }
                // Both slots keep the factory default until the user frames them:
                // reading the very same pixels twice per tick only wastes a read.
                let key = (strip.left, strip.top, strip.width, strip.height);
                if seen.contains(&key) {
                    continue;
                }
                seen.push(key);
                let attempt = capture::capture(strip.left, strip.top, strip.width, strip.height)
                    .and_then(|frame| {
                        if frame.mean_luma() < 4.0 {
                            Err(
                                "截图全黑：游戏可能处于独占全屏，请改为窗口化或窗口化全屏"
                                    .to_string(),
                            )
                        } else {
                            ocr::recognize(&frame, 3)
                        }
                    })
                    .and_then(|text| {
                        // The raw line is kept either way: it is what the panel shows
                        // when a read fails, and the fastest way to fix a bad strip.
                        parse::parse_bpm(&text)
                            .map(|bpm| (bpm, text))
                            .ok_or_else(|| "未在框选区域内找到 60–220 的 BPM 数字".to_string())
                    });
                match attempt {
                    Ok(found) => {
                        read = Ok(found);
                        break;
                    }
                    Err(message) => read = Err(message),
                }
            }

            if !resolved_any {
                let message = "游戏窗口已最小化或不可见，暂停读取".to_string();
                if let Ok(mut guard) = state.auto.lock() {
                    if guard.runtime.last_error.as_deref() != Some(message.as_str()) {
                        guard.runtime.last_error = Some(message.clone());
                        if let Err(error) =
                            app.emit("auto-bpm-error", serde_json::json!({ "message": message }))
                        {
                            eprintln!("Failed to publish the read error: {error}");
                        }
                    }
                }
                continue;
            }

            // Slides read this every tick; it is one small JSON file and keeps the
            // preset list authoritative even after an import or a hand edit.
            let presets = store::preset_summary(&app);

            let mut guard = match state.auto.lock() {
                Ok(guard) => guard,
                Err(_) => continue,
            };

            match read {
                Ok((bpm, text)) => {
                    guard.runtime.bpm = Some(bpm);
                    guard.runtime.last_text = text.clone();
                    guard.runtime.failures = 0;
                    if last_error.is_some() {
                        last_error = None;
                        guard.runtime.last_error = None;
                    }
                    // The player's own BPM presets outrank the learned curve: they are
                    // an explicit choice, the curve only fills the gaps between them.
                    let (width, source) = match preset_width(bpm, &presets) {
                        Some(width) => (width, "preset"),
                        None => (guard.config.engine.width_for(bpm), "curve"),
                    };
                    guard.runtime.source = Some(source);
                    guard.runtime.reading = Some(Reading {
                        bpm,
                        width,
                        text,
                    });
                    if let Some(reading) = guard.runtime.reading.clone() {
                        if let Err(error) = app.emit("auto-bpm", &reading) {
                            eprintln!("Failed to publish the BPM reading: {error}");
                        }
                    }

                    // A manual choice owns the width for a few seconds, and the
                    // shade is only moved when the change is big enough to see.
                    if !guard.overriding() {
                        let previous = guard.runtime.applied_width;
                        let should_apply = match previous {
                            None => true,
                            Some(last) => width.abs_diff(last) >= MIN_DELTA_PX,
                        };
                        if should_apply {
                            guard.runtime.applied_width = Some(width);
                            if let Err(error) = app.emit(
                                "auto-width",
                                serde_json::json!({ "width": width, "bpm": bpm, "source": source }),
                            ) {
                                eprintln!("Failed to publish the automatic width: {error}");
                            }
                        }
                    }
                }
                Err(message) => {
                    guard.runtime.failures = guard.runtime.failures.saturating_add(1);
                    guard.runtime.last_error = Some(message.clone());
                    // One notice per failure streak, not one per tick.
                    if last_error.as_deref() != Some(message.as_str()) {
                        last_error = Some(message.clone());
                        if let Err(error) = app.emit(
                            "auto-bpm-error",
                            serde_json::json!({ "message": message }),
                        ) {
                            eprintln!("Failed to publish the read error: {error}");
                        }
                    }
                }
            }

            if guard.dirty {
                guard.save(&app);
            }
        }
    });
}
