// Mini floating toolbar: preset shortcuts + width slider, rebuilt on the liquid-glass kit so it
// matches the main window instead of being a hand-styled bar. Native DOM is gone; the window
// still has to behave like a real desktop widget — it drags by its handle, resizes by its
// corner, folds its presets to whatever fits and grows by a row when unfolded.

import { useCallback, useEffect, useLayoutEffect, useReducer, useRef, useState, type PointerEvent as ReactPointerEvent } from "react";
import { createRoot } from "react-dom/client";
import { LogicalSize } from "@tauri-apps/api/dpi";
import { getCurrentWindow } from "@tauri-apps/api/window";
import { GlassButton } from "@/components/liquid-glass";
import { RangeSlider } from "@/components/liquid-glass/controls/RangeSlider";
import { createSettingsStore } from "@/shared/settings-store";
import type { AutoReading } from "@/shared/auto-bpm";
import { clampMaskWidth, MASK_WIDTH_MAX, MASK_WIDTH_MIN, sortPresets, type PresetSortMode, type SettingsPush } from "@/shared/settings";
import { installDesktopShell } from "@/shared/desktop-shell";
import { commands, emitTauri, events, invokeTauri, isTauri, listenTauri } from "@/shared/tauri";
import "./app.css";
import "./mini-toolbar.css";
import { subscribeLocale, t } from "./shared/i18n";

// A desktop window: no text selection, no context menu, no browser hotkeys.
installDesktopShell();

const store = createSettingsStore();
const settings = store.settings;

/** Chip tile and the gap the presets row lays them out with (see mini-toolbar.css). */
const CHIP = 42;
const CHIP_GAP = 5;
/** One row never shows more than this many presets; the rest wait behind the counter. */
const MAX_PER_ROW = 10;
/** The window never gets smaller than its two rows. */
const MIN_HEIGHT = 104;
/** After this long without an interaction the slab fades back so it stops competing
 *  with the game; any pointer movement or shade adjustment brings it back. */
const IDLE_AFTER_MS = 5000;

/** Vertical metrics of the slab, mirrored from mini-toolbar.css. */
const BAR_PADDING_Y = 20; // 10 top + 10 bottom
const ROW_GAP = 5;
const MAIN_ROW_MIN = 52; // a single row is slightly taller than a chip
const SLIDER_ROW = 27;
/** Vertical padding of the presets area: headroom for the 1 px hover lift, mirrored from the CSS. */
const PRESETS_PAD_Y = 4;

/** Height of the preset area for `rows` unfolded rows of chips. */
function rowsHeight(rows: number): number {
  if (rows <= 1) return MAIN_ROW_MIN;
  return rows * CHIP + (rows - 1) * CHIP_GAP + PRESETS_PAD_Y * 2;
}

/** The window height that shows `rows` preset rows plus the pinned width row, and nothing more. */
function windowHeightFor(rows: number): number {
  return Math.max(MIN_HEIGHT, BAR_PADDING_Y + rowsHeight(Math.max(1, rows)) + ROW_GAP + SLIDER_ROW);
}

