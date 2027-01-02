use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::fs;
use std::io::{Read, Write};
use std::path::{Component, Path, PathBuf};
use std::sync::Mutex;
use std::time::UNIX_EPOCH;

use chrono::{DateTime, Utc};
use sha2::{Digest, Sha256};
use walkdir::WalkDir;
use zip::write::SimpleFileOptions;
use zip::{CompressionMethod, ZipArchive, ZipWriter};

use crate::catalog::schema::{is_valid_switch_title_id, CatalogIndex, PlatformBadge};
use crate::error::{CoreError, Result};
use crate::state::{InstallationRecord, StateStore};
use crate::switch::{detect_switch_layout, SwitchLayoutKind};

use super::protocol::{
    SwitchProfileInfo, SyncBackupRecord, SyncCompareStatus, SyncItem, SyncItemComparison,
    SyncItemStorage, SyncKind, SyncPlatform, SETTING_SAVE_HASH_CACHE,
};
use super::titles::builtin_switch_title;

const MAX_CONTENT_HASH_BYTES: u64 = 64 * 1024 * 1024;
const RYUJINX_EXTRADATA_SIZE: usize = 0x4000;
pub const DISABLED_MODS_DIR_NAME: &str = ".unburger_disabled_mods";

#[derive(Debug, Clone)]
pub struct DirStats {
    pub file_count: usize,
    pub size_bytes: u64,
    pub last_modified_ms: i64,
    pub last_modified: String,
    pub sha256: String,
}

/// Return true when `tid` can hold a Nintendo Switch / Switch 2 save directory.
/// Switch 1 base application IDs (`0100...`) always end in `000`; `0100...001..FFF`
/// belong to DLC or updates and never hold standalone player saves.
/// Switch 2 / Switch 2 Edition IDs (`0400...`) may end in `000` or `001`.
pub fn is_switch_save_title_id(value: &str) -> bool {
    if !is_valid_switch_title_id(value) {
        return false;
    }
    let upper = value.to_ascii_uppercase();
    if upper.starts_with("0100") {
        return upper.ends_with("000");
    }
    true
}

/// Build a TitleID -> Game Title lookup map from the locally cached catalog index.
/// Switch 2 Edition TitleIDs (`0400...`) on games that also ship a Switch 1 target
/// are tagged with ` (Switch 2)` so both editions stay distinct in LAN Sync lists.
pub fn build_catalog_title_map(store: &StateStore) -> BTreeMap<String, String> {
    let mut map = BTreeMap::new();
    if let Ok(Some(cache)) = store.load_catalog_cache()
        && let Ok(index) = serde_json::from_str::<CatalogIndex>(&cache.raw_json)
    {
        for game in &index.games {
            let has_sw1 = game
                .targets
                .iter()
                .any(|t| t.platform_badge == PlatformBadge::Switch);
            for target in &game.targets {
                let is_sw2_target = target.platform_badge == PlatformBadge::Switch2;
                if let Some(sw) = &target.switch_meta {
                    for tid in &sw.title_ids {
                        let upper = tid.id.trim().to_ascii_uppercase();
                        if is_valid_switch_title_id(&upper) {
                            let label = if is_sw2_target && has_sw1 && upper.starts_with("0400") {
                                format!("{} (Switch 2)", game.title)
                            } else {
                                game.title.clone()
                            };
                            map.entry(upper).or_insert(label);
                        }
                    }
                }
            }
        }
    }
    map
}

pub fn load_save_hash_cache(store: &StateStore) -> HashMap<String, String> {
    let Ok(Some(raw)) = store.get_setting(SETTING_SAVE_HASH_CACHE) else {
        return HashMap::new();
    };
    serde_json::from_str::<HashMap<String, String>>(&raw).unwrap_or_default()
}

pub fn save_save_hash_cache(store: &StateStore, cache: &HashMap<String, String>) {
    if cache.is_empty() {
        return;
    }
    if let Ok(encoded) = serde_json::to_string(cache) {
        let _ = store.set_setting(SETTING_SAVE_HASH_CACHE, &encoded);
    }
}

pub fn resolve_game_name(
    title_id: &str,
    title_map: &BTreeMap<String, String>,
    emu_root: Option<&Path>,
) -> String {
    let tid = title_id.to_ascii_uppercase();
    if let Some(name) = title_map.get(&tid)
        && !name.trim().is_empty()
    {
        return name.clone();
    }
    if let Some(root) = emu_root
        && let Some(meta_name) = read_ryujinx_game_title(root, &tid)
    {
        return meta_name;
    }
    if let Some(name) = builtin_switch_title(&tid) {
        return name.to_string();
    }

    // Derive readable labels for Switch 1 Update/DLC TitleIDs and Switch 2 Edition IDs
    // when they are not listed directly in the catalog or offline TitleDB.
    if let Ok(val) = u64::from_str_radix(&tid, 16) {
        let low12 = val & 0xFFF;
        if tid.starts_with("0100") && low12 != 0 {
            let candidates: Vec<(u64, &str)> = if low12 == 0x800 {
                vec![(val & !0xFFF, "Update")]
            } else {
                let base_same = val & !0xFFF;
                let mut v = Vec::new();
                if base_same >= 0x1000 {
                    v.push((base_same - 0x1000, "DLC"));
                }
                v.push((base_same, "DLC"));
                v
            };
            for (base_val, suffix) in candidates {
                let base_tid = format!("{base_val:016X}");
                if let Some(base_name) = title_map
                    .get(&base_tid)
                    .map(String::as_str)
                    .or_else(|| builtin_switch_title(&base_tid))
                {
                    return format!("{base_name} ({suffix})");
                }
            }
        } else if tid.starts_with("0400") {
            let sw1_equiv = format!("0100{}000", &tid[4..13]);
            if let Some(base_name) = title_map
                .get(&sw1_equiv)
                .map(String::as_str)
                .or_else(|| builtin_switch_title(&sw1_equiv))
            {
                return format!("{base_name} (Switch 2)");
            }
        }
    }

    format!("Switch Title {tid}")
}

fn read_ryujinx_game_title(emu_root: &Path, tid_upper: &str) -> Option<String> {
    let lower = tid_upper.to_ascii_lowercase();
    for candidate in [
        emu_root.join("games").join(&lower).join("gui").join("metadata.json"),
        emu_root.join("games").join(tid_upper).join("gui").join("metadata.json"),
    ] {
        if let Ok(text) = fs::read_to_string(&candidate)
            && let Ok(val) = serde_json::from_str::<serde_json::Value>(&text)
            && let Some(title) = val.get("title").and_then(|v| v.as_str())
            && !title.trim().is_empty()
        {
            return Some(title.trim().to_string());
        }
    }
    None
}

type CollectedFile = (String, PathBuf, u64, i64);

pub(crate) fn is_ignored_junk_file(file_name: &str) -> bool {
    is_ignored_os_junk_file(file_name)
}

fn is_ignored_os_junk_file(file_name: &str) -> bool {
    matches!(
        file_name.to_ascii_lowercase().as_str(),
        ".ds_store" | "thumbs.db" | "desktop.ini" | ".nomedia"
    )
}

fn collect_sorted_files(dir: &Path) -> Result<(Vec<CollectedFile>, u64, i64)> {
    let mut files: Vec<CollectedFile> = Vec::new();
    let mut total_bytes: u64 = 0;
    let mut latest_ms: i64 = 0;

    if let Ok(dir_meta) = fs::metadata(dir)
        && let Ok(mtime) = dir_meta.modified()
        && let Ok(dur) = mtime.duration_since(UNIX_EPOCH)
    {
        latest_ms = dur.as_millis() as i64;
    }

    for entry in WalkDir::new(dir).follow_links(false) {
        let entry = entry.map_err(|e| CoreError::Io(std::io::Error::other(e.to_string())))?;
        if !entry.file_type().is_file() {
            continue;
        }
        let fname = entry.file_name().to_string_lossy();
        if is_ignored_os_junk_file(&fname) {
            continue;
        }
        let path = entry.path().to_path_buf();
        let rel = path
            .strip_prefix(dir)
            .unwrap_or(&path)
            .to_string_lossy()
            .replace('\\', "/")
            .to_ascii_lowercase();
        if rel.is_empty() {
            continue;
        }
        let meta = entry
            .metadata()
            .map_err(|e| CoreError::Io(std::io::Error::other(e.to_string())))?;
        let len = meta.len();
        total_bytes = total_bytes.saturating_add(len);
        let file_ms = meta
            .modified()
            .ok()
            .and_then(|m| m.duration_since(UNIX_EPOCH).ok())
            .map(|d| d.as_millis() as i64)
            .unwrap_or(0);
        if file_ms > latest_ms {
            latest_ms = file_ms;
        }
        files.push((rel, path, len, file_ms));
    }

    files.sort_by(|a, b| a.0.cmp(&b.0));
    Ok((files, total_bytes, latest_ms))
}

