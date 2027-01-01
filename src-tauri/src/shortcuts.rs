// User-rebindable global shortcuts.
//
// The arrow-key mask tweaks run on a low-level keyboard hook and the "-" lock
// toggle only applies while the main window is focused, so neither is managed
// here. Five actions are system-wide, but only three of them go through
// `RegisterHotKey`: F12 is reserved by Windows for debuggers, and Esc would be
// swallowed from the game if the OS claimed it, so both are matched on the
// keyboard hook instead (see `hook_bindings`).

use crate::state::AppState;
use std::collections::HashMap;
use std::str::FromStr;
use std::sync::Arc;
use std::time::Duration;
use tauri::{AppHandle, Manager};
use tauri_plugin_global_shortcut::{GlobalShortcutExt, Shortcut};

pub const ACTION_TOGGLE_OVERLAY: &str = "toggle-overlay";
pub const ACTION_MINIMIZE_WIDTH: &str = "minimize-width";
pub const ACTION_ADD_PRESET: &str = "add-preset";
pub const ACTION_TOGGLE_MINI_TOOLBAR: &str = "toggle-mini-toolbar";
pub const ACTION_TOGGLE_AUTO_SHADE: &str = "toggle-auto-shade";
pub const ACTION_TOGGLE_RULER: &str = "toggle-ruler";

/// System-wide actions in registration order.
pub const GLOBAL_ACTIONS: [&str; 6] = [
    ACTION_TOGGLE_OVERLAY,
    ACTION_MINIMIZE_WIDTH,
    ACTION_ADD_PRESET,
    ACTION_TOGGLE_MINI_TOOLBAR,
    ACTION_TOGGLE_AUTO_SHADE,
    ACTION_TOGGLE_RULER,
];

/// Actions the keyboard hook owns: never registered with `RegisterHotKey`, so the
/// key still reaches the game and cannot be refused by the OS.
pub const HOOK_ACTIONS: [&str; 2] = [ACTION_MINIMIZE_WIDTH, ACTION_TOGGLE_MINI_TOOLBAR];

pub fn default_binding(action: &str) -> &'static str {
    match action {
        ACTION_TOGGLE_OVERLAY => "F3",
        ACTION_MINIMIZE_WIDTH => "Esc",
        ACTION_ADD_PRESET => "Ctrl+N",
        ACTION_TOGGLE_MINI_TOOLBAR => "F12",
        // The automatic width owns F4; the ruler keeps one key further along.
        ACTION_TOGGLE_AUTO_SHADE => "F4",
        ACTION_TOGGLE_RULER => "F5",
        _ => "",
    }
}

/// Keys owned by the arrow-key mask tweak; binding them globally would fight it.
const RESERVED_KEYS: [&str; 8] = [
    "ARROWUP", "ARROWDOWN", "ARROWLEFT", "ARROWRIGHT", "UP", "DOWN", "LEFT", "RIGHT",
];

/// Parse an accelerator such as `F3`, `Esc` or `Ctrl+Shift+B`.
pub fn parse_binding(binding: &str) -> Option<Shortcut> {
    let trimmed = binding.trim();
    if trimmed.is_empty() {
        return None;
    }
    let key = trimmed
        .split('+')
        .next_back()
        .unwrap_or("")
        .trim()
        .to_uppercase();
    if RESERVED_KEYS.contains(&key.as_str()) {
        return None;
    }
    Shortcut::from_str(trimmed).ok()
}

/// Win32 virtual key for the accelerators the hook watches, so a rebound key keeps
/// working in game. `None` means "leave it to `RegisterHotKey`": the token is a
/// combination the hook cannot match reliably.
fn hook_virtual_key(binding: &str) -> Option<(u32, u8)> {
    let mut mask = 0u8;
    let mut key = "";
    for token in binding.split('+') {
        let token = token.trim();
        if token.is_empty() {
            return None;
        }
        match token.to_uppercase().as_str() {
            "CTRL" | "CONTROL" => mask |= 1,
            "ALT" => mask |= 2,
            "SHIFT" => mask |= 4,
            "WIN" | "META" | "SUPER" | "CMD" => return None,
            _ => key = token,
        }
    }
    let upper = key.to_uppercase();
    let vk = match upper.as_str() {
        "ESC" | "ESCAPE" => 0x1B,
        "TAB" => 0x09,
        "SPACE" => 0x20,
        "ENTER" | "RETURN" => 0x0D,
        "BACKQUOTE" | "`" => 0xC0,
        _ => {
            if let Some(number) = upper.strip_prefix('F').and_then(|rest| rest.parse::<u32>().ok()) {
                if (1..=24).contains(&number) {
                    0x70 + number - 1
                } else {
                    return None;
                }
            } else if upper.len() == 1 {
                let ch = upper.as_bytes()[0];
                match ch {
                    b'A'..=b'Z' => u32::from(ch),
                    b'0'..=b'9' => 0x30 + u32::from(ch - b'0'),
                    _ => return None,
                }
            } else {
                return None;
            }
        }
    };
    Some((vk, mask))
}