function MiniToolbar() {
  // The store holds one mutable settings object shared with the other windows; a tick keeps
  // React in step with it after every mutation instead of duplicating it into component state.
  const [, refresh] = useReducer((n: number) => n + 1, 0);

  const barRef = useRef<HTMLDivElement>(null);
  const mainRowRef = useRef<HTMLDivElement>(null);
  const sliderRowRef = useRef<HTMLDivElement>(null);
  const presetsRef = useRef<HTMLDivElement>(null);

  const [avail, setAvail] = useState(0);
  const [expanded, setExpanded] = useState(false);
  const [dragging, setDragging] = useState<number | null>(null);
  const [dragOver, setDragOver] = useState<number | null>(null);

  // Idle: the slab fades back after a few seconds without an interaction, and wakes on the
  // next pointer move, click, wheel, focus or shade adjustment pushed from another window.
  // The timeout is a preference: with it off the slab simply stays at full strength.
  const [idle, setIdle] = useState(false);
  const idleTimer = useRef<ReturnType<typeof setTimeout> | null>(null);
  const idleEnabled = settings.miniToolbarIdleTimeout !== false;

  const wake = useCallback(() => {
    setIdle(false);
    if (idleTimer.current !== null) clearTimeout(idleTimer.current);
    idleTimer.current = null;
    // Read from the live settings object rather than a captured value: the switch can
    // be flipped from the main window while this one is already running.
    if (!store.settings.miniToolbarIdleTimeout) return;
    idleTimer.current = setTimeout(() => {
      idleTimer.current = null;
      setIdle(true);
    }, IDLE_AFTER_MS);
  }, []);

  useEffect(() => {
    wake();
    const signals = ["pointermove", "pointerdown", "pointerenter", "wheel", "keydown", "focus"] as const;
    const handler = () => wake();
    signals.forEach((name) => window.addEventListener(name, handler, { passive: true }));
    // Reopening the window with F12 must not bring it back already dimmed.
    const onVisibility = () => {
      if (document.visibilityState !== "hidden") wake();
    };
    document.addEventListener("visibilitychange", onVisibility);
    return () => {
      signals.forEach((name) => window.removeEventListener(name, handler));
      document.removeEventListener("visibilitychange", onVisibility);
      if (idleTimer.current !== null) clearTimeout(idleTimer.current);
      idleTimer.current = null;
    };
  }, [wake, idleEnabled]);

  // The settings push re-applies the locale in the store; this redraws the labels.
  useEffect(() => subscribeLocale(refresh), []);

  const suppressClick = useRef(false);
  const persistTimer = useRef<ReturnType<typeof setTimeout> | null>(null);
  const adjustedTimer = useRef<ReturnType<typeof setTimeout> | null>(null);
  const positionTimer = useRef<ReturnType<typeof setTimeout> | null>(null);
  const firstFit = useRef(true);

  // How many chips fit is read from the live row width rather than only from state, so a resize
  // that the observer has not reported yet can never leave one chip too many in the line.
  const rowWidth = presetsRef.current?.clientWidth || avail;
  // What the shades are showing: the reader's width while it holds them, the
  // player's own otherwise. `settings.width` stays the player's either way.
  const shadeWidth = store.shadeWidth();
  const fit = Math.max(1, Math.min(MAX_PER_ROW, Math.floor((rowWidth + CHIP_GAP) / (CHIP + CHIP_GAP))));
  const total = settings.presets.length;
  const overflow = total > fit;
  const visible = expanded ? total : Math.min(total, fit);
  /** Rows of chips the presets area shows: 1 folded, as many as the presets need unfolded. */
  const presetRows = expanded ? Math.max(1, Math.ceil(total / Math.max(1, fit))) : 1;

  const commit = useCallback(() => {
    store.save();
    store.broadcast();
    refresh();
  }, []);

  // ---- Width -----------------------------------------------------------------
  const onWidthChange = useCallback((next: number) => {
    settings.width = clampMaskWidth(next);
    // The player has taken the width back from the reader with this gesture.
    store.setDisplayWidth(null);
    store.broadcast();
    if (isTauri) emitTauri(events.temporaryRuler).catch(() => undefined);
    if (persistTimer.current !== null) clearTimeout(persistTimer.current);
    persistTimer.current = setTimeout(() => {
      persistTimer.current = null;
      store.save();
    }, 180);
    // The main window hears the finished gesture, not every pixel of it.
    if (isTauri) {
      if (adjustedTimer.current !== null) clearTimeout(adjustedTimer.current);
      adjustedTimer.current = setTimeout(() => {
        adjustedTimer.current = null;
        emitTauri(events.widthControlAdjusted, settings.width).catch((error: unknown) => {
          console.error(t("同步滑块挡板宽度失败："), error);
        });
      }, 200);
    }
    refresh();
  }, []);

  const applyPreset = (index: number, width: number) => {
    if (isTauri) {
      emitTauri(events.presetSelected, { index, width }).catch((error: unknown) => {
        console.error(t("应用宽度预设失败："), error);
      });
      return;
    }
    settings.width = width;
    store.setDisplayWidth(null);
    commit();
  };

  // Double-clicking an unlocked chip opens that preset in the frameless editor, so a
  // name or width can be fixed without hunting for Ctrl + N and the picker. Locked
  // presets stay a single click: their whole point is not to be touched by accident.
  const editPreset = (index: number) => {
    if (!isTauri) return;
    invokeTauri(commands.openPresetEditor, { target: index }).catch((error: unknown) => {
      console.error(t("打开预设编辑器失败："), error);
    });
  };

  const toggleLock = (index: number) => {
    const preset = settings.presets[index];
    if (!preset) return;
    preset.positionLocked = !preset.positionLocked;
    commit();
  };

  const toggleSort = () => {
    const mode: PresetSortMode = settings.presetSort === "width-descending" ? "width-ascending" : "width-descending";
    settings.presets = sortPresets(settings.presets, mode);
    settings.presetSort = mode;
    commit();
  };

  const movePreset = (from: number, to: number) => {
    const presets = settings.presets;
    if (
      from < 0 || to < 0 || from >= presets.length || to >= presets.length
      || from === to || presets[from].positionLocked || presets[to].positionLocked
    ) return;
    // Locked presets keep their slot; the unlocked ones trade places among the rest.
    const slots = presets.map((preset, position) => (preset.positionLocked ? -1 : position)).filter((position) => position >= 0);
    const movable = slots.map((position) => presets[position]);
    const fromSlot = slots.indexOf(from);
    const toSlot = slots.indexOf(to);
    if (fromSlot < 0 || toSlot < 0) return;
    const [moved] = movable.splice(fromSlot, 1);
    if (!moved) return;
    movable.splice(toSlot, 0, moved);
    slots.forEach((position, index) => { presets[position] = movable[index]; });
    settings.presetSort = "manual";
    commit();
  };

  // ---- Drag a chip onto another slot to reorder -------------------------------
  const beginChipDrag = (event: ReactPointerEvent<HTMLDivElement>, index: number) => {
    if (event.button !== 0) return;
    const preset = settings.presets[index];
    if (!preset || preset.positionLocked) return;
    if (event.target instanceof Element && event.target.closest(".mini-lock")) return;

    const pointerId = event.pointerId;
    const startX = event.clientX;
    const startY = event.clientY;
    let active = false;

    const slotUnder = (x: number, y: number): number | null => {
      const hit = document.elementFromPoint(x, y)?.closest<HTMLElement>("[data-chip-index]");
      const slot = Number(hit?.dataset.chipIndex);
      return Number.isInteger(slot) && hit ? slot : null;
    };

    const move = (moveEvent: PointerEvent) => {
      if (moveEvent.pointerId !== pointerId) return;
      if (!active && Math.hypot(moveEvent.clientX - startX, moveEvent.clientY - startY) < 5) return;
      if (!active) {
        active = true;
        setDragging(index);
      }
      const slot = slotUnder(moveEvent.clientX, moveEvent.clientY);
      setDragOver(slot !== null && slot !== index ? slot : null);
    };

    const stop = (upEvent: PointerEvent) => {
      if (upEvent.pointerId !== pointerId) return;
      document.removeEventListener("pointermove", move);
      document.removeEventListener("pointerup", stop);
      document.removeEventListener("pointercancel", stop);
      setDragging(null);
      setDragOver(null);
      if (active) {
        // Let the drop finish before the button's own click would apply the preset.
        suppressClick.current = true;
        setTimeout(() => { suppressClick.current = false; }, 0);
      }
      const slot = slotUnder(upEvent.clientX, upEvent.clientY);
      if (!active || slot === null) return;
      movePreset(index, slot);
    };

    document.addEventListener("pointermove", move);
    document.addEventListener("pointerup", stop);
    document.addEventListener("pointercancel", stop);
  };

  // ---- Window: fit its height to the rows ------------------------------------
  const setWindowHeight = useCallback(async (height: number) => {
    if (!isTauri) return;
    try {
      const win = getCurrentWindow();
      const factor = await win.scaleFactor();
      const size = await win.innerSize();
      const current = size.height / factor;
      if (Math.abs(current - height) <= 1) return;
      await win.setSize(new LogicalSize(size.width / factor, height));
    } catch (error) {
      console.error(t("自适应悬浮条高度失败："), error);
    }
  }, []);

  // The height is derived from the row count rather than measured, so a resize that the browser
  // has not reported yet can never leave the window one row short of its content.
  const fitWindow = useCallback(() => {
    void setWindowHeight(windowHeightFor(presetRows));
  }, [presetRows, setWindowHeight]);

  // Unfold after the window has grown, fold before it shrinks: the pinned width row never has to
  // give up space, and the window is never taller than what the folded bar needs.
  const toggleExpanded = useCallback(async () => {
    if (expanded) {
      setExpanded(false);
      requestAnimationFrame(() => {
        requestAnimationFrame(() => { void setWindowHeight(windowHeightFor(1)); });
      });
      return;
    }
    await setWindowHeight(windowHeightFor(Math.max(1, Math.ceil(total / Math.max(1, fit)))));
    setExpanded(true);
  }, [expanded, total, fit, setWindowHeight]);

  // The presets row is the only part that decides how many chips show, so its measured width is
  // kept fresh three ways: after every render (self-correcting), on any element resize, and on
  // the window's own resize.
  const measureRow = useCallback(() => {
    const el = presetsRef.current;
    if (el) setAvail(el.clientWidth);
  }, []);

  useLayoutEffect(() => {
    measureRow();
  });

  useEffect(() => {
    const el = presetsRef.current;
    if (!el) return;
    const observer = new ResizeObserver(measureRow);
    observer.observe(el);
    window.addEventListener("resize", measureRow);
    return () => {
      observer.disconnect();
      window.removeEventListener("resize", measureRow);
    };
  }, [measureRow]);

  // Unfolding grows the window by whole rows; folding takes it back.
  useLayoutEffect(() => {
    if (firstFit.current) {
      firstFit.current = false;
      return;
    }
    fitWindow();
  }, [expanded, fitWindow]);

  // Extra presets or a narrower bar while unfolded: keep the last row visible.
  useLayoutEffect(() => {
    if (!expanded) return;
    fitWindow();
  }, [expanded, fit, total, fitWindow]);

  // ---- Window: persistence and resize feedback -------------------------------
  useEffect(() => {
    if (!isTauri) return;
    const win = getCurrentWindow();
    let disposed = false;
    const disposers: Array<() => void> = [];

    void win.onMoved(({ payload }) => {
      settings.miniToolbarPosition = { x: payload.x, y: payload.y };
      if (positionTimer.current !== null) clearTimeout(positionTimer.current);
      positionTimer.current = setTimeout(() => {
        positionTimer.current = null;
        // The bar owns this key: patch it in the settings file instead of saving the
        // whole document, whose file copy deliberately wins over the caller's.
        void invokeTauri(commands.saveMiniToolbarPosition, { x: payload.x, y: payload.y })
          .catch((error: unknown) => console.error(t("保存悬浮条位置失败："), error));
        store.broadcast();
      }, 180);
    }).then((fn) => { if (disposed) fn(); else disposers.push(fn); });

    return () => {
      disposed = true;
      disposers.forEach((fn) => fn());
    };
  }, []);

  // ---- Other windows push settings; this one follows -------------------------
  useEffect(() => {
    if (!isTauri) return;
    let disposed = false;
    let off: (() => void) | undefined;
    void listenTauri<SettingsPush>(events.settings, (payload) => {
      // A width or height change means the shades were just nudged (arrow keys, slider,
      // preset or edge drag), so the bar should be readable again. A width the reader
      // is holding comes beside the settings and is drawn, not adopted: this window's
      // copy keeps the player's own width, so its next save can not write 20 px back.
      const drawn = typeof payload.autoWidth === "number" ? payload.autoWidth : null;
      const shadesAdjusted = (drawn ?? payload.width) !== store.shadeWidth()
        || payload.height !== settings.height;
      const pushed: Record<string, unknown> = { ...payload };
      delete pushed.autoWidth;
      Object.assign(settings, pushed);
      store.setDisplayWidth(drawn);
      refresh();
      if (shadesAdjusted) wake();
    }).then((fn) => { if (disposed) fn(); else off = fn; });
    return () => {
      disposed = true;
      off?.();
    };
  }, [wake]);

  useEffect(() => {
    void store.load().then(() => refresh());
  }, []);

  // ---- BPM reader readout ----------------------------------------------------
  // One pill at the right end of the main row: the tempo the reader last saw and the
  // width it is holding for the match. Read-only, so checking a reading in game never
  // moves the bar or the shade.
  const [reading, setReading] = useState<{
    bpm: number | null;
    width: number | null;
    armed: number | null;
    enabled: boolean;
  }>({ bpm: null, width: null, armed: null, enabled: false });

  useEffect(() => {
    if (!isTauri) return;
    let disposed = false;
    const stops: Array<() => void> = [];
    type Snapshot = { bpm: number | null; width: number | null; armed: number | null; enabled: boolean };
    void invokeTauri<Snapshot>(commands.autoSnapshot)
      .then((snap) => {
        if (disposed) return;
        setReading({ bpm: snap.bpm, width: snap.width, armed: snap.armed, enabled: snap.enabled });
      })
      .catch(() => undefined);
    void listenTauri<AutoReading>(events.autoBpm, (payload) => {
      setReading((previous) => ({ ...previous, bpm: payload.bpm, width: payload.width }));
    }).then((stop) => stops.push(stop));
    void listenTauri<{ armed: number | null }>(events.autoArmed, (payload) => {
      setReading((previous) => ({ ...previous, armed: payload.armed }));
    }).then((stop) => stops.push(stop));
    void listenTauri<{ enabled: boolean }>(events.autoEnabled, (payload) => {
      setReading((previous) => ({ ...previous, enabled: payload.enabled }));
    }).then((stop) => stops.push(stop));
    return () => {
      disposed = true;
      stops.forEach((stop) => stop());
    };
  }, []);

  // ---- Resize handle (bottom-right corner) -----------------------------------
  // The bar is dragged by its handle. Doing it here rather than with Chromium's
  // `app-region: drag` keeps the grab cursor: a caption region always reports the
  // default arrow, whatever the CSS asks for.
  const beginBarDrag = (event: ReactPointerEvent<HTMLDivElement>) => {
    if (event.button !== 0 || !isTauri) return;
    void getCurrentWindow().startDragging().catch(() => undefined);
  };

  // ---- Resize handle (bottom-right corner) -----------------------------------
  const beginResize = async (event: ReactPointerEvent<HTMLDivElement>) => {
    event.preventDefault();
    event.stopPropagation();
    if (!isTauri) return;
    const handle = event.currentTarget;
    const pointerId = event.pointerId;
    try {
      const win = getCurrentWindow();
      const factor = await win.scaleFactor();
      const size = await win.innerSize();
      const start = {
        x: event.clientX,
        width: size.width / factor,
      };
      let active = true;
      try {
        handle.setPointerCapture(pointerId);
      } catch {
        /* pointer capture unavailable; window-level listeners still track the drag */
      }
      const applySize = (moveEvent: PointerEvent) => {
        if (!active || moveEvent.pointerId !== pointerId) return;
        // The grip widens the bar only: the height belongs to the content, so the width row
        // keeps its place and the slab never leaves empty glass behind.
        void win
          .setSize(new LogicalSize(Math.max(566, start.width + moveEvent.clientX - start.x), windowHeightFor(presetRows)))
          .catch((error: unknown) => console.error(t("调整悬浮条大小失败："), error));
      };
      const stop = (upEvent: PointerEvent) => {
        if (upEvent.pointerId !== pointerId) return;
        active = false;
        window.removeEventListener("pointermove", applySize);
        window.removeEventListener("pointerup", stop);
        window.removeEventListener("pointercancel", stop);
        if (handle.hasPointerCapture(pointerId)) handle.releasePointerCapture(pointerId);
      };
      window.addEventListener("pointermove", applySize);
      window.addEventListener("pointerup", stop);
      window.addEventListener("pointercancel", stop);
    } catch (error) {
      console.error(t("开始调整悬浮条大小失败："), error);
    }
  };

  const ascending = settings.presetSort === "width-ascending";

  return (
    <div className="mini-bar" ref={barRef} data-expanded={expanded ? "true" : "false"} data-idle={idle ? "true" : "false"}>
      <div className="mini-row mini-row-main" ref={mainRowRef}>
        <div
          className="mini-brand"
          aria-label={t("拖动悬浮条")}
          title={t("宽度预设 · 拖动可移动悬浮条")}
          onPointerDown={beginBarDrag}
        >
          <span className="mini-grip" aria-hidden="true">
            <i /><i /><i /><i /><i /><i />
          </span>
          <span className="mini-brand-text">
            <b>BEATUP</b>
            <b>SHADE</b>
          </span>
        </div>

        <span className="mini-divider" aria-hidden="true" />

        <div className="mini-presets" ref={presetsRef}>
          {settings.presets.map((preset, index) => {
            const active = preset.width === shadeWidth;
            return (
              <div
                key={`${index}-${preset.name}-${preset.width}`}
                className="mini-chip"
                data-chip-index={index}
                data-dragging={dragging === index ? "true" : undefined}
                data-drop={dragOver === index ? "true" : undefined}
                data-active={active ? "true" : undefined}
                hidden={index >= visible}
                onPointerDown={(event) => beginChipDrag(event, index)}
                onDoubleClick={(event) => {
                  if (preset.positionLocked || suppressClick.current) return;
                  if (event.target instanceof Element && event.target.closest(".mini-lock")) return;
                  event.preventDefault();
                  editPreset(index);
                }}
              >
                {/* A plain tile, not a GlassButton: the kit's glass layer draws its silhouette for a
                    pill and inflates past the 42 px host, so the clip of that host flattened the top
                    corners. The tile is painted in CSS instead and keeps its rounded top at every DPI. */}
                <button
                  type="button"
                  className={`mini-chip-face${active ? " accent-fill" : ""}`}
                  aria-pressed={active}
                  aria-label={t("{name}，{width} 像素", { name: t(preset.name || "预设"), width: preset.width })}
                  title={
                    preset.positionLocked
                      ? t("{name} · {width} px", { name: t(preset.name || "预设"), width: preset.width })
                      : `${t("{name} · {width} px", { name: t(preset.name || "预设"), width: preset.width })} · ${t("双击编辑")}`
                  }
                  onClick={() => {
                    if (suppressClick.current) {
                      suppressClick.current = false;
                      return;
                    }
                    applyPreset(index, preset.width);
                  }}
                >
                  <span className="mini-chip-text">
                    <span className="mini-chip-name">{t(preset.name || "预设")}</span>
                    <span className="mini-chip-px">{preset.width}px</span>
                  </span>
                </button>

                <button
                  type="button"
                  className="mini-lock"
                  data-locked={preset.positionLocked ? "true" : "false"}
                  title={preset.positionLocked ? t("解锁此预设位置") : t("锁定此预设位置")}
                  aria-label={
        preset.positionLocked
          ? t("解锁 {name} 的位置", { name: t(preset.name || "预设") })
          : t("锁定 {name} 的位置", { name: t(preset.name || "预设") })
      }
                  aria-pressed={preset.positionLocked}
                  onClick={(event) => {
                    event.stopPropagation();
                    toggleLock(index);
                  }}
                >
                  <i aria-hidden="true" />
                </button>
              </div>
            );
          })}
        </div>

        <div className="mini-actions">
          {reading.enabled && (
            <span
              className="mini-reading"
              title={t("识别读数：曲速 → 预备宽度")}
              aria-live="off"
            >
              {reading.bpm === null
                ? "—"
                : `${reading.bpm} → ${reading.armed ?? reading.width ?? "—"}`}
            </span>
          )}
          <GlassButton
            size="sm"
            material="tinted"
            className="mini-pill bg-[color:var(--fill-2)] text-[color:var(--tx-hi)]"
            title={ascending ? t("当前按宽度升序，点击改为降序") : t("当前按宽度降序，点击改为升序")}
            aria-label={ascending ? t("排序为升序，点击改为降序") : t("排序为降序，点击改为升序")}
            onClick={toggleSort}
          >
            {ascending ? t("升序") : t("降序")}
          </GlassButton>
          {overflow && (
            <GlassButton
              size="sm"
              material="tinted"
              className="mini-pill mini-pill-count bg-[color:var(--fill-2)] text-[color:var(--tx-hi)]"
              title={expanded ? t("收起隐藏其余预设") : t("展开显示全部预设")}
              aria-label={expanded ? t("收起隐藏其余预设") : t("展开显示全部预设")}
              aria-expanded={expanded}
              onClick={() => void toggleExpanded()}
            >
              {expanded ? t("收起") : `+${total - fit}`}
            </GlassButton>
          )}
        </div>
      </div>

      <div className="mini-row mini-row-slider" ref={sliderRowRef}>
        <span className="mini-label">{t("挡板宽度")}</span>
        <div className="mini-slider">
          <RangeSlider
            size="sm"
            label=""
            showValue={false}
            startIcon="none"
            endIcon="none"
            min={MASK_WIDTH_MIN}
            max={MASK_WIDTH_MAX}
            step={1}
            value={shadeWidth}
            onChange={onWidthChange}
            color="#8b7bff"
          />
        </div>
        <span className="mini-value" aria-live="off">{shadeWidth} px</span>
      </div>

      <div
        className="mini-resize"
        role="presentation"
        aria-label={t("拖动调整悬浮条宽度")}
        title={t("拖动调整悬浮条宽度")}
        onPointerDown={(event) => void beginResize(event)}
      />
    </div>
  );
}

const container = document.getElementById("root");
if (!container) throw new Error("Root container #root not found");
createRoot(container).render(<MiniToolbar />);
