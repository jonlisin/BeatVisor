// Windows built-in OCR (Windows.Media.Ocr) over a captured strip.
//
// No OCR dependency ships with the app: the engine is the one Windows installs
// for its own language packs. The strip is upscaled and binarised first, because
// game UI text is small, tinted and sits on a busy background — the three things
// the built-in engine is weakest at.

use std::cell::RefCell;

use windows::Graphics::Imaging::{BitmapPixelFormat, SoftwareBitmap};
use windows::Media::Ocr::OcrEngine;
use windows::Storage::Streams::DataWriter;

use super::capture::Frame;

thread_local! {
    static ENGINE: RefCell<Option<OcrEngine>> = const { RefCell::new(None) };
    /// A Latin-trained recogniser, looked up once per thread; `None` when the
    /// system has no English OCR pack installed.
    static LATIN: RefCell<Option<Option<OcrEngine>>> = const { RefCell::new(None) };
}

/// Mark the calling thread as a WinRT apartment. Every thread that touches the
/// OCR engine has to do this once before the first call.
pub fn ensure_com() {
    unsafe {
        let _ = windows::Win32::System::Com::CoInitializeEx(
            None,
            windows::Win32::System::Com::COINIT_MULTITHREADED,
        );
    }
}

/// A recogniser trained on Latin script, when the system has one.
///
/// The game prints its tempo as "126 bpm"; the Chinese model turns those digits
/// into letters ("12E"), while an English model keeps them. The pack is optional:
/// without it the Chinese recogniser still works, just less reliably.
fn latin_engine() -> Option<OcrEngine> {
    LATIN.with(|slot| {
        if let Some(known) = slot.borrow().as_ref() {
            return known.clone();
        }
        let mut found: Option<OcrEngine> = None;
        if let Ok(languages) = OcrEngine::AvailableRecognizerLanguages() {
            for index in 0..languages.Size().unwrap_or(0) {
                let Ok(language) = languages.GetAt(index) else {
                    continue;
                };
                let Ok(tag) = language.LanguageTag() else {
                    continue;
                };
                if !tag.to_string().to_lowercase().starts_with("en") {
                    continue;
                }
                if let Ok(engine) = OcrEngine::TryCreateFromLanguage(&language) {
                    found = Some(engine);
                    break;
                }
            }
        }
        *slot.borrow_mut() = Some(found.clone());
        found
    })
}

fn engine() -> Result<OcrEngine, String> {
    ENGINE.with(|slot| {
        if let Some(engine) = slot.borrow().as_ref() {
            return Ok(engine.clone());
        }
        let created = OcrEngine::TryCreateFromUserProfileLanguages()
            .or_else(|_| {
                // No OCR language installed for the UI languages: fall back to any
                // recogniser the system does have (digits read the same in all).
                let languages = OcrEngine::AvailableRecognizerLanguages()?;
                // E_FAIL, used only to have something to report if the list is empty.
                let mut last = windows::core::Error::from_hresult(windows::core::HRESULT(
                    0x8000_4005u32 as i32,
                ));
                for index in 0..languages.Size().unwrap_or(0) {
                    match languages.GetAt(index) {
                        Ok(language) => match OcrEngine::TryCreateFromLanguage(&language) {
                            Ok(engine) => return Ok(engine),
                            Err(error) => last = error,
                        },
                        Err(error) => last = error,
                    }
                }
                Err(last)
            })
            .map_err(|error| {
                format!(
                    "系统 OCR 不可用（{error}）。请在 Windows 设置中安装任一语言的 OCR 识别包。"
                )
            })?;
        *slot.borrow_mut() = Some(created.clone());
        Ok(created)
    })
}

