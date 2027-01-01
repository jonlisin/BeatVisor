// Windows platform layer: window enumeration, low-level hooks, the follow/overlay
// poller and the physical bounds helper the compatibility check reads.


use crate::state::{InteractionSettings, PickerHighlight, TargetWindow};
use std::{ffi::c_void, thread, time::Duration};
use tauri::{AppHandle, Emitter, Manager, PhysicalPosition, PhysicalSize, WebviewWindow};

type Hwnd = *mut c_void;
type Handle = *mut c_void;
type Bool = i32;
type Dword = u32;
type Lparam = isize;
type MouseHook = *mut c_void;

static PICKER_MOUSE_CLICKED: std::sync::atomic::AtomicBool =
    std::sync::atomic::AtomicBool::new(false);

/// Handle used by the keyboard hook to toggle the toolbar and to forward the
/// hotkeys it owns. Set once at startup, before the hook is installed.
static HOOK_APP: std::sync::OnceLock<AppHandle> = std::sync::OnceLock::new();

#[repr(C)]
#[derive(Clone, Copy)]
struct Rect {
    left: i32,
    top: i32,
    right: i32,
    bottom: i32,
}

#[repr(C)]
#[derive(Clone, Copy)]
struct Point {
    x: i32,
    y: i32,
}

#[repr(C)]
struct Message {
    window: Hwnd,
    message: u32,
    wparam: usize,
    lparam: isize,
    time: Dword,
    point: Point,
    private: Dword,
}

#[link(name = "user32")]
unsafe extern "system" {
    fn EnumWindows(
        callback: Option<unsafe extern "system" fn(Hwnd, Lparam) -> Bool>,
        data: Lparam,
    ) -> Bool;
    fn GetWindowTextW(window: Hwnd, text: *mut u16, max_count: i32) -> i32;
    fn GetWindowThreadProcessId(window: Hwnd, process_id: *mut Dword) -> Dword;
    fn GetForegroundWindow() -> Hwnd;
    fn ShowWindow(window: Hwnd, command: i32) -> Bool;
    fn GetWindowRect(window: Hwnd, rect: *mut Rect) -> Bool;
    fn GetClientRect(window: Hwnd, rect: *mut Rect) -> Bool;
    fn IsWindowVisible(window: Hwnd) -> Bool;
    fn IsIconic(window: Hwnd) -> Bool;
    fn GetCursorPos(point: *mut Point) -> Bool;
    fn ClientToScreen(window: Hwnd, point: *mut Point) -> Bool;
    fn GetAsyncKeyState(key: i32) -> i16;
    fn WindowFromPoint(point: Point) -> Hwnd;
    fn GetAncestor(window: Hwnd, flags: u32) -> Hwnd;
    fn GetSystemMetrics(index: i32) -> i32;
    fn SetWindowsHookExW(
        hook_id: i32,
        callback: Option<unsafe extern "system" fn(i32, usize, isize) -> isize>,
        module: Hwnd,
        thread_id: Dword,
    ) -> MouseHook;
    fn CallNextHookEx(hook: MouseHook, code: i32, wparam: usize, lparam: isize) -> isize;
    fn UnhookWindowsHookEx(hook: MouseHook) -> Bool;
    fn GetMessageW(message: *mut Message, window: Hwnd, min: u32, max: u32) -> Bool;
    fn TranslateMessage(message: *const Message) -> Bool;
    fn DispatchMessageW(message: *const Message) -> Lparam;
}

#[link(name = "dwmapi")]
unsafe extern "system" {
    fn DwmGetWindowAttribute(
        window: Hwnd,
        attribute: Dword,
        value: *mut c_void,
        size: Dword,
    ) -> i32;
}

#[link(name = "kernel32")]
unsafe extern "system" {
    fn OpenProcess(access: Dword, inherit_handle: Bool, process_id: Dword) -> Handle;
    fn QueryFullProcessImageNameW(
        process: Handle,
        flags: Dword,
        path: *mut u16,
        size: *mut Dword,
    ) -> Bool;
    fn CloseHandle(handle: Handle) -> Bool;
    fn GetCurrentProcessId() -> Dword;
    fn GetModuleHandleW(module_name: *const u16) -> Hwnd;
    fn GetLastError() -> Dword;
}

