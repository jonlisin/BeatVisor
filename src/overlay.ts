// Overlay window: the symmetric on-screen shade masks. Native DOM, kept as-is.

import { getCurrentWindow } from "@tauri-apps/api/window";
import { createSettingsStore } from "./shared/settings-store";
import { applySettingsToRoot, clampMaskWidth, type PickerHighlight, type SettingsPush } from "./shared/settings";
import { installDesktopShell } from "./shared/desktop-shell";
import {
  invokeTauri,
  listenTauri,
  emitTauri,
  commands,
  events,
  isTauri,
} from "./shared/tauri";

// Overlay: no text selection, no native context menu on the shade chrome.
installDesktopShell();

const root = document.documentElement;
const store = createSettingsStore();
const settings = store.settings;

document.body.classList.add("overlay-mode");
root.classList.add("overlay-mode");

// --- Width easing ------------------------------------------------------------
// The reader's widths arrive as single jumps — a song's tempo lands at once and a
// finished song pulls the shade back to its shortest — and a jump reads as a
// glitch on a shade that sits over the game for minutes. The easing happens here
// rather than in the settings window because this window is the one the game does
// not cover: its animation frames keep running while the other window's are
// throttled, which is exactly why the jump used to survive the trip to the screen.
let drawnWidth = settings.width;
let easeFrame: number | null = null;
// Last width handed to the backend as "this is what is on screen". The backend turns
// clicks and arrow keys into width changes using this number, so it may only ever be
// a width that has finished drawing — never a request, never a frame mid-ease.
let reportedWidth: number | null = null;
// The system-wide "reduce motion" switch outranks the effect: a player who turned
// animation off gets the width change without movement.
const reducedMotion = window.matchMedia("(prefers-reduced-motion: reduce)");

const drawWidth = (width: number) => {
  root.style.setProperty("--mask-width", `${width}px`);
};

const reportSettledWidth = (width: number) => {
  if (!isTauri || reportedWidth === width) return;
  reportedWidth = width;
  invokeTauri(commands.autoSettleWidth, { width }).catch((error: unknown) => {
    console.error("同步挡板实际宽度失败：", error);
  });
};

/**
 * Tell the backend where the shade is gliding to.
 *
 * Only the arrow step uses this: pressing an arrow mid-glide must add one pixel to
 * the width the shade is about to reach, not to the one it has already left.
 */
const reportHeadingWidth = (width: number) => {
  if (!isTauri) return;
  invokeTauri(commands.autoHeadWidth, { width }).catch((error: unknown) => {
    console.error("同步挡板目标宽度失败：", error);
  });
};

const cancelWidthEase = () => {
  if (easeFrame !== null) {
    cancelAnimationFrame(easeFrame);
    easeFrame = null;
  }
};

/** Report the width on screen, without motion, and stop any ease in flight. */
const settleWidth = (width: number) => {
  cancelWidthEase();
  drawnWidth = width;
  drawWidth(width);
  reportSettledWidth(width);
};

/**
 * Glide to a width instead of landing on it.
 *
 * Longer moves take proportionally longer, up to a ceiling: a 180 px retraction and
 * a 12 px correction should not take the same time, and neither should drag behind
 * the music. A new target always starts from where the shade really is, so two
 * songs in quick succession do not fight.
 */
const easeWidthTo = (target: number) => {
  cancelWidthEase();
  const from = drawnWidth;
  if (Math.abs(target - from) < 3 || reducedMotion.matches) {
    settleWidth(target);
    return;
  }
  const duration = Math.min(420, 200 + Math.abs(target - from) * 0.8);
  const started = performance.now();
  const step = () => {
    const progress = Math.min(1, (performance.now() - started) / duration);
    if (progress >= 1) {
      // Land on the exact width rather than a rounded frame of it.
      easeFrame = null;
      settleWidth(target);
      return;
    }
    // Ease-in-out: starting and ending slowly is what makes a shade look like it is
    // settling into place instead of being yanked.
    const eased = progress < 0.5
      ? 4 * progress ** 3
      : 1 - (-2 * progress + 2) ** 3 / 2;
    drawnWidth = Math.round(from + (target - from) * eased);
    drawWidth(drawnWidth);
    easeFrame = requestAnimationFrame(step);
  };
  easeFrame = requestAnimationFrame(step);
};

void store.load().then(() => settleWidth(store.shadeWidth()));

