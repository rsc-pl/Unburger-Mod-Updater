# Unburger Mod Updater

Desktop and Android installer for English localization fix mods published on GitHub Releases.

<p>
  <a href="https://github.com/rsc-pl/Unburger-Mod-Updater/releases/latest">
    <img src="https://img.shields.io/github/v/release/rsc-pl/Unburger-Mod-Updater?style=flat-square&label=release&color=f4d03f&labelColor=111318" alt="Latest release">
  </a>
  <a href="https://github.com/rsc-pl/Unburger-Mod-Updater/actions/workflows/catalog-pages.yml">
    <img src="https://img.shields.io/github/actions/workflow/status/rsc-pl/Unburger-Mod-Updater/catalog-pages.yml?style=flat-square&label=catalog&labelColor=111318" alt="Catalog status">
  </a>
  <img src="https://img.shields.io/badge/platforms-Windows%20%7C%20Linux%20%7C%20Android-7cc6fe?style=flat-square&labelColor=111318" alt="Supported platforms">
  <img src="https://img.shields.io/badge/Rust-mod--core-e67e22?style=flat-square&labelColor=111318&logo=rust&logoColor=white" alt="Rust">
  <img src="https://img.shields.io/badge/Tauri-2-24c8db?style=flat-square&labelColor=111318&logo=tauri&logoColor=white" alt="Tauri 2">
  <img src="https://img.shields.io/badge/Svelte-5-ff3e00?style=flat-square&labelColor=111318&logo=svelte&logoColor=white" alt="Svelte 5">
  <a href="https://okuribito-shop.fourthwall.com/">
    <img src="https://img.shields.io/badge/Support_Us-Shop-ff6b6b?style=flat-square&labelColor=111318" alt="Support Us">
  </a>
</p>

Instead of tracking separate GitHub repositories, checking hashes by hand, and copying files into the right emulator or game folder after every patch, Unburger Mod Updater keeps everything in one place. It fetches a small catalog index, checks which of your installed mods have newer releases, verifies every download with SHA-256 before modifying any files, and handles installation and clean updates per platform.

<p align="center">
  <img src="docs/assets/01.png" alt="Unburger Mod Updater main catalog view" width="100%">
</p>

## Download

<table>
  <tr>
    <td valign="top">
      <p><strong>Latest builds (Windows, Linux, Android APK)</strong></p>
      <p>
        Grab the latest package from the
        <a href="https://github.com/rsc-pl/Unburger-Mod-Updater/releases/latest">GitHub Releases page</a>.
      </p>
      <p>
        On a phone or Android handheld, scan the QR code to jump straight to the latest release page and download the APK.
      </p>
      <p>
        Live catalog feed:
        <code>https://rsc-pl.github.io/Unburger-Mod-Updater/index.json</code>
      </p>
    </td>
    <td align="center" width="196">
      <a href="https://github.com/rsc-pl/Unburger-Mod-Updater/releases/latest">
        <img src="docs/assets/releases-qr.svg" width="164" height="164" alt="QR code to latest GitHub Release">
      </a>
      <br>
      <sub>Scan for latest release</sub>
    </td>
  </tr>
</table>

## Supported platforms and workflows

| Platform | How installation works | Supported hosts |
| --- | --- | --- |
| **Nintendo Switch & Switch 2** | Detects emulator layouts (Eden, Citron, Sudachi, Ryujinx, Yuzu), custom `load/` folders, and Atmosphere SD roots. Matches TitleIDs and updates only the target mod folder without removing sibling mods or user config files. Separate Switch 1 and Switch 2 emulator folders can be configured in Settings. | Windows, Linux, Android |
| **PS1 / PSP / GBA / NDS** | Verifies source dumps, decompresses CSO images when needed, patches BIN+CUE (including multi-track audio), ISO, and ROM files (`xdelta3`, `PPF`, `BPS`, `IPS`), and writes a new patched image without overwriting the original. | Windows, Linux, Android |
| **PC** | Copies mod files with automatic backup and rollback, applies optional verified binary patches directly inside the app, or runs native CLI patchers where required. | Windows, Linux, Android (drop-in, binary EXE patches, bundled native patchers) |

<table>
  <tr>
    <td width="50%" align="center">
      <img src="docs/assets/02.png" alt="Unburger Mod Updater mod detail view" width="100%">
    </td>
    <td width="50%" align="center">
      <img src="docs/assets/03.png" alt="Unburger Mod Updater patching and settings view" width="100%">
    </td>
  </tr>
</table>

## Core features

- **Single-request catalog sync** — fetches `index.json` with HTTP `ETag` caching (`304 Not Modified` when nothing changed) and keeps an offline fallback copy locally.
- **Verified downloads** — supports HTTP Range resume and verifies SHA-256 checksums before unpacking (`zip`, `7z`, `tar.zst` with path traversal checks).
- **Local install tracking** — remembers installed versions and file manifests in SQLite so updates clean up obsolete files and interrupted installs can roll back from backup.
- **Update alerts** — checks for updates on startup across all platforms, plus battery-friendly periodic background checks on Android via WorkManager.
- **Interface** — English and Polish UI, dark and light themes, platform filters, and landscape-friendly modals for handheld screens.

## Android permissions

The Android build asks for permissions up front with an explanation of why each one is used:

- **All files access (`MANAGE_EXTERNAL_STORAGE`)** — lets the app read and write ROMs, disc images, backups, and PC game folders directly on internal storage and SD cards without slow cache copies.
- **Notifications (`POST_NOTIFICATIONS`)** — used for periodic background checks (every 12 hours when online) when a newer release appears for a mod you already installed.
- **Storage Access Framework (optional)** — Android restricts `/Android/data/` even with all-files access, so Switch emulator folders (Eden, Citron, Sudachi) are linked once through the system folder picker.

## Repository layout

- `crates/mod-core` — catalog schema and ETag client, downloader, archive extractor, disc/ROM/binary patchers, Switch/PC installer, SQLite state store.
- `crates/mod-cli` — headless CLI for validating catalogs and testing installs outside the GUI.
- `src/` and `src-tauri/` — Svelte 5 frontend and Tauri 2 desktop/Android shell.
- `catalog/games/` — per-game catalog recipes; `.github/workflows/catalog-pages.yml` refreshes and publishes `index.json` to GitHub Pages every 6 hours.
- `docs/` — public documentation (see [docs/adding-a-game.md](docs/adding-a-game.md)).

## Building from source

Requirements: Rust (edition 2024), Node.js, and on Linux `webkit2gtk-4.1` and `gtk3`.

```bash
npm install
cargo test --workspace
./scripts/build-release.sh desktop
```

For Android arm64 builds (Android 7.0+ / API 24+), install Android SDK/NDK 27 and JDK 21, then run:

```bash
./scripts/build-release.sh android
```

`scripts/build-release.sh` writes artifacts to `builds/` and runs `scripts/check-binary-leaks.sh` to verify that no local workspace paths leak into release binaries or APKs.
