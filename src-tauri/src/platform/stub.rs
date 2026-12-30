// Non-Windows placeholder: window enumeration and the follow loop need Win32,
// so everything degrades to a no-op instead of failing to compile.

use crate::state::{AppState, TargetWindow};
use std::sync::Arc;
use tauri::AppHandle;

pub fn list_windows() -> Vec<TargetWindow> {
    Vec::new()
}

pub fn default_target() -> Option<isize> {
    None
}

pub fn track_window(_app: AppHandle, _state: Arc<AppState>) {}

pub fn window_bounds(_handle: isize) -> Option<(i32, i32, i32, i32)> {
    None
}

pub fn client_origin(_handle: isize) -> Option<(i32, i32)> {
    None
}

pub fn client_size(_handle: isize) -> Option<(i32, i32)> {
    None
}

pub fn point_window(_x: i32, _y: i32) -> Option<isize> {
    None
}

pub fn set_window_visible(_handle: isize, _visible: bool) {}

pub fn own_windows() -> Vec<isize> {
    Vec::new()
}