// --- Scale factor sync -------------------------------------------------------
const syncOverlayScaleFactor = (scaleFactor: number) => {
  invokeTauri(commands.setOverlayScaleFactor, { scaleFactor }).catch((error: unknown) => {
    console.error("同步挡板缩放比例失败：", error);
  });
};
if (isTauri) {
  void getCurrentWindow().scaleFactor().then(syncOverlayScaleFactor).catch((error: unknown) => {
    console.error("读取挡板缩放比例失败：", error);
  });
  void getCurrentWindow().onScaleChanged(({ payload }) => {
    syncOverlayScaleFactor(payload.scaleFactor);
  });
}

// --- Window picker highlight -------------------------------------------------
let pickerScaleFactor: number | null = null;
let pendingPickerHighlight: PickerHighlight | null = null;
let temporaryRulerTimer: ReturnType<typeof setTimeout> | null = null;
const pickerHighlight = document.querySelector<HTMLElement>("#window-picker-highlight");

const renderPickerHighlight = () => {
  if (!pickerHighlight || !pendingPickerHighlight || pickerScaleFactor === null) return;
  pickerHighlight.hidden = false;
  pickerHighlight.style.left = `${pendingPickerHighlight.left / pickerScaleFactor}px`;
  pickerHighlight.style.top = `${pendingPickerHighlight.top / pickerScaleFactor}px`;
  pickerHighlight.style.width = `${pendingPickerHighlight.width / pickerScaleFactor}px`;
  pickerHighlight.style.height = `${pendingPickerHighlight.height / pickerScaleFactor}px`;
};

const reportMaskDragging = (dragging: boolean) => {
  if (!isTauri) return;
  invokeTauri(commands.setMaskDragging, { dragging }).catch((error: unknown) => {
    console.error("同步挡板拖拽状态失败：", error);
  });
};

// --- Mask selection and resize handles ---------------------------------------
for (const mask of document.querySelectorAll<HTMLElement>(".screen-overlay .shade-mask")) {
  const side = mask.classList.contains("shade-mask-left") ? "left" : "right";
  const resizeHandle = mask.querySelector<HTMLElement>(".shade-resize-handle");

  mask.addEventListener("pointerdown", (event) => {
    if (event.target instanceof Element && event.target.closest(".shade-resize-handle")) return;
    if (settings.locked) return;
    if (isTauri) invokeTauri(commands.setSelectedMask, { side }).catch((error: unknown) => {
      console.error("选中挡板失败：", error);
    });
  });

  resizeHandle?.addEventListener("pointerdown", (event) => {
    if (settings.locked) return;
    event.preventDefault();
    event.stopPropagation();
    root.classList.toggle("mask-selected-left", side === "left");
    root.classList.toggle("mask-selected-right", side === "right");
    if (isTauri) invokeTauri(commands.setSelectedMask, { side }).catch((error: unknown) => {
      console.error("选中挡板失败：", error);
    });
    reportMaskDragging(true);

    // A hand on the edge outranks anything in flight: the ease stops where it is and
    // the drag takes over from the width that is really on screen.
    cancelWidthEase();
    settings.width = drawnWidth;

    const pointerId = event.pointerId;
    const startX = event.clientX;
    const startWidth = settings.width;
    let lastWidth = startWidth;
    let pendingWidth: number | null = null;
    let resizeFrame: number | null = null;

    const emitPendingWidth = () => {
      resizeFrame = null;
      if (pendingWidth === null) return;
      const width = pendingWidth;
      pendingWidth = null;
      settings.width = width;
      settleWidth(width);
      if (isTauri) emitTauri(events.maskWidthDragged, { side, width }).catch((error: unknown) => {
        console.error("同步挡板宽度失败：", error);
      });
    };

    try {
      resizeHandle?.setPointerCapture(pointerId);
    } catch (error) {
      console.error("捕获挡板拖拽指针失败：", error);
    }

    const resize = (moveEvent: PointerEvent) => {
      if (settings.locked || moveEvent.pointerId !== pointerId) return;
      const direction = side === "left" ? 1 : -1;
      const width = clampMaskWidth(startWidth + (moveEvent.clientX - startX) * direction);
      if (width === lastWidth) return;
      lastWidth = width;
      pendingWidth = width;
      if (resizeFrame === null) resizeFrame = requestAnimationFrame(emitPendingWidth);
    };

    const stopDragging = (upEvent: PointerEvent) => {
      if (upEvent.pointerId !== pointerId) return;
      if (resizeFrame !== null) {
        cancelAnimationFrame(resizeFrame);
        emitPendingWidth();
      }
      resizeHandle?.removeEventListener("pointermove", resize);
      resizeHandle?.removeEventListener("pointerup", stopDragging);
      resizeHandle?.removeEventListener("pointercancel", stopDragging);
      if (resizeHandle?.hasPointerCapture(pointerId)) resizeHandle.releasePointerCapture(pointerId);
      if (isTauri) emitTauri(events.maskWidthDragFinished, { side, width: lastWidth }).catch((error: unknown) => {
        console.error("保存挡板宽度失败：", error);
      });
      reportMaskDragging(false);
    };

    resizeHandle?.addEventListener("pointermove", resize);
    resizeHandle?.addEventListener("pointerup", stopDragging);
    resizeHandle?.addEventListener("pointercancel", stopDragging);
  });
}

