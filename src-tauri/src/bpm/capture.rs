// Screen-region capture for the BPM reader.
//
// A small GDI BitBlt of the strip the user framed is enough: the game runs
// windowed or borderless (the compatibility page already asks for that), so the
// composed desktop holds the text. An exclusive-fullscreen window returns a
// black frame instead of an error, which the worker reports rather than feeding
// an empty image to OCR.

use std::ffi::c_void;

type Hwnd = *mut c_void;
type Hdc = *mut c_void;
type Hbitmap = *mut c_void;
type Hgdiobj = *mut c_void;

const SRCCOPY: u32 = 0x00CC_0020;
const BI_RGB: u32 = 0;
const DIB_RGB_COLORS: u32 = 0;

const SM_XVIRTUALSCREEN: i32 = 76;
const SM_YVIRTUALSCREEN: i32 = 77;
const SM_CXVIRTUALSCREEN: i32 = 78;
const SM_CYVIRTUALSCREEN: i32 = 79;

#[repr(C)]
#[derive(Clone, Copy, Default)]
struct Point {
    x: i32,
    y: i32,
}

#[repr(C)]
#[derive(Default)]
struct BitmapInfoHeader {
    size: u32,
    width: i32,
    height: i32,
    planes: u16,
    bit_count: u16,
    compression: u32,
    size_image: u32,
    x_pels: i32,
    y_pels: i32,
    clr_used: u32,
    clr_important: u32,
}

#[repr(C)]
#[derive(Default, Clone, Copy)]
struct RgbQuad {
    blue: u8,
    green: u8,
    red: u8,
    reserved: u8,
}

#[repr(C)]
#[derive(Default)]
struct BitmapInfo {
    header: BitmapInfoHeader,
    colors: [RgbQuad; 1],
}

// The two system libraries are named here rather than relying on whatever the
// rest of the dependency tree happens to link: these symbols must resolve even
// in a minimal build.
#[link(name = "user32")]
#[link(name = "gdi32")]
unsafe extern "system" {
    fn GetDC(hwnd: Hwnd) -> Hdc;
    fn ReleaseDC(hwnd: Hwnd, hdc: Hdc) -> i32;
    fn CreateCompatibleDC(hdc: Hdc) -> Hdc;
    fn CreateCompatibleBitmap(hdc: Hdc, width: i32, height: i32) -> Hbitmap;
    fn SelectObject(hdc: Hdc, object: Hgdiobj) -> Hgdiobj;
    fn BitBlt(
        destination: Hdc,
        x: i32,
        y: i32,
        width: i32,
        height: i32,
        source: Hdc,
        source_x: i32,
        source_y: i32,
        rop: u32,
    ) -> i32;
    fn GetDIBits(
        hdc: Hdc,
        bitmap: Hbitmap,
        start: u32,
        lines: u32,
        bits: *mut u8,
        info: *mut BitmapInfo,
        usage: u32,
    ) -> i32;
    fn DeleteObject(object: Hgdiobj) -> i32;
    fn DeleteDC(hdc: Hdc) -> i32;
    fn GetCursorPos(point: *mut Point) -> i32;
    fn GetSystemMetrics(index: i32) -> i32;
}

/// One captured strip, top-down BGRA at physical pixels.
#[derive(Clone)]
pub struct Frame {
    pub width: u32,
    pub height: u32,
    pub bgra: Vec<u8>,
}

impl Frame {
    /// Mean luminance, used to detect the all-black exclusive-fullscreen frame.
    pub fn mean_luma(&self) -> f64 {
        if self.bgra.is_empty() {
            return 0.0;
        }
        let mut sum = 0.0f64;
        for pixel in self.bgra.chunks_exact(4) {
            sum += 0.114 * f64::from(pixel[0])
                + 0.587 * f64::from(pixel[1])
                + 0.299 * f64::from(pixel[2]);
        }
        sum / (self.bgra.len() / 4) as f64
    }

