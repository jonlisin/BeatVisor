# Contributing

Bug reports, documentation fixes, and focused improvements are welcome. Before opening an issue or pull request, check for an existing report and describe the observed behavior, expected behavior, and reproduction steps.

## Development setup

BeatVisor's window enumeration and overlay behavior target Windows. Install Node.js 20.19 or later, Rust stable (1.85 or later), and the [Tauri 2 Windows prerequisites](https://v2.tauri.app/start/prerequisites/#windows).

```powershell
npm ci
npm run tauri dev
```

## Checks

Run the frontend type-check/build before submitting:

```powershell
npm run build
```

On Windows, also run the desktop build and manually exercise the affected behavior:

```powershell
npm run tauri build
```

Rust formatting can be checked with:

```powershell
cargo fmt --manifest-path src-tauri/Cargo.toml -- --check
```

There is currently no automated UI or end-to-end test suite. Please state which checks you ran and any Windows-only behavior you could not verify.

## Pull requests

- Keep changes focused and explain their user-visible effect.
- Include reproduction steps for bug fixes and screenshots for UI changes when practical.
- Do not include API keys, tokens, passwords, signing certificates, private keys, local settings, or machine-specific paths.
- Do not commit generated output such as `node_modules`, `dist`, or `src-tauri/target`.
- Keep third-party code and assets under their original license terms and retain required notices.
