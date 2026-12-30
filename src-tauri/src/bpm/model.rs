// The width model: a handful of anchors plus a learned curve, sampled into a
// 161-entry lookup table.
//
// Curve: W(B) = exp(a + b·ln B). Two anchors already pin it; the fit below adds
// a ridge term towards the shipped prior, so a machine that has been used twice
// still behaves predictably and one that has been used for months follows the
// player almost exactly.

use serde::{Deserialize, Serialize};
use std::time::{SystemTime, UNIX_EPOCH};

pub const BPM_MIN: u32 = 60;
pub const BPM_MAX: u32 = 220;
pub const LUT_LEN: usize = (BPM_MAX - BPM_MIN + 1) as usize;
pub const WIDTH_MIN: u32 = 20;
pub const WIDTH_MAX: u32 = 500;

/// How much one explicit anchor outweighs a learned sample.
const ANCHOR_WEIGHT: f64 = 12.0;
/// Strength of the pull back to the prior curve; divided by the total weight.
const PRIOR_STRENGTH: f64 = 3.0;
/// Sample weight halves after this many days, so taste may drift.
const HALF_LIFE_DAYS: f64 = 30.0;
/// Upper bound on stored samples; the oldest are dropped first.
const MAX_SAMPLES: usize = 400;
/// Two samples this close in tempo describe the same stretch of the curve.
const NEIGHBOUR_REACH: u32 = 6;
/// A width this far from what nearby tempos already produced is a slip, not taste.
const OUTLIER_GAP: u32 = 40;

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Anchor {
    pub bpm: u32,
    pub width: u32,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Sample {
    pub bpm: u32,
    pub width: u32,
    /// Unix milliseconds; drives the decay.
    pub at: u64,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Engine {
    pub anchors: Vec<Anchor>,
    pub samples: Vec<Sample>,
    pub prior_bpm: u32,
    pub prior_width: u32,
    /// Slope of the prior curve. The product decision is "faster song, narrower
    /// shade", i.e. −1.
    pub prior_exponent: f64,
    #[serde(skip)]
    pub lut: Option<Vec<u32>>,
}

impl Default for Engine {
    fn default() -> Self {
        Self {
            anchors: Vec::new(),
            samples: Vec::new(),
            prior_bpm: 120,
            prior_width: 200,
            prior_exponent: -1.0,
            lut: None,
        }
    }
}

/// Clamp to the range the rest of the app already uses for the shade width.
pub fn clamp_width(width: f64) -> u32 {
    width.round().clamp(WIDTH_MIN as f64, WIDTH_MAX as f64) as u32
}

fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|elapsed| elapsed.as_millis() as u64)
        .unwrap_or(0)
}

impl Engine {
    /// Drop the cached curve after any change to the data behind it.
    pub fn invalidate(&mut self) {
        self.lut = None;
    }

    /// `(a, b)` of W = exp(a + b·ln B): weighted least squares in log space with
    /// a ridge term towards the prior.
    pub fn fit(&self) -> (f64, f64) {
        let prior_bpm = f64::from(self.prior_bpm.max(1));
        let prior_width = f64::from(self.prior_width.max(WIDTH_MIN));
        let b0 = self.prior_exponent;
        let a0 = prior_width.ln() - b0 * prior_bpm.ln();

        let mut s = 0.0;
        let mut sx = 0.0;
        let mut sy = 0.0;
        let mut sxx = 0.0;
        let mut sxy = 0.0;

        let mut accumulate = |bpm: f64, width: f64, weight: f64| {
            if bpm <= 0.0 || width <= 0.0 || weight <= 0.0 {
                return;
            }
            let x = bpm.ln();
            let y = width.ln();
            s += weight;
            sx += weight * x;
            sy += weight * y;
            sxx += weight * x * x;
            sxy += weight * x * y;
        };

        for anchor in &self.anchors {
            accumulate(f64::from(anchor.bpm), f64::from(anchor.width), ANCHOR_WEIGHT);
        }
        let now = now_ms();
        for sample in &self.samples {
            let age_days = now.saturating_sub(sample.at) as f64 / 86_400_000.0;
            let weight = 0.5f64.powf(age_days / HALF_LIFE_DAYS);
            accumulate(f64::from(sample.bpm), f64::from(sample.width), weight);
        }

        let lambda = PRIOR_STRENGTH / (s + 1.0);
        let m00 = s + lambda;
        let m11 = sxx + lambda;
        let r0 = sy + lambda * a0;
        let r1 = sxy + lambda * b0;
        let determinant = m00 * m11 - sx * sx;
        if determinant.abs() < 1e-9 {
            return (a0, b0);
        }
        let a = (r0 * m11 - sx * r1) / determinant;
        let b = (m00 * r1 - sx * r0) / determinant;
        if !a.is_finite() || !b.is_finite() {
            return (a0, b0);
        }
        (a, b)
    }

