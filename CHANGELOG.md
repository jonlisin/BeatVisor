## [2.0.1] - 2026-12-23

### Fixed

- **主窗口标题栏可拖拽。** 图标、标题、标题两侧与按钮上方的空白区域均可按住拖动窗口，并显示抓取 / 攥紧手型；盾牌、最小化、关闭、主题、语言、新手引导等按钮点击不受影响。
- **主窗口尺寸锁定。** 窗口保留可拖拽移动，同时边缘与四角不再被拉伸，固定为 552×552，避免边框拖出与布局变形。

## [2.0.0] - 2026-12-23

### Changed

- **The app is BeatVisor now.** The product name changed from BeatUpShade to BeatVisor; the Chinese name stays 激舞挡板. The executable, installer, four window titles, tray tooltip and menu, About page, NSIS install and uninstall notices and both README files follow the new name, and the source repository moved to `jonlisin/BeatVisor`.
- **The bundle identifier is `com.jonlisin.beatvisor`**, which also moves the settings folder. The first launch of 2.0.0 copies the 1.x `settings.json` out of `com.jonlisin.beatupshade\BeatUpShade`, so widths, colours, presets, shortcuts and the onboarding flag carry over; the old folder is left untouched as a fallback. Because the identifier changed, 2.0.0 and 1.x are two separate installs: install 2.0.0, check the settings came across, then uninstall the old build.
- **The update feed and web storage moved with the name.** The updater endpoint and the release-API fallback now point at `jonlisin/BeatVisor`, the installer link is built from the new file name, and the browser fallback stores `beat-visor-settings` while still reading the two earlier keys so an older preview keeps its settings.

## [1.3.15] - 2026-12-23

### Changed

- The hint under the shortcut switches on the Shortcuts page is one flowing paragraph again: it used to be two stacked one-line facts, which balanced into half-width lines and left the right half of the card empty.
- The About page now shows the shipped app icon in place of the letter tile, matching the header, taskbar, tray and installer.

## [1.3.14] - 2026-12-23

### Fixed

- The add-preset window no longer flashes up beside the main window at launch: the backend now records whether the editor was actually asked to open, and the page only shows itself for a requested open.
- The mini toolbar preset tile no longer looks shaved at the top: the preset area keeps 4 px of headroom so the 1 px hover lift and the lock pip are no longer clipped, and the lock pip is back to its original size and corner position.

### Changed

- "Show the mini toolbar on launch" now defaults to on; existing settings are lifted to the new default once and then follow the user's own choice.

# Changelog

> **Run as administrator for seamless in-game shade interaction.** With administrator rights the shades sit above the game window and receive mouse input, so you can select and adjust them without clicking back to the desktop. Launch the elevated instance from the **Run as administrator** button at the top-right of the main window, or right-click the executable and choose **Run as administrator**. BeatVisor starts unelevated on purpose: an always-elevated launch made a declined UAC prompt or a failed elevated instance fight the standard one through the single-instance guard.

Notable changes to BeatVisor are recorded here.

## [1.3.13] - 2026-12-23

### Changed

- **The three Appearance tabs are now equal-width four-character labels**: 位置大小 / 颜色图片 / 宽度预设, dropping the conjunction that made the three pills different widths. Simplified Chinese, Traditional Chinese and English were updated together.
- **The preset grid shows at most nine tiles.** Three columns of three fill the panel exactly; the Expand button only appears past nine, so the list can no longer push itself out of view.

### Fixed

- **The Colour tab scrolled.** Vertical gaps were tightened, the background-image row is now a single label with the accepted formats moved into the Choose image button's tooltip, and the English status text was shortened to Not set / Selected instead of truncating to "Not sele…". Verified screen by screen in Simplified Chinese, Traditional Chinese and English, in both themes.
- **Preset tiles on the mini toolbar still looked as if their top had been shaved.** The 16 px lock dot was anchored at `top/right: -3px`, straddling the 13 px corner of the 42 px tile and biting a notch out of the glass. The dot is now 9 px and sits inside the corner; it only appears under the pointer, on keyboard focus, or when the preset is locked, so the resting tile is one unbroken piece of glass. The glass gradients, top specular and hover lift are unchanged.

