# BeatVisor

> **Rename note:** this project shipped as BeatUpShade up to v1.3.15. From v2.0.0 it is BeatVisor (Chinese name 激舞挡板), and the repository moved to [jonlisin/BeatVisor](https://github.com/jonlisin/BeatVisor). The old repository is kept as an archive and no longer receives updates.

BeatVisor is a Windows desktop screen-shade utility built with Tauri 2, Rust, and TypeScript. It follows a selected window and places symmetric shades along its left and right edges to reduce visual distractions.

The main settings window is built with React 19 and Tailwind CSS v4 on top of a liquid-glass component library; the shade overlay, mini toolbar, and preset editor remain lightweight native TypeScript pages.

> **Run as administrator for seamless in-game shade interaction.** With administrator rights the shades sit above the game window and receive mouse input, so you can select and adjust them inside the game without clicking back to the desktop. Click the shield icon at the top-right of the main window, or right-click the executable and choose **Run as administrator**. BeatVisor starts unelevated on purpose, so a declined UAC prompt cannot trap the app in a relaunch loop.

## Features

- Finds `audition.exe` and `BeatWorld.exe` first; choose another target from the window list or use the window picker. Refresh re-detects: while nothing is followed it selects `audition.exe`, falling back to `BeatWorld.exe`, and leaves an existing choice alone.
- Follows the target window and supports showing, hiding, locking, and interactively adjusting the shades.
- Opt-in elevation: a normal double-click starts unelevated, and the shield icon in the header relaunches it elevated in one click when the shades need to sit above the game window.
- Adjusts symmetric shade width, height, and vertical position; includes width presets, preset sorting, and a mini floating toolbar.
- The main window draws its own title bar — frameless, with theme-aware corners and rim, minimise and close at the top right, and a draggable title area — and its mark is the icon that ships with the installer.
- The main window is fixed at 552 × 552 and split into Console, Appearance, Shortcuts, Settings, and About pages; Appearance has Position & Size, Color & Image, and Width Presets sub-tabs.
- Interface language: Simplified Chinese, Traditional Chinese or English, following the system language by default. Language and theme both live at the top right of the header; the window, the mini toolbar, the preset window and the tray menu switch together.
- Theme: light, dark or follow the system, cycled from a single header icon (sun, moon, A for follow-the-system). In light theme the violet primaries use white ink and the slider handle keeps a visible rim; the shade preview and the shades themselves stay dark, because they stand in for a game screen.
- A tray icon stays resident: its right-click menu shows or hides the shades, toggles the mini toolbar, locks the position, switches width presets, exports/imports config, and quits; left-clicking the icon brings the main window back.
- Shortcuts are rebindable: click a keycap on the Shortcuts page and press the new combination. Show/hide shades, shrink to minimum, add preset and show/hide the mini toolbar all work system-wide, in game included.
- A built-in compatibility self-check reports whether the app runs elevated, whether the target window is exclusive fullscreen (where an overlay cannot draw above the game), and whether display scaling matches the shade dimensions. It runs once on launch and can be re-run at any time.
- A five-step first-run guide explains what the tool does, why it needs administrator rights, and how to pick the target window; reopen it any time from Guide in the header.
- Settings export to JSON and import on another machine, carrying presets, appearance, and shortcuts. An import backs up the current settings to `settings.backup.json` first.
- The shade preview reuses the overlay window's real DOM and styles, so the preview matches the live result.
- Up to 30 width presets; `Ctrl + N` or the Add button opens a separate preset editor window — a frameless card dismissed with `✕` or `Esc` — that adds a new preset or replaces an existing one. Double-clicking an unlocked preset on the mini toolbar opens that same window pre-filled with the preset, so its name and width can be edited in place.
- The mini toolbar uses the glass style, shows at most 10 presets in one row, and folds the rest behind a `+N` button; expanding adapts the window height to the rows shown, and the bottom-right handle resizes it manually.
- After five idle seconds the mini toolbar dims to an idle state; moving the pointer over it, clicking, scrolling or changing the shade width restores it, while everything stays usable while dimmed.
- Customizes color, opacity, solid-color mode, and image backgrounds. Supported image formats are PNG, SVG, JPEG, WebP, GIF, and BMP; each image must be no larger than 1.5 MB.
- A fixed 300 px width ruler with 10 segments, two tick levels, and labels 1–10 appears while a shade is selected, or for about 3 seconds after applying a preset or adjusting width; `F4` keeps it on both sides, or hides it again, for comparing widths in game.
- Checks for updates itself: a silent check 2.5 s after launch that only speaks up when a newer release exists, plus a one-click download-install-relaunch flow on the About page, verified with minisign signatures.
- One instance at a time: launching again brings the running window to the front, and an administrator launch takes over and lets the standard instance exit.
- Saves settings locally and attempts to migrate settings from the previous browser `localStorage` on first launch.

## Screenshots

![BeatVisor main window (dark)](docs/images/beatvisor-main.png)

The left column holds the console controls and game-window picker; the right column holds the shade preview, quick width and opacity sliders, and the compatibility self-check. The top-right button relaunches the app as administrator.

![BeatVisor main window (light)](docs/images/beatvisor-light.png)

The same window in light theme: white ink on the deeper violet primaries, a slider handle with a visible rim, and a title bar that follows the theme.

## Changelog

Each release's notes live on the [GitHub Releases](https://github.com/jonlisin/BeatVisor/releases) page and are updated together with the release; this file documents features only and no longer accumulates history. A release lists only what changed since the previous stable version.

## Windows requirements

- 64-bit Windows 10 or Windows 11.
- Microsoft Edge WebView2 Runtime. It is preinstalled on most supported Windows systems; install it from Microsoft if it is missing.
- Window enumeration, window tracking, and shade interaction depend on Windows. Other platforms are not currently supported runtime targets.

## Installation

1. Download the Windows installer (`.exe`) from [GitHub Releases](https://github.com/jonlisin/BeatVisor/releases).
2. Run the installer and follow its prompts.
3. Launch BeatVisor and select or pick a window to follow.

`v2.0.0` is the first release under the new name and the current recommended download: grab `BeatVisor_2.0.0_x64-setup.exe` from the Releases page and verify it against the SHA256 listed in the release notes. Because the bundle identifier changed from `com.jonlisin.beatupshade` to `com.jonlisin.beatvisor`, 2.0.0 and 1.x install side by side: quit the old build, install the new one, check that your settings came across, then uninstall the old one. On first launch the settings document is copied from the old data folder, so presets, colours, shortcuts and the onboarding flag survive; the old folder is left untouched as a fallback. The update check built into 1.x points at the old repository, which stops serving updates once archived, so 2.0.0 has to be downloaded by hand once; after that the About page updates in place. Code signing is not configured in the current workflow, so an unsigned installer may trigger a Windows SmartScreen warning.

## Keyboard shortcuts

| Default shortcut | Action | Rebindable |
| --- | --- | --- |
| `F3` | Show or hide the shades | Yes, system-wide |
| `Esc` | Set shade width to the minimum, 20 px | Yes, system-wide |
| `Ctrl + N` | Add or replace a width preset | Yes, system-wide |
| `F12` | Show or hide the mini floating toolbar | Yes, system-wide |
| `F4` | Show or hide the 300 px width ruler | Yes, system-wide |
| `-` | Lock or unlock while the main window is active | Yes, window-scoped |
| `↑` / `→` / `↓` / `←` | Adjust the width of a selected shade: `↑` and `→` widen, `↓` and `←` narrow | No |

Click a keycap on the Shortcuts page and press the new combination to rebind; press `Esc` to cancel recording. The four arrow keys are owned by the shade tweak, so they stay fixed. `F3`, `F4` and `Ctrl + N` are registered as system hotkeys, while `Esc` and `F12` are read from a low-level keyboard hook: Windows keeps `F12` for debuggers, and an OS-level `Esc` would never reach the game. Both stay available while the game window is in front. Combinations that collide with another action are rejected, a registration lost to another program is reported in the status bar and retried in the background.

Turning “Enable shortcuts” off releases the keys back to Windows. Arrow-key adjustments require a selected, unlocked shade and are captured globally, so the main window does not need to be focused. All four arrows change width only (`↑` and `→` widen, `↓` and `←` narrow); height is still set on the Appearance page. The selection clears after 5 seconds of inactivity.

## Development requirements

- Node.js 20.19 or later (required by Vite 8).
- Frontend: React 19 and Tailwind CSS v4 (Vite plugin); the glass components live in `src/components/liquid-glass/` and come from the liquid-glass component registry (MIT).
- Rust stable (Rust 2024 edition requires Rust 1.85 or later).
- On Windows, install the Microsoft C++ Build Tools, Windows SDK, and WebView2 development prerequisites required by Tauri. See [Tauri 2 Windows prerequisites](https://v2.tauri.app/start/prerequisites/#windows).

## Local development and build

Run from the repository root:

```powershell
npm ci
npm run tauri dev
```

Build the desktop application and installer:

```powershell

npm run tauri build

```

The release workflow builds a Windows NSIS installer when a version tag is pushed (for example, `v1.2.0`). It creates a draft release, uploads the installer, appends its SHA256 to the notes, and only then publishes. A tag containing a hyphen (such as `v1.0.0-rc.2`) is published as a pre-release; a tag without one (such as `v1.2.0`) is published as a full release. The workflow uses GitHub's automatically provided `GITHUB_TOKEN`; no custom release secret needs to be stored in the repository.

### Auto-update and signing

The app checks for updates itself: a silent check 2.5 s after launch that only reports a newer release, and a one-click download-install-relaunch flow on the About page. Versions come from `latest.json` in the release, and the installer is verified with a minisign signature whose public key is pinned in `src-tauri/tauri.conf.json` under `plugins.updater.pubkey`.

A local installer build needs the signing key, because `createUpdaterArtifacts` is enabled and a missing key fails the build outright:

```powershell
$env:TAURI_SIGNING_PRIVATE_KEY = Get-Content "$env:USERPROFILE\.tauri\beatvisor-updater.key" -Raw
$env:TAURI_SIGNING_PRIVATE_KEY_PASSWORD = ""
npm run tauri build -- --bundles nsis
```

CI needs `TAURI_SIGNING_PRIVATE_KEY` and `TAURI_SIGNING_PRIVATE_KEY_PASSWORD` in the repository secrets (the password may be an empty string). **Losing the private key means no installed client can ever accept later versions**, so keep an offline backup. The smoke-build workflow `build-Windows.yml` disables updater artifacts through `src-tauri/tauri.build.conf.json` and therefore needs no key.

## Settings file

On Windows, settings are stored at:

```text
%LOCALAPPDATA%\com.jonlisin.beatvisor\BeatVisor\settings.json
```

On first launch 2.0.0 copies the document from the old location, `%LOCALAPPDATA%\com.jonlisin.beatupshade\BeatUpShade\settings.json`, and leaves the original in place.

## FAQ

**Why is the target window list empty?** Make sure the target application is running, then refresh the list. The picker can select other visible windows.

**Why can I not click or drag the shades inside the game?** The game window sits above normal-privilege windows, so an unelevated shade is covered and receives no mouse input. Elevate BeatVisor: click the shield icon at the top-right of the main window, or right-click the executable and choose **Run as administrator**. The shades then line up with the game window seamlessly and no click back to the desktop is needed.

**Why are shortcuts not working?** Check that “Enable shortcuts” is turned on. Arrow keys also require a selected, unlocked shade; `-` works only while the main window is active.

**Why will the preset editor not reopen?** Closing it only hides the window instead of destroying it; `Ctrl + N` or the Add button shows it again and reloads the latest settings. Restart the app if it stops responding.

**Where are my settings stored?** Settings are saved in the current Windows user's local application data directory. To reset them, back up the file, close the app, and delete `settings.json` from the path above.

**Why does clicking the tray icon do nothing?** A left click brings the main window to the front, a right click opens the menu. Every menu entry is executed by the main window, which is raised first if another program covers it.

**How do I move my configuration to another machine?** Use Settings → Import / Export. The exported JSON leaves out the mini toolbar position (that is per machine). Importing overwrites the current settings after backing them up to `settings.backup.json`.

**The self-check reports exclusive fullscreen. What now?** An overlay cannot draw above an exclusive fullscreen game, and some games keep themselves on top. Switch the game to windowed or borderless windowed; the check turns green.

**Why does Windows show a SmartScreen warning?** Code signing is not configured for this project. Download only from the project's GitHub Releases, verify the SHA256 in the release notes, and check the source before deciding whether to continue.

## License

This project is licensed under the [MIT License](LICENSE). Third-party dependencies and assets remain subject to their own licenses.