// --- Cross-window event listeners --------------------------------------------
if (isTauri) {
  void listenTauri<SettingsPush>(events.settings, (payload) => {
    const previous = drawnWidth;
    Object.assign(settings, payload);
    // The reader's live width arrives beside the settings: the shade draws it, and
    // because this window keeps it as the current width, an edge drag starts from
    // where the shade really is instead of jumping back to the player's own width.
    if (typeof payload.autoWidth === "number") settings.width = clampMaskWidth(payload.autoWidth);
    delete (settings as { autoWidth?: number }).autoWidth;
    applySettingsToRoot(settings);
    if (payload.easeWidth) {
      // Put the shade back where it really is before gliding, so the target does not
      // paint for a frame first and turn the ease into a small hop.
      drawnWidth = previous;
      drawWidth(previous);
      reportHeadingWidth(settings.width);
      easeWidthTo(settings.width);
    } else {
      settleWidth(settings.width);
    }
  });

  // Arrow-key nudges originate in the backend. Applying them here as well keeps
  // the shades responsive even when the settings window is busy or hidden, so the
  // adjustment no longer depends on that window relaying the change.
  void listenTauri<{ width: number; height: number }>(events.interactionAdjusted, (payload) => {
    Object.assign(settings, {
      width: clampMaskWidth(payload.width),
      height: payload.height,
    });
    applySettingsToRoot(settings);
    // Arrow-key nudges are one pixel at a time and have to feel immediate.
    settleWidth(settings.width);
  });

  void listenTauri<string | null>(events.maskSelected, (payload) => {
    root.classList.toggle("mask-selected-left", payload === "left");
    root.classList.toggle("mask-selected-right", payload === "right");
  });

  // A click on a shade can hand this window the keyboard. The global hook covers the
  // in-game case, so arrows pressed while this window owns the keyboard are forwarded
  // as width changes here instead of being swallowed by the webview. The step starts
  // from the width that is really drawn: mid-ease `settings.width` is already the
  // destination, and stepping from it would add a pixel the player cannot see.
  window.addEventListener("keydown", (event) => {
    if (settings.locked) return;
    const wider = event.key === "ArrowUp" || event.key === "ArrowRight";
    const narrower = event.key === "ArrowDown" || event.key === "ArrowLeft";
    if (!wider && !narrower) return;
    event.preventDefault();
    const width = clampMaskWidth(drawnWidth + (wider ? 1 : -1));
    emitTauri(events.widthControlAdjusted, width).catch((error: unknown) => {
      console.error("同步挡板宽度失败：", error);
    });
  });

  void listenTauri<void>(events.temporaryRuler, () => {
    root.classList.add("mask-ruler-temporary");
    if (temporaryRulerTimer !== null) clearTimeout(temporaryRulerTimer);
    temporaryRulerTimer = setTimeout(() => {
      root.classList.remove("mask-ruler-temporary");
      temporaryRulerTimer = null;
    }, 3000);
  });

  // The F4 shortcut pins both rulers on screen until it is pressed again.
  void listenTauri<boolean>(events.rulerHold, (payload) => {
    root.classList.toggle("mask-ruler-hold", payload === true);
  });

  void listenTauri<boolean>(events.windowPickerMode, (payload) => {
    root.classList.toggle("window-picker-active", payload);
    root.classList.remove("window-picker-has-highlight");
    if (payload) {
      pickerScaleFactor = null;
      getCurrentWindow().scaleFactor().then((factor) => {
        pickerScaleFactor = factor;
        renderPickerHighlight();
      }).catch((error: unknown) => {
        console.error("读取窗口缩放比例失败：", error);
      });
    } else {
      pickerScaleFactor = null;
      pendingPickerHighlight = null;
      if (pickerHighlight) pickerHighlight.hidden = true;
    }
  });

  void listenTauri<PickerHighlight | null>(events.windowPickerHighlight, (payload) => {
    pendingPickerHighlight = payload;
    root.classList.toggle("window-picker-has-highlight", Boolean(payload));
    if (!payload) {
      if (pickerHighlight) pickerHighlight.hidden = true;
      return;
    }
    renderPickerHighlight();
  });
}
