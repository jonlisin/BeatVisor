// The background reader: every tick it captures the framed strips, reads the BPM
// and decides whether the shade width should follow.
//
// The loop sleeps between reads instead of running a timer thread per frame:
// 400 ms is fast enough to react to a song change before the first beat, and an
// idle machine stays at effectively zero cost.
//
// The game prints the tempo in more than one place — the song-select row, the
// countdown banner and the in-game corner — so the reader is split by phase and
// only one half runs at a time: the song-list strips while the room is up, the
// song clock once the playfield has proven the match began. Each phase is entered
// on its own evidence, so a stale row cannot move a shade mid-song and a stray
// clock cannot end a song that never started.

use std::sync::Arc;
use std::thread;
use std::time::{Duration, Instant};

use tauri::{AppHandle, Emitter};

use crate::state::AppState;
use crate::store;

use super::{
    Action, AutoState, FINISH_SECONDS, MATCH_START_MISSES, PRESETS_NEEDED, PlayExit, Reading,
    Scene, StripRect, bpm_preset_count, calibrate_once, capture, ocr, resolve_width, scan,
};

const TICK: Duration = Duration::from_millis(400);
/// Differences below this are noise and must not move the shade.
const MIN_DELTA_PX: u32 = 2;
/// Background locate attempts before the panel's own button takes over.
const MAX_ATTEMPTS: u32 = 4;
/// How many blank ticks a held width keeps asking the playfield for a tempo before
/// it stops. Past this the player has probably left the room; the width simply
/// stays put and the next song list reading starts the whole thing again.
const PROBE_GIVE_UP: u32 = 20;
/// Every third blank tick is enough to catch a banner that stays up for seconds,
/// and leaves the ordinary 0.4 s rhythm mostly intact.
const PROBE_EVERY: u32 = 3;
/// Budget for one look at the playfield: the banner is large, the corner line small.
const PROBE_DEADLINE: Duration = Duration::from_millis(900);
/// How long a tempo read on the playfield stands as a vote for the match having
/// begun. Two looks, one cadence apart, have to agree before a tempo alone starts
/// the play phase: a single frame is enough for the room's own song row to slip
/// through the band.
const START_VOTE_WINDOW: Duration = Duration::from_millis(2400);
/// The song clock counts in seconds, so half the ordinary cadence is enough to
/// catch it reaching zero within a second of the song ending.
const CLOCK_EVERY: u64 = 2;

