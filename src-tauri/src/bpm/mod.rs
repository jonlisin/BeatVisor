// Automatic shade width from the tempo the game prints on screen.
//
// Everything here is read-only towards the game: a GDI capture of one small
// strip, Windows' own OCR, and a width model that learns from the width the
// player settles on. No game files, no process access, no injected code.

pub mod capture;
pub mod commands;
pub mod model;
pub mod ocr;
pub mod parse;
pub mod worker;

use std::fs;
use std::path::PathBuf;
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};
use tauri::{AppHandle, Manager};

use crate::platform;

use model::{Engine, Reading, RegionProfile};

/// How long a manual width choice keeps the automatic value from taking over.
pub const OVERRIDE_WINDOW: Duration = Duration::from_secs(8);
/// A manual width has to stand this long before it counts as a preference.
pub const SAMPLE_DWELL: Duration = Duration::from_secs(10);
/// Bumped when the meaning or the shape of a stored region changes. Version 2 stores
/// the strip relative to the game's client area instead of the desktop; version 3
/// keeps two slots per resolution.
pub const CONFIG_VERSION: u32 = 3;

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AutoConfig {
    /// 0 for files written before the strip became window-relative.
    #[serde(default)]
    pub version: u32,
    pub enabled: bool,
    pub profiles: Vec<RegionProfile>,
    pub active: Option<String>,
    pub engine: Engine,
}

impl Default for AutoConfig {
    fn default() -> Self {
        Self {
            version: CONFIG_VERSION,
            enabled: false,
            profiles: Vec::new(),
            active: None,
            engine: Engine::default(),
        }
    }
}

/// A width the player picked by hand, waiting out its dwell window.
#[derive(Clone, Debug)]
pub struct PendingManual {
    pub width: u32,
    pub bpm: u32,
    pub at: Instant,
}

/// Runtime-only state: readings, the override clock and the pending sample.
#[derive(Debug)]
pub struct AutoRuntime {
    pub reading: Option<Reading>,
    pub last_text: String,
    pub last_error: Option<String>,
    pub override_until: Option<Instant>,
    pub pending: Option<PendingManual>,
    pub applied_width: Option<u32>,
    pub bpm: Option<u32>,
    /// "preset" or "curve": which table produced the applied width.
    pub source: Option<&'static str>,
    pub failures: u32,
}

impl Default for AutoRuntime {
    fn default() -> Self {
        Self {
            reading: None,
            last_text: String::new(),
            last_error: None,
            override_until: None,
            pending: None,
            applied_width: None,
            bpm: None,
            source: None,
            failures: 0,
        }
    }
}

#[derive(Debug, Default)]
pub struct AutoState {
    pub config: AutoConfig,
    pub runtime: AutoRuntime,
    /// Samples already written to disk since the last change, so the worker does
    /// not rewrite the file on every tick.
    pub dirty: bool,
}

impl AutoState {
    pub fn load(app: &AppHandle) -> Self {
        let mut config = config_file(app)
            .ok()
            .and_then(|path| fs::read_to_string(path).ok())
            .and_then(|contents| serde_json::from_str::<AutoConfig>(&contents).ok())
            .unwrap_or_default();
        if config.version < CONFIG_VERSION {
            // Older files frame strips with another meaning (desktop pixels, or a
            // single slot), so they are re-framed rather than guessed at. The curve,
            // its anchors and the learned samples stay: they describe widths, not
            // pixels.
            config.version = CONFIG_VERSION;
            config.profiles.clear();
            config.active = None;
        }
        Self {
            config,
            runtime: AutoRuntime::default(),
            dirty: false,
        }
    }

    pub fn save(&mut self, app: &AppHandle) {
        let Ok(path) = config_file(app) else {
            return;
        };
        match serde_json::to_vec_pretty(&self.config) {
            Ok(contents) => {
                if let Err(error) = fs::write(path, contents) {
                    eprintln!("Failed to save auto BPM settings: {error}");
                } else {
                    self.dirty = false;
                }
            }
            Err(error) => eprintln!("Failed to serialise auto BPM settings: {error}"),
        }
    }

