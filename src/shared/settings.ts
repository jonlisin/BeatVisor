// Shared settings types, normalization and preset helpers for BeatVisor.

import { isLocale, type Locale } from "./i18n";

/** A chosen language, or "system" to follow the operating system. */
export type LanguageMode = "system" | Locale;

export type MiniToolbarPosition = {
  x: number;
  y: number;
};

export type WidthPreset = {
  /** The tempo this width belongs to; presets are keyed by BPM, not by name. */
  bpm: number | null;
  name: string;
  width: number;
  usageCount: number;
  positionLocked: boolean;
};

/** Tempo range a preset may name, matching the BPM panel. */
export const PRESET_BPM_MIN = 60;
export const PRESET_BPM_MAX = 220;

/** The label shown wherever a preset appears: the tempo it names, or its old text.
 * Tempo presets print the bare number — the chips on the toolbar are 68 px wide and
 * the unit costs more room than it tells. */
export const presetLabel = (preset: WidthPreset): string =>
  preset.bpm === null ? preset.name : String(preset.bpm);

/** Clamp a preset BPM to the supported range, rounded to a whole beat. */
export const clampPresetBpm = (bpm: number): number =>
  Math.round(Math.max(PRESET_BPM_MIN, Math.min(PRESET_BPM_MAX, Number(bpm) || PRESET_BPM_MIN)));

/** Read the BPM out of a preset name written before presets were BPM-keyed. */
export function bpmFromName(name: string): number | null {
  for (const match of name.matchAll(/\d+/g)) {
    const value = Number(match[0]);
    if (value >= PRESET_BPM_MIN && value <= PRESET_BPM_MAX) return value;
  }
  return null;
}

export type PresetSortMode = "usage" | "manual" | "width-ascending" | "width-descending";

export type ShortcutAction = "toggleOverlay" | "minimizeWidth" | "addPreset" | "toggleMiniToolbar" | "toggleRuler" | "toggleAutoShade" | "toggleLock";

/** Light, dark, or follow the operating system. */
export type ThemeMode = "system" | "light" | "dark";

/** What the main window's close button does. */
export type CloseBehavior = "quit" | "tray";

/** One accelerator per user action, e.g. `F3`, `Esc`, `Ctrl+N`. */
export type ShortcutBindings = Record<ShortcutAction, string>;

/**
 * How much of the automatic-width page is shown.
 *
 * `novice` keeps only what a player needs mid-song — the tempo the game printed and
 * the width it is holding; `master` adds the strips, the anchors and the samples.
 */
export type AutoPanelMode = "novice" | "master";

/**
 * A settings push sent to the other windows.
 *
 * `width` is always the width the player chose. When the tempo reader is holding
 * the shade, the width it is showing travels beside it in `autoWidth`: the windows
 * draw that one, but never store it, so a width applied for one song can not come
 * back as the player's own after the match.
 *
 * `easeWidth` asks the shade window to glide to the new width instead of jumping:
 * the reader's widths arrive as single leaps — a song's tempo, the retraction when
 * it ends — and only that window is animating while the game covers the others.
 */
export type SettingsPush = Settings & { autoWidth?: number; easeWidth?: boolean };

export type Settings = {
  height: number;
  width: number;
  opacity: number;
  position: number;
  color: string;
  image: string | null;
  presets: WidthPreset[];
  presetSort: PresetSortMode;
  miniToolbarPosition: MiniToolbarPosition | null;
  solidColor: boolean;
  locked: boolean;
  shortcutsEnabled: boolean;
  showRuler: boolean;
  shortcuts: ShortcutBindings;
  /** Set once the first-run guide has been completed or skipped. */
  onboardingDone: boolean;
  /** Close button: quit the app, or hide the main window to the tray icon. */
  closeBehavior: CloseBehavior;
  /** Show the mini toolbar right after launch. */
  miniToolbarAutoShowOnLaunch: boolean;
  /** Show the mini toolbar when the main window is minimized. */
  miniToolbarAutoShowOnMinimize: boolean;
  /** Dim the mini toolbar back after a few seconds without an interaction. */
  miniToolbarIdleTimeout: boolean;
  /** Novice keeps the automatic-width page to the reading and the width; master shows the rest. */
  autoPanelMode: AutoPanelMode;
  /** Interface language: follow the system, Simplified Chinese, Traditional Chinese or English. */
  language: LanguageMode;
  /** Light, dark or follow the system; applies to the main window and the mini toolbar. */
  theme: ThemeMode;
  /** Stored layout of this document; bumped when a one-off migration has to run. */
  settingsVersion?: number;
};