/// Bindings the keyboard hook has to match, plus the actions the hook cannot
/// carry (a combination it cannot match, such as one with the Windows key).
pub fn hook_bindings(
    bindings: &HashMap<String, String>,
) -> (Vec<(u32, u8, String)>, Vec<String>) {
    let mut list = Vec::new();
    let mut failed = Vec::new();
    for action in HOOK_ACTIONS {
        let raw = bindings
            .get(action)
            .cloned()
            .unwrap_or_else(|| default_binding(action).to_string());
        match hook_virtual_key(&raw) {
            Some((vk, mask)) => list.push((vk, mask, action.to_string())),
            None => {
                eprintln!("Cannot watch {raw} on the keyboard hook for {action}");
                failed.push(action.to_string());
            }
        }
    }
    (list, failed)
}

/// Replace every registered global shortcut with `bindings` (action -> accelerator).
/// Returns the actions whose accelerator could not be parsed or claimed by
/// another process, so the settings page can flag them.
pub fn apply(
    app: &AppHandle,
    bindings: &HashMap<String, String>,
    enabled: bool,
) -> Result<Vec<String>, String> {
    let state = app.state::<Arc<AppState>>();
    let previous: Vec<Shortcut> = {
        let list = state.shortcuts.lock().map_err(|error| error.to_string())?;
        list.iter().map(|(shortcut, _)| *shortcut).collect()
    };
    for shortcut in previous {
        let _ = app.global_shortcut().unregister(shortcut);
    }

    // Shortcuts switched off: release every key so other programs get them back.
    if !enabled {
        state
            .shortcuts
            .lock()
            .map_err(|error| error.to_string())?
            .clear();
        if let Ok(mut hook) = state.hook_hotkeys.lock() {
            hook.clear();
        }
        state
            .hook_hotkeys_enabled
            .store(false, std::sync::atomic::Ordering::SeqCst);
        return Ok(Vec::new());
    }

    let mut next: Vec<(Shortcut, String)> = Vec::new();
    let (hook_list, mut failed) = hook_bindings(bindings);
    if let Ok(mut hook) = state.hook_hotkeys.lock() {
        *hook = hook_list;
    }
    state
        .hook_hotkeys_enabled
        .store(true, std::sync::atomic::Ordering::SeqCst);

    for action in GLOBAL_ACTIONS {
        // F12 and Esc are read from the keyboard hook: registering them here would
        // either fail (F12) or eat the key before the game sees it (Esc).
        if HOOK_ACTIONS.contains(&action) {
            continue;
        }
        let raw = bindings
            .get(action)
            .cloned()
            .unwrap_or_else(|| default_binding(action).to_string());
        let Some(shortcut) = parse_binding(&raw) else {
            eprintln!("Ignoring unsupported shortcut binding for {action}: {raw}");
            failed.push(action.to_string());
            continue;
        };
        if next.iter().any(|(existing, _)| *existing == shortcut) {
            eprintln!("Ignoring duplicate shortcut binding for {action}: {raw}");
            failed.push(action.to_string());
            continue;
        }
        if !app.global_shortcut().is_registered(shortcut) {
            if let Err(error) = app.global_shortcut().register(shortcut) {
                eprintln!("Failed to register global shortcut {raw}: {error}");
                failed.push(action.to_string());
            }
        }
        next.push((shortcut, action.to_string()));
    }

    {
        let mut list = state.shortcuts.lock().map_err(|error| error.to_string())?;
        *list = next;
    }

    if !failed.is_empty() {
        spawn_retry(app.clone());
    }
    Ok(failed)
}

/// Retry the registrations that lost to another process (usually a leftover
/// instance), so the hotkeys come back on their own instead of staying dead.
fn spawn_retry(app: AppHandle) {
    std::thread::spawn(move || {
        for _ in 0..60 {
            std::thread::sleep(Duration::from_secs(3));
            let state = app.state::<Arc<AppState>>();
            let pending: Vec<Shortcut> = match state.shortcuts.lock() {
                Ok(list) => list
                    .iter()
                    .map(|(shortcut, _)| *shortcut)
                    .filter(|shortcut| !app.global_shortcut().is_registered(*shortcut))
                    .collect(),
                Err(_) => return,
            };
            if pending.is_empty() {
                eprintln!("Global shortcuts recovered after contention");
                break;
            }
            for shortcut in pending {
                if let Err(error) = app.global_shortcut().register(shortcut) {
                    eprintln!("Global shortcut still unavailable ({shortcut}): {error}");
                }
            }
        }
    });
}

