// Main-window state and Tauri bridge. Ports the original native main-window logic to React.

import { useCallback, useEffect, useRef, useState } from "react";
import {
  type Settings,
  type SettingsPush,
  type TargetWindow,
  type PresetSortMode,
  type ShortcutAction,
  type LanguageMode,
  readSettings,
  normalizeSettings,
  applySettingsToRoot,
  resolveLanguage,
  detectSystemLanguage,
  sortPresets,
  clampPresetWidth,
  clampPresetBpm,
  clampMaskWidth,
  PRESET_BPM_MIN,
  PRESET_BPM_MAX,
  shortcutsToBackend,
  SHORTCUT_BACKEND_IDS,
  SHORTCUT_LABELS,
  MASK_WIDTH_MIN,
  MASK_WIDTH_MAX,
  STORAGE_KEY,
} from "@/shared/settings";
import { matchesBinding, isBindableConflict, captureState } from "@/shared/keys";
import { PRESETS_NEEDED } from "@/shared/auto-bpm";
import type { CompatReport } from "@/shared/compat";
import { statusStore } from "./status-store";
import {
  isTauri,
  invokeTauri,
  listenTauri,
  emitTauri,
  commands,
  events,
} from "@/shared/tauri";
import { getLocale, setLocale, t } from "../shared/i18n";

type ActivePage = "console" | "appearance" | "auto" | "shortcuts" | "settings" | "about";
type ActiveSub = "size" | "style" | "presets";

function describeError(error: unknown): string {
  return error instanceof Error ? error.message : String(error);
}