unsafe extern "system" fn picker_mouse_hook(code: i32, message: usize, data: isize) -> isize {
    if code >= 0 && message == 0x0201 {
        PICKER_MOUSE_CLICKED.store(true, std::sync::atomic::Ordering::SeqCst);
    }
    unsafe { CallNextHookEx(std::ptr::null_mut(), code, message, data) }
}

fn run_picker_mouse_hook() {
    let module = unsafe { GetModuleHandleW(std::ptr::null()) };
    let hook = unsafe { SetWindowsHookExW(14, Some(picker_mouse_hook), module, 0) };
    if hook.is_null() {
        eprintln!("Failed to install window picker mouse hook: {}", unsafe {
            GetLastError()
        });
        return;
    }

    loop {
        let mut message: Message = unsafe { std::mem::zeroed() };
        let result = unsafe { GetMessageW(&mut message, std::ptr::null_mut(), 0, 0) };
        if result <= 0 {
            if result < 0 {
                eprintln!("Window picker mouse hook message loop failed: {}", unsafe {
                    GetLastError()
                });
            }
            break;
        }
        unsafe {
            TranslateMessage(&message);
            DispatchMessageW(&message);
        }
    }
    unsafe {
        UnhookWindowsHookEx(hook);
    }
}

#[repr(C)]
struct KeyboardHookData {
    vk_code: u32,
    scan_code: u32,
    flags: u32,
    time: u32,
    extra_info: usize,
}

static KEYBOARD_STATE: std::sync::OnceLock<std::sync::Arc<crate::state::AppState>> =
    std::sync::OnceLock::new();
static HOOK_ADJUSTED: std::sync::atomic::AtomicBool =
    std::sync::atomic::AtomicBool::new(false);

/// Whether the window the user is typing into belongs to this app. The app's own
/// Esc handling (dialogs, popovers) must win over the global shrink.
fn own_window_focused() -> bool {
    let foreground = unsafe { GetForegroundWindow() };
    if foreground.is_null() {
        return false;
    }
    let mut process_id = 0;
    unsafe {
        GetWindowThreadProcessId(foreground, &mut process_id);
    }
    process_id == unsafe { GetCurrentProcessId() }
}

/// Whether the modifier state matches the recorded mask (1 Ctrl, 2 Alt, 4 Shift).
fn modifiers_match(mask: u8) -> bool {
    let down = |key: i32| unsafe { GetAsyncKeyState(key) } < 0;
    down(0x11) == (mask & 1 != 0) && down(0x12) == (mask & 2 != 0) && down(0x10) == (mask & 4 != 0)
}

/// The action bound to `vk` on the hook, if the modifiers line up.
fn hook_action_for(state: &crate::state::AppState, vk: u32) -> Option<String> {
    if !state
        .hook_hotkeys_enabled
        .load(std::sync::atomic::Ordering::SeqCst)
    {
        return None;
    }
    let list = state.hook_hotkeys.lock().ok()?;
    list.iter()
        .find(|(key, mask, _)| *key == vk && modifiers_match(*mask))
        .map(|(_, _, action)| action.clone())
}