    /// A sub-rectangle, so the locator can cut one capture into overlapping tiles
    /// instead of grabbing the screen dozens of times.
    pub fn crop(&self, x: u32, y: u32, width: u32, height: u32) -> Option<Frame> {
        if x + width > self.width || y + height > self.height || width == 0 || height == 0 {
            return None;
        }
        let mut bgra = Vec::with_capacity(width as usize * height as usize * 4);
        for row in 0..height {
            let start = ((y + row) as usize * self.width as usize + x as usize) * 4;
            let end = start + width as usize * 4;
            bgra.extend_from_slice(&self.bgra[start..end]);
        }
        Some(Frame {
            width,
            height,
            bgra,
        })
    }
}

/// Grab `width × height` physical pixels with its top-left corner at `(left, top)`
/// in virtual-screen coordinates.
pub fn capture(left: i32, top: i32, width: u32, height: u32) -> Result<Frame, String> {
    if width == 0 || height == 0 {
        return Err("识别区域尺寸为 0，请先框选 BPM 数字所在位置".to_string());
    }
    if width > 4096 || height > 4096 {
        return Err("识别区域过大，请缩小到只包含 BPM 数字".to_string());
    }
    let width_i = width as i32;
    let height_i = height as i32;

    unsafe {
        let screen = GetDC(std::ptr::null_mut());
        if screen.is_null() {
            return Err("无法获取屏幕设备上下文".to_string());
        }
        let memory = CreateCompatibleDC(screen);
        if memory.is_null() {
            ReleaseDC(std::ptr::null_mut(), screen);
            return Err("无法创建离屏设备上下文".to_string());
        }
        let bitmap = CreateCompatibleBitmap(screen, width_i, height_i);
        if bitmap.is_null() {
            DeleteDC(memory);
            ReleaseDC(std::ptr::null_mut(), screen);
            return Err("无法创建截图位图".to_string());
        }
        let previous = SelectObject(memory, bitmap as Hgdiobj);
        let copied = BitBlt(
            memory, 0, 0, width_i, height_i, screen, left, top, SRCCOPY,
        );
        SelectObject(memory, previous);

        if copied == 0 {
            DeleteObject(bitmap as Hgdiobj);
            DeleteDC(memory);
            ReleaseDC(std::ptr::null_mut(), screen);
            return Err("屏幕截图失败（游戏可能处于独占全屏）".to_string());
        }

        let mut info = BitmapInfo::default();
        info.header.size = std::mem::size_of::<BitmapInfoHeader>() as u32;
        info.header.width = width_i;
        // A negative height asks for a top-down buffer, the order OCR expects.
        info.header.height = -height_i;
        info.header.planes = 1;
        info.header.bit_count = 32;
        info.header.compression = BI_RGB;

        let mut buffer = vec![0u8; (width as usize) * (height as usize) * 4];
        let lines = GetDIBits(
            memory,
            bitmap,
            0,
            height,
            buffer.as_mut_ptr(),
            &mut info,
            DIB_RGB_COLORS,
        );

        DeleteObject(bitmap as Hgdiobj);
        DeleteDC(memory);
        ReleaseDC(std::ptr::null_mut(), screen);

        if lines == 0 {
            return Err("读取截图像素失败".to_string());
        }
        Ok(Frame {
            width,
            height,
            bgra: buffer,
        })
    }
}

/// Physical cursor position in virtual-screen coordinates.
pub fn cursor_position() -> Option<(i32, i32)> {
    let mut point = Point::default();
    let ok = unsafe { GetCursorPos(&mut point) };
    (ok != 0).then_some((point.x, point.y))
}

/// `(left, top, width, height)` of the whole virtual desktop, in physical pixels.
pub fn virtual_screen() -> (i32, i32, u32, u32) {
    unsafe {
        let left = GetSystemMetrics(SM_XVIRTUALSCREEN);
        let top = GetSystemMetrics(SM_YVIRTUALSCREEN);
        let width = GetSystemMetrics(SM_CXVIRTUALSCREEN).max(1) as u32;
        let height = GetSystemMetrics(SM_CYVIRTUALSCREEN).max(1) as u32;
        (left, top, width, height)
    }
}