    /// Width for one tempo. An explicit anchor at that exact BPM always wins.
    pub fn width_for(&self, bpm: u32) -> u32 {
        if let Some(anchor) = self.anchors.iter().find(|anchor| anchor.bpm == bpm) {
            return clamp_width(f64::from(anchor.width));
        }
        let (a, b) = self.fit();
        clamp_width((a + b * f64::from(bpm.max(1)).ln()).exp())
    }

    /// Width for the whole playable range, built once per change.
    pub fn lut(&mut self) -> Vec<u32> {
        if let Some(cached) = &self.lut {
            return cached.clone();
        }
        let (a, b) = self.fit();
        let mut table = Vec::with_capacity(LUT_LEN);
        for bpm in BPM_MIN..=BPM_MAX {
            let anchor = self.anchors.iter().find(|anchor| anchor.bpm == bpm);
            let width = match anchor {
                Some(anchor) => clamp_width(f64::from(anchor.width)),
                None => clamp_width((a + b * f64::from(bpm).ln()).exp()),
            };
            table.push(width);
        }
        self.lut = Some(table.clone());
        table
    }

    pub fn add_anchor(&mut self, bpm: u32, width: u32) {
        let bpm = bpm.clamp(BPM_MIN, BPM_MAX);
        let width = clamp_width(f64::from(width));
        match self.anchors.iter_mut().find(|anchor| anchor.bpm == bpm) {
            Some(anchor) => anchor.width = width,
            None => self.anchors.push(Anchor { bpm, width }),
        }
        self.anchors.sort_by_key(|anchor| anchor.bpm);
        self.invalidate();
    }

    pub fn remove_anchor(&mut self, bpm: u32) {
        self.anchors.retain(|anchor| anchor.bpm != bpm);
        self.invalidate();
    }

    /// Record one manual width choice. Returns false for values the model cannot
    /// use (no usable BPM, an out-of-range width, or a width it refuses to learn).
    pub fn add_sample(&mut self, bpm: u32, width: u32) -> bool {
        if !(BPM_MIN..=BPM_MAX).contains(&bpm) {
            return false;
        }
        let width = clamp_width(f64::from(width));
        // The shortest width is the "get out of the way" setting the player uses
        // while picking a song, not a width preference: learning it would drag the
        // whole curve down to the floor.
        if width <= WIDTH_MIN {
            return false;
        }
        // A value far from what songs of a nearby tempo already produced comes from
        // a slip — an overshooting drag, or a preset applied by hand — and bending the
        // curve with it would misplace every song around that tempo.
        if self.is_outlier(bpm, width) {
            return false;
        }
        self.samples.push(Sample {
            bpm,
            width,
            at: now_ms(),
        });
        if self.samples.len() > MAX_SAMPLES {
            let overflow = self.samples.len() - MAX_SAMPLES;
            self.samples.drain(0..overflow);
        }
        self.invalidate();
        true
    }

    pub fn remove_sample(&mut self, index: usize) {
        if index < self.samples.len() {
            self.samples.remove(index);
            self.invalidate();
        }
    }    pub fn clear_samples(&mut self) {
        self.samples.clear();
        self.invalidate();
    }

    /// Median width of the samples for tempos near `bpm`.
    ///
    /// The exact tempo is left out: changing one's mind about a song is the
    /// player's right, and that is what the dwell window already guards against.
    fn neighbour_width(&self, bpm: u32) -> Option<u32> {
        let mut widths: Vec<u32> = self
            .samples
            .iter()
            .filter(|sample| sample.bpm != bpm && sample.bpm.abs_diff(bpm) <= NEIGHBOUR_REACH)
            .map(|sample| sample.width)
            .collect();
        if widths.is_empty() {
            return None;
        }
        widths.sort_unstable();
        Some(widths[widths.len() / 2])
    }

    /// True when the width contradicts every song of a similar tempo already seen.
    ///
    /// With nothing to compare against the sample is accepted: a player who prefers a
    /// far wider shade than the shipped prior must be able to teach it.
    fn is_outlier(&self, bpm: u32, width: u32) -> bool {
        match self.neighbour_width(bpm) {
            Some(near) => width.abs_diff(near) > OUTLIER_GAP,
            None => false,
        }
    }
}

/// Where one BPM strip sits, stored as fractions of the game's client area so a
/// single calibration fits every resolution and every window size, plus the slot
/// it occupies: the game prints the tempo in three fixed places (song-select row,
/// countdown banner, in-game corner) and each place needs its own frame.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RegionProfile {
    pub slot: u8,
    /// Fractions of the client width / height (0..1).
    pub fx: f32,
    pub fy: f32,
    pub fw: f32,
    pub fh: f32,
    /// True once the box was found by the automatic locator rather than seeded.
    #[serde(default)]
    pub auto: bool,
}