unsafe extern "system" fn keyboard_hook(code: i32, message: usize, data: isize) -> isize {
    let state = match KEYBOARD_STATE.get() {
        Some(state) => state,
        None => return unsafe { CallNextHookEx(std::ptr::null_mut(), code, message, data) },
    };
    let is_key_down = matches!(message, 0x0100 | 0x0104);
    let vk = unsafe { (*(data as *const KeyboardHookData)).vk_code };
    // F12 and Esc are matched here instead of `RegisterHotKey`: F12 cannot be
    // registered at all, and an OS-level Esc would never reach the game. Both are
    // skipped while one of our own windows has the keyboard, so the app's own
    // handlers stay in charge.
    if code >= 0 && is_key_down && !own_window_focused() {
        if let Some(action) = hook_action_for(state.as_ref(), vk) {
            let consumes = action == crate::shortcuts::ACTION_TOGGLE_MINI_TOOLBAR;
            // A held key repeats the key-down message; one press fires once.
            let repeated = crate::state::hook_fires_too_soon(state.as_ref(), vk, 250);
            if let (false, Some(app)) = (repeated, HOOK_APP.get()) {
                if consumes {
                    let app = app.clone();
                    let _ = app.clone().run_on_main_thread(move || {
                        if let Err(error) = crate::commands::toggle_mini_toolbar_impl(&app, false) {
                            eprintln!("Failed to toggle mini toolbar from F12: {error}");
                        }
                    });
                } else if let Err(error) = app.emit("shortcut-action", action.as_str()) {
                    eprintln!("Failed to emit shortcut action: {error}");
                }
            }
            if consumes {
                // F12 is a debug key most games do not use; swallowing it keeps the
                // toolbar toggle from also reaching them.
                return 1;
            }
        }
    }
    let is_arrow = matches!(vk, 0x25..=0x28);
    let should_consume = code >= 0 && is_key_down && is_arrow && {
        let selected = state.selected_mask.lock().ok();
        let interaction = state.interaction.lock().ok();
        state.overlay_visible.load(std::sync::atomic::Ordering::SeqCst)
            && matches!((selected.as_ref(), interaction.as_ref()), (Some(s), Some(i)) if s.is_some() && i.shortcuts_enabled && !i.locked)
    };
    if should_consume {
        if let Ok(mut interaction) = state.interaction.lock() {
            // The first arrow after the reader moved the shade has to step from the
            // width that is really on screen, otherwise 194 px would jump to 21 and
            // look like the key did nothing. While the shade is still gliding, the
            // width it is heading to is the honest starting point.
            let old_width = interaction.head_width.unwrap_or(interaction.displayed_width);
            // All four arrows widen or narrow the shades: up and right longer, down
            // and left shorter. Height is set on the Appearance page only.
            match vk {
                0x26 | 0x27 => interaction.displayed_width = old_width.saturating_add(1).min(500),
                0x25 | 0x28 => interaction.displayed_width = old_width.saturating_sub(1).max(20),
                _ => {}
            }
            if old_width != interaction.displayed_width {
                interaction.width = interaction.displayed_width;
                interaction.head_width = None;
                crate::state::touch_activity(state.as_ref());
                HOOK_ADJUSTED.store(true, std::sync::atomic::Ordering::SeqCst);
            }
        }
        // Swallow the arrow key so it never reaches the focused background app.
        return 1;
    }
    unsafe { CallNextHookEx(std::ptr::null_mut(), code, message, data) }
}

fn run_keyboard_hook(state: std::sync::Arc<crate::state::AppState>) {
    let _ = KEYBOARD_STATE.set(state);
    let module = unsafe { GetModuleHandleW(std::ptr::null()) };
    let hook = unsafe { SetWindowsHookExW(13, Some(keyboard_hook), module, 0) };
    if hook.is_null() {
        eprintln!("Failed to install keyboard hook: {}", unsafe { GetLastError() });
        return;
    }
    loop {
        let mut message: Message = unsafe { std::mem::zeroed() };
        let result = unsafe { GetMessageW(&mut message, std::ptr::null_mut(), 0, 0) };
        if result <= 0 {
            if result < 0 {
                eprintln!("Keyboard hook message loop failed: {}", unsafe {
                    GetLastError()
                });
            }
            break;
        }
        unsafe {
            TranslateMessage(&message);
            DispatchMessageW(&message);
        }
    }
    unsafe {
        UnhookWindowsHookEx(hook);
    }
}

fn process_name(process_id: Dword) -> String {
    let process = unsafe { OpenProcess(0x1000, 0, process_id) };
    if process.is_null() {
        return String::new();
    }
    let mut path = vec![0u16; 32_768];
    let mut size = path.len() as Dword;
    let success =
        unsafe { QueryFullProcessImageNameW(process, 0, path.as_mut_ptr(), &mut size) != 0 };
    unsafe {
        CloseHandle(process);
    }
    if !success {
        return String::new();
    }
    String::from_utf16_lossy(&path[..size as usize])
        .rsplit(['\\', '/'])
        .next()
        .unwrap_or_default()
        .to_string()
}