/// Otsu threshold over the strip's luminance histogram.
fn otsu(histogram: &[u32; 256], total: u32) -> u8 {
    if total == 0 {
        return 128;
    }
    let sum: f64 = (0..256)
        .map(|i| f64::from(i as u32) * f64::from(histogram[i]))
        .sum();
    let mut sum_background = 0.0f64;
    let mut weight_background = 0u32;
    let mut best_variance = 0.0f64;
    let mut best_threshold = 128u8;
    for level in 0..256usize {
        weight_background += histogram[level];
        if weight_background == 0 {
            continue;
        }
        let weight_foreground = total - weight_background;
        if weight_foreground == 0 {
            break;
        }
        sum_background += (level as f64) * f64::from(histogram[level]);
        let mean_background = sum_background / f64::from(weight_background);
        let mean_foreground = (sum - sum_background) / f64::from(weight_foreground);
        let delta = mean_background - mean_foreground;
        let variance = f64::from(weight_background) * f64::from(weight_foreground) * delta * delta;
        if variance > best_variance {
            best_variance = variance;
            best_threshold = level as u8;
        }
    }
    best_threshold
}

/// Read the strip: a few renderings of it are handed to the engine and the first
/// one that yields a plausible tempo wins.
///
/// Game text is small, tinted and sits on a busy background — the three things
/// the built-in engine is weakest at — so the strip is enlarged until the engine's
/// own size limit, and the polarity is retried once before giving up.
pub fn recognize(frame: &Frame, scale: u32) -> Result<String, String> {
    let scale = scale.clamp(1, 6);
    let Some((luma, width, height)) = luma_of(frame) else {
        return Err("截图内容为空".to_string());
    };
    // Where an English model exists, ask it first: it reads the digits the game
    // prints far more faithfully than the Chinese one.
    if let Some(engine) = latin_engine() {
        if let Ok(text) = read_with(&engine, frame, scale) {
            if super::parse::parse_bpm(&text).is_some() {
                return Ok(text);
            }
        }
    }
    let canvases = render(frame, &luma, width, height, scale);
    let mut best = String::new();
    let mut last_error: Option<String> = None;
    for (canvas, canvas_width, canvas_height) in canvases {
        match recognize_canvas(&canvas, canvas_width, canvas_height) {
            Ok(text) => {
                // Only a tempo is worth returning early; otherwise keep the richest
                // line, because an empty pass must not hide a later useful one.
                if super::parse::parse_bpm(&text).is_some() {
                    return Ok(text);
                }
                if text.trim().chars().count() > best.trim().chars().count() {
                    best = text;
                }
            }
            Err(error) => last_error = Some(error),
        }
    }
    if !best.trim().is_empty() {
        return Ok(best);
    }
    match last_error {
        Some(error) => Err(error),
        None => Ok(best),
    }
}

type Canvas = (Vec<u8>, usize, usize);

/// What one sweep over the renderings of a strip found.
pub struct TempoSweep {
    /// Tempos the renderings agree on, most agreed first.
    pub votes: Vec<(u32, usize)>,
    /// Whether the engine saw any text at all. A strip with nothing on it — the
    /// song list while the room redraws its cards — is not worth a second look.
    pub text_seen: bool,
}

/// Every tempo the renderings of this strip agree on, most agreed first.
///
/// `recognize` hands back the first rendering that yields a tempo, and in the song
/// list a fragment of the title can yield one by accident ("7 1" out of "Lv.7 155").
/// Counting the renderings instead lets the majority decide, so one stray pass
/// cannot move the shade. Only a labelled readout counts: see `parse_bpm_labelled`.
pub fn tempo_votes(frame: &Frame, scale: u32) -> TempoSweep {
    let scale = scale.clamp(1, 6);
    let mut sweep = TempoSweep {
        votes: Vec::new(),
        text_seen: false,
    };
    let Some((luma, width, height)) = luma_of(frame) else {
        return sweep;
    };
    for (canvas, canvas_width, canvas_height) in render(frame, &luma, width, height, scale) {
        let Ok(text) = recognize_canvas(&canvas, canvas_width, canvas_height) else {
            continue;
        };
        if !text.trim().is_empty() {
            sweep.text_seen = true;
        }
        let Some(bpm) = super::parse::parse_bpm_labelled(&text) else {
            continue;
        };
        match sweep.votes.iter_mut().find(|(value, _)| *value == bpm) {
            Some(entry) => entry.1 += 1,
            None => sweep.votes.push((bpm, 1)),
        }
    }
    sweep.votes.sort_by(|left, right| right.1.cmp(&left.1));
    sweep
}