/// Look up the action bound to a shortcut press.
pub fn action_for(app: &AppHandle, shortcut: &Shortcut) -> Option<String> {
    let state = app.state::<Arc<AppState>>();
    let list = state.shortcuts.lock().ok()?;
    list.iter()
        .find(|(registered, _)| registered == shortcut)
        .map(|(_, action)| action.clone())
}

/// Whether the settings document has shortcuts enabled (default: yes).
pub fn enabled_from_settings(settings: &serde_json::Value) -> bool {
    settings
        .get("shortcutsEnabled")
        .and_then(|value| value.as_bool())
        .unwrap_or(true)
}

/// Read the bindings out of a saved settings document.
pub fn bindings_from_settings(settings: &serde_json::Value) -> HashMap<String, String> {
    let mut bindings = HashMap::new();
    for action in GLOBAL_ACTIONS {
        bindings.insert(action.to_string(), default_binding(action).to_string());
    }
    if let Some(saved) = settings.get("shortcuts").and_then(|value| value.as_object()) {
        for (action, value) in saved {
            if let Some(binding) = value.as_str() {
                if GLOBAL_ACTIONS.contains(&action.as_str()) && !binding.trim().is_empty() {
                    bindings.insert(action.clone(), binding.to_string());
                }
            }
        }
    }
    // The automatic width took over F4, which used to show the ruler: a document
    // written before that switch still says "ruler: F4" and knows nothing about the
    // new action. The later action in the list is the one that steps aside here, so
    // the ruler falls back to its own default and the new key keeps F4.
    dedupe(&mut bindings);
    bindings
}

/// Keep one action per accelerator: the first action in registration order wins, and
/// a loser falls back to its default when that default is still free.
fn dedupe(bindings: &mut HashMap<String, String>) {
    let mut used: Vec<String> = Vec::new();
    for action in GLOBAL_ACTIONS {
        let Some(binding) = bindings.get(action).cloned() else {
            continue;
        };
        if !used.contains(&binding) {
            used.push(binding);
            continue;
        }
        let fallback = default_binding(action).to_string();
        if !fallback.is_empty() && !used.contains(&fallback) {
            used.push(fallback.clone());
            bindings.insert(action.to_string(), fallback);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_default_binding_parses() {
        for action in GLOBAL_ACTIONS {
            let binding = default_binding(action);
            assert!(!binding.is_empty(), "{action} needs a default binding");
            assert!(parse_binding(binding).is_some(), "{binding} must parse");
        }
    }

    #[test]
    fn bindings_round_trip_through_display() {
        for binding in ["F3", "Esc", "Ctrl+N", "Ctrl+Shift+B", "Alt+F10"] {
            let parsed = parse_binding(binding).unwrap_or_else(|| panic!("{binding} should parse"));
            let printed = parsed.to_string();
            assert_eq!(
                parse_binding(&printed),
                Some(parsed),
                "{binding} must survive a round trip, printed as {printed}"
            );
        }
    }

    #[test]
    fn reserved_and_invalid_bindings_are_rejected() {
        for binding in ["", "  ", "ArrowLeft", "Ctrl+ArrowUp", "NotARealKey", "Ctrl+"] {
            assert!(parse_binding(binding).is_none(), "{binding} must be rejected");
        }
    }

    #[test]
    fn legacy_ruler_binding_yields_f4_to_the_automatic_width() {
        // A document from 3.0.0-beta2 and earlier: the ruler held F4 and the new action
        // is absent. Keys here are the backend ids this function reads.
        let saved = serde_json::json!({
            "shortcuts": {
                "toggle-overlay": "F3",
                "minimize-width": "Esc",
                "add-preset": "Ctrl+N",
                "toggle-mini-toolbar": "F12",
                "toggle-ruler": "F4"
            }
        });
        let bindings = bindings_from_settings(&saved);
        assert_eq!(bindings[ACTION_TOGGLE_AUTO_SHADE], "F4");
        assert_eq!(bindings[ACTION_TOGGLE_RULER], "F5");
    }

    #[test]
    fn a_binding_the_player_chose_is_kept() {
        let saved = serde_json::json!({
            "shortcuts": {
                "toggle-auto-shade": "F6",
                "toggle-ruler": "F4"
            }
        });
        let bindings = bindings_from_settings(&saved);
        assert_eq!(bindings[ACTION_TOGGLE_AUTO_SHADE], "F6");
        assert_eq!(bindings[ACTION_TOGGLE_RULER], "F4");
    }
}