unsafe extern "system" fn collect_window(window: Hwnd, data: Lparam) -> Bool {
    if unsafe { IsWindowVisible(window) } == 0 {
        return 1;
    }
    let mut title = vec![0u16; 1024];
    let title_len = unsafe { GetWindowTextW(window, title.as_mut_ptr(), title.len() as i32) };
    let mut process_id = 0;
    unsafe {
        GetWindowThreadProcessId(window, &mut process_id);
    }
    if process_id == unsafe { GetCurrentProcessId() } {
        return 1;
    }
    let windows = unsafe { &mut *(data as *mut Vec<TargetWindow>) };
    windows.push(TargetWindow {
        handle: window as isize,
        title: String::from_utf16_lossy(&title[..title_len.max(0) as usize]),
        process_name: process_name(process_id),
        is_default: false,
        selected: false,
    });
    1
}

pub fn list_windows() -> Vec<TargetWindow> {
    let mut windows = enumerate_windows();
    windows.sort_by_key(|window| {
        if window.process_name.eq_ignore_ascii_case("audition.exe") {
            0
        } else if window.process_name.eq_ignore_ascii_case("BeatWorld.exe") {
            1
        } else {
            2
        }
    });
    windows
}

fn enumerate_windows() -> Vec<TargetWindow> {
    let mut windows: Vec<TargetWindow> = Vec::new();
    unsafe {
        EnumWindows(Some(collect_window), &mut windows as *mut _ as Lparam);
    }
    windows
}

fn rect(handle: isize) -> Option<Rect> {
    let window = handle as Hwnd;
    if unsafe { IsWindowVisible(window) } == 0 || unsafe { IsIconic(window) } != 0 {
        return None;
    }
    let mut rect = Rect {
        left: 0,
        top: 0,
        right: 0,
        bottom: 0,
    };
    let extended_bounds = unsafe {
        DwmGetWindowAttribute(
            window,
            9,
            &mut rect as *mut Rect as *mut c_void,
            std::mem::size_of::<Rect>() as Dword,
        ) == 0
    };
    if !extended_bounds && unsafe { GetWindowRect(window, &mut rect) } == 0 {
        return None;
    }
    if rect.right <= rect.left || rect.bottom <= rect.top {
        return None;
    }
    Some(rect)
}