    /// Both framed strips for the desktop in use, created on first use so the panel
    /// has something to edit instead of an empty form.
    pub fn ensure_profiles(&mut self) -> Vec<RegionProfile> {
        let (_, _, screen_width, screen_height) = capture::virtual_screen();
        let mut created = false;
        for slot in 0..model::REGION_SLOTS {
            let id = format!("{screen_width}x{screen_height}#{slot}");
            if !self.config.profiles.iter().any(|profile| profile.id == id) {
                self.config
                    .profiles
                    .push(RegionProfile::new(screen_width, screen_height, slot));
                created = true;
            }
        }
        if created {
            self.dirty = true;
        }
        self.active_regions()
    }

    /// The strips to read right now, one per slot, in slot order.
    ///
    /// The offsets inside a profile are taken from the game's client area, so a
    /// framed strip follows the game window instead of a fixed desktop pixel.
    pub fn active_regions(&self) -> Vec<RegionProfile> {
        let (_, _, screen_width, screen_height) = capture::virtual_screen();
        let mut regions: Vec<RegionProfile> = self
            .config
            .profiles
            .iter()
            .filter(|profile| {
                profile.screen_width == screen_width && profile.screen_height == screen_height
            })
            .cloned()
            .collect();
        regions.sort_by_key(|profile| profile.slot);
        regions.dedup_by_key(|profile| profile.slot);
        regions
    }

    /// Resolve the stored offsets against the game window as it is right now.
    pub fn resolve(profile: &RegionProfile, target: Option<isize>) -> Option<StripRect> {
        let (origin, relative) = match target {
            // A followed window that is minimised or hidden has no client origin:
            // reading then would grab whatever happens to sit at those pixels.
            Some(handle) => (platform::client_origin(handle)?, true),
            None => {
                let (left, top, _, _) = capture::virtual_screen();
                ((left, top), false)
            }
        };
        Some(StripRect {
            left: origin.0.saturating_add(profile.left),
            top: origin.1.saturating_add(profile.top),
            width: profile.width,
            height: profile.height,
            relative,
        })
    }

    pub fn note_manual(&mut self, width: u32) {
        let bpm = self.runtime.bpm.unwrap_or(0);
        self.runtime.pending = Some(PendingManual {
            width,
            bpm,
            at: Instant::now(),
        });
        self.runtime.override_until = Some(Instant::now() + OVERRIDE_WINDOW);
        // A change of mind cancels the automatic value for the rest of the window,
        // and forces the next reading to re-apply rather than compare against it.
        self.runtime.applied_width = None;
    }

    /// Commit a manual width once it has stood long enough, and return whether a
    /// sample was stored.
    pub fn commit_pending(&mut self) -> bool {
        let Some(pending) = self.runtime.pending.clone() else {
            return false;
        };
        if pending.at.elapsed() < SAMPLE_DWELL {
            return false;
        }
        self.runtime.pending = None;
        if pending.bpm < model::BPM_MIN || pending.bpm > model::BPM_MAX {
            return false;
        }
        if self.config.engine.add_sample(pending.bpm, pending.width) {
            self.dirty = true;
            return true;
        }
        false
    }

    pub fn overriding(&self) -> bool {
        self.runtime
            .override_until
            .is_some_and(|until| until > Instant::now())
    }
}

pub fn config_file(app: &AppHandle) -> Result<PathBuf, String> {
    let mut directory = app
        .path()
        .app_local_data_dir()
        .map_err(|error| error.to_string())?;
    directory.push("BeatVisor");
    fs::create_dir_all(&directory).map_err(|error| error.to_string())?;
    directory.push("auto-bpm.json");
    Ok(directory)
}

/// Where the framed strip sits on screen for the current tick, in physical pixels.
#[derive(Clone, Copy, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct StripRect {
    pub left: i32,
    pub top: i32,
    pub width: u32,
    pub height: u32,
    /// True when left/top were offset from the game window's client area.
    pub relative: bool,
}

/// Everything the BPM panel needs, in one round trip.
#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AutoSnapshot {
    pub enabled: bool,
    /// Both framed strips for this resolution, in slot order.
    pub regions: Vec<RegionProfile>,
    /// The same strips resolved to screen pixels; empty while the followed window is
    /// gone or minimised.
    pub resolved: Vec<StripRect>,
    /// True when the strips follow the selected game window rather than the desktop.
    pub following: bool,
    pub screen_width: u32,
    pub screen_height: u32,
    pub bpm: Option<u32>,
    pub width: Option<u32>,
    /// Where the applied width came from: a preset labelled with this BPM, or the curve.
    pub source: Option<&'static str>,
    pub last_text: String,
    pub last_error: Option<String>,
    pub lut: Vec<u32>,
    pub anchors: Vec<model::Anchor>,
    pub samples: Vec<model::Sample>,
    pub prior_bpm: u32,
    pub prior_width: u32,
    pub exponent: f64,
    pub overriding: bool,
}

