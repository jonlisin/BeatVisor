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
                format!("系统 OCR 不可用（{error}）。请在 Windows 设置中安装任一语言的 OCR 识别包。")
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
    let sum: f64 = (0..256).map(|i| f64::from(i as u32) * f64::from(histogram[i])).sum();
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
    let canvases = render(&luma, width, height, scale);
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

/// Every rendering worth trying, cheapest and most faithful first.
fn render(luma: &[u8], width: usize, height: usize, scale: u32) -> Vec<Canvas> {
    let mut canvases: Vec<Canvas> = Vec::with_capacity(3);
    // The engine refuses (or silently downsamples) anything larger than this, and
    // a silently downsampled strip reads worse than a small honest one.
    let cap = max_dimension();
    let fit = |w: usize, h: usize| -> u32 { (cap / w.max(h)).max(1).min(scale as usize) as u32 };

    // The whole strip: smoothed grey, then a plain binary split.
    let mut histogram = [0u32; 256];
    for value in luma {
        histogram[*value as usize] += 1;
    }
    let threshold = otsu(&histogram, (width * height) as u32);
    let full = fit(width, height);
    canvases.push(render_grey(luma, width, height, full));
    canvases.push(render_binary(luma, width, height, full, threshold, true));

    // Polarity forced the other way, for a light strip with dark glyphs.
    canvases.push(render_binary(luma, width, height, full, 110, false));
    canvases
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
                    if nx >= 0 && ny >= 0 && (nx as usize) < source_width && (ny as usize) < source_height {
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

/// One word as the engine placed it, in the frame's own pixels.
pub struct Word {
    pub text: String,
    pub left: i32,
    pub top: i32,
    pub width: u32,
    pub height: u32,
}

/// One line the engine reported, with its own box and the words inside it.
pub struct Line {
    pub text: String,
    pub left: i32,
    pub top: i32,
    pub width: u32,
    pub height: u32,
    pub words: Vec<Word>,
}

/// Where one line of text sits in a captured frame, in the frame's own pixels.
pub struct TempoBox {
    pub left: i32,
    pub top: i32,
    pub width: u32,
    pub height: u32,
    pub bpm: Option<u32>,
}

/// Read the frame and return every line the engine placed, in frame pixels.
///
/// Two renderings are read: stretched grey, and a hard black-background split for
/// the light-on-dark HUD the game draws. Each rendering is one OCR call, and the
/// geometry comes back from the recognition itself rather than from guessed tiles,
/// which is what keeps the boxes on the text at every resolution.
fn lines_of(frame: &Frame, scale: u32) -> Result<Vec<Line>, String> {
    let scale = scale.clamp(1, 6);
    let Some((luma, width, height)) = luma_of(frame) else {
        return Err("截图内容为空".to_string());
    };
    let cap = max_dimension();
    let fit = (cap / width.max(height)).max(1).min(scale as usize) as u32;
    if fit < scale {
        // The engine would silently downsample, which defeats the upscale.
        return Ok(Vec::new());
    }
    let mut histogram = [0u32; 256];
    for value in &luma {
        histogram[*value as usize] += 1;
    }
    let threshold = otsu(&histogram, (width * height) as u32);

    let engine = engine()?;
    let divisor = fit as f32;
    let mut out: Vec<Line> = Vec::new();
    for (canvas, canvas_width, canvas_height) in [
        render_grey(&luma, width, height, fit),
        render_binary(&luma, width, height, fit, threshold, true),
    ] {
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
            let text = line.Text().map(|value| value.to_string()).unwrap_or_default();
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
                    left: (rect.X / divisor).floor() as i32,
                    top: (rect.Y / divisor).floor() as i32,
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
                left,
                top,
                width: (right - left) as u32,
                height: (bottom - top) as u32,
                words: packed,
            });
        }
    }
    Ok(out)
}

/// The position of every line that carries a tempo.
pub fn tempo_boxes(frame: &Frame, scale: u32) -> Result<Vec<TempoBox>, String> {
    let mut out = Vec::new();
    for line in lines_of(frame, scale)? {
        let lowered = line.text.to_lowercase();
        let bpm = super::parse::parse_bpm(&line.text);
        if !lowered.contains("bpm") && bpm.is_none() {
            continue;
        }
        out.push(TempoBox {
            left: line.left,
            top: line.top,
            width: line.width,
            height: line.height,
            bpm,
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
    for (canvas, canvas_width, canvas_height) in render(&luma, width, height, scale) {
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