pub fn track_window(app: AppHandle, target: std::sync::Arc<crate::state::AppState>) {
    let _ = HOOK_APP.set(app.clone());
    thread::spawn(run_picker_mouse_hook);
    let keyboard_target = target.clone();
    thread::spawn(move || run_keyboard_hook(keyboard_target));

    thread::spawn(move || {
        let mut last_bounds = None;
        let mut last_left_down = false;
        let mut last_picker_mode = false;
        let mut picker_input_armed = false;
        let mut last_picker_screen = None;
        let mut last_picker_highlight = None;
        let mut cursor_events_ignored = true;
        loop {
            // Park on a condvar while neither the overlay nor the picker is
            // active. The state commands wake us through `poller_notify`, so
            // an idle app does not wake on any timer at all.
            let active = target.overlay_visible.load(std::sync::atomic::Ordering::SeqCst)
                || target.picking_window.load(std::sync::atomic::Ordering::SeqCst);
            if !active {
                let mut parked = target
                    .poller_lock
                    .lock()
                    .expect("poller lock poisoned");
                // Re-check under the lock to avoid a missed notify between
                // the atomic read and parking.
                while !target.overlay_visible.load(std::sync::atomic::Ordering::SeqCst)
                    && !target.picking_window.load(std::sync::atomic::Ordering::SeqCst)
                {
                    parked = target
                        .poller_notify
                        .wait(parked)
                        .expect("poller condvar wait failed");
                }
                continue;
            }
            let left_state = unsafe { GetAsyncKeyState(0x01) };
            let left_down = left_state < 0;
            let left_clicked = (left_down && !last_left_down) || (left_state & 1 != 0);
            let picker_requested = target
                .picking_window
                .load(std::sync::atomic::Ordering::SeqCst);
            let picker_mouse_clicked =
                PICKER_MOUSE_CLICKED.swap(false, std::sync::atomic::Ordering::SeqCst);
            if picker_requested && !last_picker_mode {
                picker_input_armed = false;
            }
            if (left_clicked || picker_mouse_clicked) && picker_requested && picker_input_armed
            {
                if target
                    .picking_window
                    .swap(false, std::sync::atomic::Ordering::SeqCst)
                {
                    picker_input_armed = false;
                    last_picker_mode = false;
                    last_picker_screen = None;
                    last_picker_highlight = None;
                    if let Err(error) =
                        app.emit("window-picker-highlight", Option::<PickerHighlight>::None)
                    {
                        eprintln!("Failed to clear window picker highlight: {error}");
                    }
                    if let Err(error) = app.emit("window-picker-mode", false) {
                        eprintln!("Failed to stop window picker mode: {error}");
                    }
                    *target
                        .selected_mask
                        .lock()
                        .expect("selected mask lock poisoned") = None;
                    if let Some(handle) = window_at_cursor() {
                        if enumerate_windows()
                            .iter()
                            .any(|window| window.handle == handle)
                        {
                            if let Err(error) = app.emit("target-window-picked", handle) {
                                eprintln!("Failed to emit picked window: {error}");
                            }
                        }
                    }
                    crate::state::notify_poller(&target);
                }
            } else if left_clicked
                && !picker_requested
                && cursor_over_app_chrome(&app)
                && target
                    .overlay_visible
                    .load(std::sync::atomic::Ordering::SeqCst)
            {
                // A click inside the app's own windows (settings, mini toolbar,
                // preset editor) says nothing about the shades. Re-deriving the
                // selection from a cursor that sits over the settings window used
                // to drop it, which made the arrow-key nudge look dead whenever
                // the main window was open. Keep the selection alive instead.
                if target
                    .selected_mask
                    .lock()
                    .expect("selected mask lock poisoned")
                    .is_some()
                {
                    crate::state::touch_activity(target.as_ref());
                }
            } else if left_clicked
                && !picker_requested
                && target
                    .overlay_visible
                    .load(std::sync::atomic::Ordering::SeqCst)
            {
                let selected = *target.target.lock().expect("target lock poisoned");
                let interaction = *target
                    .interaction
                    .lock()
                    .expect("interaction lock poisoned");
                if interaction.locked {
                    *target
                        .selected_mask
                        .lock()
                        .expect("selected mask lock poisoned") = None;
                    if let Err(error) = app.emit("mask-selected", Option::<String>::None) {
                        eprintln!("Failed to clear selected mask: {error}");
                    }
                } else if let (Some(handle), Some(point)) = (selected, cursor_position()) {
                    let side = rect(handle).and_then(|bounds| {
                        mask_side(&bounds, point, interaction).map(str::to_string)
                    });
                    *target
                        .selected_mask
                        .lock()
                        .expect("selected mask lock poisoned") = side.clone();
                    if side.is_some() {
                        crate::state::touch_activity(target.as_ref());
                    }
                    if let Err(error) = app.emit("mask-selected", side) {
                        eprintln!("Failed to emit selected mask: {error}");
                    }
                } else {
                    *target
                        .selected_mask
                        .lock()
                        .expect("selected mask lock poisoned") = None;
                }
            }
            last_left_down = left_down;
            let picking_window = target
                .picking_window
                .load(std::sync::atomic::Ordering::SeqCst);
            if picking_window {
                if !last_picker_mode {
                    last_picker_mode = true;
                    last_bounds = None;
                    last_picker_screen = None;
                    if let Err(error) = app.emit("window-picker-mode", true) {
                        eprintln!("Failed to start window picker mode: {error}");
                    }
                }
                if !left_down {
                    picker_input_armed = true;
                }
                if let Some(bounds) = virtual_screen_rect() {
                    if let Some(overlay) = app.get_webview_window("overlay") {
                        let current = (bounds.left, bounds.top, bounds.right, bounds.bottom);
                        if last_picker_screen != Some(current) {
                            if let Err(error) = place_overlay(&overlay, &bounds) {
                                eprintln!("Failed to position window picker overlay: {error}");
                            } else {
                                last_picker_screen = Some(current);
                            }
                        }
                        match overlay.is_visible() {
                            Ok(false) => {
                                if let Err(error) = overlay.show() {
                                    eprintln!("Failed to show window picker overlay: {error}");
                                }
                            }
                            Err(error) => {
                                eprintln!("Failed to query window picker overlay: {error}");
                            }
                            Ok(true) => {}
                        }
                    }
                }
                let highlight = picker_highlight();
                if highlight != last_picker_highlight {
                    if let Err(error) = app.emit("window-picker-highlight", highlight) {
                        eprintln!("Failed to update window picker highlight: {error}");
                    }
                    last_picker_highlight = highlight;
                }
            } else if last_picker_mode {
                picker_input_armed = false;
                last_picker_mode = false;
                last_picker_screen = None;
                last_picker_highlight = None;
                if let Err(error) = app.emit("window-picker-mode", false) {
                    eprintln!("Failed to stop window picker mode: {error}");
                }
            } else {
                picker_input_armed = false;
            }
            let selected_mask = target
                .selected_mask
                .lock()
                .expect("selected mask lock poisoned")
                .clone();
            if selected_mask.is_some() && crate::state::selection_idle(target.as_ref()) {
                *target
                    .selected_mask
                    .lock()
                    .expect("selected mask lock poisoned") = None;
                if let Err(error) = app.emit("mask-selected", Option::<String>::None) {
                    eprintln!("Failed to auto-deselect mask: {error}");
                }
            }
            let selected = *target.target.lock().expect("target lock poisoned");
            let overlay_visible = target
                .overlay_visible
                .load(std::sync::atomic::Ordering::SeqCst);
            let interaction = *target
                .interaction
                .lock()
                .expect("interaction lock poisoned");
            if HOOK_ADJUSTED.swap(false, std::sync::atomic::Ordering::SeqCst) {
                if let Err(error) = app.emit(
                    "interaction-adjusted",
                    crate::state::InteractionAdjusted {
                        width: interaction.width,
                        height: interaction.height,
                    },
                ) {
                    eprintln!("Failed to emit adjusted dimensions: {error}");
                }
            }
            let mask_dragging = target
                .mask_dragging
                .load(std::sync::atomic::Ordering::SeqCst);
            let pointer_over_mask = !picking_window
                && overlay_visible
                && !interaction.locked
                && selected
                    .and_then(|handle| rect(handle))
                    .and_then(|bounds| {
                        cursor_position()
                            .and_then(|point| mask_side(&bounds, point, interaction))
                    })
                    .is_some();
            let allow_cursor_events = !picking_window
                && overlay_visible
                && !interaction.locked
                && (mask_dragging
                    || (left_down && selected_mask.is_some())
                    || pointer_over_mask);
            let overlay = app.get_webview_window("overlay");
            if let Some(overlay) = overlay {
                let ignore_cursor_events = !allow_cursor_events;
                if cursor_events_ignored != ignore_cursor_events {
                    if let Err(error) = overlay.set_ignore_cursor_events(ignore_cursor_events) {
                        eprintln!("Failed to update overlay mouse pass-through: {error}");
                    }
                    cursor_events_ignored = ignore_cursor_events;
                }
                if !picking_window && overlay_visible {
                    if let Some(handle) = selected {
                        if let Some(bounds) = rect(handle) {
                            let current =
                                (handle, bounds.left, bounds.top, bounds.right, bounds.bottom);
                            if last_bounds != Some(current) {
                                match place_overlay(&overlay, &bounds) {
                                    Ok(()) => last_bounds = Some(current),
                                    Err(error) => {
                                        eprintln!("Failed to position overlay: {error}")
                                    }
                                }
                            }
                            match overlay.is_visible() {
                                Ok(false) => {
                                    if let Err(error) = overlay.show() {
                                        eprintln!("Failed to show overlay: {error}");
                                    }
                                }
                                Err(error) => {
                                    eprintln!("Failed to query overlay visibility: {error}")
                                }
                                Ok(true) => {}
                            }
                        } else {
                            last_bounds = None;
                            if let Err(error) = overlay.hide() {
                                eprintln!("Failed to hide overlay: {error}");
                            }
                        }
                    } else {
                        last_bounds = None;
                        if let Err(error) = overlay.hide() {
                            eprintln!("Failed to hide overlay: {error}");
                        }
                    }
                } else {
                    if !picking_window {
                        last_bounds = None;
                        if let Ok(true) = overlay.is_visible() {
                            if let Err(error) = overlay.hide() {
                                eprintln!("Failed to hide window picker overlay: {error}");
                            }
                        }
                    }
                }
            }
            thread::sleep(Duration::from_millis(10));
        }
    });
}