/// Border the engine needs around the glyphs. Windows OCR silently returns no
/// text at all when the characters touch the edge of the bitmap, which is exactly
/// what a strip cropped around a tempo line looks like.
const MARGIN: usize = 16;

/// Border the grey frame with the colour it already has along its edge, so a
/// tight crop still reads like the text inside a larger picture.
fn pad_frame(luma: &[u8], width: usize, height: usize) -> (Vec<u8>, usize, usize) {
    if width == 0 || height == 0 {
        return (Vec::new(), width, height);
    }
    border_luma(luma, width, height, MARGIN)
}

fn luma_of(frame: &Frame) -> Option<(Vec<u8>, usize, usize)> {
    if frame.bgra.is_empty() || frame.width == 0 || frame.height == 0 {
        return None;
    }
    let mut luma = Vec::with_capacity(frame.width as usize * frame.height as usize);
    for pixel in frame.bgra.chunks_exact(4) {
        let value = (0.114 * f64::from(pixel[0])
            + 0.587 * f64::from(pixel[1])
            + 0.299 * f64::from(pixel[2]))
        .round()
        .clamp(0.0, 255.0) as u8;
        luma.push(value);
    }
    Some((luma, frame.width as usize, frame.height as usize))
}

/// How far a pixel leans away from the blue-purple the game paints its panels:
/// the tempo line is yellow-green, so this isolates the glyphs the grey picture
/// mixes into the background.
fn chroma_of(frame: &Frame) -> Option<(Vec<u8>, usize, usize)> {
    if frame.bgra.is_empty() || frame.width == 0 || frame.height == 0 {
        return None;
    }
    let mut out = Vec::with_capacity(frame.width as usize * frame.height as usize);
    for pixel in frame.bgra.chunks_exact(4) {
        let blue = f64::from(pixel[0]);
        let green = f64::from(pixel[1]);
        let red = f64::from(pixel[2]);
        let value = ((red + green) / 2.0 - blue * 0.75 + 40.0).clamp(0.0, 255.0);
        out.push(value.round() as u8);
    }
    Some((out, frame.width as usize, frame.height as usize))
}

/// Every rendering worth trying, cheapest and most faithful first.
fn render(frame: &Frame, luma: &[u8], width: usize, height: usize, scale: u32) -> Vec<Canvas> {
    render_with(frame, luma, width, height, scale, true)
}

/// The same list, with the colour-separated picture optional: locating sweeps the
/// whole client area several times, so it only pays for the one rendering that
/// carries the tinted game font.
fn render_with(
    frame: &Frame,
    luma: &[u8],
    width: usize,
    height: usize,
    scale: u32,
    full_set: bool,
) -> Vec<Canvas> {
    let (luma, width, height) = pad_frame(luma, width, height);
    let luma = luma.as_slice();
    let mut canvases: Vec<Canvas> = Vec::with_capacity(6);
    // The engine refuses (or silently downsamples) anything larger than this, and
    // a silently downsampled strip reads worse than a small honest one.
    let cap = max_dimension();
    let fit = |w: usize, h: usize| -> u32 { (cap / w.max(h)).max(1).min(scale as usize) as u32 };

    let mut histogram = [0u32; 256];
    for value in luma {
        histogram[*value as usize] += 1;
    }
    let threshold = otsu(&histogram, (width * height) as u32);
    let full = fit(width, height);

    // Colour separation first: the tempo line is yellow-green on blue-purple
    // panels, so this keeps the glyphs and throws the background away, and the
    // grey picture of the same strip reads as nothing but noise.
    if let Some((chroma, chroma_width, chroma_height)) = chroma_of(frame) {
        let (chroma, chroma_width, chroma_height) = pad_frame(&chroma, chroma_width, chroma_height);
        // Two fixed splits beat one automatic one here: the panels around the
        // tempo line are saturated enough that Otsu puts the split too low and
        // swallows the background with the glyphs.
        for split in [90u8, 110, 130, 150] {
            canvases.push(render_binary(
                &chroma,
                chroma_width,
                chroma_height,
                full,
                split,
                true,
            ));
        }
    }

    // A plain grey read, then the grey split, for everything that is not tinted.
    canvases.push(render_grey(luma, width, height, full));
    if !full_set {
        return canvases;
    }
    canvases.push(render_binary(luma, width, height, full, threshold, true));

    // Polarity forced the other way, for a light strip with dark glyphs.
    canvases.push(render_binary(luma, width, height, full, 110, false));

    // Same split, thickened: a glowing bitmap font breaks into thin strokes that
    // the detector drops, and one pixel of growth puts them back together.
    let (binary, binary_width, binary_height) =
        render_binary(luma, width, height, full, threshold, true);
    canvases.push(dilate(&binary, binary_width, binary_height));
    canvases
}