fn format_timestamp_ms(ms: i64) -> String {
    if ms > 0 {
        DateTime::<Utc>::from_timestamp_millis(ms)
            .map(|dt| dt.to_rfc3339())
            .unwrap_or_default()
    } else {
        String::new()
    }
}

fn compute_manifest_digest(files: &[CollectedFile]) -> String {
    let mut hasher = Sha256::new();
    hasher.update(b"manifest:v1\n");
    for (rel, _, size, _) in files {
        hasher.update(rel.as_bytes());
        hasher.update(b"\0");
        hasher.update(size.to_string().as_bytes());
        hasher.update(b"\n");
    }
    hex::encode(hasher.finalize())
}

/// Compute directory stats with full byte-level SHA-256 for saves (falling back to manifest
/// digest if a directory exceeds 64 MiB). Uses `hash_cache` when provided to skip re-reading
/// unchanged save directories. Matches Android SafBridge byte format identically.
pub fn compute_save_dir_stats_cached(
    dir: &Path,
    hash_cache: Option<&Mutex<HashMap<String, String>>>,
) -> Result<DirStats> {
    if !dir.is_dir() {
        return Ok(DirStats {
            file_count: 0,
            size_bytes: 0,
            last_modified_ms: 0,
            last_modified: String::new(),
            sha256: String::new(),
        });
    }

    let (files, total_bytes, latest_ms) = collect_sorted_files(dir)?;
    if files.is_empty() {
        return Ok(DirStats {
            file_count: 0,
            size_bytes: 0,
            last_modified_ms: latest_ms,
            last_modified: format_timestamp_ms(latest_ms),
            sha256: String::new(),
        });
    }

    let cache_key = format!(
        "v2|{}|{}|{}|{}",
        dir.to_string_lossy(),
        files.len(),
        total_bytes,
        latest_ms
    );
    if let Some(cache) = hash_cache
        && let Ok(guard) = cache.lock()
        && let Some(hit) = guard.get(&cache_key)
    {
        return Ok(DirStats {
            file_count: files.len(),
            size_bytes: total_bytes,
            last_modified_ms: latest_ms,
            last_modified: format_timestamp_ms(latest_ms),
            sha256: hit.clone(),
        });
    }

    let sha256 = if total_bytes <= MAX_CONTENT_HASH_BYTES {
        let mut hasher = Sha256::new();
        let mut buf = [0u8; 65536];
        for (rel, path, _, _) in &files {
            hasher.update(rel.as_bytes());
            hasher.update(b"\0");
            let mut f = fs::File::open(path)?;
            loop {
                let n = f.read(&mut buf)?;
                if n == 0 {
                    break;
                }
                hasher.update(&buf[..n]);
            }
            hasher.update(b"\n");
        }
        hex::encode(hasher.finalize())
    } else {
        compute_manifest_digest(&files)
    };

    if let Some(cache) = hash_cache
        && let Ok(mut guard) = cache.lock()
    {
        guard.insert(cache_key, sha256.clone());
    }

    Ok(DirStats {
        file_count: files.len(),
        size_bytes: total_bytes,
        last_modified_ms: latest_ms,
        last_modified: format_timestamp_ms(latest_ms),
        sha256,
    })
}

/// Compute directory stats with full byte-level SHA-256 for saves.
pub fn compute_save_dir_stats(dir: &Path) -> Result<DirStats> {
    compute_save_dir_stats_cached(dir, None)
}

/// Compute fast directory stats for mods using a deterministic manifest SHA-256 over sorted
/// (relative_path, size_bytes) without reading multi-gigabyte mod archives during scan.
/// Full cryptographic SHA-256 is verified on every transfer payload.
pub fn compute_mod_dir_stats(dir: &Path) -> Result<DirStats> {
    if !dir.is_dir() {
        return Ok(DirStats {
            file_count: 0,
            size_bytes: 0,
            last_modified_ms: 0,
            last_modified: String::new(),
            sha256: String::new(),
        });
    }
    let (files, total_bytes, latest_ms) = collect_sorted_files(dir)?;
    let sha256 = if files.is_empty() {
        String::new()
    } else {
        compute_manifest_digest(&files)
    };
    Ok(DirStats {
        file_count: files.len(),
        size_bytes: total_bytes,
        last_modified_ms: latest_ms,
        last_modified: format_timestamp_ms(latest_ms),
        sha256,
    })
}

pub fn is_profile_hex(name: &str) -> bool {
    name.len() == 32 && name.chars().all(|c| c.is_ascii_hexdigit())
}

/// Read the TitleID and whether the slot is a primary Account save from Ryujinx `ExtraData0`/`extraData0`.
/// Skips non-gameplay slots (BCAT=2, Temporary=4, Cache=5, SystemBcat=6) so they never shadow
/// the player's actual Account save (SaveDataType=1).
fn read_ryujinx_save_meta(slot_dir: &Path) -> Option<(String, bool)> {
    for meta_name in ["ExtraData0", "extraData0", "ExtraData1", "extraData1"] {
        let p = slot_dir.join(meta_name);
        if let Ok(bytes) = fs::read(&p)
            && bytes.len() >= 8
        {
            let val = u64::from_le_bytes([
                bytes[0], bytes[1], bytes[2], bytes[3], bytes[4], bytes[5], bytes[6], bytes[7],
            ]);
            if val != 0 {
                let tid = format!("{val:016X}");
                if is_switch_save_title_id(&tid) {
                    if bytes.len() > 0x20 {
                        let save_type = bytes[0x20];
                        // 0=System/synthetic, 1=Account, 3=Device; skip 2=Bcat, 4=Temp, 5=Cache, 6=SystemBcat
                        match save_type {
                            0 | 1 => return Some((tid, true)),
                            3 => return Some((tid, false)),
                            _ => return None,
                        }
                    }
                    return Some((tid, true));
                }
            }
        }
    }
    None
}

/// Normalize a user-supplied emulator or save path into its canonical emulator root if recognized.
fn normalize_root(input: &Path) -> PathBuf {
    if let Some((root, _)) = detect_switch_layout(input) {
        return root;
    }
    input.to_path_buf()
}

/// Find the Yuzu-family save root (`.../nand/user/save/0000000000000000`) from an emulator or save path.
pub fn find_yuzu_save_zero_root(path: &Path) -> Option<PathBuf> {
    let norm = normalize_root(path);
    let candidates = [
        norm.join("nand").join("user").join("save").join("0000000000000000"),
        norm.join("user").join("nand").join("user").join("save").join("0000000000000000"),
        path.join("nand").join("user").join("save").join("0000000000000000"),
        path.join("0000000000000000"),
        path.to_path_buf(),
    ];
    for cand in candidates {
        if !cand.is_dir() {
            continue;
        }
        let name = cand.file_name().and_then(|s| s.to_str()).unwrap_or("");
        let name_lower = name.to_ascii_lowercase();
        if name == "0000000000000000" {
            return Some(cand);
        }
        // Never mistake a Switch mod root (load/, mods/, contents/, atmosphere/) for a save folder.
        if matches!(
            name_lower.as_str(),
            "load" | "mods" | "contents" | "atmosphere"
        ) {
            continue;
        }
        if let Ok(rd) = fs::read_dir(&cand) {
            for e in rd.flatten() {
                if e.path().is_dir() {
                    let child = e.file_name().to_string_lossy().to_string();
                    if is_profile_hex(&child) || is_valid_switch_title_id(&child) {
                        return Some(cand);
                    }
                }
            }
        }
    }
    None
}

/// Discover all Switch user profiles across configured Yuzu-family roots.
pub fn list_switch_profiles(roots: &[PathBuf]) -> Vec<SwitchProfileInfo> {
    let mut by_id: BTreeMap<String, SwitchProfileInfo> = BTreeMap::new();
    for raw_root in roots {
        if !raw_root.is_dir() {
            continue;
        }
        let norm_root = normalize_root(raw_root);
        let root_str = norm_root.to_string_lossy().to_string();
        let Some(zero_root) = find_yuzu_save_zero_root(raw_root) else {
            continue;
        };
        let zero_name = zero_root.file_name().and_then(|s| s.to_str()).unwrap_or("");
        if is_profile_hex(zero_name) {
            let count = count_title_subdirs(&zero_root);
            let pid = zero_name.to_string();
            by_id
                .entry(pid.clone())
                .and_modify(|info| info.save_count = info.save_count.max(count))
                .or_insert(SwitchProfileInfo {
                    profile_id: pid,
                    save_count: count,
                    source_root: root_str,
                });
            continue;
        }
        let Ok(rd) = fs::read_dir(&zero_root) else {
            continue;
        };
        for entry in rd.flatten() {
            let p = entry.path();
            if !p.is_dir() {
                continue;
            }
            let child = entry.file_name().to_string_lossy().to_string();
            if is_profile_hex(&child) {
                let count = count_title_subdirs(&p);
                by_id
                    .entry(child.clone())
                    .and_modify(|info| info.save_count = info.save_count.max(count))
                    .or_insert(SwitchProfileInfo {
                        profile_id: child,
                        save_count: count,
                        source_root: root_str.clone(),
                    });
            }
        }
    }
    let mut out: Vec<SwitchProfileInfo> = by_id.into_values().collect();
    out.sort_by(|a, b| {
        b.save_count
            .cmp(&a.save_count)
            .then_with(|| a.profile_id.cmp(&b.profile_id))
    });
    out
}

