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
pub mod scan;
pub mod worker;

use std::fs;
use std::path::PathBuf;
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};
use tauri::{AppHandle, Emitter, Manager};

use crate::platform;

use model::{Engine, Reading, RegionProfile};

/// How long a manual width choice keeps the automatic value from taking over.
pub const OVERRIDE_WINDOW: Duration = Duration::from_secs(8);
/// A manual width has to stand this long before it counts as a preference.
pub const SAMPLE_DWELL: Duration = Duration::from_secs(10);
/// The song clock the game keeps in its song panel counts down to 00:00, and that
/// zero is the end of the song. Only the zero itself counts: reading 00:02 while
/// two seconds are still to play is not the end, and pulling the shade back there
/// takes those last seconds away.
pub const FINISH_SECONDS: u32 = 0;
/// How long a song has to have been running before any end-of-song reading is
/// believed. The loading screen prints its own 00:00 before the first note, and a
/// reader that trusted it would pull the shade back right after opening it.
pub const PLAY_GRACE: Duration = Duration::from_secs(10);
/// How many reads of the song list have to agree before the width is armed there.
/// The row animates while the room draws songs and loses a digit every so often,
/// so one read is not trusted; waiting another tick costs 0.4 s.
pub const CONFIRM_READS: u8 = 2;
/// Ticks without a reading, once a tempo has been seen, before the playfield is
/// worth a look. It is a delay, not a verdict: a blank song list means either a
/// match starting or a room left.
pub const MATCH_START_MISSES: u32 = 3;
/// Song-clock reads in a row that found nothing before the play phase gives up.
/// The clock is printed all song long, so a run this long means the song is over
/// or the player left it, not that one frame went unreadable. At one read every
/// 0.8 s this is roughly six seconds — short enough to hand the shade back soon
/// after the match is left, long enough to ride out a blink of the readout.
pub const CLOCK_GIVE_UP: u32 = 7;
/// Bumped when the meaning or the shape of a stored region changes. Version 2 stores
/// the strip relative to the game's client area instead of the desktop; version 3
/// keeps several slots; version 4 stores each slot as fractions of the client area,
/// so one calibration fits every resolution.
pub const CONFIG_VERSION: u32 = 4;

/// One row of the built-in width table: a tempo a song runs at, and the width the
/// shade takes there.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DefaultEntry {
    pub bpm: u32,
    pub width: u32,
}

/// The built-in table: an out-of-the-box answer for every tempo, so a player who has
/// never made a preset still gets a sensible width.
///
/// It is kept apart from the toolbar presets on purpose. As presets the rows would fill
/// the floating bar with three dozen chips, and the player's own table would be buried
/// among them; here the rows answer only where the player has said nothing, and can be
/// imported into the toolbar in one move when they want them as shortcuts.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Defaults {
    /// The switch. While on, the table answers ahead of the toolbar presets, so a stale
    /// preset cannot override the current table.
    pub enabled: bool,
    /// Rows in tempo order. An empty list reads as the built-in table, so a file that
    /// has never been edited follows whatever the program ships.
    #[serde(default)]
    pub entries: Vec<DefaultEntry>,
}

impl Default for Defaults {
    fn default() -> Self {
        Self {
            enabled: true,
            entries: Vec::new(),
        }
    }
}

/// Tempo step of the shipped table: 60, 65, … 220.
pub const DEFAULT_STEP: u32 = 5;

/// The table the program ships, built from the same "faster song, narrower shade" line
/// the learned curve starts from (120 bpm → 200 px, slope −1).
pub fn builtin_defaults() -> Vec<DefaultEntry> {
    let engine = Engine::default();
    let mut rows = Vec::new();
    let mut bpm = model::BPM_MIN;
    while bpm <= model::BPM_MAX {
        let width = model::clamp_width(
            f64::from(engine.prior_width) * f64::from(engine.prior_bpm) / f64::from(bpm.max(1)),
        );
        rows.push(DefaultEntry { bpm, width });
        bpm += DEFAULT_STEP;
    }
    rows
}

impl Defaults {
    /// The rows in force: what the file holds, or the shipped table when it holds none.
    pub fn rows(&self) -> Vec<DefaultEntry> {
        let mut rows = if self.entries.is_empty() {
            builtin_defaults()
        } else {
            self.entries.clone()
        };
        rows.sort_by_key(|row| row.bpm);
        rows.dedup_by_key(|row| row.bpm);
        rows
    }

    /// Width this table gives a tempo: the row itself when one names it exactly, a
    /// straight line between the two rows around it otherwise, and the nearest end
    /// beyond the table's ends.
    pub fn width_for(&self, bpm: u32) -> Option<u32> {
        if !self.enabled {
            return None;
        }
        let rows = self.rows();
        let first = rows.first()?;
        if let Some(row) = rows.iter().find(|row| row.bpm == bpm) {
            return Some(model::clamp_width(f64::from(row.width)));
        }
        let last = rows.last()?;
        if bpm <= first.bpm {
            return Some(model::clamp_width(f64::from(first.width)));
        }
        if bpm >= last.bpm {
            return Some(model::clamp_width(f64::from(last.width)));
        }
        let after = rows.iter().position(|row| row.bpm > bpm)?;
        let high = rows[after];
        let low = rows[after - 1];
        let span = f64::from(high.bpm.saturating_sub(low.bpm)).max(1.0);
        let t = (f64::from(bpm) - f64::from(low.bpm)) / span;
        Some(model::clamp_width(
            f64::from(low.width) + (f64::from(high.width) - f64::from(low.width)) * t,
        ))
    }

