# Unburger Mod Updater

Cross-platform desktop and Android app for downloading, verifying, and installing English localization fix mods from GitHub Releases.

## What it does

- Pulls a lightweight catalog (`index.json`) over HTTP with `ETag` caching and verifies downloaded archives against SHA-256 checksums before touching any game files.
- Tracks installed versions locally in SQLite, shows update alerts on startup, and runs periodic background update checks on Android via WorkManager.
- Handles platform-specific install workflows defined in `catalog/games/*.json`:
  - **Nintendo Switch & Switch 2**: detects emulator layouts (Eden, Citron, Sudachi, Ryujinx, Yuzu), custom `load/` folders, and Atmosphere SD roots; matches TitleIDs and updates only the target mod folder without removing other installed mods or user config files.
  - **PS1 / PSP / GBA / NDS**: verifies source dumps, decompresses CSO when needed, patches BIN+CUE / ISO / ROM images (`xdelta3`, `PPF`, `BPS`, `IPS`), and writes a new patched file without overwriting the original.
  - **PC**: replaces or adds mod files with automatic backup and rollback, applies optional verified binary patches, or runs bundled CLI patchers.
- Uses Android Storage Access Framework (SAF) on Android 7 through 16 so mods and patched ROMs can be written straight into emulator folders and SD cards.
- Available in English and Polish, with dark and light themes.

## Repository layout

- `crates/mod-core` — catalog parsing, HTTP downloads, SHA-256 checks, archive extraction, disc/ROM patchers, Switch/PC install engine, SQLite state.
- `crates/mod-cli` — command-line tool for validating catalogs and testing installs outside the UI.
- `src/` & `src-tauri/` — Svelte 5 frontend and Tauri 2 desktop/Android shell.
- `catalog/games/` — per-game catalog recipes; `.github/workflows/catalog-pages.yml` builds and publishes `index.json` to GitHub Pages.
- `docs/` — public documentation (see [docs/adding-a-game.md](docs/adding-a-game.md)).

## Building from source

Requirements: Rust (edition 2024), Node.js, and on Linux `webkit2gtk-4.1` and `gtk3`.

```bash
npm install
cargo test --workspace
./scripts/build-release.sh desktop
```

For Android arm64 builds, install Android SDK/NDK 27 and JDK 21, then run:

```bash
./scripts/build-release.sh android
```

`scripts/build-release.sh` remaps compiler paths, builds the release target into `builds/`, and runs `scripts/check-binary-leaks.sh` against every artifact.