fn cursor_position() -> Option<Point> {
    let mut point = Point { x: 0, y: 0 };
    (unsafe { GetCursorPos(&mut point) } != 0).then_some(point)
}

/// Whether the cursor sits over one of the app's own windows.
///
/// The overlay is excluded on purpose: it is the click surface for the shades and
/// always covers the followed window, so a shade click must keep flowing through
/// the normal selection path. Window rectangles and the cursor are both physical
/// pixels, so a DPI-scaled display compares correctly.
fn cursor_over_app_chrome(app: &AppHandle) -> bool {
    let Some(point) = cursor_position() else {
        return false;
    };
    for label in ["main", "mini-toolbar", "preset-editor"] {
        let Some(window) = app.get_webview_window(label) else {
            continue;
        };
        if !window.is_visible().unwrap_or(false) {
            continue;
        }
        let (Ok(position), Ok(size)) = (window.outer_position(), window.outer_size()) else {
            continue;
        };
        let right = position.x + size.width as i32;
        let bottom = position.y + size.height as i32;
        if point.x >= position.x && point.x < right && point.y >= position.y && point.y < bottom {
            return true;
        }
    }
    false
}

fn window_at_cursor() -> Option<isize> {
    let point = cursor_position()?;
    let window = unsafe { WindowFromPoint(point) };
    if !window.is_null() {
        let root = unsafe { GetAncestor(window, 2) };
        if !root.is_null() {
            let mut process_id = 0;
            unsafe {
                GetWindowThreadProcessId(root, &mut process_id);
            }
            if process_id != unsafe { GetCurrentProcessId() } && rect(root as isize).is_some() {
                return Some(root as isize);
            }
        }
    }
    enumerate_windows().into_iter().find_map(|window| {
        let bounds = rect(window.handle)?;
        (point.x >= bounds.left
            && point.x < bounds.right
            && point.y >= bounds.top
            && point.y < bounds.bottom)
            .then_some(window.handle)
    })
}

