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
/// Bumped when the meaning of a stored region changes. Version 2 stores the strip
/// relative to the game's client area instead of the desktop.
pub const CONFIG_VERSION: u32 = 2;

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
            // Version 1 stored desktop pixels; under the new meaning they would frame
            // the wrong patch, so the region is re-framed rather than guessed at.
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

    /// The profile matching the desktop in use, created on first use so the tile
    /// has something to edit instead of an empty form.
    pub fn ensure_profile(&mut self) -> RegionProfile {
        let (_, _, screen_width, screen_height) = capture::virtual_screen();
        let id = format!("{screen_width}x{screen_height}");
        if !self.config.profiles.iter().any(|profile| profile.id == id) {
            self.config.profiles.push(RegionProfile::new(screen_width, screen_height));
            self.dirty = true;
        }
        if self.config.active.as_deref() != Some(id.as_str()) {
            self.config.active = Some(id.clone());
            self.dirty = true;
        }
        self.config
            .profiles
            .iter()
            .find(|profile| profile.id == id)
            .cloned()
            .unwrap_or_else(|| RegionProfile::new(screen_width, screen_height))
    }

    /// The strip to read right now, if the app is on and this screen has one.
    ///
    /// The offsets inside the profile are taken from the game's client area, so the
    /// framed strip follows the game window instead of a fixed desktop pixel.
    pub fn active_region(&self) -> Option<RegionProfile> {
        let (_, _, screen_width, screen_height) = capture::virtual_screen();
        let id = format!("{screen_width}x{screen_height}");
        self.config
            .profiles
            .iter()
            .find(|profile| profile.id == id)
            .cloned()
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
    pub region: Option<RegionProfile>,
    /// The same region resolved to screen pixels; `None` when the followed window is
    /// gone or minimised.
    pub resolved: Option<StripRect>,
    /// True when the strip follows the selected game window rather than the desktop.
    pub following: bool,
    pub screen_width: u32,
    pub screen_height: u32,
    pub bpm: Option<u32>,
    pub width: Option<u32>,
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
        let _ = self.ensure_profile();
        let lut = self.config.engine.lut();
        let exponent = self.config.engine.fit().1;
        let region = self.active_region();
        let resolved = region
            .as_ref()
            .and_then(|profile| AutoState::resolve(profile, target));
        AutoSnapshot {
            enabled: self.config.enabled,
            region,
            resolved,
            following: target.is_some(),
            screen_width,
            screen_height,
            bpm: self.runtime.bpm,
            width: self.runtime.applied_width,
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