export type TargetWindow = {
  handle: number;
  title: string;
  processName: string;
  isDefault: boolean;
  selected: boolean;
};

export type PickerHighlight = {
  left: number;
  top: number;
  width: number;
  height: number;
};

export const defaults: Settings = {
  height: 200,
  width: 200,
  opacity: 100,
  position: 68.7,
  color: "#000000",
  image: null,
  presets: [{ bpm: 120, name: "120", width: 200, usageCount: 0, positionLocked: false }],
  presetSort: "width-descending",
  miniToolbarPosition: null,
  solidColor: false,
  locked: false,
  shortcutsEnabled: true,
  showRuler: false,
  shortcuts: {
    toggleOverlay: "F3",
    minimizeWidth: "Esc",
    addPreset: "Ctrl+N",
    toggleMiniToolbar: "F12",
    // F4 belongs to the automatic width: it is the switch a player reaches for
    // between songs, so the ruler moved one key along.
    toggleAutoShade: "F4",
    toggleRuler: "F5",
    toggleLock: "-",
  },
  onboardingDone: false,
  closeBehavior: "quit",
  miniToolbarAutoShowOnLaunch: true,
  miniToolbarAutoShowOnMinimize: false,
  // The toolbar dims back after a few quiet seconds; players who keep reading it
  // between songs can switch that off.
  miniToolbarIdleTimeout: true,
  // A newcomer opens the automatic-width page to two numbers, not to a chart.
  autoPanelMode: "novice",
  language: "system",
  theme: "system",
  settingsVersion: 2,
};

/** Actions with a rebindable accelerator, in display order. */
export const SHORTCUT_ACTIONS: ShortcutAction[] = [
  "toggleOverlay",
  "minimizeWidth",
  "addPreset",
  "toggleMiniToolbar",
  "toggleAutoShade",
  "toggleRuler",
  "toggleLock",
];

export const SHORTCUT_LABELS: Record<ShortcutAction, string> = {
  toggleOverlay: "显示 / 隐藏挡板",
  minimizeWidth: "挡板缩至最短宽度",
  addPreset: "添加或覆盖宽度预设",
  toggleMiniToolbar: "显示 / 隐藏悬浮条",
  toggleAutoShade: "开启 / 关闭自动挡屏",
  toggleRuler: "显示 / 隐藏刻度",
  toggleLock: "锁定 / 解锁挡板位置",
};

/** Actions that work system-wide, in game included. F12 and Esc reach the app
 *  through its keyboard hook (Windows keeps F12 for debuggers and Esc has to stay
 *  usable inside the game), the rest are ordinary global hotkeys. The lock toggle
 *  stays window-scoped so it never steals a key from every other program. */
export const GLOBAL_SHORTCUT_ACTIONS: ShortcutAction[] = [
  "toggleOverlay",
  "minimizeWidth",
  "addPreset",
  "toggleMiniToolbar",
  "toggleAutoShade",
  "toggleRuler",
];

export const SHORTCUT_BACKEND_IDS: Record<string, ShortcutAction> = {
  "toggle-overlay": "toggleOverlay",
  "minimize-width": "minimizeWidth",
  "add-preset": "addPreset",
  "toggle-mini-toolbar": "toggleMiniToolbar",
  "toggle-auto-shade": "toggleAutoShade",
  "toggle-ruler": "toggleRuler",
};