fn count_title_subdirs(profile_dir: &Path) -> usize {
    fs::read_dir(profile_dir)
        .map(|rd| {
            rd.flatten()
                .filter(|e| {
                    e.path().is_dir()
                        && is_valid_switch_title_id(&e.file_name().to_string_lossy().to_ascii_uppercase())
                })
                .count()
        })
        .unwrap_or(0)
}

/// Find the preferred active Switch profile directory (32-hex folder) for creating new saves.
pub fn find_preferred_yuzu_profile_dir(
    emu_or_save_root: &Path,
    preferred_profile: Option<&str>,
) -> Option<(PathBuf, String)> {
    let zero_root = find_yuzu_save_zero_root(emu_or_save_root)?;
    let name = zero_root.file_name().and_then(|s| s.to_str()).unwrap_or("");
    if is_profile_hex(name) {
        return Some((zero_root.clone(), name.to_string()));
    }

    let mut profiles: Vec<(PathBuf, String, usize)> = Vec::new();
    if let Ok(rd) = fs::read_dir(&zero_root) {
        for entry in rd.flatten() {
            let p = entry.path();
            if !p.is_dir() {
                continue;
            }
            let child_name = entry.file_name().to_string_lossy().to_string();
            if is_profile_hex(&child_name) {
                let count = count_title_subdirs(&p);
                profiles.push((p, child_name, count));
            }
        }
    }

    if let Some(pref) = preferred_profile.map(str::trim).filter(|s| is_profile_hex(s)) {
        if let Some((p, pid, _)) = profiles
            .iter()
            .find(|(_, pid, _)| pid.eq_ignore_ascii_case(pref))
        {
            return Some((p.clone(), pid.clone()));
        }
        if zero_root.file_name().and_then(|s| s.to_str()) == Some("0000000000000000") {
            return Some((zero_root.join(pref), pref.to_string()));
        }
    }

    profiles.sort_by(|a, b| b.2.cmp(&a.2).then_with(|| a.1.cmp(&b.1)));
    if let Some((p, pid, _)) = profiles.into_iter().next() {
        return Some((p, pid));
    }

    if zero_root.file_name().and_then(|s| s.to_str()) == Some("0000000000000000") {
        let fallback_profile = "00000000000000000000000000000001".to_string();
        return Some((zero_root.join(&fallback_profile), fallback_profile));
    }

    Some((zero_root, String::new()))
}

struct SaveScanJob {
    tid: String,
    dir: PathBuf,
    norm_root: PathBuf,
    root_str: String,
    profile_id: Option<String>,
    is_primary: bool,
}

struct ModScanJob {
    id: String,
    tid: String,
    mod_folder: String,
    dir: PathBuf,
    norm_root: PathBuf,
    root_str: String,
    disabled: bool,
}

fn parallel_map<T: Send, R: Send>(
    items: Vec<T>,
    max_workers: usize,
    worker_fn: impl Fn(T) -> R + Sync,
) -> Vec<R> {
    if items.len() <= 1 {
        return items.into_iter().map(worker_fn).collect();
    }
    let workers = std::thread::available_parallelism()
        .map(|n| n.get())
        .unwrap_or(4)
        .min(max_workers)
        .min(items.len())
        .max(1);

    let queue = Mutex::new(items.into_iter());
    let results = Mutex::new(Vec::new());
    std::thread::scope(|scope| {
        for _ in 0..workers {
            scope.spawn(|| loop {
                let next = {
                    let Ok(mut q) = queue.lock() else {
                        break;
                    };
                    q.next()
                };
                let Some(item) = next else {
                    break;
                };
                let out = worker_fn(item);
                if let Ok(mut r) = results.lock() {
                    r.push(out);
                }
            });
        }
    });
    results.into_inner().unwrap_or_default()
}

pub fn scan_switch_saves_in_roots(
    roots: &[PathBuf],
    title_map: &BTreeMap<String, String>,
    preferred_profile: Option<&str>,
) -> Result<Vec<SyncItem>> {
    scan_switch_saves_in_roots_cached(roots, title_map, preferred_profile, None)
}

pub fn scan_switch_saves_in_roots_cached(
    roots: &[PathBuf],
    title_map: &BTreeMap<String, String>,
    preferred_profile: Option<&str>,
    hash_cache: Option<&Mutex<HashMap<String, String>>>,
) -> Result<Vec<SyncItem>> {
    let pref_clean = preferred_profile
        .map(str::trim)
        .filter(|s| is_profile_hex(s));
    let mut jobs: Vec<SaveScanJob> = Vec::new();
    let mut seen_paths: BTreeSet<PathBuf> = BTreeSet::new();

    for raw_root in roots {
        if !raw_root.is_dir() {
            continue;
        }
        let norm_root = normalize_root(raw_root);
        let root_str = norm_root.to_string_lossy().to_string();

        // 1. Yuzu / Eden / Citron / Sudachi layout
        if let Some(zero_root) = find_yuzu_save_zero_root(raw_root) {
            let mut scan_profile_dirs: Vec<(PathBuf, Option<String>)> = Vec::new();
            let zero_name = zero_root.file_name().and_then(|s| s.to_str()).unwrap_or("");
            if is_profile_hex(zero_name) {
                if pref_clean.is_none_or(|p| p.eq_ignore_ascii_case(zero_name)) {
                    scan_profile_dirs.push((zero_root.clone(), Some(zero_name.to_string())));
                }
            } else if let Ok(rd) = fs::read_dir(&zero_root) {
                let mut direct_tids = false;
                let mut discovered_profiles: Vec<(PathBuf, String, usize)> = Vec::new();
                for entry in rd.flatten() {
                    let p = entry.path();
                    if !p.is_dir() {
                        continue;
                    }
                    let n = entry.file_name().to_string_lossy().to_string();
                    if is_profile_hex(&n) {
                        let count = count_title_subdirs(&p);
                        discovered_profiles.push((p, n, count));
                    } else if is_switch_save_title_id(&n) {
                        direct_tids = true;
                    }
                }
                discovered_profiles.sort_by(|a, b| b.2.cmp(&a.2).then_with(|| a.1.cmp(&b.1)));
                if let Some(pref) = pref_clean {
                    for (p, n, _) in discovered_profiles {
                        if n.eq_ignore_ascii_case(pref) {
                            scan_profile_dirs.push((p, Some(n)));
                        }
                    }
                } else {
                    for (p, n, _) in discovered_profiles {
                        scan_profile_dirs.push((p, Some(n)));
                    }
                }
                if direct_tids {
                    scan_profile_dirs.push((zero_root.clone(), None));
                }
            }

            let primary_profile_for_root = scan_profile_dirs
                .first()
                .and_then(|(_, pid)| pid.clone());

            for (profile_dir, profile_id) in scan_profile_dirs {
                let Ok(rd) = fs::read_dir(&profile_dir) else {
                    continue;
                };
                let is_primary = primary_profile_for_root.is_some()
                    && profile_id == primary_profile_for_root;
                for entry in rd.flatten() {
                    let p = entry.path();
                    if !p.is_dir() {
                        continue;
                    }
                    let tid = entry.file_name().to_string_lossy().to_ascii_uppercase();
                    if !is_switch_save_title_id(&tid) {
                        continue;
                    }
                    if !seen_paths.insert(p.clone()) {
                        continue;
                    }
                    jobs.push(SaveScanJob {
                        tid,
                        dir: p,
                        norm_root: norm_root.clone(),
                        root_str: root_str.clone(),
                        profile_id: profile_id.clone(),
                        is_primary,
                    });
                }
            }
        }

        // 2. Ryujinx layout: bis/user/save/<slot>/0 + extraData0
        let ryu_save_dir = norm_root.join("bis").join("user").join("save");
        if ryu_save_dir.is_dir()
            && let Ok(rd) = fs::read_dir(&ryu_save_dir)
        {
            for entry in rd.flatten() {
                let slot_dir = entry.path();
                if !slot_dir.is_dir() {
                    continue;
                }
                let data_dir = slot_dir.join("0");
                if !data_dir.is_dir() {
                    continue;
                }
                let Some((tid, is_account_save)) = read_ryujinx_save_meta(&slot_dir) else {
                    continue;
                };
                if !seen_paths.insert(data_dir.clone()) {
                    continue;
                }
                jobs.push(SaveScanJob {
                    tid,
                    dir: data_dir,
                    norm_root: norm_root.clone(),
                    root_str: root_str.clone(),
                    profile_id: None,
                    is_primary: is_account_save,
                });
            }
        }
    }

    let computed = parallel_map(jobs, 8, |job| -> Option<(SyncItem, bool)> {
        let stats = compute_save_dir_stats_cached(&job.dir, hash_cache).ok()?;
        if stats.file_count == 0 {
            return None;
        }
        let rel = job
            .dir
            .strip_prefix(&job.norm_root)
            .ok()
            .map(|r| r.to_string_lossy().replace('\\', "/"))
            .unwrap_or_default();
        Some((
            SyncItem {
                id: job.tid.clone(),
                title_id: job.tid.clone(),
                game_name: resolve_game_name(&job.tid, title_map, Some(&job.norm_root)),
                mod_name: None,
                kind: SyncKind::Save,
                last_modified: stats.last_modified,
                last_modified_ms: stats.last_modified_ms,
                size_bytes: stats.size_bytes,
                file_count: stats.file_count,
                sha256: stats.sha256,
                source_root: job.root_str,
                rel_path: rel,
                local_path: Some(job.dir.to_string_lossy().to_string()),
                profile_id: job.profile_id,
                disabled: false,
                platform: SyncPlatform::Switch,
                storage: SyncItemStorage::Directory,
                is_shared_memcard: false,
            },
            job.is_primary,
        ))
    });

    let mut by_tid: BTreeMap<String, (SyncItem, bool)> = BTreeMap::new();
    for (item, is_primary) in computed.into_iter().flatten() {
        let tid = item.title_id.clone();
        match by_tid.get(&tid) {
            Some((existing, existing_primary)) => {
                if (is_primary && !*existing_primary)
                    || (is_primary == *existing_primary
                        && item.last_modified_ms > existing.last_modified_ms)
                {
                    by_tid.insert(tid, (item, is_primary));
                }
            }
            None => {
                by_tid.insert(tid, (item, is_primary));
            }
        }
    }

    let mut out: Vec<SyncItem> = by_tid.into_values().map(|(i, _)| i).collect();
    out.sort_by(|a, b| {
        b.last_modified_ms
            .cmp(&a.last_modified_ms)
            .then_with(|| a.game_name.cmp(&b.game_name))
    });
    Ok(out)
}

