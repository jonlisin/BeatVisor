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

/// Upscale (nearest neighbour), binarise and hand the strip to the OCR engine.
///
/// `scale` of 2–3 is the useful range: the engine downsamples large inputs, so
/// more than that buys nothing and costs time.
pub fn recognize(frame: &Frame, scale: u32) -> Result<String, String> {
    if frame.bgra.is_empty() {
        return Err("截图内容为空".to_string());
    }
    let scale = scale.clamp(1, 4);
    let source_width = frame.width as usize;
    let source_height = frame.height as usize;

    // Luminance of the source, then one Otsu pass over it.
    let mut luma = Vec::with_capacity(source_width * source_height);
    let mut histogram = [0u32; 256];
    for pixel in frame.bgra.chunks_exact(4) {
        let value = (0.114 * f64::from(pixel[0])
            + 0.587 * f64::from(pixel[1])
            + 0.299 * f64::from(pixel[2]))
        .round()
        .clamp(0.0, 255.0) as u8;
        histogram[value as usize] += 1;
        luma.push(value);
    }
    let total = (source_width * source_height) as u32;
    let threshold = otsu(&histogram, total);
    let mean = luma.iter().map(|value| f64::from(*value)).sum::<f64>() / f64::from(total.max(1));
    // Dark background with light text is inverted so the engine always sees dark
    // glyphs on a light page, which is what its training data looks like.
    let dark_background = mean < 128.0;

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

    let engine = engine()?;
    let writer = DataWriter::new().map_err(|error| format!("OCR 缓冲区创建失败：{error}"))?;
    writer
        .WriteBytes(&canvas)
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