/// Grow every dark pixel by one so thin glyph strokes survive the detector.
fn dilate(canvas: &[u8], width: usize, height: usize) -> Canvas {
    let mut out = canvas.to_vec();
    for y in 0..height {
        for x in 0..width {
            let index = (y * width + x) * 4;
            if canvas[index] != 0 {
                continue;
            }
            for (dy, dx) in [(-1i32, 0i32), (1, 0), (0, -1), (0, 1)] {
                let ny = y as i32 + dy;
                let nx = x as i32 + dx;
                if nx < 0 || ny < 0 || nx as usize >= width || ny as usize >= height {
                    continue;
                }
                let at = (ny as usize * width + nx as usize) * 4;
                out[at] = 0;
                out[at + 1] = 0;
                out[at + 2] = 0;
            }
        }
    }
    (out, width, height)
}

/// Largest image the installed OCR engine accepts on either side.
fn max_dimension() -> usize {
    OcrEngine::MaxImageDimension()
        .ok()
        .and_then(|limit| usize::try_from(limit).ok())
        .map(|limit| limit.max(64))
        .unwrap_or(1000)
}

/// Grey, gently blurred (a 3 × 3 box) and stretched to the full range.
fn render_grey(luma: &[u8], source_width: usize, source_height: usize, scale: u32) -> Canvas {
    let mut blurred = vec![0u8; luma.len()];
    for y in 0..source_height {
        for x in 0..source_width {
            let mut sum = 0u32;
            let mut count = 0u32;
            for dy in -1i32..=1 {
                for dx in -1i32..=1 {
                    let ny = y as i32 + dy;
                    let nx = x as i32 + dx;
                    if nx >= 0
                        && ny >= 0
                        && (nx as usize) < source_width
                        && (ny as usize) < source_height
                    {
                        sum += u32::from(luma[ny as usize * source_width + nx as usize]);
                        count += 1;
                    }
                }
            }
            blurred[y * source_width + x] = (sum / count.max(1)) as u8;
        }
    }
    let lowest = blurred.iter().copied().min().unwrap_or(0);
    let highest = blurred.iter().copied().max().unwrap_or(255);
    let span = u32::from(highest.saturating_sub(lowest)).max(1);

    let width = source_width * scale as usize;
    let height = source_height * scale as usize;
    let mut canvas = vec![255u8; width * height * 4];
    for y in 0..height {
        let source_y = y / scale as usize;
        for x in 0..width {
            let source_x = x / scale as usize;
            let raw = u32::from(blurred[source_y * source_width + source_x]);
            let level = ((raw.saturating_sub(u32::from(lowest))) * 255 / span) as u8;
            let index = (y * width + x) * 4;
            canvas[index] = level;
            canvas[index + 1] = level;
            canvas[index + 2] = level;
            canvas[index + 3] = 255;
        }
    }
    (canvas, width, height)
}

fn render_binary(
    luma: &[u8],
    source_width: usize,
    source_height: usize,
    scale: u32,
    threshold: u8,
    dark_background: bool,
) -> Canvas {
    let width = source_width * scale as usize;
    let height = source_height * scale as usize;
    let mut canvas = vec![255u8; width * height * 4];
    for y in 0..height {
        let source_y = y / scale as usize;
        for x in 0..width {
            let source_x = x / scale as usize;
            let value = luma[source_y * source_width + source_x];
            let is_text = if dark_background {
                value > threshold
            } else {
                value < threshold
            };
            let level = if is_text { 0u8 } else { 255u8 };
            let index = (y * width + x) * 4;
            canvas[index] = level;
            canvas[index + 1] = level;
            canvas[index + 2] = level;
            canvas[index + 3] = 255;
        }
    }
    (canvas, width, height)
}