pub fn scan_switch_mods_in_roots(
    roots: &[PathBuf],
    installations: &[InstallationRecord],
    title_map: &BTreeMap<String, String>,
) -> Result<Vec<SyncItem>> {
    let mut jobs: Vec<ModScanJob> = Vec::new();
    let mut seen_dirs: BTreeSet<PathBuf> = BTreeSet::new();

    // 1. Collect all Switch / Switch 2 emulator mod folders directly on disk.
    for raw_root in roots {
        if !raw_root.is_dir() {
            continue;
        }
        let (norm_root, layout) = detect_switch_layout(raw_root)
            .unwrap_or_else(|| (raw_root.to_path_buf(), SwitchLayoutKind::DirectModRoot));
        let root_str = norm_root.to_string_lossy().to_string();

        let (mods_base, nested_mod_folders) = match layout {
            SwitchLayoutKind::YuzuFamily => (norm_root.join("load"), true),
            SwitchLayoutKind::RyujinxFamily => (norm_root.join("mods").join("contents"), true),
            SwitchLayoutKind::AtmosphereSd => (norm_root.join("atmosphere").join("contents"), false),
            SwitchLayoutKind::DirectModRoot => {
                if raw_root.join("load").is_dir() {
                    (raw_root.join("load"), true)
                } else {
                    (raw_root.to_path_buf(), true)
                }
            }
        };

        if !mods_base.is_dir() {
            continue;
        }
        let Ok(tid_entries) = fs::read_dir(&mods_base) else {
            continue;
        };
        for tid_entry in tid_entries.flatten() {
            let tid_path = tid_entry.path();
            if !tid_path.is_dir() {
                continue;
            }
            let tid = tid_entry.file_name().to_string_lossy().to_ascii_uppercase();
            if !is_valid_switch_title_id(&tid) {
                continue;
            }

            if nested_mod_folders {
                let Ok(mod_entries) = fs::read_dir(&tid_path) else {
                    continue;
                };
                for mod_entry in mod_entries.flatten() {
                    let mod_path = mod_entry.path();
                    if !mod_path.is_dir() {
                        continue;
                    }
                    let mod_folder = mod_entry.file_name().to_string_lossy().to_string();
                    if mod_folder.starts_with('.') {
                        continue;
                    }
                    if !seen_dirs.insert(mod_path.clone()) {
                        continue;
                    }
                    jobs.push(ModScanJob {
                        id: format!("{tid}/{mod_folder}"),
                        tid: tid.clone(),
                        mod_folder,
                        dir: mod_path,
                        norm_root: norm_root.clone(),
                        root_str: root_str.clone(),
                        disabled: false,
                    });
                }
            } else {
                if !seen_dirs.insert(tid_path.clone()) {
                    continue;
                }
                let mod_folder = "LayeredFS".to_string();
                jobs.push(ModScanJob {
                    id: format!("{tid}/{mod_folder}"),
                    tid,
                    mod_folder,
                    dir: tid_path,
                    norm_root: norm_root.clone(),
                    root_str: root_str.clone(),
                    disabled: false,
                });
            }
        }

        // 1b. Also scan mods parked in <norm_root>/.unburger_disabled_mods/<TitleID>/<mod_folder>.
        let disabled_base = norm_root.join(DISABLED_MODS_DIR_NAME);
        if disabled_base.is_dir()
            && let Ok(tid_entries) = fs::read_dir(&disabled_base)
        {
            for tid_entry in tid_entries.flatten() {
                let tid_path = tid_entry.path();
                if !tid_path.is_dir() {
                    continue;
                }
                let tid = tid_entry.file_name().to_string_lossy().to_ascii_uppercase();
                if !is_valid_switch_title_id(&tid) {
                    continue;
                }
                let Ok(mod_entries) = fs::read_dir(&tid_path) else {
                    continue;
                };
                for mod_entry in mod_entries.flatten() {
                    let mod_path = mod_entry.path();
                    if !mod_path.is_dir() {
                        continue;
                    }
                    let mod_folder = mod_entry.file_name().to_string_lossy().to_string();
                    if mod_folder.starts_with('.') || !seen_dirs.insert(mod_path.clone()) {
                        continue;
                    }
                    jobs.push(ModScanJob {
                        id: format!("{tid}/{mod_folder}"),
                        tid: tid.clone(),
                        mod_folder,
                        dir: mod_path,
                        norm_root: norm_root.clone(),
                        root_str: root_str.clone(),
                        disabled: true,
                    });
                }
            }
        }
    }

    // 2. Include tracked Switch installations from StateStore if they live outside configured roots.
    for inst in installations {
        if inst.status != "installed" || !inst.install_kind.starts_with("switch") {
            continue;
        }
        let Some(tid) = inst.title_id.as_deref().map(|s| s.to_ascii_uppercase()) else {
            continue;
        };
        if !is_valid_switch_title_id(&tid) || inst.install_path.starts_with("content://") {
            continue;
        }
        let mod_folder = inst
            .mod_folder_name
            .clone()
            .filter(|s| !s.trim().is_empty())
            .unwrap_or_else(|| inst.game_id.clone());
        let base = PathBuf::from(&inst.install_path);
        let candidates = [
            base.join("load").join(&tid).join(&mod_folder),
            base.join("mods").join("contents").join(&tid).join(&mod_folder),
            base.join(&tid).join(&mod_folder),
            base.join("atmosphere").join("contents").join(&tid),
        ];
        if let Some(found) = candidates.into_iter().find(|p| p.is_dir())
            && seen_dirs.insert(found.clone())
        {
            jobs.push(ModScanJob {
                id: format!("{tid}/{mod_folder}"),
                tid,
                mod_folder,
                dir: found,
                norm_root: base,
                root_str: inst.install_path.clone(),
                disabled: false,
            });
        }
    }

    let computed = parallel_map(jobs, 8, |job| -> Option<SyncItem> {
        let stats = compute_mod_dir_stats(&job.dir).ok()?;
        if stats.file_count == 0 {
            return None;
        }
        let rel = job
            .dir
            .strip_prefix(&job.norm_root)
            .ok()
            .map(|r| r.to_string_lossy().replace('\\', "/"))
            .unwrap_or_default();
        Some(SyncItem {
            id: job.id,
            title_id: job.tid.clone(),
            game_name: resolve_game_name(&job.tid, title_map, Some(&job.norm_root)),
            mod_name: Some(job.mod_folder),
            kind: SyncKind::Mod,
            last_modified: stats.last_modified,
            last_modified_ms: stats.last_modified_ms,
            size_bytes: stats.size_bytes,
            file_count: stats.file_count,
            sha256: stats.sha256,
            source_root: job.root_str,
            rel_path: rel,
            local_path: Some(job.dir.to_string_lossy().to_string()),
            profile_id: None,
            disabled: job.disabled,
            platform: SyncPlatform::Switch,
            storage: SyncItemStorage::Directory,
            is_shared_memcard: false,
        })
    });

    let mut by_id: BTreeMap<String, SyncItem> = BTreeMap::new();
    for item in computed.into_iter().flatten() {
        let key = item.id.to_ascii_uppercase();
        match by_id.get(&key) {
            Some(existing) if !existing.disabled && item.disabled => {}
            Some(existing)
                if existing.disabled == item.disabled
                    && existing.last_modified_ms >= item.last_modified_ms => {}
            _ => {
                by_id.insert(key, item);
            }
        }
    }

    let mut out: Vec<SyncItem> = by_id.into_values().collect();
    out.sort_by(|a, b| {
        b.last_modified_ms
            .cmp(&a.last_modified_ms)
            .then_with(|| a.game_name.cmp(&b.game_name))
    });
    Ok(out)
}