impl AutoState {
    pub fn snapshot(&mut self, target: Option<isize>) -> AutoSnapshot {
        let (_, _, screen_width, screen_height) = capture::virtual_screen();
        let _ = self.ensure_profiles();
        let lut = self.config.engine.lut();
        let exponent = self.config.engine.fit().1;
        let regions = self.active_regions();
        let resolved: Vec<StripRect> = regions
            .iter()
            .filter_map(|profile| AutoState::resolve(profile, target))
            .collect();
        AutoSnapshot {
            enabled: self.config.enabled,
            regions,
            resolved,
            following: target.is_some(),
            screen_width,
            screen_height,
            bpm: self.runtime.bpm,
            width: self.runtime.applied_width,
            source: self.runtime.source,
            last_text: self.runtime.last_text.clone(),
            last_error: self.runtime.last_error.clone(),
            lut,
            anchors: self.config.engine.anchors.clone(),
            samples: self.config.engine.samples.clone(),
            prior_bpm: self.config.engine.prior_bpm,
            prior_width: self.config.engine.prior_width,
            exponent,
            overriding: self.overriding(),
        }
    }
}

/// How far a preset is allowed to stand in for a tempo it does not name exactly.
pub const PRESET_REACH: u32 = 10;

/// The tempo a preset label names, e.g. "128 BPM" → 128.
///
/// Presets are the player's own table, so the label is the only place their BPM
/// lives; scanning its digits also reads the older free-text names.
pub fn label_bpm(label: &str) -> Option<u32> {
    let digits: String = label
        .chars()
        .map(|character| if character.is_ascii_digit() { character } else { ' ' })
        .collect();
    digits
        .split_whitespace()
        .filter_map(|run| run.parse::<u32>().ok())
        .find(|bpm| (model::BPM_MIN..=model::BPM_MAX).contains(bpm))
}

/// Width from the player's BPM presets: an exact match wins, otherwise the closest
/// preset within [`PRESET_REACH`]. `None` means the learned curve decides.
pub fn preset_width(bpm: u32, presets: &[(String, u32)]) -> Option<u32> {
    let mut best: Option<(u32, u32)> = None;
    for (label, width) in presets {
        let Some(preset_bpm) = label_bpm(label) else {
            continue;
        };
        let distance = preset_bpm.abs_diff(bpm);
        if distance > PRESET_REACH {
            continue;
        }
        if best.is_none_or(|(best_distance, _)| distance < best_distance) {
            best = Some((distance, *width));
        }
        if distance == 0 {
            break;
        }
    }
    best.map(|(_, width)| width)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn presets(entries: &[(u32, u32)]) -> Vec<(String, u32)> {
        entries
            .iter()
            .map(|(bpm, width)| (format!("{bpm} BPM"), *width))
            .collect()
    }

    #[test]
    fn a_preset_label_names_its_tempo() {
        assert_eq!(label_bpm("128 BPM"), Some(128));
        assert_eq!(label_bpm("128bpm"), Some(128));
        // Older free-text names still carry the number.
        assert_eq!(label_bpm("慢歌 90"), Some(90));
        assert_eq!(label_bpm("3000 像素"), None, "out-of-range numbers are ignored");
        assert_eq!(label_bpm("默认"), None);
    }

    #[test]
    fn an_exact_preset_wins() {
        let table = presets(&[(90, 260), (128, 190), (160, 150)]);
        assert_eq!(preset_width(128, &table), Some(190));
    }

    #[test]
    fn a_near_preset_stands_in_but_a_distant_one_does_not() {
        let table = presets(&[(128, 190)]);
        assert_eq!(preset_width(132, &table), Some(190), "within reach");
        assert_eq!(preset_width(150, &table), None, "outside reach falls back to the curve");
        assert_eq!(preset_width(120, &presets(&[])), None, "no presets at all");
    }

    #[test]
    fn the_closest_preset_wins_when_two_are_in_reach() {
        let table = presets(&[(120, 220), (125, 200)]);
        assert_eq!(preset_width(124, &table), Some(200));
    }
}