fn recognize_canvas(canvas: &[u8], width: usize, height: usize) -> Result<String, String> {
    let engine = engine()?;
    recognize_with_engine(&engine, canvas, width, height)
}

/// What an anchored read of the digits in front of the unit found.
pub struct Anchored {
    /// The tempo the digit crops agreed on.
    pub bpm: Option<u32>,
    /// Whether the "bpm" unit was found at all. When it was, a missing number is a
    /// read the engine could not finish, not a strip with nothing on it.
    pub label_seen: bool,
}

/// Read the tempo digits alone, cropped immediately in front of the "bpm" unit.
///
/// The song list sets its row in an 11 px tinted face, and the engine cannot hold
/// three digits of it together: whole-line reads come back as `． 6 1`, `-VT7 1 bpm`
/// or `13 刂` — the level digit plus the first digit of the tempo, with the tail
/// gone. The digits do survive on their own, though, and they survive best when the
/// crop is widened with a smooth (bilinear) upscale rather than pixel blocks: on the
/// same frames, block upscales still returned `7 1` where smooth ones returned
/// `Lv.6 130 bpm` and `Lv.7 155 bpm`.
///
/// So the unit is located first, then two crops of the number in front of it are
/// read at two upscales, and only a value the crops agree on is returned.
pub fn anchored_tempo(frame: &Frame) -> Anchored {
    let mut out = Anchored {
        bpm: None,
        label_seen: false,
    };
    let Ok(words) = words(frame, 4) else {
        return out;
    };
    let mut labels: Vec<&Word> = Vec::new();
    for word in &words {
        let lowered = word.text.to_lowercase();
        if !(lowered.contains("bpm") || lowered.starts_with("bp")) {
            continue;
        }
        // The same unit is reported by several renderings; one crop per place is
        // enough, and reading it twice would only double-count the same picture.
        if labels.iter().any(|seen| (seen.left - word.left).abs() <= 4) {
            continue;
        }
        labels.push(word);
    }
    if labels.is_empty() {
        return out;
    }
    out.label_seen = true;

    let mut votes: Vec<(u32, usize)> = Vec::new();
    for label in labels.iter().take(2) {
        for reach in [1.15f32, 1.45] {
            let span = (label.width as f32 * reach).round() as i32;
            let left = label.left - span;
            let right = label.left + 2;
            let top = label.top - 3;
            let bottom = label.top + label.height as i32 + 3;
            let (left, top, right, bottom) = (
                left.max(0),
                top.max(0),
                right.min(frame.width as i32),
                bottom.min(frame.height as i32),
            );
            if right <= left || bottom <= top {
                continue;
            }
            let Some(patch) = frame.crop(
                left as u32,
                top as u32,
                (right - left) as u32,
                (bottom - top) as u32,
            ) else {
                continue;
            };
            for scale in [8u32, 12] {
                let Some(bpm) = read_digits(&patch, scale) else {
                    continue;
                };
                match votes.iter_mut().find(|(value, _)| *value == bpm) {
                    Some(entry) => entry.1 += 1,
                    None => votes.push((bpm, 1)),
                }
            }
        }
    }
    votes.sort_by(|left, right| right.1.cmp(&left.1));
    out.bpm = match votes.as_slice() {
        [best, second, ..] if best.1 == second.1 => None,
        [(value, count), ..] if *count >= 2 => Some(*value),
        _ => None,
    };
    out
}

/// One crop of tempo digits, read at `scale` on a smoothly stretched picture.
fn read_digits(patch: &Frame, scale: u32) -> Option<u32> {
    read_digits_text(patch, scale)
        .as_deref()
        .and_then(super::parse::tempo_digits)
}

/// Border the digit crop keeps so the glyphs never touch the bitmap boundary. The
/// engine returns nothing for a picture whose characters run to the edge, and a wide
/// border is just as bad: a 16 px frame leaves the glyphs such a small share of the
/// picture that the same frames read as "" instead of "130".
const DIGIT_BORDER: usize = 2;

