// Runtime state shared by the window follower, the commands and the tray menu.

use serde::Serialize;
use std::sync::{
    Condvar, Mutex,
    atomic::{AtomicBool, Ordering},
};
use std::time::{Duration, Instant};
use tauri_plugin_global_shortcut::Shortcut;

use crate::bpm::AutoState;

/// Set when this instance is launching from an explicit elevation relaunch.
/// Suppresses the single-instance arbitration so the elevated instance can
/// start even while the standard instance is still shutting down.
pub static ELEVATED_RELAUNCH: AtomicBool = AtomicBool::new(false);

#[cfg_attr(not(target_os = "windows"), allow(dead_code))]
/// How long a selected mask stays selected without any arrow-key or drag activity.
pub const SELECTION_IDLE_TIMEOUT: Duration = Duration::from_secs(5);

pub struct AppState {
    pub target: Mutex<Option<isize>>,
    pub interaction: Mutex<InteractionSettings>,
    pub selected_mask: Mutex<Option<String>>,
    pub last_activity: Mutex<Option<Instant>>,
    pub overlay_visible: AtomicBool,
    pub picking_window: AtomicBool,
    pub mask_dragging: AtomicBool,
    /// Signals the background poller thread whenever visibility or picker mode
    /// changes, so it can sleep on the condvar instead of waking on a timer.
    pub poller_notify: Condvar,
    /// Guard for the poller's parked/active decision; paired with `poller_notify`.
    pub poller_lock: Mutex<bool>,
    /// Global shortcuts currently registered, paired with the UI action they fire.
    pub shortcuts: Mutex<Vec<(Shortcut, String)>>,
    /// Hotkeys read on the keyboard hook instead of `RegisterHotKey`: the OS keeps
    /// F12 for debuggers, and Esc has to stay usable inside the game, so both are
    /// matched here as `(virtual key, modifier mask, action)`. Mask bits: 1 Ctrl,
    /// 2 Alt, 4 Shift.
    pub hook_hotkeys: Mutex<Vec<(u32, u8, String)>>,
    /// Mirrors the "shortcuts enabled" switch for the hook, which runs off the UI thread.
    pub hook_hotkeys_enabled: AtomicBool,
    /// Last time each hook hotkey fired: a held key repeats the key-down message,
    /// and one press must not shrink the shades twice.
    pub hook_last_fire: Mutex<Vec<(u32, u64)>>,
    /// Signature of the preset list the tray submenu was last built from, so the
    /// menu is only rebuilt when the presets actually change.
    pub tray_presets: Mutex<String>,
    /// BPM reader: config from disk, the current reading, and the width model
    /// the manual adjustments train. Loaded once in `run`.
    pub auto: Mutex<AutoState>,
}

#[derive(Clone, Copy)]
pub struct InteractionSettings {
    /// The width the player owns, and the one that is written to the settings file.
    pub width: u32,
    /// The width the shade is actually drawn at. It differs from `width` while the
    /// tempo reader holds the shade: the click-through test and the arrow-key step
    /// both have to start from what the player can see, not from their own width.
    pub displayed_width: u32,
    /// Width the shade is currently heading to while it glides there.
    ///
    /// An arrow pressed mid-glide has to step from the width the shade is about to
    /// reach, not from the last one it settled on: stepping from the old width would
    /// throw away the whole difference and look like a wrong width was selected.
    pub head_width: Option<u32>,
    pub height: u32,
    pub position: f32,
    pub scale_factor: f32,
    pub locked: bool,
    pub shortcuts_enabled: bool,
}

#[cfg_attr(not(target_os = "windows"), allow(dead_code))]
#[derive(Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct InteractionAdjusted {
    pub width: u32,
    pub height: u32,
}

#[cfg_attr(not(target_os = "windows"), allow(dead_code))]
#[derive(Clone, Copy, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PickerHighlight {
    pub left: i32,
    pub top: i32,
    pub width: i32,
    pub height: i32,
}

#[derive(Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct TargetWindow {
    pub handle: isize,
    pub title: String,
    pub process_name: String,
    pub is_default: bool,
    pub selected: bool,
}

/// Whether `vk` fired on the hook less than `window_ms` ago, recording this press
/// when it did not. Keeps a held key from repeating an action.
#[cfg_attr(not(target_os = "windows"), allow(dead_code))]
pub fn hook_fires_too_soon(state: &AppState, vk: u32, window_ms: u64) -> bool {
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|elapsed| elapsed.as_millis() as u64)
        .unwrap_or(0);
    let Ok(mut fires) = state.hook_last_fire.lock() else {
        return false;
    };
    if let Some(entry) = fires.iter_mut().find(|(key, _)| *key == vk) {
        if now.saturating_sub(entry.1) < window_ms {
            return true;
        }
        entry.1 = now;
        return false;
    }
    fires.retain(|(_, at)| now.saturating_sub(*at) < 5_000);
    fires.push((vk, now));
    false
}

pub fn touch_activity(state: &AppState) {
    if let Ok(mut last) = state.last_activity.lock() {
        *last = Some(Instant::now());
    }
}

#[cfg_attr(not(target_os = "windows"), allow(dead_code))]
pub fn selection_idle(state: &AppState) -> bool {
    match state.last_activity.lock() {
        Ok(last) => match *last {
            Some(last) => last.elapsed() >= SELECTION_IDLE_TIMEOUT,
            None => true,
        },
        Err(_) => false,
    }
}

/// Wake the background poller after visibility / picker-mode state changes.
pub fn notify_poller(state: &AppState) {
    let mut parked = state.poller_lock.lock().expect("poller lock poisoned");
    *parked = false;
    state.poller_notify.notify_one();
}

impl AppState {
    pub fn new(default_target: Option<isize>) -> Self {
        Self {
            target: Mutex::new(default_target),
            interaction: Mutex::new(InteractionSettings {
                width: 200,
                displayed_width: 200,
                head_width: None,
                height: 200,
                position: 68.7,
                scale_factor: 1.0,
                locked: false,
                shortcuts_enabled: true,
            }),
            selected_mask: Mutex::new(None),
            last_activity: Mutex::new(None),
            overlay_visible: AtomicBool::new(default_target.is_some()),
            picking_window: AtomicBool::new(false),
            mask_dragging: AtomicBool::new(false),
            poller_notify: Condvar::new(),
            poller_lock: Mutex::new(false),
            shortcuts: Mutex::new(Vec::new()),
            hook_hotkeys: Mutex::new(Vec::new()),
            hook_hotkeys_enabled: AtomicBool::new(true),
            hook_last_fire: Mutex::new(Vec::new()),
            tray_presets: Mutex::new(String::new()),
            auto: Mutex::new(AutoState::default()),
        }
    }
}

/// Read the current target handle, tolerant of a poisoned lock.
pub fn target_handle(state: &AppState) -> Option<isize> {
    state.target.lock().ok().and_then(|target| *target)
}

/// Clear mask selection without touching the UI.
pub fn clear_selected_mask(state: &AppState) {
    if let Ok(mut selected) = state.selected_mask.lock() {
        *selected = None;
    }
}

/// Store the overlay visibility flag and wake the follower thread.
pub fn set_overlay_visible(state: &AppState, visible: bool) {
    state.overlay_visible.store(visible, Ordering::SeqCst);
    notify_poller(state);
}