/** Map UI bindings onto the action ids the backend registers. */
export function shortcutsToBackend(bindings: ShortcutBindings): Record<string, string> {
  return Object.fromEntries(
    GLOBAL_SHORTCUT_ACTIONS.map((action) => {
      const backendId = Object.keys(SHORTCUT_BACKEND_IDS)
        .find((id) => SHORTCUT_BACKEND_IDS[id] === action) ?? action;
      return [backendId, bindings[action]];
    }),
  );
}

export const STORAGE_KEY = "beat-visor-settings";
/** Keys written by earlier names of this app. Read only, never written back. */
export const LEGACY_STORAGE_KEYS = ["beat-up-shade-settings", "screen-shade-settings"];

/** The mask width range, everywhere: sliders, clamps and preset storage. */
export const MASK_WIDTH_MIN = 20;
export const MASK_WIDTH_MAX = 500;

/** Clamp a mask width to the supported range, rounded to whole pixels. */
export const clampMaskWidth = (width: number): number =>
  Math.round(Math.max(MASK_WIDTH_MIN, Math.min(MASK_WIDTH_MAX, Number(width) || MASK_WIDTH_MIN)));

export function normalizePresets(value: unknown): WidthPreset[] {
  if (!Array.isArray(value)) {
    return defaults.presets.map((preset) => ({ ...preset }));
  }
  return value.flatMap((item): WidthPreset[] => {
    if (!item || typeof item !== "object") return [];
    const preset = item as Partial<WidthPreset>;
    const width = Number(preset.width);
    if (!Number.isFinite(width)) return [];
    const name = typeof preset.name === "string" ? preset.name.slice(0, 24) : "自定义";
    // Older files named presets freely; the digits in those names are the only
    // trace of a tempo, and a preset without one simply never wins at auto time.
    const stored = Number(preset.bpm);
    const bpm = Number.isInteger(stored) && stored >= PRESET_BPM_MIN && stored <= PRESET_BPM_MAX
      ? stored
      : bpmFromName(name);
    return [{
      bpm,
      name: bpm === null ? name : String(bpm),
      width: clampMaskWidth(width),
      usageCount: Math.max(0, Math.floor(Number(preset.usageCount) || 0)),
      positionLocked: preset.positionLocked === true,
    }];
  });
}