/// The raw text of one digit crop, for the debug trace and the parser above.
fn read_digits_text(patch: &Frame, scale: u32) -> Option<String> {
    let (luma, width, height) = luma_of(patch)?;
    let (luma, width, height) = border_luma(&luma, width, height, DIGIT_BORDER);
    let lowest = luma.iter().copied().min().unwrap_or(0);
    let highest = luma.iter().copied().max().unwrap_or(255);
    let span = u32::from(highest.saturating_sub(lowest)).max(1);
    let (canvas, canvas_width, canvas_height) = smooth(
        &luma
            .iter()
            .map(|value| ((u32::from(*value).saturating_sub(u32::from(lowest))) * 255 / span) as u8)
            .collect::<Vec<u8>>(),
        width,
        height,
        scale,
    );
    recognize_canvas(&canvas, canvas_width, canvas_height).ok()
}

/// Frame the picture with the colour it already has along its edge.
fn border_luma(luma: &[u8], width: usize, height: usize, border: usize) -> (Vec<u8>, usize, usize) {
    if border == 0 || width == 0 || height == 0 {
        return (luma.to_vec(), width, height);
    }
    let mut edge: Vec<u8> = Vec::with_capacity(2 * (width + height));
    for x in 0..width {
        edge.push(luma[x]);
        edge.push(luma[(height - 1) * width + x]);
    }
    for y in 0..height {
        edge.push(luma[y * width]);
        edge.push(luma[y * width + width - 1]);
    }
    edge.sort_unstable();
    let fill = edge[edge.len() / 2];
    let wide = width + border * 2;
    let tall = height + border * 2;
    let mut out = vec![fill; wide * tall];
    for y in 0..height {
        let target = (y + border) * wide + border;
        out[target..target + width].copy_from_slice(&luma[y * width..y * width + width]);
    }
    (out, wide, tall)
}

/// Grow the picture smoothly instead of repeating pixels: glyph strokes stay
/// continuous, which is what the engine's line detector needs at this size.
fn smooth(plane: &[u8], width: usize, height: usize, scale: u32) -> Canvas {
    let wide = width * scale.max(1) as usize;
    let tall = height * scale.max(1) as usize;
    let step = scale.max(1) as f32;
    let mut canvas = vec![255u8; wide * tall * 4];
    for y in 0..tall {
        let source_y = (y as f32 + 0.5) / step - 0.5;
        let top = source_y.max(0.0) as usize;
        let bottom = (top + 1).min(height.saturating_sub(1));
        let mix_y = (source_y - top as f32).clamp(0.0, 1.0);
        for x in 0..wide {
            let source_x = (x as f32 + 0.5) / step - 0.5;
            let left = source_x.max(0.0) as usize;
            let right = (left + 1).min(width.saturating_sub(1));
            let mix_x = (source_x - left as f32).clamp(0.0, 1.0);
            let upper = f32::from(plane[top * width + left]) * (1.0 - mix_x)
                + f32::from(plane[top * width + right]) * mix_x;
            let lower = f32::from(plane[bottom * width + left]) * (1.0 - mix_x)
                + f32::from(plane[bottom * width + right]) * mix_x;
            let value = (upper * (1.0 - mix_y) + lower * mix_y).clamp(0.0, 255.0) as u8;
            // Dark glyphs on white, the polarity the engine reads best.
            let level = 255 - value;
            let at = (y * wide + x) * 4;
            canvas[at] = level;
            canvas[at + 1] = level;
            canvas[at + 2] = level;
            canvas[at + 3] = 255;
        }
    }
    (canvas, wide, tall)
}

/// One word as the engine placed it, in the frame's own pixels.
pub struct Word {
    pub text: String,
    pub left: i32,
    pub top: i32,
    pub width: u32,
    pub height: u32,
}

/// One line the engine reported, with the words inside it.
pub struct Line {
    pub text: String,
    pub words: Vec<Word>,
}

