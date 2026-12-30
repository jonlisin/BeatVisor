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
use crate::platform;

/// A little slack around the recognized line, so a moving highlight stays inside.
const PAD: u32 = 6;
/// An accepted box must still be a sane strip: the corner line is about 11 px tall.
const MIN_BOX: (u32, u32) = (40, 8);
/// The corner line of the in-game HUD is about 11 px tall, which a whole-frame pass
/// cannot read: the picture has to be cut into quarters and enlarged for the engine
/// to resolve glyphs that small. The whole frame is read first (the song-select
/// title and the countdown banner are big there), then each quarter.
const WHOLE_SCALE: u32 = 2;
const QUARTER_SCALE: u32 = 3;

pub struct Found {
    pub profile: RegionProfile,
    pub bpm: Option<u32>,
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
    for (x, y, width, height, scale) in passes(client_width as u32, client_height as u32) {
        if started.elapsed() > deadline || boxes.len() >= REGION_SLOTS as usize {
            break;
        }
        let Some(region) = whole.crop(x, y, width, height) else {
            continue;
        };
        match ocr::tempo_boxes(&region, scale) {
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

/// The crops to read, in order: the whole picture once, then its four quarters
/// enlarged enough to resolve an 11 px line.
fn passes(client_width: u32, client_height: u32) -> Vec<(u32, u32, u32, u32, u32)> {
    let mut list = vec![(0, 0, client_width, client_height, WHOLE_SCALE)];
    let half_width = client_width / 2;
    let half_height = client_height / 2;
    // Small overlaps keep a line that straddles a cut intact in one quarter.
    let overlap = 24;
    for (index, (x, y)) in [
        (0, 0),
        (half_width, 0),
        (0, half_height),
        (half_width, half_height),
    ]
    .into_iter()
    .enumerate()
    {
        let left = x.saturating_sub(overlap);
        let top = y.saturating_sub(overlap);
        let width = (client_width - left).min(half_width + overlap * 2);
        let height = (client_height - top).min(half_height + overlap * 2);
        if index == 0 && width >= client_width && height >= client_height {
            // A tiny window would make the "quarter" the whole picture.
            continue;
        }
        list.push((left, top, width, height, QUARTER_SCALE));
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