fn virtual_screen_rect() -> Option<Rect> {
    let left = unsafe { GetSystemMetrics(76) };
    let top = unsafe { GetSystemMetrics(77) };
    let width = unsafe { GetSystemMetrics(78) };
    let height = unsafe { GetSystemMetrics(79) };
    (width > 0 && height > 0).then_some(Rect {
        left,
        top,
        right: left + width,
        bottom: top + height,
    })
}

fn picker_highlight() -> Option<PickerHighlight> {
    let screen = virtual_screen_rect()?;
    let handle = window_at_cursor()?;
    let bounds = rect(handle)?;
    Some(PickerHighlight {
        left: bounds.left - screen.left,
        top: bounds.top - screen.top,
        width: bounds.right - bounds.left,
        height: bounds.bottom - bounds.top,
    })
}

fn mask_side(
    bounds: &Rect,
    point: Point,
    settings: InteractionSettings,
) -> Option<&'static str> {
    let vertical_center =
        bounds.top + ((bounds.bottom - bounds.top) as f32 * settings.position / 100.0) as i32;
    // Native cursor coordinates are physical pixels; mask dimensions are CSS pixels.
    let half_height = (settings.height as f32 * settings.scale_factor / 2.0) as i32;
    if point.y < vertical_center - half_height || point.y > vertical_center + half_height {
        return None;
    }
    let midpoint = bounds.left + (bounds.right - bounds.left) / 2;
    // The hit area follows the width on screen, which is the reader's value while it
    // holds the shade: gating clicks by the player's own width made the wide shade
    // unclickable and left only its first 20 px reachable.
    let width = (settings.displayed_width as f32 * settings.scale_factor) as i32;
    if point.x >= bounds.left && point.x < midpoint && point.x < bounds.left + width {
        Some("left")
    } else if point.x >= midpoint && point.x <= bounds.right && point.x > bounds.right - width {
        Some("right")
    } else {
        None
    }
}

