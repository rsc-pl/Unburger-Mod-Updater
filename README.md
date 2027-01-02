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

Unburger Mod Updater keeps your English localization fix mods in one place so you don't have to watch separate GitHub repos, check hashes by hand, and move files around after every update. It pulls a small catalog index, shows which installed mods have newer versions, checks SHA-256 hashes before touching any files, and handles installation per platform.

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

- **Single-request catalog sync:** fetches `index.json` with HTTP `ETag` caching (`304 Not Modified` when nothing changed) and keeps an offline copy locally.
- **Verified downloads:** supports HTTP Range resume and checks SHA-256 checksums before unpacking (`zip`, `7z`, `tar.zst` with path traversal checks).
- **Local install tracking:** stores installed versions and file lists in SQLite so updates clean up old files and interrupted installs can roll back from backup.
- **Update alerts and self-updater:** checks for mod and launcher updates on startup, plus background checks on Android via WorkManager.
- **LAN Save, Mod & Config Sync:** transfers saves, mods/textures, and portable emulator configuration bundles directly over your local network between PC and Android with dedicated tabs per configured emulator (**Switch / Switch 2**, **RetroArch**, **PPSSPP**, and **PS2 PCSX2 / ARMSX2 / NetherSX2**). Includes UDP discovery, 6-digit PIN pairing, fixed port `39445` (configurable in Settings), offline Switch TitleDB and PSP `PARAM.SFO` name resolution, SHA-256 verification, overwrite warnings, live transfer progress, batch sync exclusions, one-click ZIP save export/import, Switch mod enable/disable/delete controls, selective portable config backup bundles (merging user settings without breaking target device paths or drivers), and configurable backup retention with one-click restore. Both devices need to have the **LAN Sync** tab open for discovery and transfers to work.
- **Interface:** English and Polish UI, dark and light themes, release notes with Markdown rendering, platform filters, and landscape-friendly dialogs for handheld screens.

## Android permissions

The Android build asks for permissions up front and explains what each one is for:

- **All files access (`MANAGE_EXTERNAL_STORAGE`):** lets the app read and write ROMs, disc images, backups, and PC game folders directly on internal storage and SD cards without slow cache copies.
- **Notifications (`POST_NOTIFICATIONS`):** used for background checks (every 12 hours when online) when a newer release comes out for an installed mod.
- **Storage Access Framework (optional):** Android blocks direct access to `/Android/data/` even with all-files access, so scoped app folders (Eden, Citron, Sudachi, RetroArch, and DroidDeck) are linked once through the system folder picker.

## Repository layout

- `crates/mod-core`: catalog schema and ETag client, downloader, archive extractor, disc/ROM/binary patchers, Switch/PC installer, SQLite state store.
- `crates/mod-cli`: headless CLI for validating catalogs and testing installs outside the GUI.
- `src/` and `src-tauri/`: Svelte 5 frontend and Tauri 2 desktop/Android shell.
- `catalog/games/`: per-game catalog recipes; `.github/workflows/catalog-pages.yml` rebuilds and publishes `index.json` to GitHub Pages every 6 hours and after new releases.
- `docs/`: public documentation (see [docs/adding-a-game.md](docs/adding-a-game.md)).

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