## [1.3.12] - 2026-12-23

### Fixed

- **Minimise and close did nothing.** The frameless header called `minimize()` / `close()` on the window, but the capability only allowed `start-dragging` and `set-size`, so the two commands were rejected and the buttons looked dead. The capability now allows the window commands the chrome needs, and the drag attribute no longer sits on a header that wraps them: the mark, the title block and the empty band between the title and the controls are the handles, so a press on a button can only be a press.
- **The rounded window had square corners.** Chromium paints its canvas colour over the whole window rectangle — dark under `color-scheme: dark`, white in the light theme — which squared off the corners of the card (and read as a pale shadow around them). The root is transparent now and the card is painted on `#root`, with paint containment so the full-window veils behind the guide and the dialogs are clipped to the same rounded edge.
- **The preset editor flashed on every open.** The window was shown at the previous height and then jumped to another one once the page had loaded. It now opens hidden, is measured against the card it actually laid out (form, edit mode and every language lay out differently), resized once, and only then shown; the card also lost its outer shadow, and the buttons keep a 17 px margin from the bottom edge instead of sitting on it.
- **No grab cursor over the mini toolbar handle, and no glass on its presets.** `-webkit-app-region: drag` makes Chromium treat the area as a window caption and forces the default arrow, whatever the CSS asks for; the drag is started explicitly instead, so the handle shows grab / grabbing again. Preset tiles regained their hover specular, rim light and press inset.
- **The mini toolbar kept its old language.** The locale was only resolved when settings were saved, so a push from the main window changed the numbers but not the words. Applying settings now re-resolves the language and the open windows redraw; preset names stay as the user wrote them.

## [1.3.11] - 2026-12-23

### Changed

- **The main window draws its own title bar.** The system frame is gone: the window is frameless, its corners, rim and title bar follow the light / dark theme, the minimise and close buttons sit top right, and the title area drags the window. Nothing about the header now comes from Windows.
- **Elevation is a shield icon instead of a sentence.** The long "Relaunch as administrator" label looked out of place in a 552 px window; it is now a round shield button that keeps the full wording in its tooltip and accessible name and greys out once elevated. Theme, language and the guide moved to the row beneath it.
- **The header mark is the app icon.** The letter tile is replaced by the icon that ships with the installer, imported from `src-tauri/icons`, so the header matches the taskbar and the tray.
- **Presets on the mini toolbar are drawn as plain glass tiles.** They used to be rendered by the liquid-glass button, whose pill silhouette was wider than the tile and got clipped by the row, which shaved the top edge. The active tile is still white on violet.

### Added

- **Double-click a preset on the mini toolbar to edit it.** Unlocked presets open the frameless preset editor pre-filled with that preset's name and width; the add / overwrite form is unchanged.

### Fixed

- **Missing and stale translations.** Every one of the 353 interface strings was audited across Simplified Chinese, Traditional Chinese and English; the missing keys were added. Guide step 2 and the compatibility notice now point at the shield icon at the top right instead of a text button that no longer exists, and both English and Traditional Chinese guides were re-checked screen by screen for leftovers and overflow.

## [1.3.10] - 2026-12-22

### Fixed

- **Arrow-key nudging failed while the main window was open.** Every left click made the poller re-derive which shade was selected from the cursor position; a click on the settings window landed outside the shades, the selection was dropped, and the arrows then had nothing to adjust — which read as a dead shortcut. Clicks inside BeatVisor's own windows (main window, mini toolbar, preset window) no longer touch the selection and now count as activity, so the idle timer does not expire while the user is configuring. The overlay also applies arrow adjustments straight from the backend instead of waiting for the main window to relay them, and pressing an arrow with no shade selected now says so in the status bar.
- **Repeated launches piled up several instances.** The named-mutex arbitration could not see across integrity levels: a mutex created by an elevated process carries that token's DACL, so a standard instance failed to open it, assumed it was first and started a second copy. Arbitration now uses a file lock in the user's app data (`%LOCALAPPDATA%\BeatVisor\instance.lock`), which is integrity-independent and released by the OS on exit; a duplicate launch asks the running instance to come to the front and exits.
- **"Run as administrator" still reported standard rights.** The same cause made an elevated launch forward into the standard instance and quit. An elevated instance now asks the standard one to step aside and takes over, so the compatibility check and the header button match the real token.