/// Where one line of text sits in a captured frame, in the frame's own pixels.
pub struct TempoBox {
    pub left: i32,
    pub top: i32,
    pub width: u32,
    pub height: u32,
    pub bpm: Option<u32>,
    /// The whole line the box was cut from, so a caller can tell which readout it
    /// came from: the song list writes `选择歌曲：Lv.6 130 bpm …` in the same band
    /// of the picture the countdown banner uses.
    pub text: String,
}

/// Read the frame and return every line the engine placed, in frame pixels.
///
/// Two renderings are read: stretched grey, and a hard black-background split for
/// the light-on-dark HUD the game draws. Each rendering is one OCR call, and the
/// geometry comes back from the recognition itself rather than from guessed tiles,
/// which is what keeps the boxes on the text at every resolution.
fn lines_of(frame: &Frame, scale: u32) -> Result<Vec<Line>, String> {
    lines_with(frame, scale, false)
}

/// Line geometry from a chosen rendering set: locating pays only for the tinted
/// picture, reading asks for every variant.
fn lines_with(frame: &Frame, scale: u32, full_set: bool) -> Result<Vec<Line>, String> {
    let scale = scale.clamp(1, 6);
    let Some((luma, width, height)) = luma_of(frame) else {
        return Err("截图内容为空".to_string());
    };
    let cap = max_dimension();
    let fit = (cap / (width + MARGIN * 2).max(height + MARGIN * 2))
        .max(1)
        .min(scale as usize) as u32;
    if fit < scale {
        // The engine would silently downsample, which defeats the upscale.
        return Ok(Vec::new());
    }

    let engine = engine()?;
    let divisor = fit as f32;
    let mut out: Vec<Line> = Vec::new();
    for (canvas, canvas_width, canvas_height) in
        render_with(frame, &luma, width, height, fit, full_set)
    {
        let result = match recognize_result(&engine, &canvas, canvas_width, canvas_height) {
            Ok(result) => result,
            Err(error) if out.is_empty() => return Err(error),
            Err(_) => continue,
        };
        let lines = result
            .Lines()
            .map_err(|error| format!("OCR 结果读取失败：{error}"))?;
        for index in 0..lines.Size().unwrap_or(0) {
            let Ok(line) = lines.GetAt(index) else {
                continue;
            };
            let text = line
                .Text()
                .map(|value| value.to_string())
                .unwrap_or_default();
            if text.trim().is_empty() {
                continue;
            }
            let Ok(words) = line.Words() else {
                continue;
            };
            let mut packed: Vec<Word> = Vec::new();
            let (mut left, mut top) = (i32::MAX, i32::MAX);
            let (mut right, mut bottom) = (i32::MIN, i32::MIN);
            for word_index in 0..words.Size().unwrap_or(0) {
                let Ok(word) = words.GetAt(word_index) else {
                    continue;
                };
                let Ok(word_text) = word.Text() else {
                    continue;
                };
                let Ok(rect) = word.BoundingRect() else {
                    continue;
                };
                let entry = Word {
                    text: word_text.to_string(),
                    left: (rect.X / divisor).floor() as i32 - MARGIN as i32,
                    top: (rect.Y / divisor).floor() as i32 - MARGIN as i32,
                    width: ((rect.Width / divisor).ceil() as u32).max(1),
                    height: ((rect.Height / divisor).ceil() as u32).max(1),
                };
                left = left.min(entry.left);
                top = top.min(entry.top);
                right = right.max(entry.left + entry.width as i32);
                bottom = bottom.max(entry.top + entry.height as i32);
                packed.push(entry);
            }
            if packed.is_empty() || right <= left || bottom <= top {
                continue;
            }
            out.push(Line {
                text,
                words: packed,
            });
        }
    }
    Ok(out)
}