/// The three spots the game uses; three boxes cover them all.
pub const REGION_SLOTS: u8 = 3;

/// Where a fresh slot starts, as fractions: the in-game corner line that carries
/// the author, the title and the tempo. It is a guess, good enough to read a
/// tempo from and to be replaced by the automatic locator.
pub const SEED_SLOT: (f32, f32, f32, f32) = (0.107, 0.885, 0.234, 0.0625);

impl RegionProfile {
    pub fn seed(slot: u8) -> Self {
        let (fx, fy, fw, fh) = SEED_SLOT;
        Self {
            slot,
            fx,
            fy,
            fw,
            fh,
            auto: false,
        }
    }

    /// Rebuilt from a pixel box measured against a known client size, used by the
    /// manual "pick the corner" fallback and by the locator.
    pub fn from_pixels(slot: u8, left: i32, top: i32, width: u32, height: u32, client_width: u32, client_height: u32) -> Self {
        let cw = client_width.max(1) as f32;
        let ch = client_height.max(1) as f32;
        Self {
            slot,
            fx: (left as f32 / cw).clamp(0.0, 1.0),
            fy: (top as f32 / ch).clamp(0.0, 1.0),
            fw: (width as f32 / cw).clamp(0.02, 1.0),
            fh: (height as f32 / ch).clamp(0.01, 1.0),
            auto: true,
        }
    }
}

/// One successful read, handed to the window so it can show what the engine saw.
#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Reading {
    pub bpm: u32,
    pub width: u32,
    pub text: String,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn faster_songs_get_a_narrower_shade() {
        let engine = Engine::default();
        assert!(engine.width_for(140) < engine.width_for(100));
        assert!(engine.width_for(200) < engine.width_for(140));
        // The shipped prior is the familiar 200px at 120 BPM.
        assert_eq!(engine.width_for(120), 200);
    }

    #[test]
    fn an_anchor_is_used_verbatim() {
        let mut engine = Engine::default();
        engine.add_anchor(90, 321);
        assert_eq!(engine.width_for(90), 321);
        engine.add_anchor(90, 260);
        assert_eq!(engine.width_for(90), 260);
    }

    #[test]
    fn anchors_steer_their_neighbourhood() {
        let mut engine = Engine::default();
        let before = engine.width_for(180);
        engine.add_anchor(180, before + 80);
        assert!(engine.width_for(190) > before);
        assert!(engine.width_for(190) < engine.width_for(180));
    }

    #[test]
    fn samples_pull_the_curve_towards_the_player() {
        let mut engine = Engine::default();
        let before = engine.width_for(150);
        for _ in 0..30 {
            assert!(engine.add_sample(150, before + 100));
        }
        assert!(engine.width_for(150) > before + 40);
        // Neighbours move with it, and the curve stays monotone.
        assert!(engine.width_for(160) < engine.width_for(150));
    }

    #[test]
    fn out_of_range_input_is_ignored_or_clamped() {
        let mut engine = Engine::default();
        // Tempo outside the game's range cannot come from the game, so it is refused.
        assert!(!engine.add_sample(30, 200));
        assert!(!engine.add_sample(240, 200));
        // Widths are clamped rather than dropped.
        assert!(engine.add_sample(150, 9000));
        assert!(engine.width_for(150) <= WIDTH_MAX);
        engine.add_anchor(120, 9000);
        assert_eq!(engine.width_for(120), WIDTH_MAX);
    }

    #[test]
    fn the_shortest_width_is_never_learned() {
        let mut engine = Engine::default();
        // 20 px is the retracted shade used while picking a song, not a preference.
        assert!(!engine.add_sample(120, WIDTH_MIN));
        assert!(engine.samples.is_empty());
        assert!(engine.add_sample(120, WIDTH_MIN + 1));
    }

    #[test]
    fn a_value_far_from_its_neighbours_is_dropped() {
        let mut engine = Engine::default();
        assert!(engine.add_sample(120, 210));
        // 124 BPM is next door to 120 BPM: 210 px is believable, 400 px is not.
        assert!(!engine.add_sample(124, 400));
        // The same tempo may change its mind; only the neighbourhood is judged.
        assert!(engine.add_sample(120, 262));
        // 130 BPM is out of reach of what is stored, so it stands on its own.
        assert!(engine.add_sample(130, 400));
        assert_eq!(engine.samples.len(), 3);
    }

    #[test]
    fn the_table_covers_the_whole_range() {
        let mut engine = Engine::default();
        let table = engine.lut();
        assert_eq!(table.len(), LUT_LEN);
        assert!(table.iter().all(|w| (WIDTH_MIN..=WIDTH_MAX).contains(w)));
        for pair in table.windows(2) {
            assert!(pair[1] <= pair[0], "the curve must never widen with tempo");
        }
    }
}
