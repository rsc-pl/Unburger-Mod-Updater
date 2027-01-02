use std::collections::{BTreeMap, HashSet};
use std::fs::{self, File};
use std::io::{Read, Write};
use std::path::{Component, Path, PathBuf};

use chrono::Utc;
use serde::{Deserialize, Serialize};
use zip::write::SimpleFileOptions;
use zip::{CompressionMethod, ZipArchive, ZipWriter};

use crate::error::{CoreError, Result};

use super::protocol::SyncPlatform;
use super::storage::is_ignored_junk_file;

pub const BUNDLE_MANIFEST_FILENAME: &str = "unburger_bundle_manifest.json";

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct BundleSectionSummary {
    pub id: String,
    pub file_count: usize,
    pub size_bytes: u64,
    pub uses_portable_merge: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct EmulatorBackupBundleManifest {
    pub schema_version: u32,
    pub platform: SyncPlatform,
    pub created_at: String,
    pub source_device: String,
    pub sections: Vec<BundleSectionSummary>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct BundleRestoreResult {
    pub platform: SyncPlatform,
    pub restored_sections: Vec<String>,
    pub files_written: usize,
    pub merged_configs: usize,
    pub backup_zip: Option<String>,
}

/// Returns true if a `retroarch.cfg` key is safe to carry across devices (PC <-> Android).
/// Device-specific filesystem paths, drivers, display geometry, and auth tokens are excluded.
pub fn is_retroarch_portable_key(key: &str) -> bool {
    let k = key.trim().to_ascii_lowercase();
    if k.is_empty() {
        return false;
    }

    // Never transfer credentials or private tokens.
    if k.contains("password") || k.contains("token") || k.contains("username") || k.contains("account")
    {
        return false;
    }

    // Never transfer filesystem paths or directories.
    if k.ends_with("_directory")
        || k.ends_with("_dir")
        || k.ends_with("_path")
        || k.contains("_directory_")
        || k.contains("_path_")
        || k.starts_with("libretro_")
        || k.starts_with("content_history_")
        || k.starts_with("content_favorites_")
        || k.starts_with("content_image_history_")
        || k.starts_with("content_music_history_")
        || k.starts_with("content_video_history_")
        || k.starts_with("playlist_")
        || k.starts_with("rgui_browser_")
        || k.starts_with("bundle_assets_")
    {
        return false;
    }

    // Never transfer platform-specific hardware drivers or display/window geometry.
    if k.ends_with("_driver")
        || k.starts_with("video_fullscreen")
        || k.starts_with("video_window")
        || k.starts_with("video_monitor")
        || k.starts_with("video_refresh_rate")
        || k.starts_with("video_context_driver")
        || k.starts_with("video_gpu_")
        || k.starts_with("video_max_swapchain")
        || k.starts_with("audio_device")
        || k.starts_with("audio_out_rate")
        || k.starts_with("menu_scale_factor")
        || k.starts_with("input_device_p")
        || k.starts_with("input_player") && k.ends_with("_joypad_index")
        || k.starts_with("current_resolution_")
        || k.starts_with("custom_viewport_")
        || k.starts_with("crt_switch_")
    {
        return false;
    }

    true
}

fn parse_retroarch_line(line: &str) -> Option<(String, String)> {
    let trimmed = line.trim();
    if trimmed.is_empty() || trimmed.starts_with('#') {
        return None;
    }
    let (k, v) = trimmed.split_once('=')?;
    let key = k.trim().to_string();
    if key.is_empty() {
        return None;
    }
    Some((key, v.trim().to_string()))
}

/// Read a text config file lossily so a single non-UTF-8 byte (e.g. a localized Windows
/// audio/controller device name) never fails export or wipes an existing local config on merge.
fn read_text_lossy(path: &Path) -> Result<String> {
    let bytes = fs::read(path)?;
    Ok(String::from_utf8_lossy(&bytes).into_owned())
}

fn read_text_lossy_if_exists(path: &Path) -> String {
    fs::read(path)
        .map(|b| String::from_utf8_lossy(&b).into_owned())
        .unwrap_or_default()
}

/// Returns true if a config value looks like a device-specific absolute filesystem path
/// (Windows drive path or Unix/Android absolute directory), while allowing portable relative
/// emulator paths like `:/overlays/gba.cfg`.
fn looks_like_device_specific_path(raw_val: &str) -> bool {
    let v = raw_val.trim().trim_matches('"').trim_matches('\'').trim();
    if v.is_empty() || v.starts_with(":/") || v.starts_with(":\\") {
        return false;
    }
    let bytes = v.as_bytes();
    if bytes.len() >= 3
        && bytes[0].is_ascii_alphabetic()
        && bytes[1] == b':'
        && (bytes[2] == b'\\' || bytes[2] == b'/')
    {
        return true;
    }
    if v.starts_with("\\\\") || v.starts_with("~/") || v.starts_with("content://") {
        return true;
    }
    // Any Unix/macOS/Android absolute path with at least two segments (e.g. `/a/b`).
    if let Some(after_slash) = v.strip_prefix('/')
        && after_slash.contains('/')
        && !after_slash.starts_with('/')
    {
        return true;
    }
    false
}

/// Extract only portable entries from a `retroarch.cfg` or core override `.cfg` file.
pub fn filter_retroarch_cfg(content: &str) -> String {
    let mut out = Vec::new();
    for line in content.trim_start_matches('\u{feff}').lines() {
        if let Some((key, val)) = parse_retroarch_line(line)
            && is_retroarch_portable_key(&key)
            && !looks_like_device_specific_path(&val)
        {
            out.push(format!("{key} = {val}"));
        }
    }
    out.sort();
    out.join("\n") + if out.is_empty() { "" } else { "\n" }
}

/// Merge incoming portable `retroarch.cfg` keys into an existing device `retroarch.cfg`,
/// preserving all local paths, drivers, and non-portable settings verbatim.
pub fn merge_retroarch_cfg(existing_local: &str, incoming_portable: &str) -> String {
    let mut incoming_map: BTreeMap<String, String> = BTreeMap::new();
    for line in incoming_portable.trim_start_matches('\u{feff}').lines() {
        if let Some((key, val)) = parse_retroarch_line(line)
            && is_retroarch_portable_key(&key)
            && !looks_like_device_specific_path(&val)
        {
            incoming_map.insert(key, val);
        }
    }

    let mut applied = HashSet::new();
    let mut out_lines = Vec::new();
    for line in existing_local.trim_start_matches('\u{feff}').lines() {
        if let Some((key, _)) = parse_retroarch_line(line)
            && let Some(new_val) = incoming_map.get(&key)
        {
            out_lines.push(format!("{key} = {new_val}"));
            applied.insert(key);
            continue;
        }
        out_lines.push(line.to_string());
    }

    for (key, val) in incoming_map {
        if !applied.contains(&key) {
            out_lines.push(format!("{key} = {val}"));
        }
    }

    out_lines.join("\n") + if out_lines.is_empty() { "" } else { "\n" }
}

fn is_ps2_portable_entry(section: &str, key: &str) -> bool {
    let sec = section.trim().to_ascii_lowercase();
    let k = key.trim().to_ascii_lowercase();
    if sec.is_empty() || k.is_empty() {
        return false;
    }
    if sec == "folders"
        || sec == "gamelist"
        || sec == "recentgames"
        || sec == "ui"
        || sec == "autoupdater"
        || sec == "mainwindow"
    {
        return false;
    }
    if k.contains("password") || k.contains("token") || k.contains("username") {
        return false;
    }
    if k.ends_with("dir")
        || k.ends_with("directory")
        || k.ends_with("path")
        || k.ends_with("filename")
        || k == "renderer"
        || k == "adapter"
        || k == "outputmodule"
        || k == "startfullscreen"
    {
        return false;
    }
    true
}

fn is_ppsspp_portable_entry(section: &str, key: &str) -> bool {
    let sec = section.trim().to_ascii_lowercase();
    let k = key.trim().to_ascii_lowercase();
    if sec.is_empty() || k.is_empty() {
        return false;
    }
    if sec == "recent" || sec == "pinnedpaths" || sec == "upgrade" {
        return false;
    }
    if k.contains("directory")
        || k.contains("path")
        || k == "graphicsbackend"
        || k == "device"
        || k.starts_with("window")
        || k == "fullscreen"
        || k == "fullscreenmulti"
    {
        return false;
    }
    true
}

/// Extract portable INI sections/keys using a platform-specific filter predicate.
pub fn filter_ini_portable<F>(content: &str, is_portable: F) -> String
where
    F: Fn(&str, &str) -> bool,
{
    let mut by_section: BTreeMap<String, Vec<(String, String)>> = BTreeMap::new();
    let mut current_section = String::new();

    for raw_line in content.trim_start_matches('\u{feff}').lines() {
        let line = raw_line.trim();
        if line.is_empty() || line.starts_with('#') || line.starts_with(';') {
            continue;
        }
        if line.starts_with('[') && line.ends_with(']') && line.len() > 2 {
            current_section = line[1..line.len() - 1].trim().to_string();
            continue;
        }
        if let Some((k, v)) = line.split_once('=') {
            let key = k.trim();
            let val = v.trim();
            if is_portable(&current_section, key) && !looks_like_device_specific_path(val) {
                by_section
                    .entry(current_section.clone())
                    .or_default()
                    .push((key.to_string(), val.to_string()));
            }
        }
    }

    let mut out = String::new();
    for (sec, entries) in by_section {
        if entries.is_empty() {
            continue;
        }
        if !out.is_empty() {
            out.push('\n');
        }
        out.push_str(&format!("[{sec}]\n"));
        for (k, v) in entries {
            out.push_str(&format!("{k} = {v}\n"));
        }
    }
    out
}

/// Merge incoming portable INI keys into an existing local INI while keeping all local
/// non-portable sections and keys intact.
pub fn merge_ini_portable<F>(existing_local: &str, incoming_portable: &str, is_portable: F) -> String
where
    F: Fn(&str, &str) -> bool,
{
    let mut incoming: BTreeMap<String, BTreeMap<String, String>> = BTreeMap::new();
    let mut cur_sec = String::new();
    for raw_line in incoming_portable.trim_start_matches('\u{feff}').lines() {
        let line = raw_line.trim();
        if line.is_empty() || line.starts_with('#') || line.starts_with(';') {
            continue;
        }
        if line.starts_with('[') && line.ends_with(']') && line.len() > 2 {
            cur_sec = line[1..line.len() - 1].trim().to_string();
            continue;
        }
        if let Some((k, v)) = line.split_once('=') {
            let key = k.trim();
            let val = v.trim();
            if is_portable(&cur_sec, key) && !looks_like_device_specific_path(val) {
                incoming
                    .entry(cur_sec.clone())
                    .or_default()
                    .insert(key.to_string(), val.to_string());
            }
        }
    }

    let mut out_lines: Vec<String> = Vec::new();
    let mut active_sec = String::new();
    let mut applied: BTreeMap<String, HashSet<String>> = BTreeMap::new();

    let flush_remaining_for_section =
        |sec: &str,
         out: &mut Vec<String>,
         inc: &BTreeMap<String, BTreeMap<String, String>>,
         app: &mut BTreeMap<String, HashSet<String>>| {
            if sec.is_empty() {
                return;
            }
            if let Some(sec_map) = inc.get(sec) {
                let done = app.entry(sec.to_string()).or_default();
                for (k, v) in sec_map {
                    if !done.contains(k) {
                        out.push(format!("{k} = {v}"));
                        done.insert(k.clone());
                    }
                }
            }
        };

    for raw_line in existing_local.trim_start_matches('\u{feff}').lines() {
        let trimmed = raw_line.trim();
        if trimmed.starts_with('[') && trimmed.ends_with(']') && trimmed.len() > 2 {
            flush_remaining_for_section(&active_sec, &mut out_lines, &incoming, &mut applied);
            active_sec = trimmed[1..trimmed.len() - 1].trim().to_string();
            out_lines.push(raw_line.to_string());
            continue;
        }
        if !trimmed.is_empty()
            && !trimmed.starts_with('#')
            && !trimmed.starts_with(';')
            && let Some((k, _)) = trimmed.split_once('=')
        {
            let key = k.trim();
            if let Some(new_val) = incoming.get(&active_sec).and_then(|m| m.get(key)) {
                out_lines.push(format!("{key} = {new_val}"));
                applied
                    .entry(active_sec.clone())
                    .or_default()
                    .insert(key.to_string());
                continue;
            }
        }
        out_lines.push(raw_line.to_string());
    }
    flush_remaining_for_section(&active_sec, &mut out_lines, &incoming, &mut applied);

    // Append entirely new portable sections that were not in the local file.
    for (sec, sec_map) in &incoming {
        let done = applied.get(sec);
        let missing: Vec<_> = sec_map
            .iter()
            .filter(|(k, _)| done.is_none_or(|d| !d.contains(*k)))
            .collect();
        if missing.is_empty() {
            continue;
        }
        if !out_lines.is_empty() && !out_lines.last().is_some_and(|l| l.is_empty()) {
            out_lines.push(String::new());
        }
        out_lines.push(format!("[{sec}]"));
        for (k, v) in missing {
            out_lines.push(format!("{k} = {v}"));
        }
    }

    out_lines.join("\n") + if out_lines.is_empty() { "" } else { "\n" }
}

pub fn filter_ps2_ini(content: &str) -> String {
    filter_ini_portable(content, is_ps2_portable_entry)
}

pub fn merge_ps2_ini(existing_local: &str, incoming_portable: &str) -> String {
    merge_ini_portable(existing_local, incoming_portable, is_ps2_portable_entry)
}

pub fn filter_ppsspp_ini(content: &str) -> String {
    filter_ini_portable(content, is_ppsspp_portable_entry)
}

pub fn merge_ppsspp_ini(existing_local: &str, incoming_portable: &str) -> String {
    merge_ini_portable(existing_local, incoming_portable, is_ppsspp_portable_entry)
}

fn collect_files_recursive(base: &Path, cur: &Path, out: &mut Vec<(String, PathBuf)>) -> Result<()> {
    if !cur.is_dir() {
        return Ok(());
    }
    for entry in fs::read_dir(cur)? {
        let entry = entry?;
        let p = entry.path();
        if p.is_symlink() {
            continue;
        }
        if p.is_dir() {
            collect_files_recursive(base, &p, out)?;
        } else if p.is_file() {
            let name = entry.file_name().to_string_lossy().to_string();
            if is_ignored_junk_file(&name) {
                continue;
            }
            if let Ok(rel) = p.strip_prefix(base) {
                out.push((rel.to_string_lossy().replace('\\', "/"), p));
            }
        }
    }
    Ok(())
}

fn normalize_ppsspp_psp_root(root: &Path) -> PathBuf {
    let sub = root.join("PSP");
    if sub.is_dir() && (sub.join("SAVEDATA").is_dir() || sub.join("SYSTEM").is_dir()) {
        sub
    } else {
        root.to_path_buf()
    }
}

fn safe_relative_zip_path(rel: &str) -> Result<PathBuf> {
    let mut out = PathBuf::new();
    for comp in Path::new(rel).components() {
        match comp {
            Component::Normal(seg) => out.push(seg),
            Component::CurDir => {}
            _ => {
                return Err(CoreError::Archive(format!(
                    "unsafe path in backup bundle: {rel}"
                )));
            }
        }
    }
    if out.as_os_str().is_empty() {
        return Err(CoreError::Archive("empty path in backup bundle".to_string()));
    }
    Ok(out)
}

/// Locate `retroarch.cfg`: directly inside `root_dir`, under `root_dir/files/` (Android SAF
/// RetroDocumentsProvider layout), or under `/storage/emulated/0/Android/data/com.retroarch*/files/`.
fn locate_retroarch_cfg(root_dir: &Path) -> PathBuf {
    let direct = root_dir.join("retroarch.cfg");
    if direct.is_file() {
        return direct;
    }
    let in_files = root_dir.join("files").join("retroarch.cfg");
    if in_files.is_file() {
        return in_files;
    }
    let root_str = root_dir.to_string_lossy();
    if root_str.starts_with("/storage/emulated/0") {
        for pkg in [
            "com.retroarch.aarch64",
            "com.retroarch",
            "com.retroarch.ra32",
        ] {
            let cand = PathBuf::from(format!(
                "/storage/emulated/0/Android/data/{pkg}/files/retroarch.cfg"
            ));
            if cand.is_file() {
                return cand;
            }
        }
    }
    direct
}

/// Locate the main PS2 INI file (`PCSX2.ini`, `ARMSX2.ini`, `AetherSX2.ini`, or `NetherSX2.ini`).
fn locate_ps2_ini(root_dir: &Path) -> PathBuf {
    let inis = root_dir.join("inis");
    for name in ["PCSX2.ini", "ARMSX2.ini", "AetherSX2.ini", "NetherSX2.ini"] {
        let cand = inis.join(name);
        if cand.is_file() {
            return cand;
        }
    }
    inis.join("PCSX2.ini")
}

/// Inspect what portable sections currently exist inside an emulator directory on disk.
pub fn scan_available_bundle_sections(
    platform: SyncPlatform,
    root_dir: &Path,
) -> Result<Vec<BundleSectionSummary>> {
    let mut summaries = Vec::new();
    if !root_dir.is_dir() {
        return Ok(summaries);
    }

    match platform {
        SyncPlatform::Retroarch => {
            let cfg = locate_retroarch_cfg(root_dir);
            if cfg.is_file() {
                let raw = read_text_lossy_if_exists(&cfg);
                let filtered = filter_retroarch_cfg(&raw);
                summaries.push(BundleSectionSummary {
                    id: "cfg".to_string(),
                    file_count: 1,
                    size_bytes: filtered.len() as u64,
                    uses_portable_merge: true,
                });
            }

            let config_dir = root_dir.join("config");
            let mut opt_files = Vec::new();
            let mut remap_files = Vec::new();
            let mut override_files = Vec::new();
            if config_dir.is_dir() {
                let mut all_cfg = Vec::new();
                collect_files_recursive(&config_dir, &config_dir, &mut all_cfg)?;
                for (rel, path) in all_cfg {
                    let lower = rel.to_ascii_lowercase();
                    if lower.starts_with("remaps/") {
                        remap_files.push((rel, path));
                    } else if lower.ends_with(".opt") {
                        opt_files.push((rel, path));
                    } else if lower.ends_with(".cfg") {
                        override_files.push((rel, path));
                    }
                }
            }
            push_file_list_summary(&mut summaries, "core_options", &opt_files, false);
            push_file_list_summary(&mut summaries, "remaps", &remap_files, false);
            push_file_list_summary(&mut summaries, "overrides", &override_files, true);

            for (sec_id, subdir) in [
                ("shaders", "shaders/presets"),
                ("cheats", "cheats"),
                ("overlays", "overlays"),
                ("saves", "saves"),
            ] {
                let dir = root_dir.join(subdir);
                if dir.is_dir() {
                    let mut files = Vec::new();
                    collect_files_recursive(&dir, &dir, &mut files)?;
                    push_file_list_summary(&mut summaries, sec_id, &files, false);
                }
            }
        }
        SyncPlatform::Ps2 => {
            let ini = locate_ps2_ini(root_dir);
            if ini.is_file() {
                let raw = read_text_lossy_if_exists(&ini);
                let filtered = filter_ps2_ini(&raw);
                summaries.push(BundleSectionSummary {
                    id: "ini".to_string(),
                    file_count: 1,
                    size_bytes: filtered.len() as u64,
                    uses_portable_merge: true,
                });
            }
            for (sec_id, subdir) in [
                ("gamesettings", "gamesettings"),
                ("cheats", "cheats"),
                ("patches", "patches"),
                ("memcards", "memcards"),
            ] {
                let dir = root_dir.join(subdir);
                if dir.is_dir() {
                    let mut files = Vec::new();
                    collect_files_recursive(&dir, &dir, &mut files)?;
                    push_file_list_summary(&mut summaries, sec_id, &files, false);
                }
            }
        }
        SyncPlatform::Ppsspp => {
            let psp_root = normalize_ppsspp_psp_root(root_dir);
            let sys_dir = psp_root.join("SYSTEM");
            let ini = sys_dir.join("ppsspp.ini");
            if ini.is_file() {
                let raw = read_text_lossy_if_exists(&ini);
                let filtered = filter_ppsspp_ini(&raw);
                summaries.push(BundleSectionSummary {
                    id: "ini".to_string(),
                    file_count: 1,
                    size_bytes: filtered.len() as u64,
                    uses_portable_merge: true,
                });
            }
            let controls = sys_dir.join("controls.ini");
            if controls.is_file() {
                let size = fs::metadata(&controls).map(|m| m.len()).unwrap_or(0);
                summaries.push(BundleSectionSummary {
                    id: "controls".to_string(),
                    file_count: 1,
                    size_bytes: size,
                    uses_portable_merge: false,
                });
            }
            if sys_dir.is_dir() {
                let mut game_cfgs = Vec::new();
                for entry in fs::read_dir(&sys_dir)?.flatten() {
                    let p = entry.path();
                    if p.is_file() {
                        let name = entry.file_name().to_string_lossy().to_string();
                        if name.ends_with("_ppsspp.ini") {
                            game_cfgs.push((name, p));
                        }
                    }
                }
                push_file_list_summary(&mut summaries, "game_configs", &game_cfgs, true);
            }
            for (sec_id, subdir) in [("cheats", "CHEATS"), ("saves", "SAVEDATA")] {
                let dir = psp_root.join(subdir);
                if dir.is_dir() {
                    let mut files = Vec::new();
                    collect_files_recursive(&dir, &dir, &mut files)?;
                    push_file_list_summary(&mut summaries, sec_id, &files, false);
                }
            }
        }
        SyncPlatform::Switch => {}
    }

    Ok(summaries)
}

fn push_file_list_summary(
    out: &mut Vec<BundleSectionSummary>,
    id: &str,
    files: &[(String, PathBuf)],
    uses_portable_merge: bool,
) {
    if files.is_empty() {
        return;
    }
    let total_bytes: u64 = files
        .iter()
        .map(|(_, p)| fs::metadata(p).map(|m| m.len()).unwrap_or(0))
        .sum();
    out.push(BundleSectionSummary {
        id: id.to_string(),
        file_count: files.len(),
        size_bytes: total_bytes,
        uses_portable_merge,
    });
}

/// Create a portable backup bundle `.zip` containing only the user-selected sections
/// (with device-specific paths/drivers stripped from main config files).
pub fn create_emulator_backup_bundle(
    platform: SyncPlatform,
    root_dir: &Path,
    dest_zip: &Path,
    selected_sections: &[String],
    source_device: &str,
) -> Result<EmulatorBackupBundleManifest> {
    if !root_dir.is_dir() {
        return Err(CoreError::NotFound(format!(
            "emulator directory not found: {}",
            root_dir.display()
        )));
    }
    if let Some(parent) = dest_zip.parent() {
        fs::create_dir_all(parent)?;
    }

    let wanted: HashSet<String> = selected_sections
        .iter()
        .map(|s| s.trim().to_ascii_lowercase())
        .filter(|s| !s.is_empty())
        .collect();

    let tmp_zip = dest_zip.with_extension("unburger_bundle_tmp");
    let file = File::create(&tmp_zip)?;
    let mut zip = ZipWriter::new(file);
    let opts = SimpleFileOptions::default()
        .compression_method(CompressionMethod::Deflated)
        .large_file(true);

    let mut section_summaries: Vec<BundleSectionSummary> = Vec::new();

    let write_bytes = |z: &mut ZipWriter<File>, archive_path: &str, bytes: &[u8]| -> Result<()> {
        z.start_file(archive_path, opts)
            .map_err(|e| CoreError::Archive(e.to_string()))?;
        z.write_all(bytes)?;
        Ok(())
    };

    let write_disk_files = |z: &mut ZipWriter<File>,
                            sec_id: &str,
                            files: &[(String, PathBuf)],
                            filter_cfg: Option<fn(&str) -> String>|
     -> Result<Option<BundleSectionSummary>> {
        if files.is_empty() {
            return Ok(None);
        }
        let mut count = 0usize;
        let mut total_bytes = 0u64;
        for (rel, path) in files {
            let archive_path = format!("sections/{sec_id}/{rel}");
            if let Some(filter_fn) = filter_cfg {
                let raw = read_text_lossy_if_exists(path);
                let filtered = filter_fn(&raw);
                write_bytes(z, &archive_path, filtered.as_bytes())?;
                total_bytes = total_bytes.saturating_add(filtered.len() as u64);
            } else {
                z.start_file(&archive_path, opts)
                    .map_err(|e| CoreError::Archive(e.to_string()))?;
                let mut src = File::open(path)?;
                let copied = std::io::copy(&mut src, z)?;
                total_bytes = total_bytes.saturating_add(copied);
            }
            count += 1;
        }
        Ok(Some(BundleSectionSummary {
            id: sec_id.to_string(),
            file_count: count,
            size_bytes: total_bytes,
            uses_portable_merge: filter_cfg.is_some(),
        }))
    };

    match platform {
        SyncPlatform::Retroarch => {
            if wanted.contains("cfg") {
                let cfg = locate_retroarch_cfg(root_dir);
                if cfg.is_file() {
                    let raw = read_text_lossy(&cfg)?;
                    let portable = filter_retroarch_cfg(&raw);
                    write_bytes(&mut zip, "sections/cfg/retroarch.cfg", portable.as_bytes())?;
                    section_summaries.push(BundleSectionSummary {
                        id: "cfg".to_string(),
                        file_count: 1,
                        size_bytes: portable.len() as u64,
                        uses_portable_merge: true,
                    });
                }
            }
            let config_dir = root_dir.join("config");
            if config_dir.is_dir()
                && (wanted.contains("core_options")
                    || wanted.contains("remaps")
                    || wanted.contains("overrides"))
            {
                let mut all_cfg = Vec::new();
                collect_files_recursive(&config_dir, &config_dir, &mut all_cfg)?;
                let mut opt_files = Vec::new();
                let mut remap_files = Vec::new();
                let mut override_files = Vec::new();
                for (rel, path) in all_cfg {
                    let lower = rel.to_ascii_lowercase();
                    if lower.starts_with("remaps/") {
                        remap_files.push((rel, path));
                    } else if lower.ends_with(".opt") {
                        opt_files.push((rel, path));
                    } else if lower.ends_with(".cfg") {
                        override_files.push((rel, path));
                    }
                }
                if wanted.contains("core_options")
                    && let Some(sum) = write_disk_files(&mut zip, "core_options", &opt_files, None)?
                {
                    section_summaries.push(sum);
                }
                if wanted.contains("remaps")
                    && let Some(sum) = write_disk_files(&mut zip, "remaps", &remap_files, None)?
                {
                    section_summaries.push(sum);
                }
                if wanted.contains("overrides")
                    && let Some(sum) = write_disk_files(
                        &mut zip,
                        "overrides",
                        &override_files,
                        Some(filter_retroarch_cfg),
                    )?
                {
                    section_summaries.push(sum);
                }
            }
            for (sec_id, subdir) in [
                ("shaders", "shaders/presets"),
                ("cheats", "cheats"),
                ("overlays", "overlays"),
                ("saves", "saves"),
            ] {
                if !wanted.contains(sec_id) {
                    continue;
                }
                let dir = root_dir.join(subdir);
                if dir.is_dir() {
                    let mut files = Vec::new();
                    collect_files_recursive(&dir, &dir, &mut files)?;
                    if let Some(sum) = write_disk_files(&mut zip, sec_id, &files, None)? {
                        section_summaries.push(sum);
                    }
                }
            }
        }
        SyncPlatform::Ps2 => {
            if wanted.contains("ini") {
                let ini = locate_ps2_ini(root_dir);
                if ini.is_file() {
                    let raw = read_text_lossy(&ini)?;
                    let portable = filter_ps2_ini(&raw);
                    write_bytes(&mut zip, "sections/ini/PCSX2.ini", portable.as_bytes())?;
                    section_summaries.push(BundleSectionSummary {
                        id: "ini".to_string(),
                        file_count: 1,
                        size_bytes: portable.len() as u64,
                        uses_portable_merge: true,
                    });
                }
            }
            for (sec_id, subdir) in [
                ("gamesettings", "gamesettings"),
                ("cheats", "cheats"),
                ("patches", "patches"),
                ("memcards", "memcards"),
            ] {
                if !wanted.contains(sec_id) {
                    continue;
                }
                let dir = root_dir.join(subdir);
                if dir.is_dir() {
                    let mut files = Vec::new();
                    collect_files_recursive(&dir, &dir, &mut files)?;
                    if let Some(sum) = write_disk_files(&mut zip, sec_id, &files, None)? {
                        section_summaries.push(sum);
                    }
                }
            }
        }
        SyncPlatform::Ppsspp => {
            let psp_root = normalize_ppsspp_psp_root(root_dir);
            let sys_dir = psp_root.join("SYSTEM");
            if wanted.contains("ini") {
                let ini = sys_dir.join("ppsspp.ini");
                if ini.is_file() {
                    let raw = read_text_lossy(&ini)?;
                    let portable = filter_ppsspp_ini(&raw);
                    write_bytes(&mut zip, "sections/ini/ppsspp.ini", portable.as_bytes())?;
                    section_summaries.push(BundleSectionSummary {
                        id: "ini".to_string(),
                        file_count: 1,
                        size_bytes: portable.len() as u64,
                        uses_portable_merge: true,
                    });
                }
            }
            if wanted.contains("controls") {
                let controls = sys_dir.join("controls.ini");
                if controls.is_file() {
                    let bytes = fs::read(&controls)?;
                    write_bytes(&mut zip, "sections/controls/controls.ini", &bytes)?;
                    section_summaries.push(BundleSectionSummary {
                        id: "controls".to_string(),
                        file_count: 1,
                        size_bytes: bytes.len() as u64,
                        uses_portable_merge: false,
                    });
                }
            }
            if wanted.contains("game_configs") && sys_dir.is_dir() {
                let mut game_cfgs = Vec::new();
                for entry in fs::read_dir(&sys_dir)?.flatten() {
                    let p = entry.path();
                    if p.is_file() {
                        let name = entry.file_name().to_string_lossy().to_string();
                        if name.ends_with("_ppsspp.ini") {
                            game_cfgs.push((name, p));
                        }
                    }
                }
                if let Some(sum) = write_disk_files(
                    &mut zip,
                    "game_configs",
                    &game_cfgs,
                    Some(filter_ppsspp_ini),
                )? {
                    section_summaries.push(sum);
                }
            }
            for (sec_id, subdir) in [("cheats", "CHEATS"), ("saves", "SAVEDATA")] {
                if !wanted.contains(sec_id) {
                    continue;
                }
                let dir = psp_root.join(subdir);
                if dir.is_dir() {
                    let mut files = Vec::new();
                    collect_files_recursive(&dir, &dir, &mut files)?;
                    if let Some(sum) = write_disk_files(&mut zip, sec_id, &files, None)? {
                        section_summaries.push(sum);
                    }
                }
            }
        }
        SyncPlatform::Switch => {
            return Err(CoreError::Sync(
                "Portable config bundles are not used for Switch".to_string(),
            ));
        }
    }

    if section_summaries.is_empty() {
        drop(zip);
        let _ = fs::remove_file(&tmp_zip);
        return Err(CoreError::Sync(
            "No files matched the selected backup sections".to_string(),
        ));
    }

    let manifest = EmulatorBackupBundleManifest {
        schema_version: 1,
        platform,
        created_at: Utc::now().to_rfc3339(),
        source_device: source_device.to_string(),
        sections: section_summaries,
    };
    let manifest_json = serde_json::to_vec_pretty(&manifest)?;
    if let Err(e) = write_bytes(&mut zip, BUNDLE_MANIFEST_FILENAME, &manifest_json) {
        drop(zip);
        let _ = fs::remove_file(&tmp_zip);
        return Err(e);
    }
    if let Err(e) = zip.finish() {
        let _ = fs::remove_file(&tmp_zip);
        return Err(CoreError::Archive(e.to_string()));
    }
    if dest_zip.exists() {
        let _ = fs::remove_file(dest_zip);
    }
    fs::rename(&tmp_zip, dest_zip)?;

    Ok(manifest)
}

/// Read the manifest from an existing backup bundle `.zip` so the UI can let the user
/// choose which sections to restore.
pub fn inspect_emulator_backup_bundle(zip_path: &Path) -> Result<EmulatorBackupBundleManifest> {
    let file = File::open(zip_path)?;
    let mut archive = ZipArchive::new(file).map_err(|e| CoreError::Archive(e.to_string()))?;
    let mut entry = archive
        .by_name(BUNDLE_MANIFEST_FILENAME)
        .map_err(|_| CoreError::Archive("Selected ZIP is not a valid Unburger emulator backup bundle".to_string()))?;
    let mut raw = String::new();
    entry.read_to_string(&mut raw)?;
    let manifest: EmulatorBackupBundleManifest = serde_json::from_str(&raw)?;
    Ok(manifest)
}

/// Selectively restore chosen sections from a portable backup bundle into `target_root`.
/// Main config files are merged safely so target device paths and drivers remain intact.
pub fn restore_emulator_backup_bundle(
    zip_path: &Path,
    target_root: &Path,
    selected_sections: &[String],
    backups_root: &Path,
) -> Result<BundleRestoreResult> {
    let manifest = inspect_emulator_backup_bundle(zip_path)?;
    let wanted: HashSet<String> = selected_sections
        .iter()
        .map(|s| s.trim().to_ascii_lowercase())
        .filter(|s| !s.is_empty())
        .collect();
    if wanted.is_empty() {
        return Err(CoreError::Sync(
            "Select at least one section to restore".to_string(),
        ));
    }

    fs::create_dir_all(target_root)?;

    // Create a quick safety backup of the current portable config before restoring
    // inside `portable_bundles/<platform>/` so the user can 1-click roll back in the UI.
    let backup_zip = {
        let bkp_dir = backups_root
            .join("portable_bundles")
            .join(manifest.platform.as_str());
        let ts = Utc::now().format("%Y%m%dT%H%M%SZ");
        let bkp_file = bkp_dir.join(format!("pre_restore_{ts}.zip"));
        let all_local_secs: Vec<String> = scan_available_bundle_sections(manifest.platform, target_root)
            .unwrap_or_default()
            .into_iter()
            .filter(|s| wanted.contains(&s.id))
            .map(|s| s.id)
            .collect();
        if !all_local_secs.is_empty()
            && create_emulator_backup_bundle(
                manifest.platform,
                target_root,
                &bkp_file,
                &all_local_secs,
                "Pre-restore backup",
            )
            .is_ok()
        {
            Some(bkp_file.to_string_lossy().to_string())
        } else {
            None
        }
    };

    let psp_root = if manifest.platform == SyncPlatform::Ppsspp {
        normalize_ppsspp_psp_root(target_root)
    } else {
        target_root.to_path_buf()
    };

    let file = File::open(zip_path)?;
    let mut archive = ZipArchive::new(file).map_err(|e| CoreError::Archive(e.to_string()))?;

    let mut files_written = 0usize;
    let mut merged_configs = 0usize;
    let mut touched_sections: HashSet<String> = HashSet::new();

    for i in 0..archive.len() {
        let mut entry = archive
            .by_index(i)
            .map_err(|e| CoreError::Archive(e.to_string()))?;
        if entry.is_dir() {
            continue;
        }
        let name = entry.name().replace('\\', "/");
        let Some(rest) = name.strip_prefix("sections/") else {
            continue;
        };
        let Some((sec_id, rel_inside)) = rest.split_once('/') else {
            continue;
        };
        let sec_lower = sec_id.to_ascii_lowercase();
        if !wanted.contains(&sec_lower) {
            continue;
        }
        let safe_rel = safe_relative_zip_path(rel_inside)?;

        let stream_entry_to_file = |entry: &mut zip::read::ZipFile<'_, File>, dest: &Path| -> Result<()> {
            if let Some(parent) = dest.parent() {
                fs::create_dir_all(parent)?;
            }
            let tmp = dest.with_extension("unburger_restore_tmp");
            {
                let mut out = File::create(&tmp)?;
                if let Err(e) = std::io::copy(entry, &mut out) {
                    drop(out);
                    let _ = fs::remove_file(&tmp);
                    return Err(e.into());
                }
                out.flush()?;
            }
            if dest.is_file() {
                let _ = fs::remove_file(dest);
            }
            fs::rename(&tmp, dest)?;
            Ok(())
        };

        let read_entry_text_lossy = |entry: &mut zip::read::ZipFile<'_, File>| -> Result<String> {
            let mut data = Vec::new();
            entry.read_to_end(&mut data)?;
            Ok(String::from_utf8_lossy(&data).into_owned())
        };

        match (manifest.platform, sec_lower.as_str()) {
            (SyncPlatform::Retroarch, "cfg") => {
                let dest = locate_retroarch_cfg(target_root);
                if let Some(parent) = dest.parent() {
                    fs::create_dir_all(parent)?;
                }
                let incoming_str = read_entry_text_lossy(&mut entry)?;
                let existing = read_text_lossy_if_exists(&dest);
                let merged = merge_retroarch_cfg(&existing, &incoming_str);
                fs::write(&dest, merged)?;
                merged_configs += 1;
                files_written += 1;
                touched_sections.insert(sec_lower);
            }
            (SyncPlatform::Retroarch, "overrides") => {
                let dest = target_root.join("config").join(&safe_rel);
                if let Some(parent) = dest.parent() {
                    fs::create_dir_all(parent)?;
                }
                let incoming_str = read_entry_text_lossy(&mut entry)?;
                let existing = read_text_lossy_if_exists(&dest);
                let merged = merge_retroarch_cfg(&existing, &incoming_str);
                fs::write(&dest, merged)?;
                merged_configs += 1;
                files_written += 1;
                touched_sections.insert(sec_lower);
            }
            (SyncPlatform::Retroarch, "core_options" | "remaps") => {
                let dest = target_root.join("config").join(&safe_rel);
                stream_entry_to_file(&mut entry, &dest)?;
                files_written += 1;
                touched_sections.insert(sec_lower);
            }
            (SyncPlatform::Retroarch, "shaders") => {
                let dest = target_root.join("shaders").join("presets").join(&safe_rel);
                stream_entry_to_file(&mut entry, &dest)?;
                files_written += 1;
                touched_sections.insert(sec_lower);
            }
            (SyncPlatform::Retroarch, "cheats" | "overlays" | "saves") => {
                let dest = target_root.join(&sec_lower).join(&safe_rel);
                stream_entry_to_file(&mut entry, &dest)?;
                files_written += 1;
                touched_sections.insert(sec_lower);
            }
            (SyncPlatform::Ps2, "ini") => {
                let dest = locate_ps2_ini(target_root);
                if let Some(parent) = dest.parent() {
                    fs::create_dir_all(parent)?;
                }
                let incoming_str = read_entry_text_lossy(&mut entry)?;
                let existing = read_text_lossy_if_exists(&dest);
                let merged = merge_ps2_ini(&existing, &incoming_str);
                fs::write(&dest, merged)?;
                merged_configs += 1;
                files_written += 1;
                touched_sections.insert(sec_lower);
            }
            (SyncPlatform::Ps2, "gamesettings" | "cheats" | "patches" | "memcards") => {
                let dest = target_root.join(&sec_lower).join(&safe_rel);
                stream_entry_to_file(&mut entry, &dest)?;
                files_written += 1;
                touched_sections.insert(sec_lower);
            }
            (SyncPlatform::Ppsspp, "ini") => {
                let dest = psp_root.join("SYSTEM").join("ppsspp.ini");
                if let Some(parent) = dest.parent() {
                    fs::create_dir_all(parent)?;
                }
                let incoming_str = read_entry_text_lossy(&mut entry)?;
                let existing = read_text_lossy_if_exists(&dest);
                let merged = merge_ppsspp_ini(&existing, &incoming_str);
                fs::write(&dest, merged)?;
                merged_configs += 1;
                files_written += 1;
                touched_sections.insert(sec_lower);
            }
            (SyncPlatform::Ppsspp, "controls") => {
                let dest = psp_root.join("SYSTEM").join("controls.ini");
                stream_entry_to_file(&mut entry, &dest)?;
                files_written += 1;
                touched_sections.insert(sec_lower);
            }
            (SyncPlatform::Ppsspp, "game_configs") => {
                let dest = psp_root.join("SYSTEM").join(&safe_rel);
                if let Some(parent) = dest.parent() {
                    fs::create_dir_all(parent)?;
                }
                let incoming_str = read_entry_text_lossy(&mut entry)?;
                let existing = read_text_lossy_if_exists(&dest);
                let merged = merge_ppsspp_ini(&existing, &incoming_str);
                fs::write(&dest, merged)?;
                merged_configs += 1;
                files_written += 1;
                touched_sections.insert(sec_lower);
            }
            (SyncPlatform::Ppsspp, "cheats") => {
                let dest = psp_root.join("CHEATS").join(&safe_rel);
                stream_entry_to_file(&mut entry, &dest)?;
                files_written += 1;
                touched_sections.insert(sec_lower);
            }
            (SyncPlatform::Ppsspp, "saves") => {
                let dest = psp_root.join("SAVEDATA").join(&safe_rel);
                stream_entry_to_file(&mut entry, &dest)?;
                files_written += 1;
                touched_sections.insert(sec_lower);
            }
            _ => {}
        }
    }

    let mut restored_sections: Vec<String> = touched_sections.into_iter().collect();
    restored_sections.sort();

    Ok(BundleRestoreResult {
        platform: manifest.platform,
        restored_sections,
        files_written,
        merged_configs,
        backup_zip,
    })
}
