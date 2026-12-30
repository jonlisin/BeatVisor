// The background reader: every tick it captures the framed strip, reads the BPM
// and decides whether the shade width should follow.
//
// The loop sleeps between reads instead of running a timer thread per frame:
// 700 ms is far below the time it takes a player to notice, and an idle machine
// stays at effectively zero cost.

use std::sync::Arc;
use std::thread;
use std::time::Duration;

use tauri::{AppHandle, Emitter};

use crate::state::AppState;

use super::{capture, ocr, parse, AutoState, Reading};

const TICK: Duration = Duration::from_millis(700);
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
            let (enabled, profile) = match state.auto.lock() {
                Ok(guard) => (guard.config.enabled, guard.active_region()),
                Err(_) => continue,
            };
            let Some(profile) = profile else {
                continue;
            };
            if !enabled {
                continue;
            }

            // The framed strip lives inside the game picture, so it is re-resolved
            // every tick: moving the window must not leave the reader looking at
            // the old desktop pixels.
            let Some(strip) = AutoState::resolve(&profile, target) else {
                let message = "游戏窗口已最小化或不可见，暂停读取".to_string();
                if let Ok(mut guard) = state.auto.lock() {
                    if guard.runtime.last_error.as_deref() != Some(message.as_str()) {
                        guard.runtime.last_error = Some(message.clone());
                        let _ = app.emit("auto-bpm-error", serde_json::json!({ "message": message }));
                    }
                }
                continue;
            };

            let read = capture::capture(strip.left, strip.top, strip.width, strip.height)
                .map_err(|error| error)
                .and_then(|frame| {
                    if frame.mean_luma() < 4.0 {
                        Err("截图全黑：游戏可能处于独占全屏，请改为窗口化或窗口化全屏".to_string())
                    } else {
                        ocr::recognize(&frame, 3)
                    }
                })
                .and_then(|text| {
                    // The raw line is kept either way: it is what the panel shows
                    // when a read fails, and the fastest way to fix a bad region.
                    parse::parse_bpm(&text)
                        .map(|bpm| (bpm, text))
                        .ok_or_else(|| "未在框选区域内找到 60–220 的 BPM 数字".to_string())
                });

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
                    let width = guard.config.engine.width_for(bpm);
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
                                serde_json::json!({ "width": width, "bpm": bpm }),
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
