// The automatic locator.
//
// The game prints the tempo in three fixed places inside its own picture, so the
// boxes are a property of the game, not of the player's monitor. This module finds
// them once, without asking the player to drag anything: it reads the whole game
// picture with the built-in OCR and takes the line boxes the engine itself reports
// for the lines that carry a tempo. The result is stored as fractions of the
// client area, so one calibration survives any resolution or window size.
//
// Reading the whole picture is one OCR call, and the geometry comes from the
// recognition result rather than from guessed tile sizes — which is what makes the
// boxes land on the text at every resolution instead of on 320 px blocks.

use std::time::{Duration, Instant};

use super::capture;
use super::model::{RegionProfile, REGION_SLOTS};
use super::ocr;
use super::StripRect;
use crate::platform;

/// A little slack around the recognized line, so a moving highlight stays inside.
const PAD: u32 = 6;
/// A tempo readout is stored as a tight box around the digits and the unit, so it
/// is only a few characters wide; anything smaller than this is a fragment.
const MIN_BOX: (u32, u32) = (20, 8);
/// The corner line of the in-game HUD is about 11 px tall, which a whole-frame pass
/// cannot read: the picture has to be cut into smaller bands and enlarged for the
/// engine to resolve glyphs that small. The whole frame is read first (the
/// song-select title and the countdown banner are big there), then each band.
const WHOLE_SCALE: u32 = 2;
const QUARTER_SCALE: u32 = 3;

pub struct Found {
    pub profile: RegionProfile,
    pub bpm: Option<u32>,
}

/// The band of the picture that carries a tempo once the match is on: the game
/// prints the full song information along the bottom for the first seconds of a
/// song, and keeps the corner line there afterwards. Expressed as the fraction of
/// the client height where the band starts.
const PROBE_TOP: f32 = 0.56;

/// How long the two looks at one candidate are kept apart: long enough for the game
/// to repaint, short enough that starting a match stays ahead of the first beat.
const SECOND_LOOK: Duration = Duration::from_millis(130);

/// The two readouts a running match prints, as fractions of the client area.
///
/// Both were measured on the game's own 1024 × 768 client: the countdown banner
/// sits along the bottom centre while the song loads, and the song panel keeps a
/// clock in the bottom-left corner for the whole song. The HUD scales with the
/// picture, so the same fractions hold at every window size.
const BANNER_BOX: (f32, f32, f32, f32) = (0.209, 0.858, 0.634, 0.087);
const CLOCK_BOX: (f32, f32, f32, f32) = (0.137, 0.944, 0.079, 0.046);

/// What one look at the playfield read: the banner's tempo, the corner clock, or
/// neither.
#[derive(Debug, Default)]
pub struct Evidence {
    pub bpm: Option<u32>,
    /// Seconds left on the song clock.
    pub clock: Option<u32>,
}

/// The playfield readouts, in screen pixels, for the client area in use now.
fn strip(
    origin: (i32, i32),
    size: (i32, i32),
    (fx, fy, fw, fh): (f32, f32, f32, f32),
) -> (i32, i32, u32, u32) {
    let width = ((fw * size.0 as f32).round() as i32).clamp(24, size.0.max(24));
    let height = ((fh * size.1 as f32).round() as i32).clamp(12, size.1.max(12));
    let left = origin.0 + (fx * size.0 as f32).round() as i32;
    let top = origin.1 + (fy * size.1 as f32).round() as i32;
    (left, top, width as u32, height as u32)
}

/// Read the song clock in the bottom-left song panel.
///
/// The clock is the one statement of the picture that a match is still running and
/// that it is over: it counts down while the song plays and reads 00:00 when the
/// song ends. An empty or covered box yields `None` rather than a guess.
pub fn clock(target: isize) -> Result<Option<u32>, String> {
    let origin =
        platform::client_origin(target).ok_or_else(|| "游戏窗口已最小化或不可见".to_string())?;
    let size = platform::client_size(target).ok_or_else(|| "读不到游戏窗口尺寸".to_string())?;
    if size.0 < 200 || size.1 < 120 {
        return Err("游戏窗口太小".to_string());
    }
    let (left, top, width, height) = strip(origin, size, CLOCK_BOX);
    let frame = capture::capture(left, top, width, height)?;
    // A shade drawn over the panel is flat colour; reading it would turn the box
    // into whatever the player painted. Silence is the honest answer there.
    if frame.mean_luma() < 4.0 {
        return Ok(None);
    }
    let text = ocr::recognize(&frame, 3)?;
    Ok(super::parse::parse_clock(&text))
}