export function useBeatVisor() {
  const [settings, setSettings] = useState<Settings>(() => {
    // The main window keeps its own settings state, so the initial language has to
    // be applied here — before the first render resolves any label.
    const initial = readSettings();
    setLocale(resolveLanguage(initial.language));
    return initial;
  });
  const [targetWindows, setTargetWindows] = useState<TargetWindow[]>([]);
  const [overlayVisible, setOverlayVisibleState] = useState(false);
  // Status text lives in its own tiny store: changing it must not re-render the window.
  const setStatus = statusStore.set;
  const [selectedMask, setSelectedMask] = useState<string | null>(null);
  const [activePage, setActivePage] = useState<ActivePage>("console");
  const [activeSub, setActiveSub] = useState<ActiveSub>("size");
  const [presetsExpanded, setPresetsExpanded] = useState(false);
  const [presetDialogOpen, setPresetDialogOpen] = useState(false);
  const [runningAsAdmin, setRunningAsAdmin] = useState(false);
  const [compat, setCompat] = useState<CompatReport | null>(null);
  const [compatRunning, setCompatRunning] = useState(false);

  const settingsRef = useRef(settings);
  settingsRef.current = settings;
  const overlayVisibleRef = useRef(false);
  const selectedMaskRef = useRef<string | null>(null);
  // Whether the F4 shortcut is holding both rulers on screen. Runtime only: the
  // toggle is a view switch, so it is deliberately not written to the settings file.
  const rulerHoldRef = useRef(false);
  // True while the animation below is writing the width: those writes come from
  // the BPM reader, not from the player, so they must not become training data.
  const autoApplying = useRef(false);
  const autoAnimation = useRef<number | null>(null);
  // Easing frames stop arriving while the window is occluded by the game, so a
  // timer writes the target width regardless of the animation frame.
  const autoFinish = useRef<ReturnType<typeof setTimeout> | null>(null);
  // Set for the one broadcast that carries a width the reader chose, so the shade
  // window glides to it; the player's own changes are sent without it.
  const easeNextWidth = useRef(false);
  // The width the player last set themselves. While the reader owns the shade the
  // settings file keeps this value, so an automatic width never becomes their own.
  const userWidth = useRef(settings.width);
  const autoOwnsWidth = useRef(false);
  const manualNoteTimer = useRef<ReturnType<typeof setTimeout> | null>(null);
  const targetWindowsInitialized = useRef(false);
  const transientSaveTimer = useRef<ReturnType<typeof setTimeout> | null>(null);
  const interactionAdjustFrame = useRef<number | null>(null);
  const pendingInteractionAdjusted = useRef<{ width: number; height: number } | null>(null);
  // The overlay emits one width event per pointer frame; coalescing them into a
  // single state write per frame keeps the 60 Hz drag from thrashing React.
  const dragFrame = useRef<number | null>(null);
  const pendingDragWidth = useRef<number | null>(null);
  // Full-state broadcasts during a drag are throttled: every window applying the
  // whole settings object 60 times a second is pure IPC and style work.
  const lastBroadcastAt = useRef(0);
  // Accelerator signature already pushed to the backend, so rebinding only
  // re-registers global shortcuts when the bindings actually changed.
  const shortcutSignature = useRef<string>("");

  const syncSettingsState = useCallback((next: Settings) => {
    settingsRef.current = next;
    setSettings({ ...next });
  }, []);

  const applyRoot = useCallback((value: Settings) => {
    applySettingsToRoot(value);
  }, []);

  const broadcast = useCallback((value: Settings) => {
    if (!isTauri) return;
    // A width the reader is holding is a runtime state, not a preference. It rides
    // along as `autoWidth` while `width` keeps the player's own value, so the other
    // windows can draw the shade at the tempo width without ever saving it back.
    // `easeWidth` travels with the reader's own jumps only: the shade window glides,
    // everything the player drags lands at once.
    const ease = easeNextWidth.current ? { easeWidth: true } : {};
    easeNextWidth.current = false;
    const payload: SettingsPush = autoOwnsWidth.current
      ? { ...value, width: clampMaskWidth(userWidth.current), autoWidth: value.width, ...ease }
      : { ...value, ...ease };
    emitTauri(events.settings, payload).catch((error: unknown) => {
      console.error(t("同步设置失败："), error);
    });
  }, []);

  /**
   * Push the accelerator bindings to the backend, which owns registration.
   * Called on boot and whenever the settings are saved.
   */
  const syncShortcutsIfNeeded = useCallback((value: Settings) => {
    if (!isTauri) return;
    const signature = JSON.stringify([value.shortcuts, value.shortcutsEnabled]);
    if (signature === shortcutSignature.current) return;
    shortcutSignature.current = signature;
    invokeTauri<string[]>(commands.syncShortcuts, {
      bindings: shortcutsToBackend(value.shortcuts),
      enabled: value.shortcutsEnabled,
    })
      .then((failed) => {
        if (!failed.length) return;
        const labels = failed
          .map((id) => SHORTCUT_LABELS[SHORTCUT_BACKEND_IDS[id] as ShortcutAction] ?? id)
          .join("、");
        setStatus(t("以下快捷键被其他程序占用：{labels}", { labels }));
      })
      .catch((error: unknown) => {
        console.error(t("注册快捷键失败："), error);
        shortcutSignature.current = "";
      });
  }, []);

  const save = useCallback((value: Settings) => {
    // While the reader holds the shade, the width on screen is its runtime value,
    // not the player's choice: the file keeps the width they set themselves, so an
    // automatic value never becomes a setting the next launch starts from.
    const stored = autoOwnsWidth.current
      ? { ...value, width: clampMaskWidth(userWidth.current) }
      : value;
    try {
      localStorage.setItem(STORAGE_KEY, JSON.stringify(stored));
    } catch (error) {
      console.error(t("设置保存失败："), error);
    }
    if (isTauri) {
      // `languageResolved` lets the Rust side localise the tray menu even when the
      // user follows the system language and the stored value is just "system".
      invokeTauri(commands.saveSettings, {
        settings: { ...stored, languageResolved: resolveLanguage(value.language) },
      }).catch((error: unknown) => {
        console.error(t("保存配置文件失败："), error);
      });
      invokeTauri(commands.setInteractionSettings, {
        width: stored.width,
        height: value.height,
        position: value.position,
        locked: value.locked,
        shortcutsEnabled: value.shortcutsEnabled,
        // The backend keeps the player's width for the settings file, but the shade
        // on screen is the reader's: it needs to know which of the two the mouse and
        // the arrow keys should follow.
        autoOwnsWidth: autoOwnsWidth.current,
      }).catch((error: unknown) => {
        console.error(t("同步交互设置失败："), error);
      });
    }
    applyRoot(value);
    syncShortcutsIfNeeded(value);
  }, [applyRoot, syncShortcutsIfNeeded]);

  const update = useCallback((next: Partial<Settings>, persist = true, force = false) => {
    if (next.language) setLocale(resolveLanguage(next.language));
    const merged: Settings = { ...settingsRef.current, ...next };
    syncSettingsState(merged);
    // A width the player set themselves is the only thing the BPM model learns
    // from. Debounced to the final value of a drag, and skipped while the reader
    // is the one moving the shade.
    if (next.width !== undefined && !autoApplying.current) {
      // This width is the player's own from now on, so it is the one persisted and
      // the one the reader stops overriding.
      userWidth.current = merged.width;
      autoOwnsWidth.current = false;
    }
    if (next.width !== undefined && !autoApplying.current && isTauri) {
      if (manualNoteTimer.current !== null) clearTimeout(manualNoteTimer.current);
      manualNoteTimer.current = setTimeout(() => {
        manualNoteTimer.current = null;
        invokeTauri(commands.autoNoteManual, { width: settingsRef.current.width })
          .catch((error: unknown) => console.error(t("记录手动宽度失败："), error));
      }, 250);
    }
    if (persist) {
      save(merged);
    } else {
      applyRoot(merged);
    }
    // Transient changes (a drag, an arrow-key nudge) arrive per frame; the other
    // windows only need a readable refresh rate, and the final write always goes out.
    if (persist) {
      lastBroadcastAt.current = performance.now();
      broadcast(merged);
      return;
    }
    const now = performance.now();
    // A forced write is the last one of a sequence — the value the shade has to end
    // on — so it skips the rate limit instead of being dropped by it.
    if (!force && now - lastBroadcastAt.current < 120) return;
    lastBroadcastAt.current = now;
    broadcast(merged);
  }, [syncSettingsState, save, applyRoot, broadcast]);

  const schedulePersist = useCallback(() => {
    if (transientSaveTimer.current !== null) clearTimeout(transientSaveTimer.current);
    transientSaveTimer.current = setTimeout(() => {
      transientSaveTimer.current = null;
      save(settingsRef.current);
    }, 180);
  }, [save]);

  /**
   * Move the shade to the width the BPM reader asked for.
   *
   * The glide itself happens in the shade window: this one is the window the game
   * covers, so its animation frames are throttled or stopped at exactly the moment a
   * width is applied mid-match — the jump used to be the only thing that survived
   * the trip to the screen. One target is sent, marked for easing, and the shade
   * window glides to it from wherever it currently sits.
   *
   * The value is applied transiently — a tempo width is a runtime state, not
   * something to persist over the player's own width.
   */
  const applyAutoWidth = useCallback((target: number) => {
    const to = clampMaskWidth(target);
    if (autoAnimation.current !== null) {
      cancelAnimationFrame(autoAnimation.current);
      autoAnimation.current = null;
    }
    if (autoFinish.current !== null) {
      clearTimeout(autoFinish.current);
      autoFinish.current = null;
    }
    autoApplying.current = true;
    autoOwnsWidth.current = true;
    easeNextWidth.current = true;
    // Sent even when the value already matches: the other windows read the width
    // from these broadcasts, and a rate-limited frame may have been dropped, so the
    // last value has to go out unconditionally.
    update({ width: to }, false, true);
    autoApplying.current = false;
    // Report where the shade is heading, so the reader can tell a width it already
    // applied from one that never made it to the screen.
    if (isTauri) {
      void invokeTauri(commands.autoNoteShade, { width: to }).catch((error: unknown) =>
        console.error(t("同步挡板宽度失败："), error),
      );
    }
  }, [update]);

  /**
   * Put the shade back at its shortest when the song is over.
   *
   * Unlike a tempo width, this one is kept: the match has ended, and the player
   * wants the next launch to start from the shortest width as well. It therefore
   * goes through `update`, which records it as their own width and writes it to the
   * settings file — marked for easing, so the shade glides back instead of snapping.
   */
  const retractShade = useCallback(() => {
    if (autoAnimation.current !== null) {
      cancelAnimationFrame(autoAnimation.current);
      autoAnimation.current = null;
    }
    if (autoFinish.current !== null) {
      clearTimeout(autoFinish.current);
      autoFinish.current = null;
    }
    autoApplying.current = false;
    easeNextWidth.current = true;
    update({ width: MASK_WIDTH_MIN });
  }, [update]);

  // The reader owns the width only while it is on and the player has not just
  // taken over by hand (the backend stops publishing during that window). A
  // retraction is the exception: the song is over, the shade belongs back at its
  // shortest, and that is a width worth remembering for the next launch.
  useEffect(() => {
    if (!isTauri) return undefined;
    let stop: (() => void) | undefined;
    void listenTauri<{ width: number; retract?: boolean }>(events.autoWidth, (payload) => {
      if (!Number.isFinite(payload?.width)) return;
      if (payload.retract) {
        retractShade();
        return;
      }
      applyAutoWidth(payload.width);
    }).then((unlisten) => {
      stop = unlisten;
    });
    return () => stop?.();
  }, [applyAutoWidth, retractShade]);

  const showRulerTemporarily = useCallback(() => {
    if (!isTauri) return;
    emitTauri(events.temporaryRuler).catch(() => undefined);
  }, []);

  const syncOverlayVisible = useCallback((visible: boolean) => {
    overlayVisibleRef.current = visible;
    setOverlayVisibleState(visible);
    if (!visible) selectedMaskRef.current = null;
  }, []);

  const setOverlayVisible = useCallback(async (visible: boolean) => {
    try {
      if (isTauri) {
        await invokeTauri(commands.setOverlayVisible, { visible });
      }
      syncOverlayVisible(visible);
      setStatus(visible ? t("挡板已显示") : t("挡板已隐藏"));
    } catch (error) {
      setStatus(t("挡板操作失败：{msg}", { msg: describeError(error) }));
    }
  }, [syncOverlayVisible]);

  const loadTargetWindows = useCallback(async () => {
    if (!isTauri) return;
    try {
      const windows = await invokeTauri<TargetWindow[]>(commands.listTargetWindows);
      const selected = windows.find((item) => item.selected);
      if (!targetWindowsInitialized.current) {
        overlayVisibleRef.current = Boolean(selected);
        syncOverlayVisible(Boolean(selected));
        targetWindowsInitialized.current = true;
      }
      setTargetWindows(windows);
      if (selected) {
        setStatus(t("正在跟随：{name}", { name: selected.title || selected.processName || t("无标题窗口") }));
      } else if (windows.length === 0) {
        setStatus(t("未发现可用窗口，请先启动游戏并刷新列表"));
      }
    } catch (error) {
      setStatus(t("读取窗口列表失败：{msg}", { msg: describeError(error) }));
    }
  }, [syncOverlayVisible]);

  const selectTargetWindow = useCallback(async (handle: number | null) => {
    try {
      if (isTauri) {
        await invokeTauri(commands.selectTargetWindow, { handle });
      }
      overlayVisibleRef.current = Boolean(handle);
      syncOverlayVisible(Boolean(handle));
      await loadTargetWindows();
      if (!handle) setStatus(t("已取消跟随"));
    } catch (error) {
      setStatus(t("设置游戏窗口失败：{msg}", { msg: describeError(error) }));
      await loadTargetWindows();
    }
  }, [loadTargetWindows, syncOverlayVisible]);

  // Refresh is also the re-detect button: while nothing is being followed — a fresh
  // window list, or the followed game was restarted and its handle is gone — the
  // preferred processes are picked straight away, audition.exe first, BeatWorld.exe
  // second. An existing choice is left untouched.
  const refreshTargetWindows = useCallback(async () => {
    if (!isTauri) return;
    try {
      const windows = await invokeTauri<TargetWindow[]>(commands.listTargetWindows);
      const following = windows.find((item) => item.selected);
      // The backend sorts audition.exe ahead of BeatWorld.exe, so the first
      // default window is the preferred one.
      const preferred = windows.find((item) => item.isDefault);
      if (following) {
        await loadTargetWindows();
        return;
      }
      if (preferred) {
        await invokeTauri(commands.selectTargetWindow, { handle: preferred.handle });
        overlayVisibleRef.current = true;
        syncOverlayVisible(true);
        await loadTargetWindows();
        return;
      }
      setTargetWindows(windows);
      setStatus(
        windows.length === 0
          ? t("未发现可用窗口，请先启动游戏并刷新列表")
          : t("未发现 audition.exe 或 BeatWorld.exe，请手动选择窗口"),
      );
    } catch (error) {
      setStatus(t("读取窗口列表失败：{msg}", { msg: describeError(error) }));
    }
  }, [loadTargetWindows, syncOverlayVisible]);

  const recordPresetUse = useCallback((index: number) => {
    const current = settingsRef.current;
    const preset = current.presets[index];
    if (!preset) return;
    preset.usageCount += 1;
    let presets = current.presets;
    if (current.presetSort === "usage") {
      presets = sortPresets(presets, "usage");
    }
    syncSettingsState({ ...current, presets });
    save({ ...current, presets });
    broadcast({ ...current, presets });
  }, [syncSettingsState, save, broadcast]);

  // --- Preset editing ----------------------------------------------------------
  const addOrUpdatePreset = useCallback((bpm: number | null, width: number, index: number | "new") => {
    const current = settingsRef.current;
    const presets = current.presets.map((preset) => ({ ...preset }));
    const roundedWidth = clampPresetWidth(width);
    const roundedBpm = bpm === null ? null : clampPresetBpm(bpm);
    const name = roundedBpm === null ? "自定义" : String(roundedBpm);
    if (index === "new") {
      presets.push({ bpm: roundedBpm, name, width: roundedWidth, usageCount: 0, positionLocked: false });
    } else {
      const existing = presets[index];
      if (!existing) return;
      presets[index] = { ...existing, bpm: roundedBpm, name, width: roundedWidth };
    }
    syncSettingsState({ ...current, presets });
    save({ ...current, presets });
    broadcast({ ...current, presets });
    setPresetsExpanded(presets.length > 10);
  }, [syncSettingsState, save, broadcast]);

  // Language set to "follow the system": when Windows reports a new UI language the
  // shell re-renders in place, the same way an explicit pick does.
  useEffect(() => {
    if (settings.language !== "system") return;
    const onLanguageChange = () => {
      const next = detectSystemLanguage();
      if (next === getLocale()) return;
      setLocale(next);
    };
    window.addEventListener("languagechange", onLanguageChange);
    return () => window.removeEventListener("languagechange", onLanguageChange);
  }, [settings.language]);

  const setLanguage = useCallback((language: LanguageMode) => {
    const merged: Settings = { ...settingsRef.current, language };
    syncSettingsState(merged);
    save(merged);
    broadcast(merged);
    // No reload: every label already reads t() while rendering and the i18n store
    // notifies subscribers, so the window swaps words in place. Reloading here used
    // to repaint the dark shell for a frame before the light theme came back.
    setLocale(resolveLanguage(language));
  }, [syncSettingsState, save, broadcast]);

  const updatePresetBpm = useCallback((index: number, bpmText: string) => {
    const current = settingsRef.current;
    const parsed = Math.round(Number(bpmText));
    const bpm = Number.isInteger(parsed) && parsed >= PRESET_BPM_MIN && parsed <= PRESET_BPM_MAX
      ? parsed
      : null;
    const presets = current.presets.map((preset, i) =>
      i === index
        ? { ...preset, bpm, name: bpm === null ? preset.name : String(bpm) }
        : preset,
    );
    syncSettingsState({ ...current, presets });
    save({ ...current, presets });
    broadcast({ ...current, presets });
  }, [syncSettingsState, save, broadcast]);

  const updatePresetWidth = useCallback((index: number, width: number) => {
    const current = settingsRef.current;
    const presets = current.presets.map((preset, i) =>
      i === index ? { ...preset, width: clampPresetWidth(width) } : preset,
    );
    syncSettingsState({ ...current, presets });
    save({ ...current, presets });
    broadcast({ ...current, presets });
  }, [syncSettingsState, save, broadcast]);

  const deletePreset = useCallback((index: number) => {
    const current = settingsRef.current;
    const presets = current.presets.filter((_, i) => i !== index);
    syncSettingsState({ ...current, presets });
    save({ ...current, presets });
    broadcast({ ...current, presets });
  }, [syncSettingsState, save, broadcast]);

  const togglePresetLock = useCallback((index: number) => {
    const current = settingsRef.current;
    const presets = current.presets.map((preset, i) =>
      i === index ? { ...preset, positionLocked: !preset.positionLocked } : preset,
    );
    syncSettingsState({ ...current, presets });
    save({ ...current, presets });
    broadcast({ ...current, presets });
  }, [syncSettingsState, save, broadcast]);

  const resortPresets = useCallback((mode: PresetSortMode) => {
    const current = settingsRef.current;
    const presets = sortPresets(current.presets, mode);
    syncSettingsState({ ...current, presets, presetSort: mode });
    save({ ...current, presets, presetSort: mode });
    broadcast({ ...current, presets, presetSort: mode });
  }, [syncSettingsState, save, broadcast]);

  /**
   * Copy the built-in width table into the toolbar as ordinary presets.
   *
   * The table already answers for every tempo, so this is for the first run: with
   * nothing in the toolbar the player has no shortcut to press. Tempos already
   * named keep their own width, so importing twice never overwrites an edit.
   */
  const importDefaultPresets = useCallback((rows: { bpm: number; width: number }[]) => {
    const current = settingsRef.current;
    const taken = new Set(current.presets.map((preset) => preset.bpm));
    const added = rows
      .filter((row) => !taken.has(row.bpm))
      .map((row) => ({
        bpm: row.bpm,
        name: String(row.bpm),
        width: clampPresetWidth(row.width),
        usageCount: 0,
        positionLocked: false,
      }));
    if (added.length === 0) return 0;
    const presets = [...current.presets, ...added];
    syncSettingsState({ ...current, presets });
    save({ ...current, presets });
    broadcast({ ...current, presets });
    setPresetsExpanded(true);
    return added.length;
  }, [syncSettingsState, save, broadcast]);

  // --- Actions -----------------------------------------------------------------
  const relaunchAsAdmin = useCallback(async () => {
    if (!isTauri) return;
    try {
      const started = await invokeTauri<boolean>(commands.relaunchAsAdmin);
      // The backend closes the current instance itself after the elevated
      // hand-off. If UAC was cancelled it returns false and we stay open.
      if (!started) setStatus(t("已取消提权，程序以普通权限继续运行"));
    } catch (error: unknown) {
      console.error(t("提权重启失败："), error);
      setStatus(t("提权重启失败"));
    }
  }, [setStatus]);

  const openPresetEditor = useCallback(() => {
    if (isTauri) {
      invokeTauri(commands.openPresetEditor, { target: null }).catch((error: unknown) => {
        console.error(t("打开预设编辑器失败："), error);
        setStatus(t("打开预设编辑器失败"));
      });
    } else {
      setPresetDialogOpen(true);
    }
  }, [setStatus]);

  const applyAction = useCallback((action: string) => {
    const current = settingsRef.current;
    switch (action) {
      case "toggle-overlay":
        void setOverlayVisible(!overlayVisibleRef.current);
        break;
      case "minimize-width":
        update({ width: MASK_WIDTH_MIN });
        setStatus(t("挡板宽度已缩至最短：20 px"));
        break;
      case "increase-width":
        if (selectedMaskRef.current && !current.locked) {
          update({ width: Math.min(MASK_WIDTH_MAX, current.width + 1) });
        }
        break;
      case "decrease-width":
        if (selectedMaskRef.current && !current.locked) {
          update({ width: Math.max(20, current.width - 1) });
        }
        break;
      case "toggle-lock":
        update({ locked: !current.locked });
        break;
      case "toggle-mini-toolbar":
        if (isTauri) invokeTauri(commands.toggleMiniToolbar).catch((error: unknown) => {
          console.error(t("切换悬浮条失败："), error);
        });
        break;
      case "add-preset":
        openPresetEditor();
        break;
      case "toggle-auto-shade": {
        // F4 flips the reader from anywhere, in game included. The backend owns the
        // switch and refuses to turn it on over a thin tempo table, so the refusal is
        // reported with the same wording the panel uses.
        if (!isTauri) break;
        const tempoPresets = current.presets.filter((preset) => preset.bpm !== null).length;
        void invokeTauri<{ enabled: boolean }>(commands.autoToggleEnabled)
          .then((snapshot) => {
            setStatus(
              snapshot.enabled
                ? t("已开启 BPM 自动挡屏")
                : t("已关闭 BPM 自动挡屏"),
            );
          })
          .catch((error: unknown) => {
            setStatus(
              String(error).includes("need-presets")
                ? t("自定义预设数量设置越多，密度越高，自动挡屏越精准")
                  + t("（当前 {n}/{need} 个曲速预设）", { n: tempoPresets, need: PRESETS_NEEDED })
                : t("切换 BPM 自动挡屏失败：{msg}", { msg: String(error) }),
            );
          });
        break;
      }
      case "toggle-ruler": {
        // The F4 switch pins both rulers on the shade edges until it is pressed
        // again, so the 300 px reference can be read in game without first
        // selecting a shade. It overrides the "auto show while selecting" setting
        // for as long as it is on, but never rewrites it.
        const hold = !rulerHoldRef.current;
        rulerHoldRef.current = hold;
        if (isTauri) emitTauri(events.rulerHold, hold).catch(() => undefined);
        setStatus(hold ? t("刻度已显示") : t("刻度已隐藏"));
        break;
      }
      default:
        break;
    }
  }, [update, setOverlayVisible, openPresetEditor]);

  const setShortcut = useCallback((action: ShortcutAction, binding: string) => {
    const current = settingsRef.current;
    const conflict = isBindableConflict(current.shortcuts, action, binding);
    if (conflict) {
      const label = SHORTCUT_LABELS[conflict as ShortcutAction] ?? conflict;
      setStatus(t("「{binding}」已被「{label}」占用，请更换其他组合", { binding, label: t(label) }));
      return false;
    }
    update({ shortcuts: { ...current.shortcuts, [action]: binding } });
    setStatus(t("{label}，已改为 {binding}", { label: t(SHORTCUT_LABELS[action]), binding }));
    return true;
  }, [update]);

  const applyPresetIndex = useCallback((index: number) => {
    const current = settingsRef.current;
    const preset = current.presets[index];
    if (!preset) return;
    update({ width: clampMaskWidth(preset.width) });
    showRulerTemporarily();
    recordPresetUse(index);
    setStatus(t("已应用预设：{width} px（{name}）", { width: preset.width, name: preset.name }));
  }, [update, showRulerTemporarily, recordPresetUse]);

  const runCompatCheck = useCallback(async () => {
    if (!isTauri) return;
    setCompatRunning(true);
    try {
      const report = await invokeTauri<CompatReport>(commands.runCompatCheck);
      setCompat(report);
    } catch (error: unknown) {
      console.error(t("兼容性检测失败："), error);
      setStatus(t("兼容性检测未完成，请稍后重试"));
    } finally {
      setCompatRunning(false);
    }
  }, []);

  const exportSettings = useCallback(async () => {
    if (!isTauri) return;
    try {
      const path = await invokeTauri<string | null>(commands.pickSettingsPath, { mode: "save" });
      if (!path) return;
      await invokeTauri(commands.exportSettings, { path });
      setStatus(t("配置已导出"));
    } catch (error: unknown) {
      console.error(t("导出配置失败："), error);
      setStatus(t("导出失败：{msg}", { msg: describeError(error) }));
    }
  }, []);

  const importSettings = useCallback(async () => {
    if (!isTauri) return;
    try {
      const selected = await invokeTauri<string | null>(commands.pickSettingsPath, {
        mode: "open",
      });
      if (!selected) return;
      const raw = await invokeTauri<unknown>(commands.importSettings, { path: selected });
      const next = normalizeSettings(raw);
      syncSettingsState(next);
      save(next);
      broadcast(next);
      setStatus(t("配置已导入，原设置已备份为 settings.backup.json"));
      void runCompatCheck();
    } catch (error: unknown) {
      console.error(t("导入配置失败："), error);
      setStatus(t("导入失败：{msg}", { msg: describeError(error) }));
    }
  }, [broadcast, runCompatCheck, save, syncSettingsState]);

  // --- Boot: load persisted settings + register cross-window listeners ---------
  useEffect(() => {
    let cancelled = false;

    async function boot() {
      if (isTauri) {
        try {
          const saved = await invokeTauri<Settings | null>(commands.loadSettings);
          if (saved) {
            const normalized = normalizeSettings(saved);
            // People who already had settings before the guide existed should not
            // be greeted by it after upgrading.
            if (typeof (saved as { onboardingDone?: unknown }).onboardingDone !== "boolean") {
              normalized.onboardingDone = true;
            }
            if (normalized.presetSort === "width-ascending" || normalized.presetSort === "width-descending") {
              normalized.presets = sortPresets(normalized.presets, normalized.presetSort);
            }
            syncSettingsState(normalized);
            localStorage.setItem(STORAGE_KEY, JSON.stringify(normalized));
          }
          const admin = await invokeTauri<boolean>(commands.isRunningAsAdmin);
          if (!cancelled) setRunningAsAdmin(admin);
        } catch (error) {
          console.error(t("读取提权状态失败："), error);
        }
      }
      if (cancelled) return;
      save(settingsRef.current);
      broadcast(settingsRef.current);
      // Tell the BPM reader where the shade already sits: a shade left at its
      // shortest means the player is still picking a song, so the width the tempo
      // asks for has to wait for the match to start.
      if (isTauri) {
        void invokeTauri(commands.autoNoteShade, { width: settingsRef.current.width })
          .catch((error: unknown) => console.error(t("同步挡板宽度失败："), error));
      }
      void loadTargetWindows();
      // Let the overlay window report its scale factor first, so the DPI check
      // compares against the scale the masks are actually drawn at.
      setTimeout(() => void runCompatCheck(), 1200);
    }
    void boot();

    const unlisten: Array<() => void> = [];

    async function registerListeners() {
      if (!isTauri) return;
      unlisten.push(await listenTauri<string>(events.shortcutAction, (payload) => {
        if (captureState.active) return;
        if (settingsRef.current.shortcutsEnabled) applyAction(payload);
      }));
      unlisten.push(await listenTauri<string | null>(events.maskSelected, (payload) => {
        selectedMaskRef.current = payload;
        setSelectedMask(payload);
        setStatus(
        payload
          ? t("已选中{side}侧挡板，可用方向键微调", { side: payload === "left" ? t("左") : t("右") })
          : t("挡板未选中"),
      );
      }));
      unlisten.push(await listenTauri<{ width: number; height: number }>(events.interactionAdjusted, (payload) => {
        pendingInteractionAdjusted.current = payload;
        if (interactionAdjustFrame.current === null) {
          interactionAdjustFrame.current = requestAnimationFrame(() => {
            interactionAdjustFrame.current = null;
            const next = pendingInteractionAdjusted.current;
            pendingInteractionAdjusted.current = null;
            if (!next) return;
            update(next, false);
            schedulePersist();
          });
        }
      }));
      unlisten.push(await listenTauri<number>(events.widthControlAdjusted, (payload) => {
        if (!Number.isFinite(payload)) return;
        update({ width: clampMaskWidth(payload) });
      }));
      unlisten.push(await listenTauri<{ side: string; width: number }>(events.maskWidthDragged, (payload) => {
        if ((payload.side !== "left" && payload.side !== "right") || !Number.isFinite(payload.width)) return;
        if (selectedMaskRef.current !== payload.side) {
          selectedMaskRef.current = payload.side;
          setSelectedMask(payload.side);
        }
        pendingDragWidth.current = clampMaskWidth(payload.width);
        if (dragFrame.current === null) {
          dragFrame.current = requestAnimationFrame(() => {
            dragFrame.current = null;
            const width = pendingDragWidth.current;
            pendingDragWidth.current = null;
            if (width === null) return;
            update({ width }, false);
          });
        }
      }));
      unlisten.push(await listenTauri<{ side: string; width: number }>(events.maskWidthDragFinished, (payload) => {
        if ((payload.side !== "left" && payload.side !== "right") || !Number.isFinite(payload.width)) return;
        if (dragFrame.current !== null) {
          cancelAnimationFrame(dragFrame.current);
          dragFrame.current = null;
        }
        pendingDragWidth.current = null;
        selectedMaskRef.current = payload.side;
        setSelectedMask(payload.side);
        update({ width: clampMaskWidth(payload.width) });
      }));
      unlisten.push(await listenTauri<{ index: number; width: number }>(events.presetSelected, (payload) => {
        const preset = settingsRef.current.presets[payload.index];
        update({ width: payload.width });
        showRulerTemporarily();
        if (preset) recordPresetUse(payload.index);
        setStatus(t("已应用预设：{width} px", { width: payload.width }) + (preset ? `（${preset.name}）` : ""));
      }));
      unlisten.push(await listenTauri<number>(events.targetWindowPicked, async (payload) => {
        try {
          await invokeTauri(commands.selectTargetWindow, { handle: payload });
          overlayVisibleRef.current = true;
          syncOverlayVisible(true);
          await loadTargetWindows();
        } catch (error) {
          setStatus(t("设置游戏窗口失败：{msg}", { msg: describeError(error) }));
        }
      }));
      unlisten.push(await listenTauri<string>(events.trayAction, (payload) => {
        if (payload === "export-settings") { void exportSettings(); return; }
        if (payload === "import-settings") { void importSettings(); return; }
        applyAction(payload);
      }));
      unlisten.push(await listenTauri<number>(events.trayPreset, (payload) => {
        applyPresetIndex(payload);
      }));
      unlisten.push(await listenTauri<SettingsPush>(events.settings, (payload) => {
        // The other windows push the player's own settings — that is how a change
        // made in the toolbar reaches this window's file. A reader width is never
        // part of it, so it is dropped rather than merged in.
        const pushed: Record<string, unknown> = { ...payload };
        delete pushed.autoWidth;
        syncSettingsState({ ...settingsRef.current, ...pushed } as Settings);
        save(settingsRef.current);
      }));
    }
    void registerListeners();

    return () => {
      cancelled = true;
      unlisten.forEach((off) => off());
    };
  }, [applyAction, applyPresetIndex, broadcast, exportSettings, importSettings, loadTargetWindows, recordPresetUse, runCompatCheck, save, schedulePersist, showRulerTemporarily, syncSettingsState, update, syncOverlayVisible]);

  // --- Keyboard shortcuts -------------------------------------------------------
  useEffect(() => {
    const onKeyDown = (event: KeyboardEvent) => {
      const target = event.target;
      const isField = target instanceof HTMLInputElement
        || target instanceof HTMLSelectElement
        || target instanceof HTMLTextAreaElement;
      if (!isTauri && event.key === "F12") {
        event.preventDefault();
        applyAction("toggle-mini-toolbar");
        return;
      }
      if (!isTauri && settingsRef.current.shortcutsEnabled && event.ctrlKey && event.key.toLowerCase() === "n") {
        event.preventDefault();
        applyAction("add-preset");
        return;
      }
      if (!settingsRef.current.shortcutsEnabled || isField) return;
      // Esc shrinks the shade here too: the Rust keyboard hook only handles the key
      // while another program is in front, and a dialog keeps it for closing itself.
      if (!event.defaultPrevented && !captureState.active && document.body.dataset.modal !== "1"
        && matchesBinding(event, settingsRef.current.shortcuts.minimizeWidth)) {
        applyAction("minimize-width");
      }
      if (!isTauri && event.key === "F3") applyAction("toggle-overlay");
      // All four arrows resize the shades horizontally: up and right longer, down
      // and left shorter. Height is left to the Appearance page. This also runs in
      // Tauri: the global hook only nudges the shades while another program is in
      // front, so a selected shade has to be served here whenever one of the app's
      // own windows holds the keyboard — otherwise the key was swallowed silently.
      const wider = event.key === "ArrowUp" || event.key === "ArrowRight";
      const narrower = event.key === "ArrowDown" || event.key === "ArrowLeft";
      if (wider || narrower) {
        if (selectedMaskRef.current && !settingsRef.current.locked) {
          event.preventDefault();
          applyAction(wider ? "increase-width" : "decrease-width");
        } else if (isTauri && !selectedMaskRef.current && overlayVisibleRef.current) {
          // With no shade selected the arrows do nothing at all, which reads as a
          // broken shortcut. Say what is missing instead of staying silent.
          setStatus(t("先点选挡板两侧边缘，再用方向键调节"));
        }
      }
      if (matchesBinding(event, settingsRef.current.shortcuts.toggleLock)) applyAction("toggle-lock");
    };
    window.addEventListener("keydown", onKeyDown);
    return () => window.removeEventListener("keydown", onKeyDown);
  }, [applyAction]);

  // Re-run the compatibility check whenever the shades become live, so picking a
  // window or showing the overlay refreshes the DPI / fullscreen verdict.
  useEffect(() => {
    if (!overlayVisible) return;
    const timer = setTimeout(() => void runCompatCheck(), 800);
    return () => clearTimeout(timer);
  }, [overlayVisible, runCompatCheck]);

  const pickWindow = useCallback(() => {
    if (!isTauri) return;
    invokeTauri(commands.startWindowPicker).catch((error: unknown) => {
      setStatus(t("启动窗口点选失败：{msg}", { msg: describeError(error) }));
    });
  }, []);

  return {
    settings,
    targetWindows,
    overlayVisible,
    selectedMask,
    runningAsAdmin,
    compat,
    compatRunning,
    activePage,
    setActivePage,
    activeSub,
    setActiveSub,
    presetsExpanded,
    setPresetsExpanded,
    presetDialogOpen,
    actions: {
      update,
    setLanguage,
      schedulePersist,
      setOverlayVisible,
      loadTargetWindows,
      refreshTargetWindows,
      selectTargetWindow,
      applyAction,
      pickWindow,
      addOrUpdatePreset,
      updatePresetBpm,
      updatePresetWidth,
      deletePreset,
      togglePresetLock,
      resortPresets,
      importDefaultPresets,
      showRulerTemporarily,
      setStatus,
      setPresetDialogOpen,
      openPresetEditor,
      relaunchAsAdmin,
      setShortcut,
      applyPresetIndex,
      runCompatCheck,
      exportSettings,
      importSettings,
    },
  };
}
