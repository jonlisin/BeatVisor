// Tray icon and its right-click menu. The menu is a thin trigger surface: every
// entry forwards to the main window, which stays the single owner of the
// settings document, so the tray can never drift from the UI.

use crate::state::AppState;
use crate::store;
use std::sync::Arc;
use std::sync::atomic::{AtomicU8, Ordering};
use tauri::menu::{IsMenuItem, Menu, MenuItem, PredefinedMenuItem, Submenu};
use tauri::tray::{MouseButton, MouseButtonState, TrayIconBuilder, TrayIconEvent};
use tauri::{AppHandle, Emitter, Manager, Wry};

pub const TRAY_ID: &str = "main-tray";
/// Event emitted when a tray entry maps to a main-window action.
pub const TRAY_ACTION_EVENT: &str = "tray-action";
/// Event emitted with the preset index when a tray preset is clicked.
pub const TRAY_PRESET_EVENT: &str = "tray-preset";

const MAX_TRAY_PRESETS: usize = 12;

/// Interface language for the menu labels: 0 Simplified Chinese, 1 Traditional, 2 English.
static LANG: AtomicU8 = AtomicU8::new(0);

/// Records the language the main window is using; the menu is rebuilt on the next sync.
pub fn set_language(code: &str) {
    let value = match code {
        "zh-TW" => 1,
        "en" => 2,
        _ => 0,
    };
    LANG.store(value, Ordering::Relaxed);
}

fn lang() -> u8 {
    LANG.load(Ordering::Relaxed)
}

/// Label for the "more presets than the menu shows" hint.
fn overflow_label(extra: usize) -> String {
    match lang() {
        1 => format!("另有 {extra} 個預設，請使用懸浮條（F12）檢視"),
        2 => format!("{extra} more presets — open the mini toolbar (F12)"),
        _ => format!("另有 {extra} 个预设，请使用悬浮条（F12）查看"),
    }
}

/// Menu labels in the three supported languages, picked by index.
fn tr(key: &str) -> &'static str {
    let table = match key {
        "toggle-overlay" => ["显示 / 隐藏挡板", "顯示 / 隱藏擋板", "Show / hide the shade"],
        "toggle-toolbar" => ["显示 / 隐藏悬浮条", "顯示 / 隱藏懸浮條", "Show / hide the mini toolbar"],
        "toggle-lock" => ["锁定 / 解锁挡板位置", "鎖定 / 解鎖擋板位置", "Lock / unlock the shade position"],
        "presets" => ["宽度预设", "寬度預設", "Width presets"],
        "preset-empty" => ["（暂无宽度预设）", "（尚無寬度預設）", "(No width presets yet)"],
        "export" => ["导出配置…", "匯出設定…", "Export settings…"],
        "import" => ["导入配置…", "匯入設定…", "Import settings…"],
        "open-main" => ["打开主窗口", "開啟主視窗", "Open the main window"],
        "quit" => ["退出 BeatVisor", "結束 BeatVisor", "Quit BeatVisor"],
        _ => ["", "", ""],
    };
    table[lang() as usize]
}

pub fn setup(app: &AppHandle) -> Result<(), String> {
    if let Some(language) = store::read_value(app)
        .ok()
        .flatten()
        .and_then(|value| {
            value
                .get("languageResolved")
                .or_else(|| value.get("language"))
                .and_then(|item| item.as_str())
                .map(str::to_owned)
        })
    {
        set_language(&language);
    }
    let presets = store::preset_summary(app);
    let menu = build_menu(app, &presets).map_err(|error| error.to_string())?;

    let mut builder = TrayIconBuilder::with_id(TRAY_ID)
        .tooltip("BeatVisor · 激舞挡板")
        .menu(&menu)
        .show_menu_on_left_click(false)
        .on_menu_event(|app, event| handle_menu_event(app, &event.id().0))
        .on_tray_icon_event(|tray, event| {
            if let TrayIconEvent::Click {
                button: MouseButton::Left,
                button_state: MouseButtonState::Up,
                ..
            } = event
            {
                show_main_window(tray.app_handle());
            }
        });

    if let Some(icon) = app.default_window_icon().cloned() {
        builder = builder.icon(icon);
    }
    builder.build(app).map_err(|error| error.to_string())?;

    if let Some(state) = app.try_state::<Arc<AppState>>() {
        if let Ok(mut signature) = state.tray_presets.lock() {
            *signature = signature_of(&presets);
        }
    }
    Ok(())
}