/// Whether a recognized line is the room's own song row rather than the playfield's.
///
/// The room prints `选择歌曲：Lv.6 130 bpm PENTAGON …` along the very bottom of the
/// picture — inside the same band, and at nearly the same height, as the countdown
/// banner `ATB 138 BPM`. The row always carries either the menu label or a level
/// token in front of the tempo, while the banner never does, so the words on the
/// line tell the two apart without depending on where they happen to sit.
fn reads_picker_row(text: &str) -> bool {
    if text.contains("选择歌曲") || text.contains("選擇歌曲") {
        return true;
    }
    let chars: Vec<char> = text.chars().collect();
    for index in 0..chars.len().saturating_sub(1) {
        let first = chars[index].to_ascii_lowercase();
        let second = chars[index + 1].to_ascii_lowercase();
        // The tinted row loses the level word's shape, so `Lv.6` comes back as
        // `Lv.6`, `LV.6` or `Ly.3`; all three spellings are the room's.
        if first != 'l' || (second != 'v' && second != 'y') {
            continue;
        }
        let rest: String = chars[index + 2..].iter().take(3).collect();
        let rest = rest.trim_start_matches(['.', ':', ' ']);
        if rest.chars().next().is_some_and(|c| c.is_ascii_digit()) {
            return true;
        }
    }
    false
}

/// Read the stored song-list row once more, to see whether the tempo the playfield
/// band shows is really that row shining through a blink.
fn picker_tempo(picker: StripRect) -> Option<u32> {
    let frame = capture::capture(picker.left, picker.top, picker.width, picker.height).ok()?;
    if frame.mean_luma() < 4.0 {
        return None;
    }
    ocr::anchored_tempo(&frame).bpm
}

/// The tempo the countdown banner states, or `None` when the box holds the song
/// list's own row instead.
fn banner_tempo(frame: &capture::Frame, scale: u32, picker_bpm: Option<u32>) -> Option<u32> {
    let text = ocr::recognize(frame, scale).ok()?;
    let bpm = super::parse::parse_bpm(&text)?;
    if reads_picker_row(&text) || picker_bpm == Some(bpm) {
        return None;
    }
    Some(bpm)
}

/// The tempo on one band crop, skipping the room's own row.
fn band_tempo(
    picture: &capture::Frame,
    crop: (u32, u32, u32, u32, u32),
    picker_bpm: Option<u32>,
) -> Option<u32> {
    let (x, y, width, height, scale) = crop;
    let region = picture.crop(x, y, width, height)?;
    let found = ocr::tempo_boxes(&region, scale, true).ok()?;
    found.into_iter().find_map(|entry| {
        let bpm = entry.bpm?;
        if reads_picker_row(&entry.text) || picker_bpm == Some(bpm) {
            None
        } else {
            Some(bpm)
        }
    })
}

