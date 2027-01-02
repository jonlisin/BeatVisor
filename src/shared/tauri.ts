// Thin typed wrappers around the Tauri API, shared by all window entries.

import { invoke } from "@tauri-apps/api/core";
import { emit, listen } from "@tauri-apps/api/event";
import { getCurrentWindow } from "@tauri-apps/api/window";

export const isTauri = "__TAURI_INTERNALS__" in window;

let cachedLabel: string | null = null;

export function currentWindowLabel(): string {
  if (!isTauri) return "web";
  if (cachedLabel === null) {
    cachedLabel = getCurrentWindow().label;
  }
  return cachedLabel;
}

export const isOverlayWindow = isTauri && currentWindowLabel() === "overlay";
export const isMiniToolbar = isTauri && currentWindowLabel() === "mini-toolbar";

export function invokeTauri<T>(command: string, args?: Record<string, unknown>): Promise<T> {
  return invoke<T>(command, args);
}

export function listenTauri<T>(event: string, handler: (payload: T) => void): Promise<() => void> {
  return listen<T>(event, ({ payload }) => handler(payload));
}

export function emitTauri(event: string, payload?: unknown): Promise<void> {
  return emit(event, payload);
}

// Rust command names (keep in sync with src-tauri/src/lib.rs).
export const commands = {
  listTargetWindows: "list_target_windows",
  selectTargetWindow: "select_target_window",
  setOverlayVisible: "set_overlay_visible",
  setInteractionSettings: "set_interaction_settings",
  setOverlayScaleFactor: "set_overlay_scale_factor",
  setMaskDragging: "set_mask_dragging",
  setSelectedMask: "set_selected_mask",
  startWindowPicker: "start_window_picker",
  toggleMiniToolbar: "toggle_mini_toolbar",
  toggleMiniToolbarFromKey: "toggle_mini_toolbar_from_key",
  saveMiniToolbarPosition: "save_mini_toolbar_position",
  openPresetEditor: "open_preset_editor",
  showPresetEditor: "show_preset_editor",
  presetEditorTarget: "preset_editor_target",
  presetEditorRequested: "preset_editor_requested",
  hidePresetEditor: "hide_preset_editor",
  loadSettings: "load_settings",
  saveSettings: "save_settings",
  relaunchAsAdmin: "relaunch_as_admin",
  isRunningAsAdmin: "is_running_as_admin",
  syncShortcuts: "sync_shortcuts",
  runCompatCheck: "run_compat_check",
  exportSettings: "export_settings",
  importSettings: "import_settings",
  pickSettingsPath: "pick_settings_path",
  autoSnapshot: "auto_snapshot",
  autoSetEnabled: "auto_set_enabled",
  autoToggleEnabled: "auto_toggle_enabled",
  autoSetRegion: "auto_set_region",
  autoCalibrate: "auto_calibrate",
  autoPreview: "auto_preview",
  autoCursorAndScreen: "auto_cursor_and_screen",
  autoAddAnchor: "auto_add_anchor",
  autoRemoveAnchor: "auto_remove_anchor",
  autoNoteManual: "auto_note_manual",
  autoNoteShade: "auto_note_shade",
  autoSettleWidth: "auto_settle_width",
  autoHeadWidth: "auto_head_width",
  autoDeleteSample: "auto_delete_sample",
  autoResetLearning: "auto_reset_learning",
  autoSetDefaults: "auto_set_defaults",
  autoResetDefaults: "auto_reset_defaults",
} as const;

// Event names shared across windows.
export const events = {
  settings: "shade-settings",
  temporaryRuler: "show-temporary-ruler",
  rulerHold: "hold-ruler",
  maskSelected: "mask-selected",
  maskWidthDragged: "mask-width-dragged",
  maskWidthDragFinished: "mask-width-drag-finished",
  presetSelected: "width-preset-selected",
  widthControlAdjusted: "width-control-adjusted",
  shortcutAction: "shortcut-action",
  interactionAdjusted: "interaction-adjusted",
  targetWindowPicked: "target-window-picked",
  windowPickerMode: "window-picker-mode",
  windowPickerHighlight: "window-picker-highlight",
  trayAction: "tray-action",
  trayPreset: "tray-preset",
  // BPM reader: one reading per tick, one width whenever the shade should move,
  // one notice per failure streak and one ping when a manual width was learned.
  autoBpm: "auto-bpm",
  autoWidth: "auto-width",
  autoBpmError: "auto-bpm-error",
  autoLearned: "auto-learned",
  autoCalibrated: "auto-calibrated",
  autoArmed: "auto-armed",
  // The switch itself moved — from this window's panel, the F4 hotkey or the tray —
  // so every view of it reads the new state instead of its own stale copy.
  autoEnabled: "auto-enabled",
} as const;