/// Build an up-to-date `SyncItem` for a single directory immediately after applying a transfer.
#[allow(clippy::too_many_arguments)]
pub fn build_sync_item_from_dir(
    kind: SyncKind,
    item_id: &str,
    dir: &Path,
    source_root: String,
    rel_path: String,
    local_path: Option<String>,
    profile_id: Option<String>,
    title_map: &BTreeMap<String, String>,
) -> Result<Option<SyncItem>> {
    let stats = match kind {
        SyncKind::Save => compute_save_dir_stats(dir)?,
        SyncKind::Mod => compute_mod_dir_stats(dir)?,
    };
    if stats.file_count == 0 {
        return Ok(None);
    }
    let (tid, mod_name) = match kind {
        SyncKind::Save => (item_id.trim().to_ascii_uppercase(), None),
        SyncKind::Mod => {
            let mut parts = item_id.splitn(2, '/');
            let t = parts.next().unwrap_or("").trim().to_ascii_uppercase();
            let m = parts.next().unwrap_or("Mod").to_string();
            (t, Some(m))
        }
    };
    let emu_root_opt = if source_root.starts_with("content://") || source_root.is_empty() {
        None
    } else {
        Some(Path::new(&source_root))
    };
    Ok(Some(SyncItem {
        id: item_id.to_string(),
        title_id: tid.clone(),
        game_name: resolve_game_name(&tid, title_map, emu_root_opt),
        mod_name,
        kind,
        last_modified: stats.last_modified,
        last_modified_ms: stats.last_modified_ms,
        size_bytes: stats.size_bytes,
        file_count: stats.file_count,
        sha256: stats.sha256,
        source_root,
        rel_path,
        local_path,
        profile_id,
        disabled: false,
        platform: SyncPlatform::Switch,
        storage: SyncItemStorage::Directory,
        is_shared_memcard: false,
    }))
}

/// Compare local and remote items of the same kind, checking digest equality before timestamps.
pub fn compare_item_lists(
    local_items: &[SyncItem],
    remote_items: &[SyncItem],
) -> Vec<SyncItemComparison> {
    let mut keys: BTreeMap<String, (Option<SyncItem>, Option<SyncItem>)> = BTreeMap::new();
    for item in local_items {
        let key = item.id.to_ascii_uppercase();
        keys.entry(key).or_insert((None, None)).0 = Some(item.clone());
    }
    for item in remote_items {
        let key = item.id.to_ascii_uppercase();
        keys.entry(key).or_insert((None, None)).1 = Some(item.clone());
    }

    let mut out = Vec::with_capacity(keys.len());
    for (_key, (local, remote)) in keys {
        let primary = local.as_ref().or(remote.as_ref());
        let Some(ref_item) = primary else {
            continue;
        };
        let status = match (&local, &remote) {
            (Some(l), Some(r)) => {
                if !l.sha256.is_empty() && l.sha256.eq_ignore_ascii_case(&r.sha256) {
                    SyncCompareStatus::InSync
                } else if l.last_modified_ms > r.last_modified_ms {
                    SyncCompareStatus::LocalNewer
                } else if r.last_modified_ms > l.last_modified_ms {
                    SyncCompareStatus::RemoteNewer
                } else {
                    SyncCompareStatus::Differs
                }
            }
            (Some(_), None) => SyncCompareStatus::OnlyLocal,
            (None, Some(_)) => SyncCompareStatus::OnlyRemote,
            (None, None) => continue,
        };
        let game_name = match (&local, &remote) {
            (Some(l), Some(r)) => {
                if !l.game_name.starts_with("Switch Title ") {
                    l.game_name.clone()
                } else {
                    r.game_name.clone()
                }
            }
            _ => ref_item.game_name.clone(),
        };
        out.push(SyncItemComparison {
            id: ref_item.id.clone(),
            title_id: ref_item.title_id.clone(),
            game_name,
            mod_name: ref_item.mod_name.clone(),
            kind: ref_item.kind,
            platform: ref_item.platform,
            storage: ref_item.storage,
            is_shared_memcard: local.as_ref().is_some_and(|i| i.is_shared_memcard)
                || remote.as_ref().is_some_and(|i| i.is_shared_memcard),
            status,
            local,
            remote,
        });
    }

    out.sort_by(|a, b| {
        let a_ts = a
            .local
            .as_ref()
            .map(|i| i.last_modified_ms)
            .unwrap_or(0)
            .max(a.remote.as_ref().map(|i| i.last_modified_ms).unwrap_or(0));
        let b_ts = b
            .local
            .as_ref()
            .map(|i| i.last_modified_ms)
            .unwrap_or(0)
            .max(b.remote.as_ref().map(|i| i.last_modified_ms).unwrap_or(0));
        b_ts.cmp(&a_ts).then_with(|| a.game_name.cmp(&b.game_name))
    });
    out
}

/// Pack a directory into a ZIP file and return its SHA-256 hex digest.
/// Uses Deflate for saves and Stored for mods (which are usually already compressed archives).
pub fn pack_directory_to_zip(src_dir: &Path, dest_zip: &Path, kind: SyncKind) -> Result<String> {
    pack_directory_to_zip_with_progress(src_dir, dest_zip, kind, |_, _, _, _| {})
}

/// Pack a directory into a ZIP file while reporting `(bytes_done, bytes_total, files_done, files_total)`.
pub fn pack_directory_to_zip_with_progress(
    src_dir: &Path,
    dest_zip: &Path,
    kind: SyncKind,
    mut on_progress: impl FnMut(u64, u64, usize, usize),
) -> Result<String> {
    if !src_dir.is_dir() {
        return Err(CoreError::NotFound(format!(
            "source directory does not exist: {}",
            src_dir.display()
        )));
    }
    if let Some(parent) = dest_zip.parent() {
        fs::create_dir_all(parent)?;
    }

    let mut files: Vec<(String, PathBuf, u64)> = Vec::new();
    let mut total_bytes: u64 = 0;
    for entry in WalkDir::new(src_dir).follow_links(false) {
        let entry = entry.map_err(|e| CoreError::Io(std::io::Error::other(e.to_string())))?;
        if entry.file_type().is_file() {
            let p = entry.path().to_path_buf();
            let rel = p
                .strip_prefix(src_dir)
                .unwrap_or(&p)
                .to_string_lossy()
                .replace('\\', "/");
            if !rel.is_empty() {
                let sz = entry.metadata().map(|m| m.len()).unwrap_or(0);
                total_bytes = total_bytes.saturating_add(sz);
                files.push((rel, p, sz));
            }
        }
    }
    files.sort_by(|a, b| a.0.cmp(&b.0));
    let total_files = files.len();

    let out_file = fs::File::create(dest_zip)?;
    let mut zip = ZipWriter::new(out_file);
    let method = match kind {
        SyncKind::Save => CompressionMethod::Deflated,
        SyncKind::Mod => CompressionMethod::Stored,
    };
    let opts = SimpleFileOptions::default()
        .compression_method(method)
        .large_file(true);

    on_progress(0, total_bytes, 0, total_files);
    let mut bytes_done: u64 = 0;
    let mut files_done: usize = 0;
    let mut last_emit = std::time::Instant::now();
    let mut buf = [0u8; 65536];

    for (rel, p, _sz) in files {
        zip.start_file(&rel, opts)
            .map_err(|e| CoreError::Archive(e.to_string()))?;
        let mut f = fs::File::open(&p)?;
        loop {
            let n = f.read(&mut buf)?;
            if n == 0 {
                break;
            }
            zip.write_all(&buf[..n])?;
            bytes_done = bytes_done.saturating_add(n as u64);
            if last_emit.elapsed() >= std::time::Duration::from_millis(90) {
                last_emit = std::time::Instant::now();
                on_progress(bytes_done, total_bytes, files_done, total_files);
            }
        }
        files_done += 1;
        if files_done == total_files || last_emit.elapsed() >= std::time::Duration::from_millis(90)
        {
            last_emit = std::time::Instant::now();
            on_progress(bytes_done, total_bytes, files_done, total_files);
        }
    }
    zip.finish()
        .map_err(|e| CoreError::Archive(e.to_string()))?;

    on_progress(total_bytes, total_bytes, total_files, total_files);
    compute_file_sha256(dest_zip)
}

