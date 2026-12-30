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
use windows::core::HSTRING;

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
    let mut first: Option<String> = None;
    let mut last_error: Option<String> = None;
    for (canvas, canvas_width, canvas_height) in canvases {
        match recognize_canvas(&canvas, canvas_width, canvas_height) {
            Ok(text) => {
                if first.is_none() {
                    first = Some(text.clone());
                }
                // Digits survive binarisation poorly on tinted game text, so a
                // second rendering often rescues a line the first one mangled.
                if super::parse::parse_bpm(&text).is_some() {
                    return Ok(text);
                }
            }
            Err(error) => last_error = Some(error),
        }
    }
    match (first, last_error) {
        (Some(text), _) => Ok(text),
        (None, Some(error)) => Err(error),
        (None, None) => Err("OCR 未返回内容".to_string()),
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

    let result: HSTRING = engine
        .RecognizeAsync(&bitmap)
        .and_then(|operation| operation.join())
        .and_then(|result| result.Text())
        .map_err(|error| format!("OCR 识别失败：{error}"))?;
    Ok(result.to_string())
}