/// Look for evidence that the match is on, once, without touching the stored boxes.
///
/// Used while a width is held back in the song list: leaving the room blanks the
/// list exactly like starting a song does, so a run of missed reads proves nothing.
/// The tempo the game prints on the playfield — the big countdown banner first, then
/// the corner line — and the running song clock are the evidence that the match has
/// begun. `picker` is the stored song-list box: a tempo read where that row still is
/// belongs to the room, however confidently it was read.
///
/// Every tempo candidate is read twice from the same pixels a blink apart, so one
/// frame caught mid-animation cannot start a match — the double look costs a tenth
/// of a second here instead of a whole tick in the caller, which is what used to
/// put the width several seconds behind the first beat.
pub fn probe(
    target: isize,
    deadline: Duration,
    picker: Option<StripRect>,
) -> Result<Evidence, String> {
    let picker_bpm = picker.and_then(picker_tempo);
    let origin = platform::client_origin(target)
        .ok_or_else(|| "游戏窗口已最小化或不可见".to_string())?;
    let (client_width, client_height) = platform::client_size(target)
        .ok_or_else(|| "读不到游戏窗口尺寸".to_string())?;
    if client_width < 200 || client_height < 120 {
        return Err("游戏窗口太小".to_string());
    }

    let mut evidence = Evidence::default();
    let started = Instant::now();

    // The banner is the largest tempo the game prints, so its own box is read
    // first: cheaper than sweeping the band and far more faithful to the text.
    let (banner_left, banner_top, banner_width, banner_height) =
        strip(origin, (client_width, client_height), BANNER_BOX);
    if let Ok(frame) = capture::capture(banner_left, banner_top, banner_width, banner_height) {
        if frame.mean_luma() >= 4.0 {
            for scale in [2u32, 3] {
                let Some(bpm) = banner_tempo(&frame, scale, picker_bpm) else {
                    continue;
                };
                std::thread::sleep(SECOND_LOOK);
                let again = capture::capture(
                    banner_left,
                    banner_top,
                    banner_width,
                    banner_height,
                )
                .ok()
                .filter(|again| again.mean_luma() >= 4.0)
                .and_then(|again| banner_tempo(&again, scale, picker_bpm));
                if again == Some(bpm) {
                    return Ok(Evidence {
                        bpm: Some(bpm),
                        clock: None,
                    });
                }
                // The frame disagreed with itself: a repaint, not a banner. The band
                // sweep below still gets its chance.
                break;
            }
        }
    }

    // The clock keeps the same shape all song long and needs no bar of text.
    if let Ok(Some(seconds)) = clock(target) {
        evidence.clock = Some(seconds);
    }

    let band_top = (client_height as f32 * PROBE_TOP) as i32;
    let band_height = (client_height - band_top).max(48) as u32;
    let picture =
        capture::capture(origin.0, origin.1 + band_top, client_width as u32, band_height)?;
    if picture.mean_luma() < 4.0 {
        return Err("截图全黑：游戏可能处于独占全屏".to_string());
    }

    let half = client_width as u32 / 2;
    // The banner is wide and the corner line is small, so the band is read whole
    // first and then in two halves at a bigger upscale.
    let crops = [
        (0u32, 0u32, client_width as u32, band_height, 2u32),
        (0, 0, half, band_height, 3),
        (half, 0, client_width as u32 - half, band_height, 3),
    ];
    for crop in crops {
        if started.elapsed() > deadline {
            break;
        }
        let Some(bpm) = band_tempo(&picture, crop, picker_bpm) else {
            continue;
        };
        // The same pixels, a blink later, have to say the same thing.
        std::thread::sleep(SECOND_LOOK);
        let again = capture::capture(origin.0, origin.1 + band_top, client_width as u32, band_height)
            .ok()
            .filter(|again| again.mean_luma() >= 4.0)
            .filter(|again| band_tempo(again, crop, picker_bpm) == Some(bpm));
        if again.is_some() {
            return Ok(Evidence {
                bpm: Some(bpm),
                clock: evidence.clock,
            });
        }
    }
    Ok(evidence)
}

/// Scan the target window's client area and return up to `REGION_SLOTS` boxes.
pub fn locate(target: isize, deadline: Duration) -> Result<Vec<Found>, String> {
    let origin = platform::client_origin(target)
        .ok_or_else(|| "游戏窗口已最小化或不可见，无法自动定位".to_string())?;
    let (client_width, client_height) = platform::client_size(target)
        .ok_or_else(|| "读不到游戏窗口尺寸，无法自动定位".to_string())?;
    if client_width < 200 || client_height < 120 {
        return Err("游戏窗口太小，无法自动定位".to_string());
    }

    let whole = capture::capture(origin.0, origin.1, client_width as u32, client_height as u32)?;
    if whole.mean_luma() < 4.0 {
        return Err("截图全黑：游戏可能处于独占全屏，请改为窗口化或窗口化全屏".to_string());
    }

    let started = Instant::now();
    let mut boxes: Vec<(i32, i32, u32, u32, Option<u32>)> = Vec::new();
    let mut last_error: Option<String> = None;
    // A single sweep of the engine misses a small line every so often, and the
    // whole point of this pass is to be trusted with the game's real layout, so
    // an empty sweep is retried on the same picture before reporting a failure.
    for attempt in 0..2 {
        if attempt > 0 {
            std::thread::sleep(Duration::from_millis(120));
        }
        for (x, y, width, height, scale) in passes(client_width as u32, client_height as u32) {
            if started.elapsed() > deadline || boxes.len() >= REGION_SLOTS as usize {
                break;
            }
            let Some(region) = whole.crop(x, y, width, height) else {
                continue;
            };
            match ocr::tempo_boxes(&region, scale, attempt > 0) {
                Ok(found) => {
                    for mut entry in found {
                        entry.left += x as i32;
                        entry.top += y as i32;
                        collect(&mut boxes, entry, client_width as u32, client_height as u32);
                    }
                }
                Err(error) => last_error = Some(error),
            }
        }
        if !boxes.is_empty() {
            break;
        }
    }

    if boxes.is_empty() {
        if let Some(error) = last_error {
            return Err(error);
        }
        return Ok(Vec::new());
    }

    let found: Vec<Found> = boxes
        .into_iter()
        .filter(|(_, _, width, height, _)| *width >= MIN_BOX.0 && *height >= MIN_BOX.1)
        .take(REGION_SLOTS as usize)
        .enumerate()
        .map(|(index, (left, top, width, height, bpm))| Found {
            profile: RegionProfile::from_pixels(
                index as u8,
                left,
                top,
                width,
                height,
                client_width as u32,
                client_height as u32,
            ),
            bpm,
        })
        .collect();
    Ok(found)
}

