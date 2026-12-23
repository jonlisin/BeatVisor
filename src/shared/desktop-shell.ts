// Desktop-shell behaviour shared by every BeatVisor window (main console, overlay,
// mini toolbar, preset editor). A desktop program never lets you drag-select its own
// chrome, never pops a web context menu and has no page to reload, print or search,
// so all of that is switched off here once per entry. Text fields stay typeable and
// selectable, but they get no browser menu either.

import { installGlassRepaint } from "./glass-repaint";
import { commands, invokeTauri, isOverlayWindow, isTauri } from "./tauri";

/** Inputs, selects and editable regions stay ordinary editable controls. */
const EDITABLE_SELECTOR =
  "input, textarea, select, [contenteditable]:not([contenteditable='false'])";

const isEditable = (target: EventTarget | null): boolean =>
  target instanceof Element && target.closest(EDITABLE_SELECTOR) !== null;

/**
 * Keys that only a browser has a use for. `F3` / `F12` / `Esc` / `-` / arrow keys and
 * `Ctrl + N` are the app's own shortcuts and are deliberately not listed here.
 */
const BROWSER_FUNCTION_KEYS = new Set(["F5", "F7"]);

/** Ctrl/⌘ + letter: reload, print, find, save, open, view-source, history, downloads, close. */
const BROWSER_COMMAND_KEYS = new Set([
  "r", // reload
  "p", // print
  "f", // find
  "g", // find next
  "s", // save page
  "o", // open file
  "u", // view source
  "d", // bookmark this page
  "h", // history
  "j", // downloads
  "l", // address bar
  "w", // close tab
]);

/** Ctrl/⌘ + these: page zoom in, out, reset. */
const BROWSER_ZOOM_KEYS = new Set(["=", "+", "-", "_", "0"]);

const isBrowserShortcut = (event: KeyboardEvent): boolean => {
  if (BROWSER_FUNCTION_KEYS.has(event.key)) return true;
  if (!event.ctrlKey && !event.metaKey) return false;
  const key = event.key.toLowerCase();
  return BROWSER_COMMAND_KEYS.has(key) || BROWSER_ZOOM_KEYS.has(key);
};

/**
 * Installs the native-app shell guards on the current window. `contextmenu` is
 * handled in the capture phase and swallowed everywhere — including text fields,
 * whose WebView2 menu is a browser menu, not a native one — so no component handler
 * can re-enable it halfway down the tree. `selectstart` / `dragstart` stay off the
 * chrome but keep running inside editable fields, which would be unusable otherwise.
 * Browser hotkeys are cancelled before the app sees them, so `Ctrl + R` cannot reload
 * the window and `Ctrl + P` cannot print it.
 */
export function installDesktopShell(): void {
  if (typeof document === "undefined") return;

  document.documentElement.classList.add("desktop-shell");
  installGlassRepaint();

  document.addEventListener(
    "contextmenu",
    (event) => event.preventDefault(),
    { capture: true },
  );

  const keepEditable = (event: Event): void => {
    if (isEditable(event.target)) return;
    event.preventDefault();
  };
  document.addEventListener("selectstart", keepEditable, { capture: true });
  document.addEventListener("dragstart", keepEditable, { capture: true });

  window.addEventListener(
    "keydown",
    (event) => {
      if (!isBrowserShortcut(event)) return;
      event.preventDefault();
      event.stopPropagation();
    },
    { capture: true },
  );

  // Ctrl + wheel is browser page zoom; the windows size their own content.
  window.addEventListener(
    "wheel",
    (event) => {
      if (event.ctrlKey) event.preventDefault();
    },
    { capture: true, passive: false },
  );

  // F12 toggles the mini toolbar from whichever of the app's windows has the
  // keyboard. The Rust layer forwards the same key when another program (the game)
  // is in front; a press both of them see is settled there, so it still toggles
  // exactly once.
  window.addEventListener(
    "keydown",
    (event) => {
      if (event.key !== "F12" || event.repeat) return;
      if (!isTauri || isOverlayWindow) return;
      event.preventDefault();
      event.stopPropagation();
      void invokeTauri(commands.toggleMiniToolbarFromKey).catch(() => {});
    },
    { capture: true },
  );
}