pub fn compute_file_sha256(path: &Path) -> Result<String> {
    let mut f = fs::File::open(path)?;
    let mut hasher = Sha256::new();
    let mut buf = [0u8; 65536];
    loop {
        let n = f.read(&mut buf)?;
        if n == 0 {
            break;
        }
        hasher.update(&buf[..n]);
    }
    Ok(hex::encode(hasher.finalize()))
}

fn sanitize_zip_rel_path(name: &str) -> Result<PathBuf> {
    let normalized = name.replace('\\', "/");
    let rel = Path::new(&normalized);
    let mut clean = PathBuf::new();
    for comp in rel.components() {
        match comp {
            Component::Normal(part) => clean.push(part),
            Component::CurDir => {}
            Component::ParentDir | Component::RootDir | Component::Prefix(_) => {
                return Err(CoreError::ArchiveTraversal(name.to_string()));
            }
        }
    }
    if clean.as_os_str().is_empty() {
        return Err(CoreError::ArchiveTraversal(name.to_string()));
    }
    Ok(clean)
}

/// Safely unpack a ZIP archive into `dest_dir` with Zip Slip and symlink protection.
pub fn unpack_zip_safely(zip_path: &Path, dest_dir: &Path) -> Result<usize> {
    unpack_zip_safely_with_progress(zip_path, dest_dir, |_, _, _, _| {})
}

/// Safely unpack a ZIP archive while reporting `(bytes_done, bytes_total, files_done, files_total)`.
pub fn unpack_zip_safely_with_progress(
    zip_path: &Path,
    dest_dir: &Path,
    mut on_progress: impl FnMut(u64, u64, usize, usize),
) -> Result<usize> {
    let f = fs::File::open(zip_path)?;
    let mut archive = ZipArchive::new(f).map_err(|e| CoreError::Archive(e.to_string()))?;
    if dest_dir.exists() {
        fs::remove_dir_all(dest_dir)?;
    }
    fs::create_dir_all(dest_dir)?;

    let mut total_files = 0usize;
    let mut total_bytes = 0u64;
    for i in 0..archive.len() {
        if let Ok(entry) = archive.by_index(i)
            && !entry.is_dir()
        {
            total_files += 1;
            total_bytes = total_bytes.saturating_add(entry.size());
        }
    }

    on_progress(0, total_bytes, 0, total_files);
    let mut count = 0usize;
    let mut bytes_done = 0u64;
    let mut last_emit = std::time::Instant::now();
    let mut buf = [0u8; 65536];

    for i in 0..archive.len() {
        let mut entry = archive
            .by_index(i)
            .map_err(|e| CoreError::Archive(e.to_string()))?;
        if entry.is_dir() {
            continue;
        }
        if entry.is_symlink() {
            return Err(CoreError::ArchiveTraversal(entry.name().to_string()));
        }
        let rel = sanitize_zip_rel_path(entry.name())?;
        let out_path = dest_dir.join(&rel);
        if let Some(parent) = out_path.parent() {
            fs::create_dir_all(parent)?;
        }
        let mut out = fs::File::create(&out_path)?;
        loop {
            let n = entry.read(&mut buf)?;
            if n == 0 {
                break;
            }
            out.write_all(&buf[..n])?;
            bytes_done = bytes_done.saturating_add(n as u64);
            if last_emit.elapsed() >= std::time::Duration::from_millis(90) {
                last_emit = std::time::Instant::now();
                on_progress(bytes_done, total_bytes, count, total_files);
            }
        }
        count += 1;
        if count == total_files || last_emit.elapsed() >= std::time::Duration::from_millis(90) {
            last_emit = std::time::Instant::now();
            on_progress(bytes_done, total_bytes, count, total_files);
        }
    }
    on_progress(total_bytes, total_bytes, count, total_files);
    Ok(count)
}

pub fn safe_backup_slug(raw: &str) -> String {
    raw.chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || c == '-' || c == '_' {
                c
            } else {
                '_'
            }
        })
        .collect()
}

/// Create a timestamped ZIP backup of an existing directory before overwriting it.
pub fn create_sync_backup(
    backups_root: &Path,
    kind: SyncKind,
    item_id: &str,
    game_name: &str,
    existing_dir: &Path,
    source_root: Option<&str>,
    rel_path: Option<&str>,
) -> Result<Option<PathBuf>> {
    if !existing_dir.is_dir() {
        return Ok(None);
    }
    let has_files = WalkDir::new(existing_dir)
        .follow_links(false)
        .into_iter()
        .flatten()
        .any(|e| e.file_type().is_file());
    if !has_files {
        return Ok(None);
    }

    let ts = Utc::now().format("%Y%m%d-%H%M%S-%3f").to_string();
    let slug = safe_backup_slug(item_id);
    let dir = backups_root
        .join("sync_backups")
        .join(kind.as_str())
        .join(&slug);
    fs::create_dir_all(&dir)?;

    let zip_path = dir.join(format!("{ts}.zip"));
    pack_directory_to_zip(existing_dir, &zip_path, kind)?;

    let meta_path = dir.join(format!("{ts}.json"));
    let meta = serde_json::json!({
        "kind": kind.as_str(),
        "item_id": item_id,
        "game_name": game_name,
        "created_at": Utc::now().to_rfc3339(),
        "target_dir": existing_dir.to_string_lossy(),
        "source_root": source_root,
        "rel_path": rel_path,
    });
    let _ = fs::write(&meta_path, serde_json::to_string_pretty(&meta)?);

    Ok(Some(zip_path))
}

pub fn list_sync_backups(backups_root: &Path) -> Result<Vec<SyncBackupRecord>> {
    let base = backups_root.join("sync_backups");
    if !base.is_dir() {
        return Ok(Vec::new());
    }
    let mut records = Vec::new();
    for entry in WalkDir::new(&base).follow_links(false) {
        let Ok(entry) = entry else { continue };
        if !entry.file_type().is_file() {
            continue;
        }
        let p = entry.path();
        if p.extension().and_then(|e| e.to_str()) != Some("zip") {
            continue;
        }
        let size_bytes = fs::metadata(p).map(|m| m.len()).unwrap_or(0);
        let meta_path = p.with_extension("json");
        let (kind, item_id, game_name, created_at, target_dir, source_root, rel_path) =
            if let Ok(text) = fs::read_to_string(&meta_path)
                && let Ok(val) = serde_json::from_str::<serde_json::Value>(&text)
            {
                let k = val
                    .get("kind")
                    .and_then(|v| v.as_str())
                    .and_then(SyncKind::parse)
                    .unwrap_or(SyncKind::Save);
                let iid = val
                    .get("item_id")
                    .and_then(|v| v.as_str())
                    .unwrap_or("")
                    .to_string();
                let gn = val
                    .get("game_name")
                    .and_then(|v| v.as_str())
                    .unwrap_or(&iid)
                    .to_string();
                let ct = val
                    .get("created_at")
                    .and_then(|v| v.as_str())
                    .unwrap_or("")
                    .to_string();
                let td = val
                    .get("target_dir")
                    .and_then(|v| v.as_str())
                    .filter(|s| !s.is_empty())
                    .map(String::from);
                let sr = val
                    .get("source_root")
                    .and_then(|v| v.as_str())
                    .filter(|s| !s.is_empty())
                    .map(String::from);
                let rp = val
                    .get("rel_path")
                    .and_then(|v| v.as_str())
                    .filter(|s| !s.is_empty())
                    .map(String::from);
                (k, iid, gn, ct, td, sr, rp)
            } else {
                let fname = p
                    .file_stem()
                    .and_then(|s| s.to_str())
                    .unwrap_or("backup")
                    .to_string();
                (
                    SyncKind::Save,
                    fname.clone(),
                    fname,
                    String::new(),
                    None,
                    None,
                    None,
                )
            };

        records.push(SyncBackupRecord {
            id: p.to_string_lossy().to_string(),
            kind,
            item_id,
            game_name,
            created_at,
            size_bytes,
            zip_path: p.to_string_lossy().to_string(),
            target_dir,
            source_root,
            rel_path,
        });
    }
    records.sort_by(|a, b| b.created_at.cmp(&a.created_at));
    Ok(records)
}