const SHORTCUT_PATTERN = /^[A-Za-z0-9+\-\[\];',.\/\\`=]*$/;

/** Keep only plausible accelerators; anything else falls back to the default. */
export function normalizeShortcuts(value: unknown): ShortcutBindings {
  const parsed = (value && typeof value === "object" ? value : {}) as Partial<ShortcutBindings>;
  const next = { ...defaults.shortcuts };
  for (const action of SHORTCUT_ACTIONS) {
    const binding = parsed[action];
    if (typeof binding === "string") {
      const trimmed = binding.trim();
      if (trimmed.length > 0 && trimmed.length <= 24 && SHORTCUT_PATTERN.test(trimmed)) {
        next[action] = trimmed;
      }
    }
  }
  // The automatic width took over F4, which used to show the ruler. A document
  // written before that switch still says "ruler: F4" and knows nothing about the
  // new action, so the ruler is the one that steps aside — back to its own default.
  // The same rule covers any pair that ended up sharing a key: the later action in
  // display order is the one that moves, so no window ever registers a duplicate.
  const used = new Set<string>();
  for (const action of SHORTCUT_ACTIONS) {
    const binding = next[action];
    if (!used.has(binding)) {
      used.add(binding);
      continue;
    }
    const fallback = defaults.shortcuts[action];
    if (!used.has(fallback)) {
      next[action] = fallback;
      used.add(fallback);
    }
  }
  return next;
}

export function normalizeSettings(value: unknown): Settings {
  if (!value || typeof value !== "object") {
    return { ...defaults, presets: defaults.presets.map((preset) => ({ ...preset })) };
  }
  const parsed = value as Partial<Settings>;
  // v1 stored the toolbar explicitly, so every existing document says "off" even though
  // the shipped default is now "on". The switch belongs to the user from here on: this
  // lifts the old documents to the new default exactly once, and their next choice sticks.
  const liftToolbarDefault = Number(parsed.settingsVersion ?? 1) < 2;
  const oldBuiltInPresetCount = Array.isArray(parsed.presets)
    && parsed.presets.length >= 10
    && parsed.presets.slice(0, 10).every((item, index) => {
      if (!item || typeof item !== "object") return false;
      const preset = item as Partial<WidthPreset>;
      return preset.name === `预设${index + 1}` && Number(preset.width) === (index + 1) * 50;
    });
  return {
    ...defaults,
    ...parsed,
    height: Math.max(150, Math.min(250, Number(parsed.height) || defaults.height)),
    width: clampMaskWidth(Number(parsed.width) || defaults.width),
    opacity: Math.max(20, Math.min(100, Number(parsed.opacity) || defaults.opacity)),
    position: Math.max(65, Math.min(75, Number(parsed.position) || defaults.position)),
    presets: oldBuiltInPresetCount
      ? [...defaults.presets.map((preset) => ({ ...preset })), ...normalizePresets(parsed.presets?.slice(10))]
      : normalizePresets(parsed.presets),
    presetSort: ["manual", "width-ascending", "width-descending"].includes(String(parsed.presetSort))
      ? parsed.presetSort as PresetSortMode
      : defaults.presetSort,
    miniToolbarPosition: parsed.miniToolbarPosition
      && Number.isFinite(parsed.miniToolbarPosition.x)
      && Number.isFinite(parsed.miniToolbarPosition.y)
      ? { x: parsed.miniToolbarPosition.x, y: parsed.miniToolbarPosition.y }
      : null,
    color: typeof parsed.color === "string" && /^#[\da-f]{6}$/i.test(parsed.color)
      ? parsed.color
      : defaults.color,
    image: typeof parsed.image === "string" && parsed.image.startsWith("data:image/")
      ? parsed.image
      : null,
    showRuler: typeof parsed.showRuler === "boolean" ? parsed.showRuler : defaults.showRuler,
    shortcuts: normalizeShortcuts(parsed.shortcuts),
    onboardingDone: typeof parsed.onboardingDone === "boolean" ? parsed.onboardingDone : defaults.onboardingDone,
    closeBehavior: parsed.closeBehavior === "tray" ? "tray" : defaults.closeBehavior,
    miniToolbarAutoShowOnLaunch: liftToolbarDefault
      ? true
      : typeof parsed.miniToolbarAutoShowOnLaunch === "boolean"
        ? parsed.miniToolbarAutoShowOnLaunch
        : defaults.miniToolbarAutoShowOnLaunch,
    miniToolbarAutoShowOnMinimize: typeof parsed.miniToolbarAutoShowOnMinimize === "boolean"
      ? parsed.miniToolbarAutoShowOnMinimize
      : defaults.miniToolbarAutoShowOnMinimize,
    miniToolbarIdleTimeout: typeof parsed.miniToolbarIdleTimeout === "boolean"
      ? parsed.miniToolbarIdleTimeout
      : defaults.miniToolbarIdleTimeout,
    autoPanelMode: parsed.autoPanelMode === "master" ? "master" : "novice",
    language: isLanguageMode(parsed.language) ? parsed.language : defaults.language,
    theme: parsed.theme === "light" || parsed.theme === "dark" ? parsed.theme : defaults.theme,
  };
}

export function readSettings(): Settings {
  const saved =
    localStorage.getItem(STORAGE_KEY) ??
    LEGACY_STORAGE_KEYS.map((key) => localStorage.getItem(key)).find((value) => value !== null) ??
    null;
  if (!saved) return normalizeSettings(null);
  try {
    return normalizeSettings(JSON.parse(saved));
  } catch {
    return normalizeSettings(null);
  }
}

/** True for a stored language value: "system" or one of the three shipped locales. */
export function isLanguageMode(value: unknown): value is LanguageMode {
  return value === "system" || isLocale(value);
}

/** Maps one BCP 47 tag onto a shipped locale; Traditional Chinese wins for TW / HK / MO. */
function localeFromTag(tag: string): Locale | null {
  const lower = tag.toLowerCase();
  if (lower.startsWith("zh")) {
    return /-(tw|hk|mo)\b/.test(lower) || lower.includes("hant") ? "zh-TW" : "zh-CN";
  }
  if (lower.startsWith("en")) return "en";
  return null;
}

/** The locale the operating system asks for; falls back to English. */
export function detectSystemLanguage(): Locale {
  if (typeof navigator === "undefined") return "en";
  const tags = navigator.languages?.length ? navigator.languages : [navigator.language];
  for (const tag of tags) {
    const match = localeFromTag(tag ?? "");
    if (match) return match;
  }
  return "en";
}

/** The locale actually painted: "system" resolves through the operating system. */
export function resolveLanguage(mode: LanguageMode): Locale {
  return mode === "system" ? detectSystemLanguage() : mode;
}

/** Apply settings as CSS custom properties / classes on the document root. */
export function applySettingsToRoot(settings: Settings): void {
  const root = document.documentElement;
  root.style.setProperty("--mask-height", `${settings.height}px`);
  root.style.setProperty("--mask-width", `${settings.width}px`);
  root.style.setProperty("--mask-ruler-position", `calc(${settings.position}% + ${settings.height / 2}px)`);
  root.style.setProperty("--mask-opacity-percent", `${settings.opacity}%`);
  root.style.setProperty("--mask-position", `${settings.position}%`);
  root.style.setProperty("--mask-color", settings.color);
  if (settings.image) {
    root.style.setProperty("--mask-image", `url("${settings.image}")`);
  } else {
    root.style.removeProperty("--mask-image");
  }
  root.classList.toggle("mask-has-image", Boolean(settings.image));
  root.classList.toggle("mask-solid-color", settings.solidColor);
  root.classList.toggle("shade-locked", settings.locked);
  root.classList.toggle("mask-ruler-enabled", settings.showRuler);
  applyTheme(settings.theme);
}

/** The theme actually painted right now: "system" resolves through the OS. */
export function resolveTheme(mode: ThemeMode): "light" | "dark" {
  if (mode === "light" || mode === "dark") return mode;
  if (typeof window === "undefined" || typeof window.matchMedia !== "function") return "dark";
  return window.matchMedia("(prefers-color-scheme: light)").matches ? "light" : "dark";
}

/** Paints the theme onto the document root; the glass kit picks it up from there. */
export function applyTheme(mode: ThemeMode): void {
  if (typeof document === "undefined") return;
  const resolved = resolveTheme(mode);
  const root = document.documentElement;
  root.dataset.theme = resolved;
  // The glass kit reads data-theme first, then falls back to a Tailwind-style
  // .dark on <html>, so both are kept in sync: index.html ships with .dark.
  root.classList.toggle("dark", resolved === "dark");
  root.style.colorScheme = resolved;
}

/** Pure sort: non-locked presets reordered by mode; locked ones keep their slots. */
export function sortPresets(presets: WidthPreset[], mode: PresetSortMode): WidthPreset[] {
  const unlocked = presets.filter((preset) => !preset.positionLocked);
  if (mode === "usage") {
    unlocked.sort((a, b) => b.usageCount - a.usageCount);
  } else if (mode === "width-ascending") {
    unlocked.sort((a, b) => a.width - b.width);
  } else if (mode === "width-descending") {
    unlocked.sort((a, b) => b.width - a.width);
  }
  let nextIndex = 0;
  return presets.map((preset) => (preset.positionLocked ? preset : unlocked[nextIndex++]));
}

export function escapeHtml(value: string): string {
  return value.replace(/[&<>"']/g, (character) => ({
    "&": "&amp;",
    "<": "&lt;",
    ">": "&gt;",
    '"': "&quot;",
    "'": "&#39;",
  })[character] ?? character);
}

export const clampPresetWidth = (width: number): number => clampMaskWidth(width);