    /// Whether the table can stand in for a thick preset list: it needs two rows at
    /// least, so every tempo between them resolves to something.
    pub fn usable(&self) -> bool {
        self.enabled && self.rows().len() >= 2
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AutoConfig {
    /// 0 for files written before the strip became window-relative.
    #[serde(default)]
    pub version: u32,
    pub enabled: bool,
    /// Set the first time the player switches the reader on. Files written before
    /// this flag existed read as false, so the reader starts switched off after the
    /// update and waits to be opted into.
    #[serde(default)]
    pub opt_in: bool,
    pub profiles: Vec<RegionProfile>,
    pub active: Option<String>,
    pub engine: Engine,
    /// The built-in width table, switched on unless the player turns it off.
    #[serde(default)]
    pub defaults: Defaults,
}

impl Default for AutoConfig {
    fn default() -> Self {
        Self {
            version: CONFIG_VERSION,
            enabled: false,
            opt_in: false,
            profiles: Vec::new(),
            active: None,
            engine: Engine::default(),
            defaults: Defaults::default(),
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

/// The screen the reader believes it is watching.
///
/// The game prints the tempo twice over: on the song-select list while a song is
/// being picked, and again once the match has begun. The two need different
/// behaviour, because the player retracts the shade to its shortest to see the
/// song list, and only wants it back when the beat starts.
///
/// The two readers never run together: in [`Scene::Select`] only the song-list
/// strips are read, in [`Scene::Play`] only the song clock. Each phase is entered
/// on its own proof — a tempo on the playfield to start the match, the clock
/// reaching zero (or disappearing for good) to end it — so a stale row or a
/// stray clock cannot override the other phase's decision.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum Scene {
    Unknown,
    Select,
    Play,
}

impl Default for Scene {
    fn default() -> Self {
        Scene::Unknown
    }
}

/// What one successful reading means for the shade.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Action {
    /// Move the shade to this width now.
    Apply(u32),
    /// Hold this width back until the match begins.
    Hold(u32),
}

/// What the end of the play phase does with the shade.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PlayExit {
    /// The song really ran: hand the shade back at its shortest.
    Retract(u32),
    /// The play phase turned out not to be one — no clock ever counted down — so the
    /// scene goes back to the song list and the shade keeps the width it has.
    Yield,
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
    /// True while the locator is scanning the game picture.
    pub calibrating: bool,
    /// Width the shade is showing right now, as last reported by a window.
    pub shade_width: Option<u32>,
    /// Width held back while the shade sits at its shortest in the song list.
    pub armed: Option<u32>,
    /// Consecutive ticks without a reading after one had already been seen.
    pub misses: u32,
    /// The screen the reader thinks it is watching.
    pub scene: Scene,
    /// Seconds left on the song clock as last read, for the panel.
    pub clock: Option<u32>,
    /// Song-clock reads in a row that found nothing, to notice the song ending
    /// without the clock saying so.
    pub clock_misses: u32,
    /// When the play phase began, so a zero or a blank clock on the loading screen
    /// is not mistaken for the end of a song that has only just started.
    pub play_started: Option<Instant>,
    /// True once a clock with time still on it has been read in this match. A match
    /// whose clock has never counted down was never really a match — the room's
    /// waiting screen has no countdown, and pulling the shade back there would only
    /// undo the width the song list had just asked for.
    pub clock_seen: bool,
    /// A tempo read in the song list that has not been believed yet, with how many
    /// reads agree on it.
    pub pending_read: Option<(u32, u8)>,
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
            calibrating: false,
            shade_width: None,
            armed: None,
            misses: 0,
            scene: Scene::Unknown,
            clock: None,
            clock_misses: 0,
            play_started: None,
            clock_seen: false,
            pending_read: None,
        }
    }
}