pub fn load_backup_record(backups_root: &Path, zip_path: &str) -> Result<SyncBackupRecord> {
    let target = PathBuf::from(zip_path);
    let canonical_base = fs::canonicalize(backups_root.join("sync_backups"))?;
    let canonical_target = fs::canonicalize(&target)?;
    if !canonical_target.starts_with(&canonical_base) {
        return Err(CoreError::ArchiveTraversal(
            "backup path escapes sync_backups directory".to_string(),
        ));
    }
    list_sync_backups(backups_root)?
        .into_iter()
        .find(|r| {
            fs::canonicalize(&r.zip_path)
                .map(|c| c == canonical_target)
                .unwrap_or(false)
        })
        .ok_or_else(|| CoreError::NotFound(format!("backup not found: {zip_path}")))
}

pub fn delete_sync_backup(backups_root: &Path, zip_path: &str) -> Result<()> {
    let record = load_backup_record(backups_root, zip_path)?;
    let p = PathBuf::from(&record.zip_path);
    if p.is_file() {
        fs::remove_file(&p)?;
    }
    let meta = p.with_extension("json");
    if meta.is_file() {
        let _ = fs::remove_file(&meta);
    }
    Ok(())
}

/// Prune oldest sync backups per `(kind, item_id)` exceeding `max_saves` / `max_mods`.
/// A limit of `0` disables pruning for that kind. Returns `(removed_count, freed_bytes)`.
pub fn prune_sync_backups(
    backups_root: &Path,
    max_saves: usize,
    max_mods: usize,
) -> Result<(usize, u64)> {
    let records = list_sync_backups(backups_root)?;
    let mut grouped: BTreeMap<(SyncKind, String), Vec<SyncBackupRecord>> = BTreeMap::new();
    for rec in records {
        let key = (rec.kind, rec.item_id.to_ascii_uppercase());
        grouped.entry(key).or_default().push(rec);
    }

    let mut removed = 0usize;
    let mut freed = 0u64;
    for ((kind, _), mut items) in grouped {
        let limit = match kind {
            SyncKind::Save => max_saves,
            SyncKind::Mod => max_mods,
        };
        if limit == 0 || items.len() <= limit {
            continue;
        }
        items.sort_by(|a, b| b.created_at.cmp(&a.created_at));
        for stale in items.into_iter().skip(limit) {
            if delete_sync_backup(backups_root, &stale.zip_path).is_ok() {
                removed += 1;
                freed = freed.saturating_add(stale.size_bytes);
            }
        }
    }
    Ok((removed, freed))
}

/// Restore a backup ZIP directly on Desktop into its recorded target directory.
pub fn restore_sync_backup_desktop(
    backups_root: &Path,
    staging_root: &Path,
    zip_path: &str,
) -> Result<(usize, PathBuf)> {
    let record = load_backup_record(backups_root, zip_path)?;
    let target_str = record
        .target_dir
        .filter(|s| !s.starts_with("content://"))
        .ok_or_else(|| {
            CoreError::NotFound(
                "This backup belongs to an Android SAF tree and cannot be restored via direct path."
                    .to_string(),
            )
        })?;
    let target_dir = PathBuf::from(target_str);
    let tmp_unpack = staging_root.join(format!(
        "sync_restore_{}_{}",
        safe_backup_slug(&record.item_id),
        Utc::now().timestamp_millis()
    ));
    let files_written = unpack_zip_safely(Path::new(&record.zip_path), &tmp_unpack)?;

    let item_lower = record.item_id.to_ascii_lowercase();
    let is_single_file_backup = target_dir.is_file()
        || (!target_dir.is_dir()
            && files_written == 1
            && (item_lower.starts_with("ra:") || item_lower.starts_with("ps2:card/")));

    if is_single_file_backup {
        let unpacked_file = fs::read_dir(&tmp_unpack)?
            .flatten()
            .map(|e| e.path())
            .find(|p| p.is_file())
            .ok_or_else(|| CoreError::Archive("backup archive contains no file".to_string()))?;
        if let Some(parent) = target_dir.parent() {
            fs::create_dir_all(parent)?;
        }
        let tmp_dest = target_dir.with_extension("unburger_restore_tmp");
        fs::copy(&unpacked_file, &tmp_dest)?;
        if target_dir.is_file() {
            let _ = fs::remove_file(&target_dir);
        }
        fs::rename(&tmp_dest, &target_dir)?;
        let _ = fs::remove_dir_all(&tmp_unpack);
        return Ok((1, target_dir));
    }

    if target_dir.exists() {
        fs::remove_dir_all(&target_dir)?;
    }
    if let Some(parent) = target_dir.parent() {
        fs::create_dir_all(parent)?;
    }
    if fs::rename(&tmp_unpack, &target_dir).is_err() {
        copy_dir_recursive(&tmp_unpack, &target_dir)?;
        let _ = fs::remove_dir_all(&tmp_unpack);
    }
    Ok((files_written, target_dir))
}

/// Unpack a backup ZIP into staging so Android SAF can sync it back into its content:// tree.
pub fn prepare_restore_backup_for_saf(
    backups_root: &Path,
    staging_root: &Path,
    zip_path: &str,
) -> Result<(SyncBackupRecord, PathBuf, usize)> {
    let record = load_backup_record(backups_root, zip_path)?;
    let staged_dir = staging_root.join(format!(
        "sync_saf_restore_{}_{}",
        safe_backup_slug(&record.item_id),
        Utc::now().timestamp_millis()
    ));
    let files_written = unpack_zip_safely(Path::new(&record.zip_path), &staged_dir)?;
    Ok((record, staged_dir, files_written))
}

/// Replace `target_dir` contents safely using a freshly unpacked ZIP, after creating a backup.
#[allow(clippy::too_many_arguments)]
pub fn apply_zip_to_directory(
    zip_path: &Path,
    target_dir: &Path,
    staging_root: &Path,
    backups_root: &Path,
    kind: SyncKind,
    item_id: &str,
    game_name: &str,
) -> Result<(usize, Option<PathBuf>)> {
    apply_zip_to_directory_with_progress(
        zip_path,
        target_dir,
        staging_root,
        backups_root,
        kind,
        item_id,
        game_name,
        |_, _, _, _| {},
    )
}

#[allow(clippy::too_many_arguments)]
pub fn apply_zip_to_directory_with_progress(
    zip_path: &Path,
    target_dir: &Path,
    staging_root: &Path,
    backups_root: &Path,
    kind: SyncKind,
    item_id: &str,
    game_name: &str,
    on_progress: impl FnMut(u64, u64, usize, usize),
) -> Result<(usize, Option<PathBuf>)> {
    let backup = create_sync_backup(
        backups_root,
        kind,
        item_id,
        game_name,
        target_dir,
        None,
        None,
    )?;

    let tmp_unpack = staging_root.join(format!(
        "sync_apply_{}_{}",
        safe_backup_slug(item_id),
        Utc::now().timestamp_millis()
    ));
    let files_written = unpack_zip_safely_with_progress(zip_path, &tmp_unpack, on_progress)?;

    if target_dir.exists() {
        fs::remove_dir_all(target_dir)?;
    }
    if let Some(parent) = target_dir.parent() {
        fs::create_dir_all(parent)?;
    }

    if fs::rename(&tmp_unpack, target_dir).is_err() {
        copy_dir_recursive(&tmp_unpack, target_dir)?;
        let _ = fs::remove_dir_all(&tmp_unpack);
    }

    // For Ryujinx save slots (`.../bis/user/save/<slot>/0`), keep the committed mirror directory `1/`
    // synchronized when it already exists so Ryujinx never rolls back to stale files.
    if kind == SyncKind::Save
        && target_dir.file_name().and_then(|s| s.to_str()) == Some("0")
        && let Some(slot_dir) = target_dir.parent()
    {
        let mirror_dir = slot_dir.join("1");
        let is_ryu_slot = slot_dir.join("ExtraData0").is_file()
            || slot_dir.join("extraData0").is_file()
            || slot_dir.join("ExtraData1").is_file()
            || slot_dir.join("extraData1").is_file();
        if is_ryu_slot && mirror_dir.is_dir() {
            let _ = fs::remove_dir_all(&mirror_dir);
            let _ = copy_dir_recursive(target_dir, &mirror_dir);
        }
    }

    Ok((files_written, backup))
}

pub fn copy_dir_recursive(src: &Path, dst: &Path) -> Result<()> {
    fs::create_dir_all(dst)?;
    for entry in WalkDir::new(src).follow_links(false) {
        let entry = entry.map_err(|e| CoreError::Io(std::io::Error::other(e.to_string())))?;
        let rel = entry.path().strip_prefix(src).unwrap_or(entry.path());
        if rel.as_os_str().is_empty() {
            continue;
        }
        let target = dst.join(rel);
        if entry.file_type().is_dir() {
            fs::create_dir_all(&target)?;
        } else if entry.file_type().is_file() {
            if let Some(parent) = target.parent() {
                fs::create_dir_all(parent)?;
            }
            fs::copy(entry.path(), &target)?;
        }
    }
    Ok(())
}