pub fn spawn(app: AppHandle, state: Arc<AppState>) {
    spawn_calibrator(app.clone(), state.clone());
    thread::spawn(move || {
        // WinRT needs an apartment on this thread before the first OCR call.
        ocr::ensure_com();
        let mut last_error: Option<String> = None;
        let mut tick: u64 = 0;
        // A tempo read on the playfield that has not been seen twice yet, with the
        // moment it was first read. Cleared as soon as the song list reads again:
        // the room is still up, so nothing there can be a banner.
        let mut start_vote: Option<(u32, Instant)> = None;

        loop {
            thread::sleep(TICK);
            tick += 1;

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
            let (enabled, regions, scene) = match state.auto.lock() {
                Ok(guard) => (
                    guard.config.enabled,
                    guard.active_regions(),
                    guard.runtime.scene,
                ),
                Err(_) => continue,
            };
            if !enabled || regions.is_empty() {
                continue;
            }

            // One reader per phase. The song-list strips are read while the room is
            // up; once the playfield has proven the match began they are not looked
            // at again until the song clock closes the song, so a half-drawn row or
            // a stale frame cannot move the width of a match in progress.
            let playing = scene == Scene::Play;

            let mut resolved_any = false;
            let mut read: Result<(u32, String), String> =
                Err("游戏窗口已最小化或不可见，暂停读取".to_string());
            let mut seen: Vec<(i32, i32, u32, u32)> = Vec::new();
            if !playing {
                for profile in &regions {
                    // The framed strips live inside the game picture, so they are
                    // re-resolved every tick: moving the window must not leave the
                    // reader looking at the old desktop pixels.
                    let Some(strip) = AutoState::resolve(profile, target) else {
                        continue;
                    };
                    resolved_any = true;
                    let (left, top, width, height) = breathing_room(strip, target);
                    let key = (left, top, width, height);
                    if seen.contains(&key) {
                        continue;
                    }
                    seen.push(key);
                    let attempt = capture::capture(left, top, width, height).and_then(|frame| {
                        if frame.mean_luma() < 4.0 {
                            Err("截图全黑：游戏可能处于独占全屏，请改为窗口化或窗口化全屏"
                                .to_string())
                        } else {
                            read_tempo(&frame)
                        }
                    });
                    match attempt {
                        Ok(found) => {
                            read = Ok(found);
                            break;
                        }
                        Err(message) => read = Err(message),
                    }
                }
            }

            if !playing && !resolved_any {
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
            // The reader only pays off with a dense tempo table: below that most
            // songs would fall back to the curve, so the feature stays idle even if
            // an older settings file still has it switched on.
            if bpm_preset_count(&presets) < PRESETS_NEEDED {
                continue;
            }

            // A width held back in the song list waits for positive evidence. The
            // strips going blank is not evidence: leaving the room blanks them too.
            // So once the strips have been blank for a moment, the playfield itself
            // gets one look per tick — the game prints the full song information
            // along its bottom for the first seconds of a song, and the corner line
            // keeps carrying the tempo after that.
            let mut started = false;
            let mut banner_bpm: Option<u32> = None;
            if read.is_ok() {
                // The song list answered, so the room is still up: nothing the
                // playfield showed a moment ago was a banner.
                start_vote = None;
            } else if !playing {
                let probe_now = state
                    .auto
                    .lock()
                    .map(|guard| {
                        guard.runtime.scene == Scene::Select
                            && guard.runtime.armed.is_some()
                            && !guard.overriding()
                            && guard.runtime.misses.saturating_add(1) >= MATCH_START_MISSES
                            && guard.runtime.misses.saturating_add(1) % PROBE_EVERY == 0
                            && guard.runtime.misses < PROBE_GIVE_UP
                    })
                    .unwrap_or(false);
                if probe_now {
                    if let Some(handle) = target {
                        // The stored song-list box goes along: a tempo read where that
                        // row still is belongs to the room, not to the playfield.
                        let picker = regions
                            .first()
                            .and_then(|profile| AutoState::resolve(profile, target))
                            .map(|strip| breathing_room(strip, target))
                            .map(|(left, top, width, height)| StripRect {
                                left,
                                top,
                                width,
                                height,
                                relative: true,
                            });
                        if let Ok(evidence) = scan::probe(handle, PROBE_DEADLINE, picker) {
                            banner_bpm = evidence.bpm;
                            // A clock still counting down is a statement only a
                            // running match makes, so it stands on its own. A tempo
                            // alone can be the room's own row showing through a
                            // blink, so it has to come back on the next look.
                            let clock_running = evidence
                                .clock
                                .is_some_and(|seconds| seconds > FINISH_SECONDS);
                            match evidence.bpm {
                                Some(bpm) => {
                                    let confirmed = start_vote.is_some_and(|(voted, at)| {
                                        voted == bpm && at.elapsed() <= START_VOTE_WINDOW
                                    });
                                    if !confirmed {
                                        start_vote = Some((bpm, Instant::now()));
                                    }
                                    started = clock_running || confirmed;
                                }
                                None => {
                                    start_vote = None;
                                    started = clock_running;
                                }
                            }
                        }
                    }
                }
            }

            // The other half of the phase gate: the play phase reads nothing but the
            // song clock. It counts down to 00:00 and the shade goes back to its
            // shortest, so the result screen and the song list are readable again;
            // a clock that has been gone for a while ends the song the same way, for
            // a match left early.
            let mut clock_now: Option<u32> = None;
            let mut clock_blank = false;
            if playing && tick % CLOCK_EVERY == 0 {
                match target.map(|handle| scan::clock(handle)) {
                    Some(Ok(Some(seconds))) => clock_now = Some(seconds),
                    // The box was captured but held no clock: the song panel is not
                    // there any more.
                    Some(Ok(None)) => clock_blank = true,
                    // The window itself is unavailable — minimised, moved away. That
                    // is not the song ending, so the run of misses is left alone.
                    Some(Err(_)) => {}
                    None => clock_blank = true,
                }
            }

            let mut guard = match state.auto.lock() {
                Ok(guard) => guard,
                Err(_) => continue,
            };

            match read {
                Ok((bpm, text)) => {
                    // The song list animates while the room draws songs, so a tempo
                    // read there is only believed once a second read agrees with it.
                    // In play the banner states it outright, so no waiting there.
                    if guard.runtime.scene == Scene::Select && !guard.runtime.believe(bpm) {
                        continue;
                    }
                    guard.runtime.bpm = Some(bpm);
                    guard.runtime.last_text = text.clone();
                    guard.runtime.failures = 0;
                    guard.runtime.misses = 0;
                    if last_error.is_some() {
                        last_error = None;
                        guard.runtime.last_error = None;
                    }
                    // The player's own statements outrank the model: their preset,
                    // their hand-set width at this tempo, the nearest tempo they
                    // named, and only then the learned curve.
                    let (width, source) = resolve_width(bpm, &presets, &guard.config.engine);
                    guard.runtime.source = Some(source);
                    guard.runtime.reading = Some(Reading { bpm, width, text });
                    if let Some(reading) = guard.runtime.reading.clone() {
                        if let Err(error) = app.emit("auto-bpm", &reading) {
                            eprintln!("Failed to publish the BPM reading: {error}");
                        }
                    }

                    // A manual choice owns the width for a few seconds, and the
                    // shade is only moved when the change is big enough to see.
                    if !guard.overriding() {
                        let held_before = guard.runtime.armed;
                        match guard.decide(width) {
                            Action::Apply(target) => {
                                let previous = guard.runtime.applied_width;
                                // The shade the window reports is the truth: if a width was
                                // published but never reached the screen, the reader has to
                                // publish it again instead of assuming it landed.
                                let actual = guard.runtime.shade_width;
                                let pending = match actual {
                                    None => true,
                                    Some(real) => target.abs_diff(real) >= MIN_DELTA_PX,
                                };
                                let should_apply = pending
                                    || match previous {
                                        None => true,
                                        Some(last) => target.abs_diff(last) >= MIN_DELTA_PX,
                                    };
                                if should_apply {
                                    guard.runtime.applied_width = Some(target);
                                    guard.runtime.shade_width = Some(target);
                                    if let Err(error) = app.emit(
                                        "auto-width",
                                        serde_json::json!({ "width": target, "bpm": bpm, "source": source }),
                                    ) {
                                        eprintln!("Failed to publish the automatic width: {error}");
                                    }
                                }
                                if held_before.is_some() {
                                    if let Err(error) = app.emit(
                                        "auto-armed",
                                        serde_json::json!({ "armed": null, "scene": "select" }),
                                    ) {
                                        eprintln!("Failed to publish the armed width: {error}");
                                    }
                                }
                            }
                            Action::Hold(held) => {
                                // The shade sits at its shortest in the song list: the
                                // width this song needs waits for the match to start.
                                if held_before != Some(held) {
                                    if let Err(error) = app.emit(
                                        "auto-armed",
                                        serde_json::json!({ "armed": held, "scene": "select" }),
                                    ) {
                                        eprintln!("Failed to publish the armed width: {error}");
                                    }
                                }
                            }
                        }
                    }
                }
                Err(message) => {
                    if !playing {
                        guard.runtime.failures = guard.runtime.failures.saturating_add(1);
                        guard.note_miss();
                    }
                    // Only the playfield printing a tempo, or a clock that is still
                    // counting down, releases the held width.
                    let mut entered = false;
                    let released = if started {
                        match banner_bpm {
                            // The banner states the tempo of its own accord, so it
                            // outranks the song-list read: recalculate the width from
                            // it and apply the result rather than the held value.
                            Some(bpm) => {
                                let (width, source) =
                                    resolve_width(bpm, &presets, &guard.config.engine);
                                guard.runtime.source = Some(source);
                                if guard.runtime.bpm != Some(bpm) {
                                    guard.runtime.bpm = Some(bpm);
                                    guard.runtime.reading = Some(Reading {
                                        bpm,
                                        width,
                                        text: format!("{bpm} bpm"),
                                    });
                                    if let Some(reading) = guard.runtime.reading.clone() {
                                        if let Err(error) = app.emit("auto-bpm", &reading) {
                                            eprintln!("Failed to publish the BPM reading: {error}");
                                        }
                                    }
                                }
                                entered = guard.runtime.scene != Scene::Play;
                                guard
                                    .confirm_start_with(width)
                                    .map(|width| (width, bpm, source))
                            }
                            None => {
                                let bpm = guard.runtime.bpm.unwrap_or(0);
                                let source = guard.runtime.source.unwrap_or("curve");
                                entered = guard.runtime.scene != Scene::Play;
                                guard.confirm_start().map(|width| (width, bpm, source))
                            }
                        }
                    } else {
                        None
                    };
                    if let Some((width, bpm, source)) = released {
                        if let Err(error) = app.emit(
                            "auto-width",
                            serde_json::json!({ "width": width, "bpm": bpm, "source": source }),
                        ) {
                            eprintln!("Failed to publish the held width: {error}");
                        }
                    }
                    // The phase change is announced even when the shade was already
                    // carrying the width: the panel has to know the clock is being
                    // watched from now on, and the strip reader shut off.
                    if entered {
                        if let Err(error) = app.emit(
                            "auto-armed",
                            serde_json::json!({ "armed": null, "scene": "play", "clock": null }),
                        ) {
                            eprintln!("Failed to publish the armed width: {error}");
                        }
                    }
                    // Once a tempo is known, a strip that stopped showing it — the
                    // song-select row during play, say — is not an error worth
                    // reporting: the last reading still drives the shade.
                    if guard.runtime.bpm.is_none() {
                        guard.runtime.last_error = Some(message.clone());
                        if last_error.as_deref() != Some(message.as_str()) {
                            last_error = Some(message.clone());
                            if let Err(error) = app
                                .emit("auto-bpm-error", serde_json::json!({ "message": message }))
                            {
                                eprintln!("Failed to publish the read error: {error}");
                            }
                        }
                    }
                }
            }

            // The song clock is the one statement that the match is over: the game
            // counts it down to 00:00, and the shade goes back to its shortest so
            // the result screen and the song list are readable again.
            if let Some(seconds) = clock_now {
                match guard.note_clock(seconds) {
                    Some(exit) => {
                        publish_exit(&app, &guard, exit);
                    }
                    None => {
                        if let Err(error) = app.emit(
                            "auto-armed",
                            serde_json::json!({ "armed": null, "scene": "play", "clock": seconds }),
                        ) {
                            eprintln!("Failed to publish the song clock: {error}");
                        }
                    }
                }
            } else if clock_blank {
                // The clock has been gone long enough that the song is over without
                // the game saying so: the shade goes back to its shortest and the
                // song list, with its strip reader, takes over again. A play phase
                // that never showed a clock only hands the reader back.
                if let Some(exit) = guard.note_clock_miss() {
                    publish_exit(&app, &guard, exit);
                }
            }

            if guard.dirty {
                guard.save(&app);
            }
        }
    });
}

/// Publish what the end of the play phase did with the shade: a really finished
/// song hands the shade back at its shortest, a play phase that turned out to be the
/// waiting room only hands the reader back.
fn publish_exit(app: &AppHandle, guard: &AutoState, exit: PlayExit) {
    if let PlayExit::Retract(width) = exit {
        let bpm = guard.runtime.bpm.unwrap_or(0);
        let source = guard.runtime.source.unwrap_or("curve");
        if let Err(error) = app.emit(
            "auto-width",
            serde_json::json!({
                "width": width,
                "bpm": bpm,
                "source": source,
                "retract": true
            }),
        ) {
            eprintln!("Failed to retract the shade: {error}");
        }
    }
    if let Err(error) = app.emit(
        "auto-armed",
        serde_json::json!({ "armed": null, "scene": "select", "clock": null }),
    ) {
        eprintln!("Failed to publish the scene: {error}");
    }
}

/// Read one strip: the digits in front of the unit first, the whole line as a
/// fallback for strips framed without a readable unit.
fn read_tempo(frame: &capture::Frame) -> Result<(u32, String), String> {
    // The row is set in an 11 px tinted face where a whole-line read loses the tail
    // of the tempo ("Lv.6 130 bpm" → "． 6 1"); two crops of the digits alone, on a
    // smoothly stretched picture, read it whole.
    let anchored = ocr::anchored_tempo(frame);
    if let Some(bpm) = anchored.bpm {
        // The panel prints this line verbatim, so it stays the shape the game uses.
        return Ok((bpm, format!("{bpm} bpm")));
    }
    // The unit was there but its digits were not read whole. Adjusting on a fragment
    // is worse than waiting a beat for the next frame.
    if anchored.label_seen {
        return Err("框内曲速数字未能读全，已跳过本次读数".to_string());
    }

    // No unit on the strip: count the renderings of the whole line instead. Two
    // upscales are counted because each one misreads its own way.
    let mut sweep = ocr::tempo_votes(frame, 3);
    if sweep.text_seen {
        let finer = ocr::tempo_votes(frame, 5);
        for (value, count) in finer.votes {
            match sweep.votes.iter_mut().find(|(seen, _)| *seen == value) {
                Some(entry) => entry.1 += count,
                None => sweep.votes.push((value, count)),
            }
        }
        sweep.votes.sort_by(|left, right| right.1.cmp(&left.1));
    }
    // A tie means the renderings split between two tempos, and neither is believed.
    let agreed = match sweep.votes.as_slice() {
        [best, second, ..] if best.1 == second.1 => None,
        [best, ..] => Some(*best),
        [] => None,
    };
    match agreed {
        Some((bpm, _)) => Ok((bpm, format!("{bpm} bpm"))),
        None => Err("未在框选区域内找到 60–220 的 BPM 数字".to_string()),
    }
}

/// The patch actually read: the stored box plus room around it.
///
/// The box was located on one particular song, and the song list writes its row
/// from a fixed left edge: a two-digit level ("Lv.10") pushes the tempo a few
/// pixels right, which used to shave the leading digit off the readout and turn
/// 136 into "36" or "38". Reading a wider patch keeps the whole readout inside
/// whatever the level, the marquee or a window drag does to it.
fn breathing_room(strip: StripRect, target: Option<isize>) -> (i32, i32, u32, u32) {
    let pad_x = ((strip.width as f32 * 0.4).round() as i32).max(10);
    let pad_y = ((strip.height as f32 * 0.3).round() as i32).max(3);
    let mut left = strip.left - pad_x;
    let mut top = strip.top - pad_y;
    let mut right = strip.left + strip.width as i32 + pad_x;
    let mut bottom = strip.top + strip.height as i32 + pad_y;
    // Never read outside the game picture: those pixels belong to another window.
    if let Some(handle) = target {
        if let (Some((origin_x, origin_y)), Some((width, height))) = (
            crate::platform::client_origin(handle),
            crate::platform::client_size(handle),
        ) {
            left = left.max(origin_x);
            top = top.max(origin_y);
            right = right.min(origin_x + width);
            bottom = bottom.min(origin_y + height);
        }
    }
    left = left.max(0);
    top = top.max(0);
    (
        left,
        top,
        (right - left).max(1) as u32,
        (bottom - top).max(1) as u32,
    )
}

/// The locator, while the boxes are still a guess.
/// A fresh install only has a seeded box, so the real ones are looked for in the
/// background as soon as the game window is available and the feature is on. It
/// stops for good once the picture has been calibrated once: the boxes are stored
/// as fractions, so a resolution change does not invalidate them.
fn spawn_calibrator(app: AppHandle, state: Arc<AppState>) {
    thread::spawn(move || {
        ocr::ensure_com();
        let mut failures = 0u32;
        loop {
            // Give the game a moment to settle, and back off after a failed scan so
            // an exclusive-fullscreen session is not hammered.
            thread::sleep(TICK + Duration::from_secs(2 + u64::from(failures.min(4)) * 2));

            let enabled = state
                .auto
                .lock()
                .map(|guard| guard.config.enabled && guard.needs_calibration())
                .unwrap_or(false);
            if !enabled {
                continue;
            }
            // Four passes is enough to cover the song-select screen, the countdown
            // banner and the in-game corner. Past that the picture simply has no
            // readable tempo on it; the panel's button retries on demand instead of
            // scanning the game for the rest of the session.
            if failures >= MAX_ATTEMPTS {
                break;
            }
            let target = state.target.lock().ok().and_then(|handle| *handle);
            if target.is_none() {
                continue;
            }
            match calibrate_once(&app, &state) {
                Ok(count) => {
                    failures = 0;
                    if let Err(error) =
                        app.emit("auto-calibrated", serde_json::json!({ "boxes": count }))
                    {
                        eprintln!("Failed to announce the calibration: {error}");
                    }
                }
                Err(error) => {
                    failures += 1;
                    if failures >= MAX_ATTEMPTS {
                        let message = format!(
                            "未能自动定位曲速显示位置（{error}）。请在游戏显示曲速的界面点「自动定位」重试。"
                        );
                        if let Ok(mut guard) = state.auto.lock() {
                            guard.runtime.last_error = Some(message.clone());
                        }
                        if let Err(error) =
                            app.emit("auto-bpm-error", serde_json::json!({ "message": message }))
                        {
                            eprintln!("Failed to publish the locate error: {error}");
                        }
                    }
                }
            }
        }
    });
}