impl AutoRuntime {
    /// Whether a tempo read in the song list is to be believed yet.
    ///
    /// The row animates while the room draws songs and loses a digit every so
    /// often, so the same value has to come back twice before it is used. A value
    /// already in force is believed at once, and blank ticks in between do not
    /// reset the count: the room blanks the row for several ticks at a time.
    pub fn believe(&mut self, bpm: u32) -> bool {
        if self.bpm == Some(bpm) {
            self.pending_read = None;
            return true;
        }
        let hits = match self.pending_read {
            Some((value, hits)) if value == bpm => hits + 1,
            _ => 1,
        };
        if hits >= CONFIRM_READS {
            self.pending_read = None;
            self.bpm = Some(bpm);
            return true;
        }
        self.pending_read = Some((bpm, hits));
        false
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
        // A file written before the tempo table rule — or one whose presets were
        // later deleted — must not come up switched on: the reader would run with
        // almost nothing to resolve against. Files from before the opt-in flag count
        // as opted out, so the feature is off until the player switches it on.
        let was_enabled = config.enabled;
        if !config.opt_in
            || !enough_presets(&crate::store::preset_summary(app), &config.defaults)
        {
            config.enabled = false;
        }
        // Written back at once, so the file states what the window shows instead of
        // waiting for the next unrelated save.
        if was_enabled && !config.enabled {
            if let Ok(path) = config_file(app) {
                if let Ok(contents) = serde_json::to_vec_pretty(&config) {
                    let _ = fs::write(path, contents);
                }
            }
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

    /// The strips to read right now, one per slot, in slot order.
    ///
    /// A profile is stored as fractions of the game's client area, so one
    /// calibration keeps working across window sizes and resolutions.
    pub fn active_regions(&self) -> Vec<RegionProfile> {
        let mut regions: Vec<RegionProfile> = self.config.profiles.clone();
        regions.sort_by_key(|profile| profile.slot);
        regions.dedup_by_key(|profile| profile.slot);
        regions.truncate(model::REGION_SLOTS as usize);
        regions
    }

    /// The framed strips for the game in use, seeded on first use so the reader
    /// has somewhere to look before the locator has seen a song.
    pub fn ensure_profiles(&mut self) -> Vec<RegionProfile> {
        if self.config.profiles.is_empty() {
            self.config.profiles.push(RegionProfile::seed(0));
            self.dirty = true;
        }
        self.active_regions()
    }

    /// True while nothing has been auto-located yet, i.e. only seeded boxes exist.
    pub fn needs_calibration(&self) -> bool {
        !self.config.profiles.iter().any(|profile| profile.auto)
    }

    /// Replace the boxes with what the locator found, keeping the best one as the
    /// primary read.
    pub fn adopt_calibration(&mut self, found: Vec<RegionProfile>) {
        if found.is_empty() {
            return;
        }
        let mut boxes = found;
        for (index, profile) in boxes.iter_mut().enumerate() {
            profile.slot = index as u8;
            profile.auto = true;
        }
        boxes.truncate(model::REGION_SLOTS as usize);
        self.config.profiles = boxes;
        self.config.active = None;
        self.dirty = true;
    }

    /// Resolve a stored fraction against the game window as it is right now.
    pub fn resolve(profile: &RegionProfile, target: Option<isize>) -> Option<StripRect> {
        let ((left, top), (client_width, client_height), relative) = match target {
            // A followed window that is minimised or hidden has no client origin:
            // reading then would grab whatever happens to sit at those pixels.
            Some(handle) => {
                let origin = platform::client_origin(handle)?;
                let size = platform::client_size(handle)?;
                (origin, size, true)
            }
            None => {
                let (left, top, width, height) = capture::virtual_screen();
                ((left, top), (width as i32, height as i32), false)
            }
        };
        let client_width = client_width.max(1) as f32;
        let client_height = client_height.max(1) as f32;
        let width = ((profile.fw * client_width).round() as i32).clamp(24, client_width as i32);
        let height = ((profile.fh * client_height).round() as i32).clamp(12, client_height as i32);
        let offset_x = (profile.fx * client_width).round() as i32;
        let offset_y = (profile.fy * client_height).round() as i32;
        Some(StripRect {
            left: left.saturating_add(offset_x),
            top: top.saturating_add(offset_y),
            width: width as u32,
            height: height as u32,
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
        self.note_shade(width);
    }

    /// Remember the width the shade is showing.
    ///
    /// The reader needs this to tell a shade the player retracted while browsing
    /// songs from one that is already in use, and to keep the armed width honest
    /// after the player drags the shade by hand.
    pub fn note_shade(&mut self, width: u32) {
        self.runtime.shade_width = Some(model::clamp_width(f64::from(width)));
    }

    /// Decide what a freshly read tempo means for the shade.
    ///
    /// A shade sitting at its shortest belongs to the song list: the width this song
    /// needs is held back, because moving it now would cover the list the player is
    /// still reading. At any other width the tempo applies at once — but the phase
    /// stays the song list, because a tempo is not proof of anything else. The play
    /// phase is entered on the playfield's own reading of the tempo, and entering it
    /// stops the strip reader: a stale row must not be able to jump the width of a
    /// match in progress.
    pub fn decide(&mut self, width: u32) -> Action {
        let retracted = self
            .runtime
            .shade_width
            .is_some_and(|current| current <= model::WIDTH_MIN);
        if retracted {
            self.runtime.scene = Scene::Select;
            self.runtime.armed = Some(width);
            return Action::Hold(width);
        }
        if self.runtime.scene == Scene::Unknown {
            self.runtime.scene = Scene::Select;
        }
        self.runtime.armed = None;
        Action::Apply(width)
    }

    /// Account for a tick that produced no tempo.
    ///
    /// A blank song list is *not* evidence that the match has begun: leaving the
    /// room blanks it just the same. The count only decides when the playfield is
    /// worth a look — see [`AutoState::confirm_start`].
    pub fn note_miss(&mut self) {
        self.runtime.misses = self.runtime.misses.saturating_add(1);
    }

    /// Enter the play phase: from here on only the song clock is read.
    ///
    /// A width held back in the song list is applied on the way in; a shade that
    /// was already carrying the song's width is left alone.
    fn enter_play(&mut self) -> Option<u32> {
        let armed = self.runtime.armed.take();
        if let Some(width) = armed {
            self.runtime.applied_width = Some(width);
            self.runtime.shade_width = Some(width);
        }
        self.runtime.scene = Scene::Play;
        self.runtime.misses = 0;
        self.runtime.clock_misses = 0;
        self.runtime.clock = None;
        self.runtime.clock_seen = false;
        self.runtime.play_started = Some(Instant::now());
        armed
    }

    /// How long the play phase has been running; zero before it starts.
    fn play_for(&self) -> Duration {
        self.runtime
            .play_started
            .map_or(Duration::ZERO, |at| at.elapsed())
    }

    /// Release a held width once the playfield itself has printed a tempo.
    ///
    /// The game shows the full song information along the bottom of the picture for
    /// the first seconds of a song, and the corner line keeps carrying it after that,
    /// so a tempo found there is proof the match has begun rather than that the
    /// player walked out of the room.
    pub fn confirm_start(&mut self) -> Option<u32> {
        if self.overriding() || self.runtime.scene == Scene::Play {
            return None;
        }
        self.enter_play()
    }

    /// Release a held width for a tempo the playfield itself printed.
    ///
    /// The banner is the game's own statement of the tempo, so it outranks the song
    /// list: when the two disagree — a misread row, a song swapped at the last
    /// second — the width is recomputed from the banner and the caller applies it.
    pub fn confirm_start_with(&mut self, width: u32) -> Option<u32> {
        if self.overriding() || self.runtime.scene == Scene::Play {
            return None;
        }
        self.enter_play();
        self.runtime.applied_width = Some(width);
        self.runtime.shade_width = Some(width);
        Some(width)
    }

    /// A play-phase tick that found no song clock.
    ///
    /// The clock is printed for the whole song, so once it has been gone long
    /// enough the song is over in a way the game did not write down — the player
    /// pressed `Esc`, the room was left, the result screen came up. The song list
    /// gets the shade back, and with it the strip reader.
    pub fn note_clock_miss(&mut self) -> Option<PlayExit> {
        if self.runtime.scene != Scene::Play || self.play_for() < PLAY_GRACE {
            return None;
        }
        self.runtime.clock_misses = self.runtime.clock_misses.saturating_add(1);
        if self.runtime.clock_misses < CLOCK_GIVE_UP {
            return None;
        }
        self.runtime.clock_misses = 0;
        self.confirm_finish()
    }

    /// Note the song clock, and close the match when it reaches zero.
    ///
    /// While a song plays the panel clock counts down; when it reads 00:00 the song
    /// is over and the shade goes back to its shortest, so the player gets the
    /// result screen and the song list back. A clock seen mid-song only refreshes
    /// what the panel displays: it is not a reason to move a shade the player has
    /// pulled back by hand.
    ///
    /// A zero is only believed once this match has shown a clock with time left on
    /// it: a play phase that never got one is the room's waiting screen, and the
    /// width the song list asked for stays where it is.
    pub fn note_clock(&mut self, seconds: u32) -> Option<PlayExit> {
        self.runtime.clock = Some(seconds);
        self.runtime.clock_misses = 0;
        if seconds > FINISH_SECONDS {
            self.runtime.clock_seen = true;
        }
        // The loading screen counts down from its own zero before the first note:
        // nothing it says in the first seconds of the match ends the song.
        if seconds > FINISH_SECONDS || self.overriding() || self.play_for() < PLAY_GRACE {
            return None;
        }
        self.confirm_finish()
    }

    fn confirm_finish(&mut self) -> Option<PlayExit> {
        if self.runtime.scene != Scene::Play {
            return None;
        }
        let ran = self.runtime.clock_seen;
        self.runtime.scene = Scene::Select;
        self.runtime.armed = None;
        self.runtime.misses = 0;
        self.runtime.clock_misses = 0;
        self.runtime.play_started = None;
        self.runtime.clock_seen = false;
        if !ran {
            // Nothing ever counted down, so no song ended: the shade keeps the width
            // it was given while the reader goes back to the song list.
            return Some(PlayExit::Yield);
        }
        self.runtime.applied_width = None;
        self.runtime.shade_width = Some(model::WIDTH_MIN);
        Some(PlayExit::Retract(model::WIDTH_MIN))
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
    /// The framed strips, in slot order.
    pub regions: Vec<RegionProfile>,
    /// True while only a seeded box exists and the locator has not run yet.
    pub needs_calibration: bool,
    /// True while a scan is running right now.
    pub calibrating: bool,
    /// The same strips resolved to screen pixels; empty while the followed window is
    /// gone or minimised.
    pub resolved: Vec<StripRect>,
    /// True when the strips follow the selected game window rather than the desktop.
    pub following: bool,
    pub screen_width: u32,
    pub screen_height: u32,
    pub bpm: Option<u32>,
    pub width: Option<u32>,
    /// Where the applied width came from: a preset at this tempo, the player's own
    /// widths there, the built-in table, the nearest tempo they named, or the learned
    /// curve.
    pub source: Option<&'static str>,
    /// True while the built-in table answers ahead of the toolbar presets.
    pub defaults_enabled: bool,
    /// The built-in table in force, in tempo order, with the shipped rows filled in
    /// when the file holds none.
    pub defaults: Vec<DefaultEntry>,
    pub last_text: String,
    pub last_error: Option<String>,
    pub lut: Vec<u32>,
    pub anchors: Vec<model::Anchor>,
    pub samples: Vec<model::Sample>,
    pub prior_bpm: u32,
    pub prior_width: u32,
    pub exponent: f64,
    pub overriding: bool,
    /// Width the shade is showing, as last reported by a window.
    pub shade_width: Option<u32>,
    /// Width held back while the shade sits at its shortest in the song list.
    pub armed: Option<u32>,
    /// "select" while the reader waits for the match, "play" once it applies.
    pub scene: Scene,
    /// Seconds left on the song clock as last read, for the panel.
    pub clock: Option<u32>,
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
            needs_calibration: self.needs_calibration(),
            calibrating: self.runtime.calibrating,
            resolved,
            following: target.is_some(),
            screen_width,
            screen_height,
            bpm: self.runtime.bpm,
            width: self.runtime.applied_width,
            source: self.runtime.source,
            defaults_enabled: self.config.defaults.enabled,
            defaults: self.config.defaults.rows(),
            last_text: self.runtime.last_text.clone(),
            last_error: self.runtime.last_error.clone(),
            lut,
            anchors: self.config.engine.anchors.clone(),
            samples: self.config.engine.samples.clone(),
            prior_bpm: self.config.engine.prior_bpm,
            prior_width: self.config.engine.prior_width,
            exponent,
            overriding: self.overriding(),
            shade_width: self.runtime.shade_width,
            armed: self.runtime.armed,
            scene: self.runtime.scene,
            clock: self.runtime.clock,
        }
    }
}

/// How far a preset is allowed to stand in for a tempo it does not name exactly.
pub const PRESET_REACH: u32 = 10;

/// Where a width came from, ranked by how much of the player's own intent it
/// carries: their preset, their hand-set widths at this tempo, the built-in table,
/// the nearest tempo they named, and last the model's curve.
pub const SOURCE_PRESET: &str = "preset";
pub const SOURCE_SAMPLE: &str = "sample";
pub const SOURCE_DEFAULT: &str = "default";
pub const SOURCE_NEAREST: &str = "nearest";
pub const SOURCE_CURVE: &str = "curve";

/// The average of the widths the player set by hand at exactly this tempo.
pub fn sample_mean(engine: &model::Engine, bpm: u32) -> Option<u32> {
    let mut sum = 0u64;
    let mut count = 0u64;
    for sample in engine.samples.iter().filter(|sample| sample.bpm == bpm) {
        sum += u64::from(sample.width);
        count += 1;
    }
    if count == 0 {
        return None;
    }
    Some(model::clamp_width(sum as f64 / count as f64))
}

/// The nearest tempo the player has named, either as a preset or by hand, within
/// [`PRESET_REACH`] of this song.
///
/// A tie goes to the slower song: what has to be cleared is the notes of a song
/// around that tempo, and the slower song's width is the roomier of the two.
fn nearby_width(bpm: u32, presets: &[(String, u32)], engine: &model::Engine) -> Option<u32> {
    let mut best: Option<(u32, u32, u32)> = None;
    let mut consider = |at: u32, width: u32| {
        let distance = at.abs_diff(bpm);
        if distance == 0 || distance > PRESET_REACH {
            return;
        }
        let closer = match best {
            None => true,
            Some((best_distance, best_bpm, _)) => {
                distance < best_distance || (distance == best_distance && at < best_bpm)
            }
        };
        if closer {
            best = Some((distance, at, width));
        }
    };
    for (label, width) in presets {
        if let Some(at) = label_bpm(label) {
            consider(at, *width);
        }
    }
    for sample in &engine.samples {
        if let Some(width) = sample_mean(engine, sample.bpm) {
            consider(sample.bpm, width);
        }
    }
    best.map(|(_, _, width)| width)
}

/// Width for one tempo, and where it came from.
///
/// The player's own statements outrank the table and the model: an exact preset, then
/// the widths they dialled in by hand at this tempo, then the built-in table, then the
/// nearest tempo they named, and only then the learned curve. A preset clicked by hand
/// is not part of this chain — it holds the width outright for the dwell window, before
/// anything here is asked.
pub fn resolve_width(
    bpm: u32,
    presets: &[(String, u32)],
    engine: &model::Engine,
    defaults: &Defaults,
) -> (u32, &'static str) {
    for (label, width) in presets {
        if label_bpm(label) == Some(bpm) {
            return (model::clamp_width(f64::from(*width)), SOURCE_PRESET);
        }
    }
    if let Some(width) = sample_mean(engine, bpm) {
        return (width, SOURCE_SAMPLE);
    }
    if let Some(width) = defaults.width_for(bpm) {
        return (width, SOURCE_DEFAULT);
    }
    if let Some(width) = nearby_width(bpm, presets, engine) {
        return (width, SOURCE_NEAREST);
    }
    (engine.width_for(bpm), SOURCE_CURVE)
}

/// Whether the reader has enough to work from: either the player's own tempo presets
/// are thick enough, or the built-in table covers the range for them.
pub fn enough_presets(presets: &[(String, u32)], defaults: &Defaults) -> bool {
    bpm_preset_count(presets) >= PRESETS_NEEDED || defaults.usable()
}

/// The number of presets that name a tempo. A table this thin leaves most songs
/// to the learned curve, which is the estimate the presets exist to replace.
pub fn bpm_preset_count(presets: &[(String, u32)]) -> usize {
    presets
        .iter()
        .filter(|(label, _)| label_bpm(label).is_some())
        .count()
}

/// Below this many tempo presets the automatic width stays off: with a handful of
/// them the reader would mostly fall back to the curve, which is worse than what
/// the player sets by hand.
pub const PRESETS_NEEDED: usize = 10;

/// The tempo a preset label names, e.g. "128 BPM" → 128.
///
/// Presets are the player's own table, so the label is the only place their BPM
/// lives; scanning its digits also reads the older free-text names.
pub fn label_bpm(label: &str) -> Option<u32> {
    let digits: String = label
        .chars()
        .map(|character| {
            if character.is_ascii_digit() {
                character
            } else {
                ' '
            }
        })
        .collect();
    digits
        .split_whitespace()
        .filter_map(|run| run.parse::<u32>().ok())
        .find(|bpm| (model::BPM_MIN..=model::BPM_MAX).contains(bpm))
}

/// Run the locator once and keep what it found.
///
/// Shared by the panel button and the background calibrator, so both behave the
/// same way: the boxes are stored as fractions and the current tempo is adopted
/// immediately when the scan happened to see one.
pub fn calibrate_once(
    app: &AppHandle,
    state: &std::sync::Arc<crate::state::AppState>,
) -> Result<usize, String> {
    let target = state.target.lock().ok().and_then(|handle| *handle);
    let target = target.ok_or_else(|| "请先在「控制台」选中游戏窗口".to_string())?;

    if let Ok(mut guard) = state.auto.lock() {
        guard.runtime.calibrating = true;
    }
    ocr::ensure_com();

    // Our panels are screen-space windows drawn on top of the game: the toolbar
    // alone shows "128 BPM" badges. Hide them for the length of the scan so the
    // screenshot only ever contains the game, then put them back.
    let own = own_windows();
    for handle in &own {
        platform::set_window_visible(*handle, false);
    }
    if !own.is_empty() {
        std::thread::sleep(Duration::from_millis(180));
    }

    let visible = game_is_front(target);
    let result = if visible {
        scan::locate(target, Duration::from_secs(10))
    } else {
        Err("游戏窗口被别的窗口挡住了：请切回游戏再点「自动定位」。".to_string())
    };

    for handle in &own {
        platform::set_window_visible(*handle, true);
    }

    let mut guard = state.auto.lock().map_err(|error| error.to_string())?;
    guard.runtime.calibrating = false;
    match result {
        Ok(found) if !found.is_empty() => {
            let tempo = found.iter().find_map(|entry| entry.bpm);
            let profiles: Vec<RegionProfile> =
                found.into_iter().map(|entry| entry.profile).collect();
            guard.adopt_calibration(profiles);
            if let Some(bpm) = tempo {
                guard.runtime.bpm = Some(bpm);
            }
            guard.save(app);
            let count = guard.config.profiles.len();
            drop(guard);
            let _ = app.emit(
                "auto-calibrated",
                serde_json::json!({ "boxes": count, "bpm": tempo }),
            );
            Ok(count)
        }
        Ok(_) => {
            guard.runtime.last_error = Some(
                "没有在当前画面里找到 BPM 文字：请停留在一首歌曲显示曲速的界面再试".to_string(),
            );
            let message = guard.runtime.last_error.clone().unwrap_or_default();
            drop(guard);
            let _ = app.emit("auto-bpm-error", serde_json::json!({ "message": message }));
            Err("没有在当前画面里找到 BPM 文字".to_string())
        }
        Err(error) => {
            guard.runtime.last_error = Some(error.clone());
            drop(guard);
            let _ = app.emit("auto-bpm-error", serde_json::json!({ "message": error }));
            Err(error)
        }
    }
}

/// Every top-level window this application owns, which the locator has to hide
/// before it screenshots the game.
fn own_windows() -> Vec<isize> {
    platform::own_windows()
}

/// Whether the screen really shows the game at the points we are about to
/// screenshot. A covered window would hand us another application's pixels, and
/// every number read from those is garbage.
fn game_is_front(target: isize) -> bool {
    let Some((left, top)) = platform::client_origin(target) else {
        return false;
    };
    let Some((width, height)) = platform::client_size(target) else {
        return false;
    };
    let probes = [
        (left + width / 2, top + height / 2),
        (left + width / 2, top + height * 3 / 4),
        (left + width / 4, top + height / 4),
    ];
    let hits = probes
        .into_iter()
        .filter(|(x, y)| platform::point_window(*x, *y) == Some(target))
        .count();
    hits >= 2
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The old chain, with the built-in table switched off so each step still shows.
    fn off() -> Defaults {
        Defaults {
            enabled: false,
            entries: Vec::new(),
        }
    }

    fn presets(entries: &[(u32, u32)]) -> Vec<(String, u32)> {
        entries
            .iter()
            .map(|(bpm, width)| (format!("{bpm} BPM"), *width))
            .collect()
    }

    /// Backdates the start of the match past the loading screen, the way a song a
    /// few seconds old would be.
    fn song_has_played(state: &mut AutoState) {
        state.runtime.play_started = Some(Instant::now() - PLAY_GRACE - Duration::from_secs(1));
    }

    #[test]
    fn a_preset_label_names_its_tempo() {
        assert_eq!(label_bpm("128 BPM"), Some(128));
        assert_eq!(label_bpm("128bpm"), Some(128));
        // Older free-text names still carry the number.
        assert_eq!(label_bpm("慢歌 90"), Some(90));
        assert_eq!(
            label_bpm("3000 像素"),
            None,
            "out-of-range numbers are ignored"
        );
        assert_eq!(label_bpm("默认"), None);
    }

    #[test]
    fn an_exact_preset_wins() {
        let table = presets(&[(90, 260), (128, 190), (160, 150)]);
        let engine = model::Engine::default();
        assert_eq!(resolve_width(128, &table, &engine, &off()), (190, SOURCE_PRESET));
    }

    #[test]
    fn hand_set_widths_at_the_same_tempo_outrank_a_distant_preset() {
        let table = presets(&[(128, 190)]);
        let mut engine = model::Engine::default();
        // Two hand-set widths at 155, both accepted by the outlier guard.
        assert!(engine.add_sample(155, 170));
        assert!(engine.add_sample(155, 180));
        assert_eq!(resolve_width(155, &table, &engine, &off()), (175, SOURCE_SAMPLE));
    }

    #[test]
    fn a_preset_outranks_hand_set_widths_at_the_same_tempo() {
        let table = presets(&[(155, 190)]);
        let mut engine = model::Engine::default();
        assert!(engine.add_sample(155, 175));
        assert_eq!(resolve_width(155, &table, &engine, &off()), (190, SOURCE_PRESET));
    }

    #[test]
    fn the_nearest_named_tempo_stands_in_but_a_distant_one_does_not() {
        let table = presets(&[(128, 190)]);
        let engine = model::Engine::default();
        assert_eq!(resolve_width(132, &table, &engine, &off()), (190, SOURCE_NEAREST));
        // Outside reach the model takes over.
        let (width, source) = resolve_width(150, &table, &engine, &off());
        assert_eq!(source, SOURCE_CURVE);
        assert_eq!(width, engine.width_for(150));
        let (width, source) = resolve_width(120, &presets(&[]), &engine, &off());
        assert_eq!(source, SOURCE_CURVE);
        assert_eq!(width, engine.width_for(120));
    }

    #[test]
    fn the_closest_named_tempo_wins_when_two_are_in_reach() {
        let table = presets(&[(120, 220), (125, 200)]);
        let engine = model::Engine::default();
        assert_eq!(resolve_width(124, &table, &engine, &off()), (200, SOURCE_NEAREST));
    }

    #[test]
    fn a_tie_goes_to_the_slower_song() {
        // 127 sits between 126 and 128: one BPM either way, so the slower song's
        // width is the one used.
        let table = presets(&[(126, 200), (128, 190)]);
        let engine = model::Engine::default();
        assert_eq!(resolve_width(127, &table, &engine, &off()), (200, SOURCE_NEAREST));
        // The same rule for hand-set widths.
        let mut engine = model::Engine::default();
        assert!(engine.add_sample(126, 205));
        assert!(engine.add_sample(128, 195));
        assert_eq!(resolve_width(127, &presets(&[]), &engine, &off()), (205, SOURCE_NEAREST));
    }

    #[test]
    fn a_retracted_shade_only_arms_the_width() {
        let mut state = AutoState::default();
        state.note_shade(model::WIDTH_MIN);
        assert_eq!(state.decide(210), Action::Hold(210));
        assert_eq!(state.runtime.armed, Some(210));
        assert_eq!(state.runtime.scene, Scene::Select);
    }

    #[test]
    fn a_song_list_read_applies_without_claiming_the_match() {
        let mut state = AutoState::default();
        state.note_shade(200);
        assert_eq!(state.decide(210), Action::Apply(210));
        assert_eq!(state.runtime.armed, None);
        // The tempo says what the shade should be, not that a song is playing: the
        // strip reader keeps running until the playfield says otherwise.
        assert_eq!(state.runtime.scene, Scene::Select);
    }

    #[test]
    fn a_run_of_misses_releases_nothing_on_its_own() {
        let mut state = AutoState::default();
        state.note_shade(model::WIDTH_MIN);
        let _ = state.decide(210);
        // Leaving the room blanks the song list exactly like starting a song does,
        // so a run of missed reads is only a reason to look at the playfield, never
        // a verdict of its own.
        for _ in 0..10 {
            state.note_miss();
        }
        assert_eq!(state.runtime.armed, Some(210));
        assert_eq!(state.runtime.scene, Scene::Select);
        assert_eq!(state.runtime.applied_width, None);
    }

    #[test]
    fn a_tempo_on_the_playfield_releases_the_held_width() {
        let mut state = AutoState::default();
        state.note_shade(model::WIDTH_MIN);
        let _ = state.decide(210);
        state.note_miss();
        state.note_miss();
        // The playfield printed a tempo: the match has begun.
        assert_eq!(state.confirm_start(), Some(210));
        assert_eq!(state.runtime.armed, None);
        assert_eq!(state.runtime.scene, Scene::Play);
        assert_eq!(state.runtime.applied_width, Some(210));
        assert_eq!(state.runtime.shade_width, Some(210));
        assert_eq!(
            state.confirm_start(),
            None,
            "there is nothing left to release"
        );
    }

    #[test]
    fn the_playfield_still_starts_the_match_when_nothing_is_held() {
        let mut state = AutoState::default();
        state.note_shade(200);
        assert_eq!(state.decide(210), Action::Apply(210));
        // Nothing was armed, so no width changes — but the phase does, and with it
        // the clock becomes the only thing read.
        assert_eq!(state.confirm_start(), None);
        assert_eq!(state.runtime.scene, Scene::Play);
        assert_eq!(state.runtime.shade_width, Some(200));
        assert_eq!(state.runtime.applied_width, None);
    }

    #[test]
    fn the_banners_tempo_can_release_a_different_width() {
        let mut state = AutoState::default();
        state.note_shade(model::WIDTH_MIN);
        let _ = state.decide(203);
        // The banner prints 138 while the song list had been read as 126, so the
        // width the banner implies is the one that gets applied.
        assert_eq!(state.confirm_start_with(190), Some(190));
        assert_eq!(state.runtime.applied_width, Some(190));
        assert_eq!(state.runtime.armed, None);
    }

    #[test]
    fn a_running_clock_only_refreshes_what_the_panel_shows() {
        let mut state = AutoState::default();
        state.note_shade(model::WIDTH_MIN);
        let _ = state.decide(190);
        assert_eq!(state.confirm_start_with(190), Some(190));
        assert_eq!(state.note_clock(331), None);
        assert_eq!(state.runtime.clock, Some(331));
        assert_eq!(state.runtime.scene, Scene::Play, "the match is still on");
        assert_eq!(state.runtime.applied_width, Some(190));
    }

    #[test]
    fn the_clock_reaching_zero_retracts_the_shade() {
        let mut state = AutoState::default();
        state.note_shade(model::WIDTH_MIN);
        let _ = state.decide(190);
        assert_eq!(state.confirm_start_with(190), Some(190));
        // The clock has to have been seen running for this match to be a match.
        assert_eq!(state.note_clock(95), None);
        song_has_played(&mut state);
        assert_eq!(
            state.note_clock(0),
            Some(PlayExit::Retract(model::WIDTH_MIN))
        );
        assert_eq!(state.runtime.scene, Scene::Select);
        assert_eq!(state.runtime.applied_width, None);
        assert_eq!(state.runtime.shade_width, Some(model::WIDTH_MIN));
        assert_eq!(
            state.note_clock(0),
            None,
            "there is nothing left to retract"
        );
    }

    #[test]
    fn a_zero_on_the_loading_screen_does_not_end_the_song() {
        let mut state = AutoState::default();
        state.note_shade(model::WIDTH_MIN);
        let _ = state.decide(190);
        assert_eq!(state.confirm_start_with(190), Some(190));
        // The loading screen prints its own 00:00 before the first note.
        assert_eq!(state.note_clock(0), None, "the song has only just begun");
        assert_eq!(state.runtime.scene, Scene::Play);
        assert_eq!(state.runtime.shade_width, Some(190));
    }

    #[test]
    fn the_last_seconds_of_a_song_are_not_its_end() {
        let mut state = AutoState::default();
        state.note_shade(model::WIDTH_MIN);
        let _ = state.decide(190);
        assert_eq!(state.confirm_start_with(190), Some(190));
        song_has_played(&mut state);
        for seconds in [3, 2, 1] {
            assert_eq!(
                state.note_clock(seconds),
                None,
                "{seconds} s still to play is not the end"
            );
        }
        assert_eq!(
            state.note_clock(0),
            Some(PlayExit::Retract(model::WIDTH_MIN))
        );
    }

    #[test]
    fn a_clock_in_the_song_list_retracts_nothing() {
        let mut state = AutoState::default();
        state.note_shade(model::WIDTH_MIN);
        let _ = state.decide(210);
        assert_eq!(state.note_clock(0), None);
        assert_eq!(
            state.runtime.armed,
            Some(210),
            "the held width is still waiting"
        );
        assert_eq!(state.runtime.scene, Scene::Select);
    }

    #[test]
    fn a_clock_that_stays_away_ends_the_song() {
        let mut state = AutoState::default();
        state.note_shade(model::WIDTH_MIN);
        let _ = state.decide(190);
        assert_eq!(state.confirm_start_with(190), Some(190));
        song_has_played(&mut state);
        assert_eq!(state.note_clock(180), None);
        for _ in 1..CLOCK_GIVE_UP {
            assert_eq!(
                state.note_clock_miss(),
                None,
                "the panel may still be coming back"
            );
        }
        // The panel has been gone long enough: the song is over even though the
        // clock never said so, and the song list gets its reader back.
        assert_eq!(
            state.note_clock_miss(),
            Some(PlayExit::Retract(model::WIDTH_MIN))
        );
        assert_eq!(state.runtime.scene, Scene::Select);
        assert_eq!(state.runtime.shade_width, Some(model::WIDTH_MIN));
    }

    #[test]
    fn a_play_phase_that_never_counted_down_keeps_its_width() {
        let mut state = AutoState::default();
        state.note_shade(model::WIDTH_MIN);
        let _ = state.decide(203);
        // The room's own song row slipped through the band and started a play phase
        // that never had a clock.
        assert_eq!(state.confirm_start_with(203), Some(203));
        song_has_played(&mut state);
        assert_eq!(
            state.note_clock(0),
            Some(PlayExit::Yield),
            "no song ended here"
        );
        assert_eq!(state.runtime.scene, Scene::Select);
        assert_eq!(
            state.runtime.shade_width,
            Some(203),
            "the width the song list asked for stays put"
        );
    }

    #[test]
    fn a_play_phase_without_a_clock_never_seen_keeps_its_width() {
        let mut state = AutoState::default();
        state.note_shade(model::WIDTH_MIN);
        let _ = state.decide(203);
        assert_eq!(state.confirm_start_with(203), Some(203));
        song_has_played(&mut state);
        for _ in 1..CLOCK_GIVE_UP {
            assert_eq!(state.note_clock_miss(), None);
        }
        assert_eq!(state.note_clock_miss(), Some(PlayExit::Yield));
        assert_eq!(state.runtime.shade_width, Some(203));
        assert_eq!(state.runtime.applied_width, Some(203));
    }

    #[test]
    fn a_clock_read_restarts_the_missing_run() {
        let mut state = AutoState::default();
        state.note_shade(model::WIDTH_MIN);
        let _ = state.decide(190);
        assert_eq!(state.confirm_start_with(190), Some(190));
        for _ in 0..CLOCK_GIVE_UP * 2 {
            assert_eq!(state.note_clock_miss(), None);
            state.note_clock(120);
        }
        assert_eq!(state.runtime.scene, Scene::Play, "the song is still on");
    }

    #[test]
    fn a_manual_width_outlives_the_end_of_the_song() {
        let mut state = AutoState::default();
        state.note_shade(190);
        let _ = state.decide(190);
        state.note_manual(240);
        assert_eq!(
            state.note_clock(0),
            None,
            "a hand-picked width is not overridden"
        );
        assert_eq!(state.runtime.applied_width, None);
    }

    #[test]
    fn a_song_list_tempo_is_believed_on_the_second_read() {
        let mut runtime = AutoRuntime::default();
        // "Lv.7 155 bpm" half-read as "7 1" would have armed 71 on its own, so the
        // first read only records the value.
        assert!(!runtime.believe(71));
        assert!(
            !runtime.believe(155),
            "a different value starts the count again"
        );
        assert!(
            runtime.believe(155),
            "two reads of the same tempo are enough"
        );
        assert!(
            runtime.believe(155),
            "a value in force needs no second look"
        );
    }

    #[test]
    fn blank_ticks_do_not_reset_the_count() {
        let mut runtime = AutoRuntime::default();
        assert!(!runtime.believe(128));
        // The room blanks the row for several ticks while it draws a new card, and
        // `believe` is simply not called then.
        assert!(runtime.believe(128), "the earlier read still counts");
    }

    #[test]
    fn a_believed_tempo_replaces_the_one_in_force_after_two_reads() {
        let mut runtime = AutoRuntime::default();
        runtime.bpm = Some(136);
        assert!(
            !runtime.believe(120),
            "a change of song is not taken at once"
        );
        assert!(runtime.believe(120));
    }

    #[test]
    fn only_tempo_presets_count_towards_the_gate() {
        let mut presets: Vec<(String, u32)> = (0..9).map(|step| ((100 + step).to_string(), 200)).collect();
        // A preset without a tempo in its name gives the reader nothing to match,
        // so it must not make the table look denser than it is.
        presets.push(("练习用".to_string(), 160));
        presets.push(("ESC".to_string(), 20));
        assert_eq!(bpm_preset_count(&presets), 9);
        assert!(bpm_preset_count(&presets) < PRESETS_NEEDED);

        presets.push(("128".to_string(), 201));
        assert_eq!(bpm_preset_count(&presets), 10);
        assert_eq!(PRESETS_NEEDED, 10);
    }

    #[test]
    fn the_shipped_table_steps_by_five_and_gets_narrower() {
        let rows = builtin_defaults();
        assert_eq!(rows.first().map(|row| row.bpm), Some(model::BPM_MIN));
        assert_eq!(rows.last().map(|row| row.bpm), Some(model::BPM_MAX));
        assert_eq!(rows.len(), 33);
        for pair in rows.windows(2) {
            assert_eq!(pair[1].bpm - pair[0].bpm, DEFAULT_STEP);
            assert!(
                pair[1].width < pair[0].width,
                "a faster song must not get a wider shade: {pair:?}"
            );
        }
        for row in &rows {
            assert!((model::WIDTH_MIN..=model::WIDTH_MAX).contains(&row.width));
        }
    }

    #[test]
    fn the_table_fills_a_tempo_between_its_rows_with_a_straight_line() {
        let table = Defaults {
            enabled: true,
            entries: vec![
                DefaultEntry {
                    bpm: 100,
                    width: 240,
                },
                DefaultEntry {
                    bpm: 110,
                    width: 200,
                },
            ],
        };
        assert_eq!(table.width_for(100), Some(240), "a row names its tempo");
        assert_eq!(table.width_for(105), Some(220), "halfway between two rows");
        assert_eq!(table.width_for(103), Some(228));
        assert_eq!(table.width_for(110), Some(200));
        // Beyond either end the nearest row stands in, so no song falls through.
        assert_eq!(table.width_for(70), Some(240));
        assert_eq!(table.width_for(200), Some(200));
    }

    #[test]
    fn an_unedited_table_is_the_shipped_one() {
        let shipped = Defaults::default();
        assert!(shipped.enabled, "the table answers out of the box");
        assert_eq!(shipped.width_for(120), Some(200), "the curve's own anchor");
        assert_eq!(shipped.rows().len(), 33);
        assert_eq!(shipped.rows(), builtin_defaults());
    }

    #[test]
    fn a_table_switched_off_answers_nothing() {
        let table = Defaults {
            enabled: false,
            entries: Vec::new(),
        };
        assert_eq!(table.width_for(120), None);
        assert!(!table.usable());
        // The chain falls back to the curve, exactly as before the table existed.
        let engine = model::Engine::default();
        let (width, source) = resolve_width(120, &presets(&[]), &engine, &table);
        assert_eq!(source, SOURCE_CURVE);
        assert_eq!(width, engine.width_for(120));
    }

    #[test]
    fn the_table_beats_a_distant_preset_but_not_the_players_own_one() {
        let engine = model::Engine::default();
        let table = Defaults::default();
        // 132 with a 128 preset nearby: the table answers instead of borrowing 128.
        let (width, source) = resolve_width(132, &presets(&[(128, 190)]), &engine, &table);
        assert_eq!(source, SOURCE_DEFAULT);
        assert_eq!(width, table.width_for(132).expect("the table covers 132"));
        // An exact preset still wins, and so does a width set by hand at the tempo.
        assert_eq!(
            resolve_width(132, &presets(&[(132, 198)]), &engine, &table),
            (198, SOURCE_PRESET)
        );
        let mut engine = model::Engine::default();
        assert!(engine.add_sample(132, 205));
        assert_eq!(
            resolve_width(132, &presets(&[]), &engine, &table),
            (205, SOURCE_SAMPLE)
        );
    }

    #[test]
    fn the_table_makes_the_gate_open_without_any_presets() {
        let thin: Vec<(String, u32)> = (0..3).map(|step| ((100 + step).to_string(), 200)).collect();
        assert!(!enough_presets(&thin, &off()));
        assert!(enough_presets(&thin, &Defaults::default()));
        // One row cannot fill the range, so it must not open the gate either.
        let single = Defaults {
            enabled: true,
            entries: vec![DefaultEntry {
                bpm: 120,
                width: 200,
            }],
        };
        assert!(!enough_presets(&thin, &single));
    }
}
