use std::collections::BTreeMap;
use std::fs::{self, File};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::time::UNIX_EPOCH;

use chrono::{DateTime, Utc};
use zip::write::SimpleFileOptions;
use zip::{CompressionMethod, ZipArchive, ZipWriter};

use crate::error::{CoreError, Result};

use super::protocol::{EmulatorSyncRoot, SyncItem, SyncItemStorage, SyncKind, SyncPlatform};
use super::storage::{
    compute_file_sha256, compute_mod_dir_stats, compute_save_dir_stats, is_ignored_junk_file,
    safe_backup_slug,
};

const RETROARCH_SAVE_EXTS: &[&str] = &[
    "srm", "sav", "dsv", "mcr", "mcd", "eep", "fla", "sra", "rtc", "mpk", "brm", "nv",
];

const PS2_MEMCARD_EXTS: &[&str] = &["ps2", "mcd", "mcr"];

/// Auto-detect installed desktop emulator folders for RetroArch, PPSSPP, and PCSX2
/// (including Linux / Steam Deck Flatpak sandboxes).
pub fn detect_extra_emulator_roots() -> Vec<EmulatorSyncRoot> {
    let mut candidates: Vec<(SyncPlatform, &'static str, PathBuf)> = Vec::new();

    if let Some(cfg) = dirs::config_dir() {
        candidates.push((SyncPlatform::Retroarch, "RetroArch", cfg.join("retroarch")));
        candidates.push((SyncPlatform::Ppsspp, "PPSSPP", cfg.join("ppsspp").join("PSP")));
        candidates.push((SyncPlatform::Ps2, "PCSX2", cfg.join("PCSX2")));
    }

    if let Some(data) = dirs::data_dir() {
        candidates.push((SyncPlatform::Retroarch, "RetroArch", data.join("RetroArch")));
        candidates.push((SyncPlatform::Ppsspp, "PPSSPP", data.join("PPSSPP").join("PSP")));
        candidates.push((SyncPlatform::Ps2, "PCSX2", data.join("PCSX2")));
    }

    if let Some(docs) = dirs::document_dir() {
        candidates.push((SyncPlatform::Ppsspp, "PPSSPP", docs.join("PPSSPP").join("PSP")));
        candidates.push((SyncPlatform::Ps2, "PCSX2", docs.join("PCSX2")));
    }

    #[cfg(target_os = "windows")]
    {
        candidates.push((
            SyncPlatform::Retroarch,
            "RetroArch",
            PathBuf::from(r"C:\RetroArch-Win64"),
        ));
    }

    #[cfg(target_os = "linux")]
    if let Some(home) = dirs::home_dir() {
        let fp = home.join(".var").join("app");
        candidates.push((
            SyncPlatform::Retroarch,
            "RetroArch (Flatpak)",
            fp.join("org.libretro.RetroArch").join("config").join("retroarch"),
        ));
        candidates.push((
            SyncPlatform::Ppsspp,
            "PPSSPP (Flatpak)",
            fp.join("org.ppsspp.PPSSPP").join("config").join("ppsspp").join("PSP"),
        ));
        candidates.push((
            SyncPlatform::Ps2,
            "PCSX2 (Flatpak)",
            fp.join("net.pcsx2.PCSX2").join("config").join("PCSX2"),
        ));
    }

    let mut out = Vec::new();
    let mut seen = std::collections::HashSet::new();
    for (platform, label, path) in candidates {
        if !path.is_dir() {
            continue;
        }
        let canon = fs::canonicalize(&path).unwrap_or(path);
        if seen.insert((platform, canon.clone())) {
            out.push(EmulatorSyncRoot {
                platform,
                label: label.to_string(),
                path: canon.to_string_lossy().to_string(),
            });
        }
    }
    out
}

/// Read the UTF-8 `TITLE` field from a PlayStation `PARAM.SFO` binary file (used by PSP and Vita saves).
pub fn read_param_sfo_title(path: &Path) -> Option<String> {
    let bytes = fs::read(path).ok()?;
    if bytes.len() < 20 || &bytes[0..4] != b"\x00PSF" {
        return None;
    }
    let key_table_start = u32::from_le_bytes(bytes[8..12].try_into().ok()?) as usize;
    let data_table_start = u32::from_le_bytes(bytes[12..16].try_into().ok()?) as usize;
    let entry_count = u32::from_le_bytes(bytes[16..20].try_into().ok()?) as usize;
    if entry_count > 512 {
        return None;
    }

    let mut fallback_title: Option<String> = None;
    for i in 0..entry_count {
        let base = 20 + i * 16;
        if base + 16 > bytes.len() {
            break;
        }
        let key_off = u16::from_le_bytes(bytes[base..base + 2].try_into().ok()?) as usize;
        let data_len = u32::from_le_bytes(bytes[base + 4..base + 8].try_into().ok()?) as usize;
        let data_off = u32::from_le_bytes(bytes[base + 12..base + 16].try_into().ok()?) as usize;

        let ks = key_table_start.checked_add(key_off)?;
        if ks >= bytes.len() {
            continue;
        }
        let ke = bytes[ks..].iter().position(|&b| b == 0).map(|n| ks + n)?;
        let key = std::str::from_utf8(&bytes[ks..ke]).ok()?;

        if key == "TITLE" || key == "SAVEDATA_TITLE" {
            let ds = data_table_start.checked_add(data_off)?;
            let de = ds.checked_add(data_len)?.min(bytes.len());
            if ds >= de {
                continue;
            }
            let slice = &bytes[ds..de];
            let end = slice.iter().position(|&b| b == 0).unwrap_or(slice.len());
            let clean = String::from_utf8_lossy(&slice[..end])
                .replace(['\r', '\n'], " ")
                .split_whitespace()
                .collect::<Vec<_>>()
                .join(" ");
            if !clean.is_empty() {
                if key == "TITLE" {
                    return Some(clean);
                }
                fallback_title = Some(clean);
            }
        }
    }
    fallback_title
}

fn file_mtime_ms(path: &Path) -> i64 {
    fs::metadata(path)
        .and_then(|m| m.modified())
        .ok()
        .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
        .map(|d| d.as_millis() as i64)
        .unwrap_or(0)
}

fn format_ms_utc(ms: i64) -> String {
    DateTime::<Utc>::from_timestamp_millis(ms)
        .unwrap_or_else(Utc::now)
        .to_rfc3339()
}

fn normalize_psp_root(root: &Path) -> PathBuf {
    let sub = root.join("PSP");
    if sub.is_dir() && (sub.join("SAVEDATA").is_dir() || sub.join("TEXTURES").is_dir()) {
        sub
    } else {
        root.to_path_buf()
    }
}

/// Scan desktop folders for RetroArch, PPSSPP, and PS2 (PCSX2 / ARMSX2).
pub fn scan_extra_emulator_items(roots: &[EmulatorSyncRoot]) -> (Vec<SyncItem>, Vec<SyncItem>) {
    let mut saves_by_id: BTreeMap<String, SyncItem> = BTreeMap::new();
    let mut mods_by_id: BTreeMap<String, SyncItem> = BTreeMap::new();

    for root in roots {
        if root.path.trim().is_empty() || root.path.starts_with("content://") {
            continue;
        }
        let base = PathBuf::from(&root.path);
        if !base.is_dir() {
            continue;
        }
        match root.platform {
            SyncPlatform::Ppsspp => {
                scan_ppsspp_root(&base, &root.path, &mut saves_by_id, &mut mods_by_id);
            }
            SyncPlatform::Retroarch => {
                scan_retroarch_root(&base, &root.path, &mut saves_by_id);
            }
            SyncPlatform::Ps2 => {
                scan_ps2_root(&base, &root.path, &mut saves_by_id, &mut mods_by_id);
            }
            SyncPlatform::Switch => {}
        }
    }

    let mut saves: Vec<SyncItem> = saves_by_id.into_values().collect();
    let mut mods: Vec<SyncItem> = mods_by_id.into_values().collect();
    saves.sort_by(|a, b| {
        b.last_modified_ms
            .cmp(&a.last_modified_ms)
            .then_with(|| a.game_name.cmp(&b.game_name))
    });
    mods.sort_by(|a, b| {
        b.last_modified_ms
            .cmp(&a.last_modified_ms)
            .then_with(|| a.game_name.cmp(&b.game_name))
    });
    (saves, mods)
}

fn scan_ppsspp_root(
    base: &Path,
    source_root: &str,
    saves: &mut BTreeMap<String, SyncItem>,
    mods: &mut BTreeMap<String, SyncItem>,
) {
    let psp = normalize_psp_root(base);
    let savedata = psp.join("SAVEDATA");
    if savedata.is_dir()
        && let Ok(entries) = fs::read_dir(&savedata)
    {
        for entry in entries.flatten() {
            let dir = entry.path();
            if !dir.is_dir() {
                continue;
            }
            let slot_name = entry.file_name().to_string_lossy().to_string();
            if slot_name.starts_with('.') {
                continue;
            }
            let Ok(stats) = compute_save_dir_stats(&dir) else {
                continue;
            };
            if stats.file_count == 0 {
                continue;
            }
            let title = read_param_sfo_title(&dir.join("PARAM.SFO"))
                .unwrap_or_else(|| slot_name.clone());
            let game_id = slot_name.chars().take(9).collect::<String>().to_ascii_uppercase();
            let id = format!("psp:{slot_name}");
            let rel = dir
                .strip_prefix(base)
                .ok()
                .map(|r| r.to_string_lossy().replace('\\', "/"))
                .unwrap_or_else(|| format!("SAVEDATA/{slot_name}"));
            let key = id.to_ascii_uppercase();
            saves.insert(
                key,
                SyncItem {
                    id,
                    title_id: game_id,
                    game_name: title,
                    mod_name: Some(slot_name),
                    kind: SyncKind::Save,
                    last_modified: stats.last_modified,
                    last_modified_ms: stats.last_modified_ms,
                    size_bytes: stats.size_bytes,
                    file_count: stats.file_count,
                    sha256: stats.sha256,
                    source_root: source_root.to_string(),
                    rel_path: rel,
                    local_path: Some(dir.to_string_lossy().to_string()),
                    profile_id: None,
                    disabled: false,
                    platform: SyncPlatform::Ppsspp,
                    storage: SyncItemStorage::Directory,
                    is_shared_memcard: false,
                },
            );
        }
    }

    let textures = psp.join("TEXTURES");
    if textures.is_dir()
        && let Ok(entries) = fs::read_dir(&textures)
    {
        for entry in entries.flatten() {
            let dir = entry.path();
            if !dir.is_dir() {
                continue;
            }
            let gid = entry.file_name().to_string_lossy().to_ascii_uppercase();
            if gid.starts_with('.') {
                continue;
            }
            let Ok(stats) = compute_mod_dir_stats(&dir) else {
                continue;
            };
            if stats.file_count == 0 {
                continue;
            }
            let id = format!("psp:tex/{gid}");
            let rel = dir
                .strip_prefix(base)
                .ok()
                .map(|r| r.to_string_lossy().replace('\\', "/"))
                .unwrap_or_else(|| format!("TEXTURES/{gid}"));
            mods.insert(
                id.to_ascii_uppercase(),
                SyncItem {
                    id,
                    title_id: gid.clone(),
                    game_name: format!("PSP Textures ({gid})"),
                    mod_name: Some(format!("TEXTURES/{gid}")),
                    kind: SyncKind::Mod,
                    last_modified: stats.last_modified,
                    last_modified_ms: stats.last_modified_ms,
                    size_bytes: stats.size_bytes,
                    file_count: stats.file_count,
                    sha256: stats.sha256,
                    source_root: source_root.to_string(),
                    rel_path: rel,
                    local_path: Some(dir.to_string_lossy().to_string()),
                    profile_id: None,
                    disabled: false,
                    platform: SyncPlatform::Ppsspp,
                    storage: SyncItemStorage::Directory,
                    is_shared_memcard: false,
                },
            );
        }
    }
}

fn scan_retroarch_root(base: &Path, source_root: &str, saves: &mut BTreeMap<String, SyncItem>) {
    let saves_dir = if base.join("saves").is_dir() {
        base.join("saves")
    } else if base
        .file_name()
        .and_then(|s| s.to_str())
        .is_some_and(|n| n.eq_ignore_ascii_case("saves"))
    {
        base.to_path_buf()
    } else {
        return;
    };

    let mut found_files: Vec<(Option<String>, PathBuf)> = Vec::new();
    if let Ok(entries) = fs::read_dir(&saves_dir) {
        for entry in entries.flatten() {
            let p = entry.path();
            if p.is_file() {
                found_files.push((None, p));
            } else if p.is_dir() {
                let core_name = entry.file_name().to_string_lossy().to_string();
                if core_name.starts_with('.') {
                    continue;
                }
                if let Ok(sub_entries) = fs::read_dir(&p) {
                    for sub in sub_entries.flatten() {
                        let sp = sub.path();
                        if sp.is_file() {
                            found_files.push((Some(core_name.clone()), sp));
                        }
                    }
                }
            }
        }
    }

    for (core_opt, path) in found_files {
        let Some(fname) = path.file_name().and_then(|s| s.to_str()) else {
            continue;
        };
        if is_ignored_junk_file(fname) {
            continue;
        }
        let ext = path
            .extension()
            .and_then(|s| s.to_str())
            .unwrap_or("")
            .to_ascii_lowercase();
        if !RETROARCH_SAVE_EXTS.contains(&ext.as_str()) {
            continue;
        }
        let Ok(meta) = fs::metadata(&path) else {
            continue;
        };
        if meta.len() == 0 {
            continue;
        }
        let Ok(sha256) = compute_file_sha256(&path) else {
            continue;
        };
        let mtime_ms = file_mtime_ms(&path);
        let stem = path
            .file_stem()
            .and_then(|s| s.to_str())
            .unwrap_or(fname)
            .to_string();
        // Match across flat `saves/Game.srm` and sorted `saves/mGBA/Game.srm` by basename!
        let id = format!("ra:{}", fname.to_ascii_lowercase());
        let rel = path
            .strip_prefix(base)
            .ok()
            .map(|r| r.to_string_lossy().replace('\\', "/"))
            .unwrap_or_else(|| format!("saves/{fname}"));
        let key = id.to_ascii_uppercase();
        if let Some(existing) = saves.get(&key)
            && existing.last_modified_ms >= mtime_ms
        {
            continue;
        }
        saves.insert(
            key,
            SyncItem {
                id,
                title_id: core_opt.clone().unwrap_or_else(|| ext.to_ascii_uppercase()),
                game_name: stem,
                mod_name: core_opt.map(|c| format!("{c}/{fname}")).or_else(|| Some(fname.to_string())),
                kind: SyncKind::Save,
                last_modified: format_ms_utc(mtime_ms),
                last_modified_ms: mtime_ms,
                size_bytes: meta.len(),
                file_count: 1,
                sha256,
                source_root: source_root.to_string(),
                rel_path: rel,
                local_path: Some(path.to_string_lossy().to_string()),
                profile_id: None,
                disabled: false,
                platform: SyncPlatform::Retroarch,
                storage: SyncItemStorage::SingleFile,
                is_shared_memcard: false,
            },
        );
    }
}

fn scan_ps2_root(
    base: &Path,
    source_root: &str,
    saves: &mut BTreeMap<String, SyncItem>,
    mods: &mut BTreeMap<String, SyncItem>,
) {
    let memcards_opt = if base.join("memcards").is_dir() {
        Some(base.join("memcards"))
    } else if base
        .file_name()
        .and_then(|s| s.to_str())
        .is_some_and(|n| n.eq_ignore_ascii_case("memcards"))
    {
        Some(base.to_path_buf())
    } else {
        None
    };

    if let Some(memcards) = memcards_opt
        && let Ok(entries) = fs::read_dir(&memcards)
    {
        for entry in entries.flatten() {
            let p = entry.path();
            let name = entry.file_name().to_string_lossy().to_string();
            if name.starts_with('.') || is_ignored_junk_file(&name) {
                continue;
            }
            if p.is_dir() {
                // Folder Memory Card (e.g. Mcd001.ps2/ containing per-game save directories)
                let mut found_subgames = false;
                if let Ok(sub_entries) = fs::read_dir(&p) {
                    for sub in sub_entries.flatten() {
                        let sp = sub.path();
                        if !sp.is_dir() {
                            continue;
                        }
                        let sub_name = sub.file_name().to_string_lossy().to_string();
                        if sub_name.starts_with('.') || sub_name.eq_ignore_ascii_case("_pcsx2_superblock")
                        {
                            continue;
                        }
                        let Ok(stats) = compute_save_dir_stats(&sp) else {
                            continue;
                        };
                        if stats.file_count == 0 {
                            continue;
                        }
                        found_subgames = true;
                        let id = format!("ps2:slot/{sub_name}");
                        let rel = sp
                            .strip_prefix(base)
                            .ok()
                            .map(|r| r.to_string_lossy().replace('\\', "/"))
                            .unwrap_or_else(|| format!("memcards/{name}/{sub_name}"));
                        saves.insert(
                            id.to_ascii_uppercase(),
                            SyncItem {
                                id,
                                title_id: sub_name.clone(),
                                game_name: sub_name.clone(),
                                mod_name: Some(name.clone()),
                                kind: SyncKind::Save,
                                last_modified: stats.last_modified,
                                last_modified_ms: stats.last_modified_ms,
                                size_bytes: stats.size_bytes,
                                file_count: stats.file_count,
                                sha256: stats.sha256,
                                source_root: source_root.to_string(),
                                rel_path: rel,
                                local_path: Some(sp.to_string_lossy().to_string()),
                                profile_id: None,
                                disabled: false,
                                platform: SyncPlatform::Ps2,
                                storage: SyncItemStorage::Directory,
                                is_shared_memcard: false,
                            },
                        );
                    }
                }
                if !found_subgames
                    && let Ok(stats) = compute_save_dir_stats(&p)
                    && stats.file_count > 0
                {
                    let id = format!("ps2:card/{}", name.to_ascii_lowercase());
                    let rel = p
                        .strip_prefix(base)
                        .ok()
                        .map(|r| r.to_string_lossy().replace('\\', "/"))
                        .unwrap_or_else(|| format!("memcards/{name}"));
                    saves.insert(
                        id.to_ascii_uppercase(),
                        SyncItem {
                            id,
                            title_id: name.clone(),
                            game_name: name,
                            mod_name: None,
                            kind: SyncKind::Save,
                            last_modified: stats.last_modified,
                            last_modified_ms: stats.last_modified_ms,
                            size_bytes: stats.size_bytes,
                            file_count: stats.file_count,
                            sha256: stats.sha256,
                            source_root: source_root.to_string(),
                            rel_path: rel,
                            local_path: Some(p.to_string_lossy().to_string()),
                            profile_id: None,
                            disabled: false,
                            platform: SyncPlatform::Ps2,
                            storage: SyncItemStorage::Directory,
                            is_shared_memcard: true,
                        },
                    );
                }
            } else if p.is_file() {
                let ext = p
                    .extension()
                    .and_then(|s| s.to_str())
                    .unwrap_or("")
                    .to_ascii_lowercase();
                if !PS2_MEMCARD_EXTS.contains(&ext.as_str()) {
                    continue;
                }
                let Ok(meta) = fs::metadata(&p) else {
                    continue;
                };
                if meta.len() == 0 {
                    continue;
                }
                let Ok(sha256) = compute_file_sha256(&p) else {
                    continue;
                };
                let mtime_ms = file_mtime_ms(&p);
                let id = format!("ps2:card/{}", name.to_ascii_lowercase());
                let rel = p
                    .strip_prefix(base)
                    .ok()
                    .map(|r| r.to_string_lossy().replace('\\', "/"))
                    .unwrap_or_else(|| format!("memcards/{name}"));
                saves.insert(
                    id.to_ascii_uppercase(),
                    SyncItem {
                        id,
                        title_id: name.clone(),
                        game_name: name.clone(),
                        mod_name: Some("Memory Card".to_string()),
                        kind: SyncKind::Save,
                        last_modified: format_ms_utc(mtime_ms),
                        last_modified_ms: mtime_ms,
                        size_bytes: meta.len(),
                        file_count: 1,
                        sha256,
                        source_root: source_root.to_string(),
                        rel_path: rel,
                        local_path: Some(p.to_string_lossy().to_string()),
                        profile_id: None,
                        disabled: false,
                        platform: SyncPlatform::Ps2,
                        storage: SyncItemStorage::SingleFile,
                        is_shared_memcard: true,
                    },
                );
            }
        }
    }

    let textures = base.join("textures");
    if textures.is_dir()
        && let Ok(entries) = fs::read_dir(&textures)
    {
        for entry in entries.flatten() {
            let dir = entry.path();
            if !dir.is_dir() {
                continue;
            }
            let serial = entry.file_name().to_string_lossy().to_ascii_uppercase();
            if serial.starts_with('.') {
                continue;
            }
            let Ok(stats) = compute_mod_dir_stats(&dir) else {
                continue;
            };
            if stats.file_count == 0 {
                continue;
            }
            let id = format!("ps2:tex/{serial}");
            let rel = dir
                .strip_prefix(base)
                .ok()
                .map(|r| r.to_string_lossy().replace('\\', "/"))
                .unwrap_or_else(|| format!("textures/{serial}"));
            mods.insert(
                id.to_ascii_uppercase(),
                SyncItem {
                    id,
                    title_id: serial.clone(),
                    game_name: format!("PS2 Textures ({serial})"),
                    mod_name: Some(format!("textures/{serial}")),
                    kind: SyncKind::Mod,
                    last_modified: stats.last_modified,
                    last_modified_ms: stats.last_modified_ms,
                    size_bytes: stats.size_bytes,
                    file_count: stats.file_count,
                    sha256: stats.sha256,
                    source_root: source_root.to_string(),
                    rel_path: rel,
                    local_path: Some(dir.to_string_lossy().to_string()),
                    profile_id: None,
                    disabled: false,
                    platform: SyncPlatform::Ps2,
                    storage: SyncItemStorage::Directory,
                    is_shared_memcard: false,
                },
            );
        }
    }
}

/// Pack a single save file (e.g. RetroArch `.srm` or PS2 `.ps2`) into a ZIP archive.
pub fn pack_single_file_to_zip(src_file: &Path, zip_dest: &Path) -> Result<String> {
    if !src_file.is_file() {
        return Err(CoreError::NotFound(format!(
            "save file not found: {}",
            src_file.display()
        )));
    }
    if let Some(parent) = zip_dest.parent() {
        fs::create_dir_all(parent)?;
    }
    let file_name = src_file
        .file_name()
        .and_then(|s| s.to_str())
        .ok_or_else(|| CoreError::Sync("invalid save filename".to_string()))?;

    let out = File::create(zip_dest)?;
    let mut zip = ZipWriter::new(out);
    let opts = SimpleFileOptions::default()
        .compression_method(CompressionMethod::Deflated)
        .large_file(true);
    zip.start_file(file_name, opts)
        .map_err(|e| CoreError::Archive(e.to_string()))?;
    let mut src = File::open(src_file)?;
    std::io::copy(&mut src, &mut zip)?;
    zip.finish()
        .map_err(|e| CoreError::Archive(e.to_string()))?;

    compute_file_sha256(zip_dest)
}

/// Extract the original file name (preserving case) of the first file entry in a ZIP archive.
pub fn first_zip_entry_filename(zip_path: &Path) -> Option<String> {
    let file = File::open(zip_path).ok()?;
    let mut archive = ZipArchive::new(file).ok()?;
    for i in 0..archive.len() {
        let entry = archive.by_index(i).ok()?;
        if entry.is_dir() {
            continue;
        }
        let raw = entry.name().replace('\\', "/");
        let base = raw.rsplit('/').next()?.trim();
        if !base.is_empty() && base != "." && base != ".." {
            return Some(base.to_string());
        }
    }
    None
}

/// Atomically apply a single-file save ZIP onto `dest_file`, backing up the old file first
/// without touching any sibling save files in the same directory.
pub fn apply_zip_to_single_file(
    zip_path: &Path,
    dest_file: &Path,
    backups_root: &Path,
    item_id: &str,
    game_name: &str,
) -> Result<(usize, Option<PathBuf>)> {
    let mut backup_opt = None;
    if dest_file.is_file() {
        let slug = safe_backup_slug(item_id);
        let bkp_dir = backups_root.join("sync_backups").join("save").join(&slug);
        fs::create_dir_all(&bkp_dir)?;
        let ts = Utc::now().format("%Y%m%dT%H%M%SZ");
        let bkp_zip = bkp_dir.join(format!("{ts}.zip"));
        let _ = pack_single_file_to_zip(dest_file, &bkp_zip)?;
        let size_bytes = fs::metadata(&bkp_zip).map(|m| m.len()).unwrap_or(0);
        let meta = serde_json::json!({
            "id": format!("save:{slug}:{ts}"),
            "kind": "save",
            "item_id": item_id,
            "game_name": game_name,
            "created_at": Utc::now().to_rfc3339(),
            "size_bytes": size_bytes,
            "zip_path": bkp_zip.to_string_lossy(),
            "target_dir": dest_file.to_string_lossy(),
        });
        let _ = fs::write(bkp_zip.with_extension("json"), serde_json::to_vec_pretty(&meta)?);
        backup_opt = Some(bkp_zip);
    }

    let file = File::open(zip_path)?;
    let mut archive = ZipArchive::new(file).map_err(|e| CoreError::Archive(e.to_string()))?;
    let mut chosen_idx = None;
    for i in 0..archive.len() {
        let entry = archive
            .by_index(i)
            .map_err(|e| CoreError::Archive(e.to_string()))?;
        if !entry.is_dir() {
            chosen_idx = Some(i);
            break;
        }
    }
    let idx = chosen_idx.ok_or_else(|| CoreError::Archive("empty save archive".to_string()))?;
    let mut entry = archive
        .by_index(idx)
        .map_err(|e| CoreError::Archive(e.to_string()))?;

    if let Some(parent) = dest_file.parent() {
        fs::create_dir_all(parent)?;
    }
    let tmp_path = dest_file.with_extension("unburger_tmp");
    {
        let mut out = File::create(&tmp_path)?;
        std::io::copy(&mut entry, &mut out)?;
        out.flush()?;
    }
    if dest_file.exists() {
        let _ = fs::remove_file(dest_file);
    }
    fs::rename(&tmp_path, dest_file)?;

    Ok((1, backup_opt))
}