### Changed

- The hint under **Pick window** is two statements instead of one long sentence — the process names cannot break, so the old copy wrapped into three ragged lines with a wide gap on the right. English and Traditional Chinese are split the same way, and the English "Restore defaults" button is shortened to `Reset` so it stops clipping at the card edge.
- The unused `tauri-plugin-single-instance` dependency is gone, trimming the installer.

## [1.3.9] - 2026-12-22

### Changed

- **F12 now follows the same path as the other shortcuts.** Windows keeps `F12` for debuggers, so registering it as a system hotkey often fails; `F12` and `Esc` are read from the low-level keyboard hook instead, while `F3` and `Ctrl + N` stay registered hotkeys. All four work while the game window is in front, and one press still fires once.
- **Esc shrinks the shades system-wide, in game included.** The key is no longer swallowed, so the game still receives `Esc`. When one of the app's own windows is in front the interface keeps handling it, and while a dialog or the guide is open `Esc` only closes that.
- **F12 and Esc are rebindable** on the Shortcuts page like every other action, with the usual conflict warning.
- **All interface text is one step larger.** Every page and the mini toolbar moved up by 1 px for high-DPI reading; the Shortcuts page, the English About page and the English hints were re-laid out, and all five pages were measured in three languages to stay inside one screen without scrolling or clipping.

### Fixed

- **The mini toolbar forgot its position after being hidden and shown again.** A dragged position is now written through a save that patches only that field instead of being overwritten by the older settings on disk, and the position is also flushed just before hiding.
- The English About page keeps its acknowledgements and author's note inside the window at the larger font.

## [1.3.8] - 2026-12-22

### Fixed

- **F12 did nothing while the main window had the keyboard.** The toggle ran straight from the hook's worker thread, and every window operation from there round-trips to the event loop and waits for it. With one of the app's own windows in front that loop is busy servicing the webview, so the wait expired and the press was lost; with the game in front it was idle and the press worked. The toggle is now handed to the main thread, without taking focus.
- **F12 is also read by the windows themselves.** Every app window now reports F12 from its own key handler, and the two paths are settled in Rust so a press the hook already forwarded is not toggled a second time.

## [1.3.7] - 2026-12-22

### Fixed

- **F12 stopped working whenever the shades were hidden.** The key was read by the overlay poller, which parks on a wait signal while nothing is being followed, so pressing F12 after hiding the shades, or before a game window had been picked, did nothing at all even though the tray menu and the console button still toggled the bar. F12 now rides the existing low-level keyboard hook and toggles the bar from its own thread, independent of the shade state.
- **F12 could pull focus away from the game.** Showing the bar called `set_focus` unconditionally, which stole keyboard focus mid-match and could minimise an exclusive-fullscreen game. The shortcut and the two automatic show paths now open the bar without focus; only a click in the app or the tray hands it focus.
- **The bar could open off screen.** The saved position is a physical coordinate, so after unplugging a display or shrinking the resolution it pointed outside every work area. A position that would leave less than a third of the bar visible is now ignored and the bar opens bottom-centre on the primary display.

### Changed

- Dragging the bar no longer rewrites the settings file on every window move event. The toolbar UI already persists the position with a debounce, so the duplicate writer (and the risk of two writers racing over settings) is gone.

Older entries live on the [GitHub Releases](https://github.com/jonlisin/BeatVisor/releases) page: each release there lists what changed since the previous stable version.