/// Rebuild the preset submenu after the settings were saved, but only when the
/// preset list actually changed.
pub fn sync_presets(app: &AppHandle) {
    let Some(state) = app.try_state::<Arc<AppState>>() else {
        return;
    };
    let presets = store::preset_summary(app);
    // The language is part of the signature: switching it rebuilds the labels.
    let signature = format!("{}#{}", lang(), signature_of(&presets));
    {
        let Ok(mut cached) = state.tray_presets.lock() else {
            return;
        };
        if *cached == signature {
            return;
        }
        *cached = signature;
    }
    let Some(tray) = app.tray_by_id(TRAY_ID) else {
        return;
    };
    match build_menu(app, &presets) {
        Ok(menu) => {
            if let Err(error) = tray.set_menu(Some(menu)) {
                eprintln!("Failed to refresh the tray preset menu: {error}");
            }
        }
        Err(error) => eprintln!("Failed to rebuild the tray menu: {error}"),
    }
}

fn signature_of(presets: &[(String, u32)]) -> String {
    presets
        .iter()
        .map(|(name, width)| format!("{name}:{width}"))
        .collect::<Vec<_>>()
        .join("|")
}

fn build_menu(app: &AppHandle, presets: &[(String, u32)]) -> tauri::Result<Menu<Wry>> {
    let toggle_overlay = MenuItem::with_id(
        app,
        "toggle-overlay",
        tr("toggle-overlay"),
        true,
        None::<&str>,
    )?;
    let toggle_toolbar = MenuItem::with_id(
        app,
        "toggle-mini-toolbar",
        tr("toggle-toolbar"),
        true,
        None::<&str>,
    )?;
    let toggle_lock = MenuItem::with_id(
        app,
        "toggle-lock",
        tr("toggle-lock"),
        true,
        None::<&str>,
    )?;

    let mut preset_items: Vec<MenuItem<Wry>> = Vec::new();
    if presets.is_empty() {
        preset_items.push(MenuItem::with_id(
            app,
            "preset-empty",
            tr("preset-empty"),
            false,
            None::<&str>,
        )?);
    } else {
        for (index, (name, width)) in presets.iter().take(MAX_TRAY_PRESETS).enumerate() {
            preset_items.push(MenuItem::with_id(
                app,
                format!("preset-{index}"),
                format!("{name} · {width} px"),
                true,
                None::<&str>,
            )?);
        }
        if presets.len() > MAX_TRAY_PRESETS {
            preset_items.push(MenuItem::with_id(
                app,
                "preset-overflow",
                overflow_label(presets.len() - MAX_TRAY_PRESETS),
                false,
                None::<&str>,
            )?);
        }
    }
    let preset_refs: Vec<&dyn IsMenuItem<Wry>> = preset_items
        .iter()
        .map(|item| item as &dyn IsMenuItem<Wry>)
        .collect();
    let presets_menu = Submenu::with_items(app, tr("presets"), true, &preset_refs)?;

    let export = MenuItem::with_id(app, "export-settings", tr("export"), true, None::<&str>)?;
    let import = MenuItem::with_id(app, "import-settings", tr("import"), true, None::<&str>)?;
    let open_main = MenuItem::with_id(app, "open-main", tr("open-main"), true, None::<&str>)?;
    let quit = MenuItem::with_id(app, "quit", tr("quit"), true, None::<&str>)?;

    let separator_top = PredefinedMenuItem::separator(app)?;
    let separator_bottom = PredefinedMenuItem::separator(app)?;
    let separator_quit = PredefinedMenuItem::separator(app)?;

    Menu::with_items(
        app,
        &[
            &toggle_overlay,
            &toggle_toolbar,
            &toggle_lock,
            &presets_menu,
            &separator_top,
            &export,
            &import,
            &separator_bottom,
            &open_main,
            &separator_quit,
            &quit,
        ],
    )
}

fn handle_menu_event(app: &AppHandle, id: &str) {
    match id {
        "open-main" => show_main_window(app),
        "quit" => app.exit(0),
        "toggle-overlay" | "toggle-mini-toolbar" | "toggle-lock" | "export-settings"
        | "import-settings" => {
            if let Err(error) = app.emit(TRAY_ACTION_EVENT, id) {
                eprintln!("Failed to forward tray action {id}: {error}");
            }
        }
        other => {
            if let Some(index) = other
                .strip_prefix("preset-")
                .and_then(|index| index.parse::<usize>().ok())
            {
                if let Err(error) = app.emit(TRAY_PRESET_EVENT, index) {
                    eprintln!("Failed to forward tray preset {index}: {error}");
                }
            }
        }
    }
}

pub fn show_main_window(app: &AppHandle) {
    if let Some(window) = app.get_webview_window("main") {
        let _ = window.show();
        let _ = window.unminimize();
        let _ = window.set_focus();
    }
}