/// The crops to read, in order: the whole picture once, then a 2 × 3 band grid
/// enlarged enough to resolve an 11 px line.
fn passes(client_width: u32, client_height: u32) -> Vec<(u32, u32, u32, u32, u32)> {
    let mut list = vec![(0, 0, client_width, client_height, WHOLE_SCALE)];
    let third_width = client_width / 2;
    let third_height = client_height / 3;
    // Small overlaps keep a line that straddles a cut intact in one band.
    let overlap = 24;
    for row in 0..3 {
        for column in 0..2 {
            let x = third_width * column;
            let y = third_height * row;
            let left = x.saturating_sub(overlap);
            let top = y.saturating_sub(overlap);
            let width = (client_width - left).min(third_width + overlap * 2);
            let height = (client_height - top).min(third_height + overlap * 2);
            if width >= client_width && height >= client_height {
                // A tiny window would make the "band" the whole picture.
                continue;
            }
            list.push((left, top, width, height, QUARTER_SCALE));
        }
    }
    list
}

/// Pad a recognized line and fold it into the list, joining boxes that overlap so
/// one line does not eat two of the three available slots.
fn collect(
    boxes: &mut Vec<(i32, i32, u32, u32, Option<u32>)>,
    entry: ocr::TempoBox,
    client_width: u32,
    client_height: u32,
) {
    let left = (entry.left - PAD as i32).max(0) as u32;
    let top = (entry.top - PAD as i32).max(0) as u32;
    let width = (entry.width + PAD * 2).min(client_width.saturating_sub(left));
    let height = (entry.height + PAD * 2).min(client_height.saturating_sub(top));
    if width == 0 || height == 0 {
        return;
    }
    merge(
        boxes,
        (left as i32, top as i32, width, height, entry.bpm),
    );
}

fn merge(boxes: &mut Vec<(i32, i32, u32, u32, Option<u32>)>, hit: (i32, i32, u32, u32, Option<u32>)) {

    for existing in boxes.iter_mut() {
        let overlap_x = (existing.0 + existing.2 as i32).min(hit.0 + hit.2 as i32) - existing.0.max(hit.0);
        let overlap_y = (existing.1 + existing.3 as i32).min(hit.1 + hit.3 as i32) - existing.1.max(hit.1);
        if overlap_x > 20 && overlap_y > 4 {
            let left = existing.0.min(hit.0);
            let top = existing.1.min(hit.1);
            let right = (existing.0 + existing.2 as i32).max(hit.0 + hit.2 as i32);
            let bottom = (existing.1 + existing.3 as i32).max(hit.1 + hit.3 as i32);
            existing.0 = left;
            existing.1 = top;
            existing.2 = (right - left).max(1) as u32;
            existing.3 = (bottom - top).max(1) as u32;
            if existing.4.is_none() {
                existing.4 = hit.4;
            }
            return;
        }
    }
    boxes.push(hit);
}

#[cfg(test)]
mod tests {
    use super::reads_picker_row;

    #[test]
    fn the_rooms_song_row_is_not_the_banner() {
        // The room prints this row in the same band as the countdown banner.
        assert!(reads_picker_row("选择歌曲： Lv.4 130 bpm PENTAGON Do or Not"));
        assert!(reads_picker_row("選擇歌曲： Lv.6 144 bpm"));
        // The tinted 11 px row loses the level word's shape.
        assert!(reads_picker_row("Ly.3 128 bpm 的"));
        assert!(reads_picker_row("LV 7 155 bpm"));
        assert!(reads_picker_row("Lv6 140 bpm"));
        // A fragment where only the level survived still counts.
        assert!(reads_picker_row("Lv.6"));
    }

    #[test]
    fn the_banner_and_song_titles_are_believed() {
        assert!(!reads_picker_row("ATB  138 BPM"));
        assert!(!reads_picker_row("Ecstasy (Morten Granau Remix)"));
        // A title that happens to carry the letters is not a level token: no digit
        // follows, so it stays a candidate.
        assert!(!reads_picker_row("Love Mode BPM 190"));
        assert!(!reads_picker_row("Only You 128 bpm"));
        assert!(!reads_picker_row("138 BPM"));
    }
}