/// Allocate a new Ryujinx save slot under `<emu_root>/bis/user/save/<slot>/0` with a valid `extraData0`.
fn allocate_ryujinx_save_slot(emu_root: &Path, tid_upper: &str) -> Result<PathBuf> {
    let tid_u64 = u64::from_str_radix(tid_upper, 16).map_err(|_| {
        CoreError::SwitchTarget(format!("invalid hex TitleID for Ryujinx save: {tid_upper}"))
    })?;
    let save_base = emu_root.join("bis").join("user").join("save");
    fs::create_dir_all(&save_base)?;

    let mut max_slot: u64 = 0;
    let mut template_extradata: Option<Vec<u8>> = None;
    if let Ok(rd) = fs::read_dir(&save_base) {
        for entry in rd.flatten() {
            let p = entry.path();
            if !p.is_dir() {
                continue;
            }
            let name = entry.file_name().to_string_lossy().to_string();
            if let Ok(slot_num) = u64::from_str_radix(&name, 16)
                && slot_num > max_slot
            {
                max_slot = slot_num;
            }
            if template_extradata.is_none() {
                for ed_name in ["ExtraData0", "extraData0"] {
                    let ed = p.join(ed_name);
                    if let Ok(bytes) = fs::read(&ed)
                        && bytes.len() >= 0x40
                        && (bytes[0x20] == 1 || bytes[0x20] == 0)
                    {
                        template_extradata = Some(bytes);
                        break;
                    }
                }
            }
        }
    }

    let next_slot = max_slot.saturating_add(1);
    let slot_dir = save_base.join(format!("{next_slot:016x}"));
    let data_dir = slot_dir.join("0");
    fs::create_dir_all(&data_dir)?;

    let mut extra = template_extradata.unwrap_or_else(|| vec![0u8; RYUJINX_EXTRADATA_SIZE]);
    if extra.len() < RYUJINX_EXTRADATA_SIZE {
        extra.resize(RYUJINX_EXTRADATA_SIZE, 0);
    }
    extra[0..8].copy_from_slice(&tid_u64.to_le_bytes());
    extra[0x20] = 1; // SaveDataType::Account
    fs::write(slot_dir.join("extraData0"), &extra)?;
    fs::write(slot_dir.join("extraData1"), &extra)?;

    Ok(data_dir)
}

/// Resolve the destination filesystem path on Desktop when receiving an item that may or may not exist locally yet.
pub fn resolve_desktop_target_dir(
    kind: SyncKind,
    item_id: &str,
    existing_items: &[SyncItem],
    configured_roots: &[PathBuf],
    preferred_profile: Option<&str>,
) -> Result<PathBuf> {
    if let Some(existing) = existing_items
        .iter()
        .find(|i| i.kind == kind && i.id.eq_ignore_ascii_case(item_id))
        && let Some(local) = existing.local_path.as_deref()
        && !local.is_empty()
    {
        return Ok(PathBuf::from(local));
    }

    let first_root = configured_roots
        .iter()
        .find(|p| p.is_dir())
        .ok_or_else(|| {
            CoreError::NotFound(
                "No Switch emulator directory is configured on this device. Set one in Settings first."
                    .to_string(),
            )
        })?;

    match kind {
        SyncKind::Save => {
            let tid = item_id.trim().to_ascii_uppercase();
            if !is_valid_switch_title_id(&tid) {
                return Err(CoreError::SwitchTarget(format!(
                    "invalid Switch TitleID for save sync: {item_id}"
                )));
            }
            for root in configured_roots {
                if !root.is_dir() {
                    continue;
                }
                if let Some((profile_dir, _)) =
                    find_preferred_yuzu_profile_dir(root, preferred_profile)
                {
                    return Ok(profile_dir.join(&tid));
                }
                if let Some((norm, SwitchLayoutKind::RyujinxFamily)) = detect_switch_layout(root) {
                    return allocate_ryujinx_save_slot(&norm, &tid);
                }
            }
            let (norm, layout) = detect_switch_layout(first_root)
                .unwrap_or_else(|| (first_root.clone(), SwitchLayoutKind::YuzuFamily));
            if layout == SwitchLayoutKind::RyujinxFamily {
                return allocate_ryujinx_save_slot(&norm, &tid);
            }
            let profile = preferred_profile
                .map(str::trim)
                .filter(|s| is_profile_hex(s))
                .unwrap_or("00000000000000000000000000000001");
            Ok(norm
                .join("nand")
                .join("user")
                .join("save")
                .join("0000000000000000")
                .join(profile)
                .join(&tid))
        }
        SyncKind::Mod => {
            let mut parts = item_id.splitn(2, '/');
            let tid = parts.next().unwrap_or("").trim().to_ascii_uppercase();
            let mod_folder = parts.next().unwrap_or("Mod");
            if !is_valid_switch_title_id(&tid)
                || mod_folder.trim().is_empty()
                || mod_folder == "."
                || mod_folder == ".."
                || mod_folder.contains('/')
                || mod_folder.contains('\\')
            {
                return Err(CoreError::SwitchTarget(format!(
                    "invalid mod identifier for sync: {item_id}"
                )));
            }
            let (norm, layout) = detect_switch_layout(first_root)
                .unwrap_or_else(|| (first_root.clone(), SwitchLayoutKind::YuzuFamily));
            Ok(match layout {
                SwitchLayoutKind::YuzuFamily => norm.join("load").join(&tid).join(mod_folder),
                SwitchLayoutKind::RyujinxFamily => {
                    norm.join("mods").join("contents").join(&tid).join(mod_folder)
                }
                SwitchLayoutKind::AtmosphereSd => norm.join("atmosphere").join("contents").join(&tid),
                SwitchLayoutKind::DirectModRoot => norm.join(&tid).join(mod_folder),
            })
        }
    }
}

/// Move a desktop Switch mod between its active emulator folder and `<emu_root>/.unburger_disabled_mods/<TID>/<mod>`.
pub fn toggle_mod_disabled_desktop(
    current_dir: &Path,
    source_root: &Path,
    title_id: &str,
    mod_folder: &str,
    currently_disabled: bool,
) -> Result<PathBuf> {
    if !current_dir.is_dir() {
        return Err(CoreError::NotFound(format!(
            "mod directory not found: {}",
            current_dir.display()
        )));
    }
    let tid = title_id.trim().to_ascii_uppercase();
    if !is_valid_switch_title_id(&tid)
        || mod_folder.trim().is_empty()
        || mod_folder == "."
        || mod_folder == ".."
        || mod_folder.contains('/')
        || mod_folder.contains('\\')
    {
        return Err(CoreError::SwitchTarget(format!(
            "invalid mod toggle target: {title_id}/{mod_folder}"
        )));
    }
    let (norm, layout) = detect_switch_layout(source_root)
        .unwrap_or_else(|| (source_root.to_path_buf(), SwitchLayoutKind::YuzuFamily));
    let dest = if currently_disabled {
        match layout {
            SwitchLayoutKind::YuzuFamily => norm.join("load").join(&tid).join(mod_folder),
            SwitchLayoutKind::RyujinxFamily => {
                norm.join("mods").join("contents").join(&tid).join(mod_folder)
            }
            SwitchLayoutKind::AtmosphereSd => norm.join("atmosphere").join("contents").join(&tid),
            SwitchLayoutKind::DirectModRoot => norm.join(&tid).join(mod_folder),
        }
    } else {
        norm.join(DISABLED_MODS_DIR_NAME).join(&tid).join(mod_folder)
    };

    if dest == current_dir {
        return Ok(dest);
    }
    if dest.exists() {
        fs::remove_dir_all(&dest)?;
    }
    if let Some(parent) = dest.parent() {
        fs::create_dir_all(parent)?;
    }
    if fs::rename(current_dir, &dest).is_err() {
        copy_dir_recursive(current_dir, &dest)?;
        let _ = fs::remove_dir_all(current_dir);
    }
    Ok(dest)
}

/// Delete a desktop mod directory after creating a timestamped backup in `backups_root`.
pub fn delete_mod_desktop(
    target_dir: &Path,
    backups_root: &Path,
    item_id: &str,
    game_name: &str,
) -> Result<Option<PathBuf>> {
    if !target_dir.is_dir() {
        return Err(CoreError::NotFound(format!(
            "mod directory not found: {}",
            target_dir.display()
        )));
    }
    let backup = create_sync_backup(
        backups_root,
        SyncKind::Mod,
        item_id,
        game_name,
        target_dir,
        None,
        None,
    )?;
    fs::remove_dir_all(target_dir)?;
    Ok(backup)
}