/// The position of every line that carries a tempo.
pub fn tempo_boxes(frame: &Frame, scale: u32, full_set: bool) -> Result<Vec<TempoBox>, String> {
    let mut out = Vec::new();
    for line in lines_with(frame, scale, full_set)? {
        let line_bpm = super::parse::parse_bpm(&line.text);
        let Some(label) = line
            .words
            .iter()
            .position(|word| word.text.to_lowercase().contains("bpm"))
        else {
            // Without the unit there is no way to tell a tempo readout from a
            // level or a score, so a bare number never earns a profile.
            continue;
        };
        let label = &line.words[label];
        let number = line
            .words
            .iter()
            .filter(|word| super::parse::parse_bpm(&word.text).is_some())
            .min_by_key(|word| {
                let gap = label.left - (word.left + word.width as i32);
                (gap.unsigned_abs(), word.left)
            });
        let bpm = number
            .and_then(|word| super::parse::parse_bpm(&word.text))
            .or(line_bpm);
        // The digits and the unit are two separate words: reading just those two
        // survives an 11 px line, while the whole sentence does not. The stored
        // box is therefore their union and not the line box.
        let (left, top, right, bottom) = match number {
            Some(word) => (
                word.left.min(label.left),
                word.top.min(label.top),
                (word.left + word.width as i32).max(label.left + label.width as i32),
                (word.top + word.height as i32).max(label.top + label.height as i32),
            ),
            None => {
                // Only the unit was recognized: reach back for the digits that
                // must sit in front of it, so the stored box can read the tempo
                // rather than just the label.
                let reach = label.width as i32 * 2;
                let left = (label.left - reach).max(0);
                (
                    left,
                    label.top,
                    label.left + label.width as i32,
                    label.top + label.height as i32,
                )
            }
        };
        out.push(TempoBox {
            left,
            top,
            width: (right - left).max(1) as u32,
            height: (bottom - top).max(1) as u32,
            bpm,
            text: line.text,
        });
    }
    Ok(out)
}

/// Every word the engine can see, with its box, in reading order.
///
/// Used to take a second, tighter look at the number in front of "bpm": an 11 px
/// HUD line loses digits when the whole phrase is read at once, while two or three
/// digits alone survive a bigger upscale.
pub fn words(frame: &Frame, scale: u32) -> Result<Vec<Word>, String> {
    let mut out = Vec::new();
    for line in lines_of(frame, scale)? {
        out.extend(line.words);
    }
    Ok(out)
}

fn recognize_result(
    engine: &OcrEngine,
    canvas: &[u8],
    width: usize,
    height: usize,
) -> Result<windows::Media::Ocr::OcrResult, String> {
    let writer = DataWriter::new().map_err(|error| format!("OCR 缓冲区创建失败：{error}"))?;
    writer
        .WriteBytes(canvas)
        .map_err(|error| format!("OCR 数据写入失败：{error}"))?;
    let buffer = writer
        .DetachBuffer()
        .map_err(|error| format!("OCR 缓冲区读取失败：{error}"))?;
    let bitmap = SoftwareBitmap::CreateCopyFromBuffer(
        &buffer,
        BitmapPixelFormat::Bgra8,
        width as i32,
        height as i32,
    )
    .map_err(|error| format!("OCR 位图创建失败：{error}"))?;
    engine
        .RecognizeAsync(&bitmap)
        .and_then(|operation| operation.join())
        .map_err(|error| format!("OCR 识别失败：{error}"))
}

fn recognize_with_engine(
    engine: &OcrEngine,
    canvas: &[u8],
    width: usize,
    height: usize,
) -> Result<String, String> {
    let result = recognize_result(engine, canvas, width, height)?;
    result
        .Text()
        .map(|text| text.to_string())
        .map_err(|error| format!("OCR 结果读取失败：{error}"))
}

/// Run the same variant sweep with a caller-chosen recogniser, so a language
/// whose digits read better can be picked once and reused.
pub(crate) fn read_with(engine: &OcrEngine, frame: &Frame, scale: u32) -> Result<String, String> {
    let scale = scale.clamp(1, 6);
    let Some((luma, width, height)) = luma_of(frame) else {
        return Ok(String::new());
    };
    let mut best = String::new();
    for (canvas, canvas_width, canvas_height) in render(frame, &luma, width, height, scale) {
        if let Ok(text) = recognize_with_engine(engine, &canvas, canvas_width, canvas_height) {
            if super::parse::parse_bpm(&text).is_some() {
                return Ok(text);
            }
            if text.trim().chars().count() > best.trim().chars().count() {
                best = text;
            }
        }
    }
    Ok(best)
}