fn place_overlay(overlay: &WebviewWindow, bounds: &Rect) -> Result<(), String> {
    let width = (bounds.right - bounds.left) as u32;
    let height = (bounds.bottom - bounds.top) as u32;
    overlay
        .set_position(PhysicalPosition::new(bounds.left, bounds.top))
        .map_err(|error| error.to_string())?;
    overlay
        .set_size(PhysicalSize::new(width, height))
        .map_err(|error| error.to_string())
}

pub fn default_target() -> Option<isize> {
    let windows = list_windows();
    ["audition.exe", "BeatWorld.exe"]
        .iter()
        .find_map(|preferred| {
            windows
                .iter()
                .find(|window| window.process_name.eq_ignore_ascii_case(preferred))
                .map(|window| window.handle)
        })
}

/// Physical screen bounds of a window, used by the compatibility self-check.
pub fn window_bounds(handle: isize) -> Option<(i32, i32, i32, i32)> {
    rect(handle).map(|bounds| (bounds.left, bounds.top, bounds.right, bounds.bottom))
}

/// Screen position of the window's client area, so a framed strip can be stored
/// relative to the game picture instead of the desktop and keep following the
/// window when it is moved.
pub fn client_origin(handle: isize) -> Option<(i32, i32)> {
    let window = handle as Hwnd;
    if handle == 0 || unsafe { IsWindowVisible(window) } == 0 || unsafe { IsIconic(window) } != 0 {
        return None;
    }
    let mut point = Point { x: 0, y: 0 };
    let ok = unsafe { ClientToScreen(window, &mut point) };
    (ok != 0).then_some((point.x, point.y))
}

/// Size of the window's client area, so a framed strip can be checked against
/// the game picture before the reader grabs pixels outside it.
pub fn client_size(handle: isize) -> Option<(i32, i32)> {
    let window = handle as Hwnd;
    if handle == 0 || unsafe { IsWindowVisible(window) } == 0 || unsafe { IsIconic(window) } != 0 {
        return None;
    }
    let mut bounds = Rect {
        left: 0,
        top: 0,
        right: 0,
        bottom: 0,
    };
    let ok = unsafe { GetClientRect(window, &mut bounds) };
    (ok != 0).then_some((bounds.right - bounds.left, bounds.bottom - bounds.top))
}

/// Which window the screen actually shows at this physical point, resolved to
/// its top-level window. Used to refuse a screenshot that would read another
/// application's pixels.
pub fn point_window(x: i32, y: i32) -> Option<isize> {
    let window = unsafe { WindowFromPoint(Point { x, y }) };
    if window.is_null() {
        return None;
    }
    let root = unsafe { GetAncestor(window, 2) };
    (!root.is_null()).then_some(root as isize)
}

/// Hide or show one of our own windows, so the panels we render never land in
/// the screenshot the tempo locator reads.
pub fn set_window_visible(handle: isize, visible: bool) {
    if handle == 0 {
        return;
    }
    let command = if visible { 5 } else { 0 };
    unsafe { ShowWindow(handle as Hwnd, command) };
}

unsafe extern "system" fn collect_own(window: Hwnd, data: Lparam) -> Bool {
    if unsafe { IsWindowVisible(window) } == 0 {
        return 1;
    }
    let mut process_id = 0;
    unsafe {
        GetWindowThreadProcessId(window, &mut process_id);
    }
    if process_id != unsafe { GetCurrentProcessId() } {
        return 1;
    }
    let mut title = vec![0u16; 256];
    let length = unsafe { GetWindowTextW(window, title.as_mut_ptr(), title.len() as i32) };
    if length > 0 {
        let handles = unsafe { &mut *(data as *mut Vec<isize>) };
        handles.push(window as isize);
    }
    1
}

/// Handles of this application's own visible top-level windows: the console, the
/// toolbars, the shade itself and any open editor.
pub fn own_windows() -> Vec<isize> {
    let mut handles: Vec<isize> = Vec::new();
    unsafe { EnumWindows(Some(collect_own), &mut handles as *mut _ as Lparam) };
    handles
}
