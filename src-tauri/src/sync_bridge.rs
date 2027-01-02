use std::collections::{BTreeMap, HashMap};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, RwLock};
use std::time::Duration;

use chrono::{DateTime, Utc};
use mod_core::catalog::schema::is_valid_switch_title_id;
#[cfg(not(target_os = "android"))]
use mod_core::detect::discover_switch_emulators;
use mod_core::error::{CoreError, Result as CoreResult};
use mod_core::state::StateStore;
use mod_core::sync::{
    apply_zip_to_directory, apply_zip_to_directory_with_progress, apply_zip_to_single_file,
    build_catalog_title_map, build_sync_item_from_dir, builtin_switch_title, compare_item_lists,
    compute_file_sha256, compute_save_dir_stats, constant_time_eq, create_emulator_backup_bundle,
    create_sync_backup,
    delete_mod_desktop, delete_sync_backup, detect_extra_emulator_roots, detect_local_lan_ips,
    fetch_peer_inventory, first_zip_entry_filename, generate_auth_token, generate_japanese_name,
    generate_pairing_pin,
    inspect_emulator_backup_bundle, is_profile_hex, list_switch_profiles, list_sync_backups,
    load_backup_retention, load_batch_ignored_ids, load_configured_sync_port, load_emulator_roots,
    load_or_create_identity, load_paired_peers, load_preferred_profile, load_save_hash_cache,
    pack_directory_to_zip, pack_directory_to_zip_with_progress, pack_single_file_to_zip,
    pair_with_peer, prepare_restore_backup_for_saf, prune_sync_backups,
    pull_zip_from_peer_with_progress, push_zip_to_peer_with_progress, remove_paired_peer,
    resolve_desktop_target_dir, resolve_game_name, restore_emulator_backup_bundle,
    restore_sync_backup_desktop, safe_backup_slug, save_batch_ignored_ids, save_emulator_roots,
    save_save_hash_cache, scan_available_bundle_sections, scan_extra_emulator_items,
    scan_switch_mods_in_roots, scan_switch_saves_in_roots_cached, snapshot_discovered_peers,
    spawn_lan_discovery, start_sync_server, toggle_mod_disabled_desktop, unpack_zip_safely,
    unpack_zip_safely_with_progress, upsert_paired_peer, BoxFuture, BundleRestoreResult,
    BundleSectionSummary, DeviceIdentity, DiscoveredPeer, EmulatorBackupBundleManifest,
    EmulatorSyncRoot, IncomingZipRequest, PairRequest, PairResponse, PairedPeer,
    PreparedOutgoingZip, ServerInfoResponse, SwitchProfileInfo, SyncBackupRecord,
    SyncConflictInfo, SyncInventory, SyncItem, SyncItemComparison, SyncItemStorage, SyncKind,
    SyncPlatform, SyncServerBackend, SyncTransferResult, DEFAULT_BACKUP_MAX_MODS,
    DEFAULT_BACKUP_MAX_SAVES, DISABLED_MODS_DIR_NAME, SETTING_BACKUP_MAX_MODS,
    SETTING_BACKUP_MAX_SAVES, SETTING_CUSTOM_MOD_DIR, SETTING_CUSTOM_SAVE_DIR, SETTING_DEVICE_NAME,
    SETTING_PREFERRED_PROFILE, SETTING_SYNC_PORT, SYNC_DEFAULT_PORT,
};
use serde::{Deserialize, Serialize};
use tauri::{AppHandle, Emitter, Manager, State};
use tokio::sync::{oneshot, watch};

#[derive(Debug, Clone, Default)]
pub struct AndroidSafSnapshot {
    pub saves: Vec<SyncItem>,
    pub mods: Vec<SyncItem>,
    pub profiles: Vec<SwitchProfileInfo>,
    pub default_tree_uri: Option<String>,
    pub default_profile: Option<String>,
    pub default_layout: Option<String>,
}

#[derive(Debug, Clone, Default)]
struct CachedDesktopInventory {
    saves: Vec<SyncItem>,
    mods: Vec<SyncItem>,
    profiles: Vec<SwitchProfileInfo>,
}

#[derive(Debug, Clone, Serialize)]
struct SyncSafBridgeRequestEvent {
    req_id: String,
    op: String,
    tree_uri: String,
    rel_path: String,
    local_dir: String,
}

#[derive(Debug, Clone, Serialize)]
pub struct SyncTransferProgressEvent {
    pub kind: SyncKind,
    pub item_id: String,
    pub game_name: String,
    pub direction: String,
    pub phase: String,
    pub bytes_done: u64,
    pub bytes_total: u64,
    pub files_done: usize,
    pub files_total: usize,
    pub percent: u8,
}

#[allow(clippy::too_many_arguments)]
fn emit_transfer_progress(
    app: &AppHandle,
    kind: SyncKind,
    item_id: &str,
    game_name: &str,
    direction: &str,
    phase: &str,
    bytes_done: u64,
    bytes_total: u64,
    files_done: usize,
    files_total: usize,
) {
    let percent = if bytes_total > 0 {
        ((bytes_done.saturating_mul(100)) / bytes_total).min(100) as u8
    } else if files_total > 0 {
        ((files_done.saturating_mul(100)) / files_total).min(100) as u8
    } else {
        0
    };
    let _ = app.emit(
        "sync://transfer-progress",
        SyncTransferProgressEvent {
            kind,
            item_id: item_id.to_string(),
            game_name: game_name.to_string(),
            direction: direction.to_string(),
            phase: phase.to_string(),
            bytes_done,
            bytes_total,
            files_done,
            files_total,
            percent,
        },
    );
}

#[derive(Debug, Serialize)]
pub struct SyncStatusPayload {
    pub running: bool,
    pub port: u16,
    pub pin: String,
    pub local_ips: Vec<String>,
    pub identity: DeviceIdentity,
    pub paired_peers: Vec<PairedPeer>,
    pub discovered_peers: Vec<DiscoveredPeer>,
    pub custom_save_dir: String,
    pub custom_mod_dir: String,
    pub preferred_profile: String,
    pub configured_roots: Vec<String>,
    pub detected_profiles: Vec<SwitchProfileInfo>,
    pub backup_max_saves: usize,
    pub backup_max_mods: usize,
    pub batch_ignored_ids: Vec<String>,
    pub emulator_roots: Vec<EmulatorSyncRoot>,
}

#[derive(Debug, Serialize)]
pub struct SyncLocalInventoryPayload {
    pub saves: Vec<SyncItem>,
    pub mods: Vec<SyncItem>,
    pub configured_roots: Vec<String>,
    pub detected_profiles: Vec<SwitchProfileInfo>,
}

#[derive(Debug, Serialize)]
pub struct SyncComparePayload {
    pub peer: PairedPeer,
    pub saves: Vec<SyncItemComparison>,
    pub mods: Vec<SyncItemComparison>,
}

#[derive(Debug, Deserialize)]
pub struct RawAndroidSafItem {
    pub id: String,
    pub title_id: String,
    #[serde(default)]
    pub game_name: Option<String>,
    #[serde(default)]
    pub mod_name: Option<String>,
    pub rel_path: String,
    #[serde(default)]
    pub profile_id: Option<String>,
    pub size_bytes: u64,
    pub file_count: usize,
    pub last_modified_ms: i64,
    pub sha256: String,
    pub source_root: String,
    #[serde(default)]
    pub disabled: bool,
    #[serde(default)]
    pub platform: SyncPlatform,
    #[serde(default)]
    pub storage: SyncItemStorage,
    #[serde(default)]
    pub is_shared_memcard: bool,
}

#[derive(Debug, Deserialize)]
pub struct AndroidSafInventoryInput {
    pub saves: Vec<RawAndroidSafItem>,
    pub mods: Vec<RawAndroidSafItem>,
    #[serde(default)]
    pub profiles: Vec<SwitchProfileInfo>,
    #[serde(default)]
    pub default_tree_uri: Option<String>,
    #[serde(default)]
    pub default_profile: Option<String>,
    #[serde(default)]
    pub default_layout: Option<String>,
}

#[derive(Debug, Serialize)]
pub struct SyncRestoreResult {
    pub ok: bool,
    pub files_written: usize,
    pub target_path: Option<String>,
    pub staged_dir: Option<String>,
    pub staged_file: Option<String>,
    pub is_single_file: bool,
    pub source_root: Option<String>,
    pub rel_path: Option<String>,
    pub message: String,
}

struct RunningServer {
    port: u16,
    pin: String,
    shutdown_tx: watch::Sender<bool>,
}

type PendingSafOpMap = Arc<Mutex<HashMap<String, oneshot::Sender<std::result::Result<(), String>>>>>;
type CombinedInventory = (
    Vec<SyncItem>,
    Vec<SyncItem>,
    Vec<String>,
    Vec<SwitchProfileInfo>,
);

pub struct SyncRuntime {
    server: Mutex<Option<RunningServer>>,
    identity_cache: Arc<RwLock<DeviceIdentity>>,
    discovered_peers: Arc<RwLock<HashMap<String, DiscoveredPeer>>>,
    desktop_cache: Arc<RwLock<Option<CachedDesktopInventory>>>,
    saf_snapshot: Arc<RwLock<AndroidSafSnapshot>>,
    pending_saf_ops: PendingSafOpMap,
}

impl Default for SyncRuntime {
    fn default() -> Self {
        Self::new()
    }
}

impl SyncRuntime {
    pub fn new() -> Self {
        Self {
            server: Mutex::new(None),
            identity_cache: Arc::new(RwLock::new(DeviceIdentity {
                device_id: String::new(),
                name: String::new(),
                os: std::env::consts::OS.to_string(),
            })),
            discovered_peers: Arc::new(RwLock::new(HashMap::new())),
            desktop_cache: Arc::new(RwLock::new(None)),
            saf_snapshot: Arc::new(RwLock::new(AndroidSafSnapshot::default())),
            pending_saf_ops: Arc::new(Mutex::new(HashMap::new())),
        }
    }

    fn sync_identity_cache(&self, id: &DeviceIdentity) {
        if let Ok(mut guard) = self.identity_cache.write() {
            *guard = id.clone();
        }
    }

    pub fn invalidate_desktop_cache(&self) {
        if let Ok(mut guard) = self.desktop_cache.write() {
            *guard = None;
        }
    }

    async fn request_android_saf_op(
        &self,
        app: &AppHandle,
        op: &str,
        tree_uri: &str,
        rel_path: &str,
        local_dir: &Path,
    ) -> CoreResult<()> {
        let req_id = format!(
            "saf_op_{}_{}",
            Utc::now().timestamp_millis(),
            generate_pairing_pin()
        );
        let (tx, rx) = oneshot::channel();
        {
            let mut guard = self
                .pending_saf_ops
                .lock()
                .map_err(|_| CoreError::Sync("SAF bridge lock poisoned".to_string()))?;
            guard.insert(req_id.clone(), tx);
        }

        let _ = app.emit(
            "sync://saf-bridge-request",
            SyncSafBridgeRequestEvent {
                req_id: req_id.clone(),
                op: op.to_string(),
                tree_uri: tree_uri.to_string(),
                rel_path: rel_path.to_string(),
                local_dir: local_dir.to_string_lossy().to_string(),
            },
        );

        match tokio::time::timeout(Duration::from_secs(300), rx).await {
            Ok(Ok(Ok(()))) => Ok(()),
            Ok(Ok(Err(err))) => Err(CoreError::Sync(err)),
            Ok(Err(_)) => Err(CoreError::Sync(
                "Android SAF bridge channel closed unexpectedly".to_string(),
            )),
            Err(_) => {
                if let Ok(mut guard) = self.pending_saf_ops.lock() {
                    guard.remove(&req_id);
                }
                Err(CoreError::Sync(
                    "Timed out waiting for Android SAF transfer".to_string(),
                ))
            }
        }
    }
}

fn app_paths(app: &AppHandle) -> std::result::Result<(PathBuf, PathBuf, PathBuf), String> {
    let data_dir = app
        .path()
        .app_data_dir()
        .map_err(|e| format!("failed to resolve app data directory: {e}"))?;
    let cache_dir = app
        .path()
        .app_cache_dir()
        .unwrap_or_else(|_| data_dir.join("cache"));
    Ok((
        data_dir.join("state.db"),
        cache_dir.join("staging"),
        data_dir.join("backups"),
    ))
}

fn parse_saved_dir_list(json_raw: Option<String>, single_raw: Option<String>) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    if let Some(raw) = json_raw
        && let Ok(list) = serde_json::from_str::<Vec<String>>(&raw)
    {
        for entry in list {
            let clean = entry.trim().to_string();
            if !clean.is_empty() && !out.contains(&clean) {
                out.push(clean);
            }
        }
    }
    if let Some(single) = single_raw {
        let clean = single.trim().to_string();
        if !clean.is_empty() && !out.contains(&clean) {
            out.insert(0, clean);
        }
    }
    out
}

/// Gather all configured + auto-detected Switch / Switch 2 roots from settings.
fn collect_configured_roots(store: &StateStore) -> (Vec<String>, Vec<PathBuf>, Vec<PathBuf>) {
    let sw1 = parse_saved_dir_list(
        store.get_setting("switch1_dirs_json").ok().flatten(),
        store.get_setting("default_switch1_dir").ok().flatten(),
    );
    let sw2 = parse_saved_dir_list(
        store.get_setting("switch2_dirs_json").ok().flatten(),
        store.get_setting("default_switch2_dir").ok().flatten(),
    );
    let custom_save = store
        .get_setting(SETTING_CUSTOM_SAVE_DIR)
        .ok()
        .flatten()
        .unwrap_or_default()
        .trim()
        .to_string();
    let custom_mod = store
        .get_setting(SETTING_CUSTOM_MOD_DIR)
        .ok()
        .flatten()
        .unwrap_or_default()
        .trim()
        .to_string();

    let mut all_display: Vec<String> = Vec::new();
    let mut save_fs_roots: Vec<PathBuf> = Vec::new();
    let mut mod_fs_roots: Vec<PathBuf> = Vec::new();

    let mut push_unique_str = |s: &str| {
        if !s.is_empty() && !all_display.iter().any(|x| x == s) {
            all_display.push(s.to_string());
        }
    };

    for dir in sw1.iter().chain(sw2.iter()) {
        push_unique_str(dir);
        if !dir.starts_with("content://") {
            let p = PathBuf::from(dir);
            if !save_fs_roots.contains(&p) {
                save_fs_roots.push(p.clone());
            }
            if !mod_fs_roots.contains(&p) {
                mod_fs_roots.push(p);
            }
        }
    }

    if !custom_save.is_empty() {
        push_unique_str(&custom_save);
        if !custom_save.starts_with("content://") {
            let p = PathBuf::from(&custom_save);
            if !save_fs_roots.contains(&p) {
                save_fs_roots.push(p);
            }
        }
    }
    if !custom_mod.is_empty() {
        push_unique_str(&custom_mod);
        if !custom_mod.starts_with("content://") {
            let p = PathBuf::from(&custom_mod);
            if !mod_fs_roots.contains(&p) {
                mod_fs_roots.push(p);
            }
        }
    }

    #[cfg(not(target_os = "android"))]
    {
        for det in discover_switch_emulators() {
            let s = det.path.to_string_lossy().trim().to_string();
            if s.is_empty() {
                continue;
            }
            push_unique_str(&s);
            let p = det.path;
            if !save_fs_roots.contains(&p) {
                save_fs_roots.push(p.clone());
            }
            if !mod_fs_roots.contains(&p) {
                mod_fs_roots.push(p);
            }
        }
    }

    (all_display, save_fs_roots, mod_fs_roots)
}

fn format_ms_rfc3339(ms: i64) -> String {
    if ms > 0 {
        DateTime::<Utc>::from_timestamp_millis(ms)
            .map(|dt| dt.to_rfc3339())
            .unwrap_or_default()
    } else {
        String::new()
    }
}

fn resolve_saf_target_location(
    kind: SyncKind,
    item_id: &str,
    snap: &AndroidSafSnapshot,
    configured_roots: &[String],
    preferred_profile: Option<&str>,
) -> CoreResult<(String, String)> {
    let items = match kind {
        SyncKind::Save => &snap.saves,
        SyncKind::Mod => &snap.mods,
    };
    if let Some(existing) = items.iter().find(|i| i.id.eq_ignore_ascii_case(item_id))
        && existing.source_root.starts_with("content://")
        && !existing.rel_path.is_empty()
    {
        return Ok((existing.source_root.clone(), existing.rel_path.clone()));
    }

    let tree_uri = snap
        .default_tree_uri
        .clone()
        .filter(|u| u.starts_with("content://"))
        .or_else(|| {
            configured_roots
                .iter()
                .find(|r| r.starts_with("content://"))
                .cloned()
        })
        .ok_or_else(|| {
            CoreError::NotFound(
                "No Android Switch emulator folder (SAF) is configured. Set one in Settings first."
                    .to_string(),
            )
        })?;

    match kind {
        SyncKind::Save => {
            let tid = item_id.trim().to_ascii_uppercase();
            if !is_valid_switch_title_id(&tid) {
                return Err(CoreError::SwitchTarget(format!(
                    "invalid Switch TitleID: {item_id}"
                )));
            }
            let profile = preferred_profile
                .map(str::trim)
                .filter(|s| is_profile_hex(s))
                .or_else(|| {
                    snap.default_profile
                        .as_deref()
                        .filter(|s| is_profile_hex(s))
                })
                .unwrap_or("00000000000000000000000000000001");
            Ok((
                tree_uri,
                format!("nand/user/save/0000000000000000/{profile}/{tid}"),
            ))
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
                    "invalid mod identifier: {item_id}"
                )));
            }
            let rel = match snap.default_layout.as_deref() {
                Some("ryujinx_family") => format!("mods/contents/{tid}/{mod_folder}"),
                Some("atmosphere_sd") => format!("atmosphere/contents/{tid}"),
                Some("direct_mod_root") => format!("{tid}/{mod_folder}"),
                _ => format!("load/{tid}/{mod_folder}"),
            };
            Ok((tree_uri, rel))
        }
    }
}

fn upsert_item_in_vec(list: &mut Vec<SyncItem>, item: SyncItem) {
    if let Some(slot) = list
        .iter_mut()
        .find(|x| x.kind == item.kind && x.id.eq_ignore_ascii_case(&item.id))
    {
        *slot = item;
    } else {
        list.push(item);
    }
    list.sort_by(|a, b| {
        b.last_modified_ms
            .cmp(&a.last_modified_ms)
            .then_with(|| a.game_name.cmp(&b.game_name))
    });
}

fn upsert_desktop_cached_item(
    desktop_cache: &Arc<RwLock<Option<CachedDesktopInventory>>>,
    item: SyncItem,
) {
    if let Ok(mut guard) = desktop_cache.write()
        && let Some(cached) = guard.as_mut()
    {
        match item.kind {
            SyncKind::Save => upsert_item_in_vec(&mut cached.saves, item),
            SyncKind::Mod => upsert_item_in_vec(&mut cached.mods, item),
        }
    }
}

fn upsert_saf_cached_item(saf_snapshot: &Arc<RwLock<AndroidSafSnapshot>>, item: SyncItem) {
    if let Ok(mut guard) = saf_snapshot.write() {
        match item.kind {
            SyncKind::Save => upsert_item_in_vec(&mut guard.saves, item),
            SyncKind::Mod => upsert_item_in_vec(&mut guard.mods, item),
        }
    }
}

/// Scan desktop roots (or reuse cached scan when `force_refresh == false`) and merge Android SAF snapshot.
fn get_combined_inventory(
    store: &StateStore,
    desktop_cache: &Arc<RwLock<Option<CachedDesktopInventory>>>,
    saf_snapshot: &Arc<RwLock<AndroidSafSnapshot>>,
    force_refresh: bool,
) -> CoreResult<CombinedInventory> {
    let desktop_data = if !force_refresh
        && let Ok(guard) = desktop_cache.read()
        && let Some(cached) = guard.as_ref()
    {
        cached.clone()
    } else {
        let (_, save_fs_roots, mod_fs_roots) = collect_configured_roots(store);
        let title_map = build_catalog_title_map(store);
        let preferred_profile = load_preferred_profile(store)?;
        let installations = store.list_installations()?;

        let hash_cache = Mutex::new(load_save_hash_cache(store));
        let mut saves = scan_switch_saves_in_roots_cached(
            &save_fs_roots,
            &title_map,
            preferred_profile.as_deref(),
            Some(&hash_cache),
        )?;
        if let Ok(final_cache) = hash_cache.into_inner() {
            save_save_hash_cache(store, &final_cache);
        }

        let mut mods = scan_switch_mods_in_roots(&mod_fs_roots, &installations, &title_map)?;
        let emu_roots = load_emulator_roots(store)?;
        let (extra_saves, extra_mods) = scan_extra_emulator_items(&emu_roots);
        saves.extend(extra_saves);
        mods.extend(extra_mods);
        let profiles = list_switch_profiles(&save_fs_roots);

        let fresh = CachedDesktopInventory {
            saves,
            mods,
            profiles,
        };
        if let Ok(mut guard) = desktop_cache.write() {
            *guard = Some(fresh.clone());
        }
        fresh
    };

    let mut saves = desktop_data.saves;
    let mut mods = desktop_data.mods;
    // Always read configured_roots live so settings changes reflect immediately even on cache hit.
    let (mut configured_roots, _, _) = collect_configured_roots(store);
    if let Ok(emu_roots) = load_emulator_roots(store) {
        for r in emu_roots {
            if !r.path.trim().is_empty() && !configured_roots.iter().any(|x| x == &r.path) {
                configured_roots.push(r.path);
            }
        }
    }
    let mut profiles = desktop_data.profiles;

    if let Ok(snap) = saf_snapshot.read() {
        if let Some(tree) = snap.default_tree_uri.as_deref()
            && !tree.is_empty()
            && !configured_roots.iter().any(|r| r == tree)
        {
            configured_roots.push(tree.to_string());
        }
        for s in &snap.saves {
            if !saves.iter().any(|x| x.id.eq_ignore_ascii_case(&s.id)) {
                saves.push(s.clone());
            }
        }
        for m in &snap.mods {
            if !mods.iter().any(|x| x.id.eq_ignore_ascii_case(&m.id)) {
                mods.push(m.clone());
            }
        }
        for p in &snap.profiles {
            if !profiles
                .iter()
                .any(|x| x.profile_id.eq_ignore_ascii_case(&p.profile_id))
            {
                profiles.push(p.clone());
            }
        }
    }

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
    profiles.sort_by(|a, b| {
        b.save_count
            .cmp(&a.save_count)
            .then_with(|| a.profile_id.cmp(&b.profile_id))
    });

    Ok((saves, mods, configured_roots, profiles))
}

fn is_extra_emulator_item_id(id: &str) -> bool {
    let lower = id.to_ascii_lowercase();
    lower.starts_with("ra:") || lower.starts_with("psp:") || lower.starts_with("ps2:")
}

fn find_single_file_in_dir(path: &Path) -> Option<PathBuf> {
    if path.is_file() {
        return Some(path.to_path_buf());
    }
    if !path.is_dir() {
        return None;
    }
    if let Ok(rd) = std::fs::read_dir(path) {
        for entry in rd.flatten() {
            let p = entry.path();
            if p.is_file() {
                return Some(p);
            }
        }
    }
    None
}

/// Resolve an Android SAF (`content://`) target for extra emulators (RetroArch, PPSSPP, PS2)
/// when the configured root (or existing scanned item) uses a `DocumentsProvider` URI.
fn resolve_extra_emulator_saf_target(
    item_id: &str,
    existing_items: &[SyncItem],
    emu_roots: &[EmulatorSyncRoot],
    incoming_zip: Option<&Path>,
) -> CoreResult<Option<(String, String, SyncItemStorage)>> {
    if let Some(existing) = existing_items
        .iter()
        .find(|i| i.id.eq_ignore_ascii_case(item_id))
        && existing.source_root.starts_with("content://")
        && !existing.rel_path.is_empty()
    {
        return Ok(Some((
            existing.source_root.clone(),
            existing.rel_path.clone(),
            existing.storage,
        )));
    }

    let lower = item_id.to_ascii_lowercase();
    if lower.starts_with("ra:") {
        let Some(root) = emu_roots
            .iter()
            .find(|r| r.platform == SyncPlatform::Retroarch && r.path.starts_with("content://"))
        else {
            return Ok(None);
        };
        let fname = incoming_zip
            .and_then(first_zip_entry_filename)
            .and_then(|n| sanitize_single_segment(&n).ok())
            .unwrap_or(sanitize_single_segment(&item_id[3..])?);
        let saves_prefix = existing_items
            .iter()
            .find(|i| i.platform == SyncPlatform::Retroarch && i.source_root == root.path)
            .and_then(|i| {
                if i.rel_path.starts_with("files/saves/") {
                    Some("files/saves")
                } else if i.rel_path.starts_with("saves/") {
                    Some("saves")
                } else {
                    None
                }
            })
            .unwrap_or("saves");
        return Ok(Some((
            root.path.clone(),
            format!("{saves_prefix}/{fname}"),
            SyncItemStorage::SingleFile,
        )));
    }

    if lower.starts_with("psp:tex/") {
        let Some(root) = emu_roots
            .iter()
            .find(|r| r.platform == SyncPlatform::Ppsspp && r.path.starts_with("content://"))
        else {
            return Ok(None);
        };
        let gid = sanitize_single_segment(&item_id[8..])?;
        return Ok(Some((
            root.path.clone(),
            format!("PSP/TEXTURES/{gid}"),
            SyncItemStorage::Directory,
        )));
    }

    if lower.starts_with("psp:") {
        let Some(root) = emu_roots
            .iter()
            .find(|r| r.platform == SyncPlatform::Ppsspp && r.path.starts_with("content://"))
        else {
            return Ok(None);
        };
        let slot = sanitize_single_segment(&item_id[4..])?;
        return Ok(Some((
            root.path.clone(),
            format!("PSP/SAVEDATA/{slot}"),
            SyncItemStorage::Directory,
        )));
    }

    if lower.starts_with("ps2:tex/") {
        let Some(root) = emu_roots
            .iter()
            .find(|r| r.platform == SyncPlatform::Ps2 && r.path.starts_with("content://"))
        else {
            return Ok(None);
        };
        let serial = sanitize_single_segment(&item_id[8..])?;
        return Ok(Some((
            root.path.clone(),
            format!("textures/{serial}"),
            SyncItemStorage::Directory,
        )));
    }

    if lower.starts_with("ps2:card/") {
        let Some(root) = emu_roots
            .iter()
            .find(|r| r.platform == SyncPlatform::Ps2 && r.path.starts_with("content://"))
        else {
            return Ok(None);
        };
        let fname = incoming_zip
            .and_then(first_zip_entry_filename)
            .and_then(|n| sanitize_single_segment(&n).ok())
            .unwrap_or(sanitize_single_segment(&item_id[9..])?);
        return Ok(Some((
            root.path.clone(),
            format!("memcards/{fname}"),
            SyncItemStorage::SingleFile,
        )));
    }

    if lower.starts_with("ps2:slot/") {
        let Some(root) = emu_roots
            .iter()
            .find(|r| r.platform == SyncPlatform::Ps2 && r.path.starts_with("content://"))
        else {
            return Ok(None);
        };
        let slot = sanitize_single_segment(&item_id[9..])?;
        return Ok(Some((
            root.path.clone(),
            format!("memcards/Mcd001.ps2/{slot}"),
            SyncItemStorage::Directory,
        )));
    }

    Ok(None)
}

fn sanitize_single_segment(name: &str) -> CoreResult<String> {
    let trimmed = name.trim();
    if trimmed.is_empty()
        || trimmed == "."
        || trimmed == ".."
        || trimmed.contains('/')
        || trimmed.contains('\\')
    {
        return Err(CoreError::Sync(format!("invalid item segment: {name}")));
    }
    Ok(trimmed.to_string())
}

fn resolve_extra_emulator_target(
    item_id: &str,
    existing_items: &[SyncItem],
    emu_roots: &[EmulatorSyncRoot],
    incoming_zip: Option<&Path>,
) -> CoreResult<(PathBuf, SyncItemStorage)> {
    if let Some(existing) = existing_items
        .iter()
        .find(|i| i.id.eq_ignore_ascii_case(item_id))
        && let Some(local) = existing.local_path.as_deref().filter(|s| !s.is_empty())
    {
        return Ok((PathBuf::from(local), existing.storage));
    }

    let lower = item_id.to_ascii_lowercase();
    if let Some(rest) = lower.strip_prefix("ra:") {
        let root = emu_roots
            .iter()
            .find(|r| r.platform == SyncPlatform::Retroarch && !r.path.starts_with("content://"))
            .ok_or_else(|| {
                CoreError::NotFound(
                    "No RetroArch folder configured on this device (Settings -> Emulators)".to_string(),
                )
            })?;
        // Prefer the original filename from the ZIP archive so case-sensitive filesystems
        // (Linux / Android) preserve exact ROM save casing (e.g. `Chrono Trigger.srm`).
        let fname = incoming_zip
            .and_then(first_zip_entry_filename)
            .and_then(|n| sanitize_single_segment(&n).ok())
            .unwrap_or(sanitize_single_segment(&item_id[3..])?);
        let base = PathBuf::from(&root.path);
        let saves_dir = if base.join("saves").is_dir() {
            base.join("saves")
        } else {
            let _ = std::fs::create_dir_all(base.join("saves"));
            base.join("saves")
        };
        let _ = rest;
        return Ok((saves_dir.join(fname), SyncItemStorage::SingleFile));
    }

    if let Some(gid_raw) = lower.strip_prefix("psp:tex/") {
        let root = emu_roots
            .iter()
            .find(|r| r.platform == SyncPlatform::Ppsspp && !r.path.starts_with("content://"))
            .ok_or_else(|| {
                CoreError::NotFound(
                    "No PPSSPP folder configured on this device (Settings -> Emulators)".to_string(),
                )
            })?;
        let gid = sanitize_single_segment(&item_id[8..])?;
        let _ = gid_raw;
        let base = PathBuf::from(&root.path);
        let psp = if base.join("PSP").is_dir() {
            base.join("PSP")
        } else {
            base
        };
        return Ok((psp.join("TEXTURES").join(gid), SyncItemStorage::Directory));
    }

    if lower.starts_with("psp:") {
        let root = emu_roots
            .iter()
            .find(|r| r.platform == SyncPlatform::Ppsspp && !r.path.starts_with("content://"))
            .ok_or_else(|| {
                CoreError::NotFound(
                    "No PPSSPP folder configured on this device (Settings -> Emulators)".to_string(),
                )
            })?;
        let slot = sanitize_single_segment(&item_id[4..])?;
        let base = PathBuf::from(&root.path);
        let psp = if base.join("PSP").is_dir() {
            base.join("PSP")
        } else {
            base
        };
        return Ok((psp.join("SAVEDATA").join(slot), SyncItemStorage::Directory));
    }

    if lower.starts_with("ps2:tex/") {
        let root = emu_roots
            .iter()
            .find(|r| r.platform == SyncPlatform::Ps2 && !r.path.starts_with("content://"))
            .ok_or_else(|| {
                CoreError::NotFound(
                    "No PS2 (PCSX2/ARMSX2) folder configured on this device (Settings -> Emulators)"
                        .to_string(),
                )
            })?;
        let serial = sanitize_single_segment(&item_id[8..])?;
        return Ok((
            PathBuf::from(&root.path).join("textures").join(serial),
            SyncItemStorage::Directory,
        ));
    }

    if lower.starts_with("ps2:slot/") {
        let root = emu_roots
            .iter()
            .find(|r| r.platform == SyncPlatform::Ps2 && !r.path.starts_with("content://"))
            .ok_or_else(|| {
                CoreError::NotFound(
                    "No PS2 (PCSX2/ARMSX2) folder configured on this device (Settings -> Emulators)"
                        .to_string(),
                )
            })?;
        let slot = sanitize_single_segment(&item_id[9..])?;
        let memcards = PathBuf::from(&root.path).join("memcards");
        let card_dir = std::fs::read_dir(&memcards)
            .ok()
            .and_then(|rd| {
                rd.flatten()
                    .map(|e| e.path())
                    .find(|p| p.is_dir())
            })
            .unwrap_or_else(|| memcards.join("Mcd001.ps2"));
        return Ok((card_dir.join(slot), SyncItemStorage::Directory));
    }

    if lower.starts_with("ps2:card/") {
        let root = emu_roots
            .iter()
            .find(|r| r.platform == SyncPlatform::Ps2 && !r.path.starts_with("content://"))
            .ok_or_else(|| {
                CoreError::NotFound(
                    "No PS2 (PCSX2/ARMSX2) folder configured on this device (Settings -> Emulators)"
                        .to_string(),
                )
            })?;
        let card = incoming_zip
            .and_then(first_zip_entry_filename)
            .and_then(|n| sanitize_single_segment(&n).ok())
            .unwrap_or(sanitize_single_segment(&item_id[9..])?);
        let dest = PathBuf::from(&root.path).join("memcards").join(card);
        let storage = if dest.is_dir() {
            SyncItemStorage::Directory
        } else {
            SyncItemStorage::SingleFile
        };
        return Ok((dest, storage));
    }

    Err(CoreError::Sync(format!(
        "Unsupported emulator sync item id: {item_id}"
    )))
}

fn enrich_item_titles_offline(items: &mut [SyncItem], catalog_titles: &BTreeMap<String, String>) {
    for item in items {
        if item.game_name.starts_with("Switch Title ") {
            let tid = item.title_id.to_ascii_uppercase();
            if let Some(name) = catalog_titles.get(&tid)
                && !name.is_empty()
            {
                item.game_name = name.clone();
            } else if let Some(name) = builtin_switch_title(&tid) {
                item.game_name = name.to_string();
            }
        }
    }
}

struct TauriSyncBackend {
    app: AppHandle,
    db_path: PathBuf,
    staging_root: PathBuf,
    backups_root: PathBuf,
    pin: String,
    desktop_cache: Arc<RwLock<Option<CachedDesktopInventory>>>,
    saf_snapshot: Arc<RwLock<AndroidSafSnapshot>>,
}

impl SyncServerBackend for TauriSyncBackend {
    fn server_info(&self) -> ServerInfoResponse {
        let id = StateStore::open(&self.db_path)
            .and_then(|s| load_or_create_identity(&s))
            .unwrap_or_else(|_| DeviceIdentity {
                device_id: String::new(),
                name: "Unburger Device".to_string(),
                os: std::env::consts::OS.to_string(),
            });
        ServerInfoResponse {
            device_id: id.device_id,
            name: id.name,
            os: id.os,
            app_version: env!("CARGO_PKG_VERSION").to_string(),
        }
    }

    fn staging_dir(&self) -> PathBuf {
        self.staging_root.clone()
    }

    fn verify_pin(&self, pin: &str) -> bool {
        !self.pin.is_empty() && constant_time_eq(&self.pin, pin)
    }

    fn is_valid_token(&self, token: &str) -> bool {
        let Ok(store) = StateStore::open(&self.db_path) else {
            return false;
        };
        let Ok(peers) = load_paired_peers(&store) else {
            return false;
        };
        peers.iter().any(|p| constant_time_eq(&p.token, token))
    }

    fn accept_pair(&self, req: PairRequest, remote_ip: String) -> CoreResult<PairResponse> {
        let store = StateStore::open(&self.db_path)?;
        let identity = load_or_create_identity(&store)?;
        let token = generate_auth_token();
        upsert_paired_peer(
            &store,
            PairedPeer {
                device_id: req.device_id,
                name: req.name,
                os: req.os,
                host: remote_ip,
                port: req.port,
                token: token.clone(),
                paired_at: Utc::now().to_rfc3339(),
            },
        )?;
        let _ = self.app.emit("sync://peers-changed", ());
        Ok(PairResponse {
            device_id: identity.device_id,
            name: identity.name,
            os: identity.os,
            token,
        })
    }

    fn get_inventory(&self) -> BoxFuture<'_, CoreResult<SyncInventory>> {
        Box::pin(async move {
            let db_path = self.db_path.clone();
            let desk_cache = self.desktop_cache.clone();
            let saf_snap = self.saf_snapshot.clone();
            tokio::task::spawn_blocking(move || {
                let store = StateStore::open(&db_path)?;
                let id = load_or_create_identity(&store)?;
                let (saves, mods, _, _) =
                    get_combined_inventory(&store, &desk_cache, &saf_snap, false)?;
                Ok(SyncInventory {
                    device_id: id.device_id,
                    device_name: id.name,
                    os: id.os,
                    saves,
                    mods,
                })
            })
            .await
            .map_err(|e| CoreError::Sync(e.to_string()))?
        })
    }

    fn prepare_outgoing_zip(
        &self,
        kind: SyncKind,
        item_id: String,
    ) -> BoxFuture<'_, CoreResult<PreparedOutgoingZip>> {
        Box::pin(async move {
            let db_path = self.db_path.clone();
            let desk_cache = self.desktop_cache.clone();
            let saf_snap = self.saf_snapshot.clone();
            let item_id_lookup = item_id.clone();

            let item = tokio::task::spawn_blocking(move || {
                let store = StateStore::open(&db_path)?;
                let (saves, mods, _, _) =
                    get_combined_inventory(&store, &desk_cache, &saf_snap, false)?;
                let list = match kind {
                    SyncKind::Save => saves,
                    SyncKind::Mod => mods,
                };
                if let Some(found) = list
                    .into_iter()
                    .find(|i| i.id.eq_ignore_ascii_case(&item_id_lookup))
                {
                    return Ok(found);
                }
                let (saves2, mods2, _, _) =
                    get_combined_inventory(&store, &desk_cache, &saf_snap, true)?;
                let list2 = match kind {
                    SyncKind::Save => saves2,
                    SyncKind::Mod => mods2,
                };
                list2
                    .into_iter()
                    .find(|i| i.id.eq_ignore_ascii_case(&item_id_lookup))
                    .ok_or_else(|| CoreError::NotFound(format!("Item not found: {item_id_lookup}")))
            })
            .await
            .map_err(|e| CoreError::Sync(e.to_string()))??;

            let nonce = Utc::now().timestamp_millis();
            let zip_path = self
                .staging_root
                .join(format!("sync_out_{}_{nonce}.zip", safe_backup_slug(&item.id)));

            let (src_dir, temp_export_dir) = if let Some(local) = item.local_path.as_deref()
                && !local.is_empty()
                && !local.starts_with("content://")
            {
                (PathBuf::from(local), None)
            } else if item.source_root.starts_with("content://") && !item.rel_path.is_empty() {
                let export_dir = self.staging_root.join(format!(
                    "sync_saf_out_{}_{nonce}",
                    safe_backup_slug(&item.id)
                ));
                let rt = self.app.state::<SyncRuntime>();
                rt.request_android_saf_op(
                    &self.app,
                    "export",
                    &item.source_root,
                    &item.rel_path,
                    &export_dir,
                )
                .await?;
                (export_dir.clone(), Some(export_dir))
            } else {
                return Err(CoreError::NotFound(format!(
                    "Item has no readable source path: {}",
                    item.id
                )));
            };

            let zip_for_pack = zip_path.clone();
            let is_single_file =
                item.storage == SyncItemStorage::SingleFile || src_dir.is_file();
            let sha256 = tokio::task::spawn_blocking(move || {
                if is_single_file {
                    let file_path = find_single_file_in_dir(&src_dir).ok_or_else(|| {
                        CoreError::NotFound(format!(
                            "Exported single save file missing inside {}",
                            src_dir.display()
                        ))
                    })?;
                    pack_single_file_to_zip(&file_path, &zip_for_pack)
                } else {
                    pack_directory_to_zip(&src_dir, &zip_for_pack, kind)
                }
            })
            .await
            .map_err(|e| CoreError::Sync(e.to_string()))??;

            if let Some(tmp_dir) = temp_export_dir {
                let _ = tokio::fs::remove_dir_all(tmp_dir).await;
            }

            Ok(PreparedOutgoingZip {
                zip_path,
                sha256,
                item,
            })
        })
    }

    fn receive_incoming_zip(
        &self,
        req: IncomingZipRequest,
    ) -> BoxFuture<'_, CoreResult<SyncTransferResult>> {
        Box::pin(async move {
            // Handle incoming portable config backup bundles (`bundle:<platform>`).
            if req.item_id.to_ascii_lowercase().starts_with("bundle:") {
                let zip_in = req.zip_path.clone();
                let backups_root = self.backups_root.clone();
                let sha = req.zip_sha256.clone();
                let (dest_path, platform_name) = tokio::task::spawn_blocking(move || {
                    let manifest = inspect_emulator_backup_bundle(&zip_in)?;
                    let dir = backups_root
                        .join("portable_bundles")
                        .join(manifest.platform.as_str());
                    std::fs::create_dir_all(&dir)?;
                    let ts = Utc::now().format("%Y%m%dT%H%M%SZ");
                    let slug = safe_backup_slug(&manifest.source_device);
                    let dest = dir.join(format!("{ts}_{slug}.zip"));
                    std::fs::copy(&zip_in, &dest)?;
                    Ok::<_, CoreError>((dest, manifest.platform.as_str().to_string()))
                })
                .await
                .map_err(|e| CoreError::Sync(e.to_string()))??;

                let _ = self.app.emit("sync://inventory-changed", ());
                return Ok(SyncTransferResult {
                    ok: true,
                    conflict: None,
                    backup_path: None,
                    target_path: Some(dest_path.to_string_lossy().to_string()),
                    staged_dir: None,
                    staged_file: None,
                    is_single_file: false,
                    target_source_root: None,
                    rel_target_subpath: None,
                    files_written: 1,
                    sha256: sha,
                    message: format!("Received portable {platform_name} backup bundle"),
                });
            }

            let db_path = self.db_path.clone();
            let desk_cache = self.desktop_cache.clone();
            let saf_snap = self.saf_snapshot.clone();
            let req_kind = req.kind;
            let req_id = req.item_id.clone();

            let (existing_items, configured_roots, save_fs_roots, mod_fs_roots, preferred_profile, title_map, emu_roots) =
                tokio::task::spawn_blocking(move || {
                    let store = StateStore::open(&db_path)?;
                    let (saves, mods, roots, _) =
                        get_combined_inventory(&store, &desk_cache, &saf_snap, false)?;
                    let (_, save_fs, mod_fs) = collect_configured_roots(&store);
                    let pref = load_preferred_profile(&store)?;
                    let titles = build_catalog_title_map(&store);
                    let emus = load_emulator_roots(&store)?;
                    let existing = match req_kind {
                        SyncKind::Save => saves,
                        SyncKind::Mod => mods,
                    };
                    Ok::<_, CoreError>((existing, roots, save_fs, mod_fs, pref, titles, emus))
                })
                .await
                .map_err(|e| CoreError::Sync(e.to_string()))??;

            let existing_match = existing_items
                .iter()
                .find(|i| i.id.eq_ignore_ascii_case(&req_id))
                .cloned();

            if !req.force
                && let Some(ref local) = existing_match
                && local.last_modified_ms > req.last_modified_ms
            {
                return Ok(SyncTransferResult {
                    ok: false,
                    conflict: Some(SyncConflictInfo {
                        kind: req.kind,
                        id: req.item_id,
                        local_last_modified: local.last_modified.clone(),
                        local_last_modified_ms: local.last_modified_ms,
                        incoming_last_modified: req.last_modified,
                        incoming_last_modified_ms: req.last_modified_ms,
                        message: "Destination already has a newer version".to_string(),
                    }),
                    backup_path: None,
                    target_path: local.local_path.clone(),
                    staged_dir: None,
                    staged_file: None,
                    is_single_file: false,
                    target_source_root: None,
                    rel_target_subpath: None,
                    files_written: 0,
                    sha256: req.zip_sha256,
                    message: "Conflict: destination is newer".to_string(),
                });
            }

            let target_fs_roots = match req.kind {
                SyncKind::Save => save_fs_roots,
                SyncKind::Mod => mod_fs_roots,
            };
            let snap_clone = self
                .saf_snapshot
                .read()
                .map(|g| g.clone())
                .unwrap_or_default();
            let snap_has_tree = snap_clone
                .default_tree_uri
                .as_deref()
                .is_some_and(|u| u.starts_with("content://"));

            let saf_target: Option<(String, String, SyncItemStorage)> =
                if is_extra_emulator_item_id(&req.item_id) {
                    resolve_extra_emulator_saf_target(
                        &req.item_id,
                        &existing_items,
                        &emu_roots,
                        Some(&req.zip_path),
                    )?
                } else {
                    let is_switch_saf = existing_match
                        .as_ref()
                        .map(|m| m.source_root.starts_with("content://"))
                        .unwrap_or_else(|| {
                            snap_has_tree
                                || configured_roots.iter().any(|r| r.starts_with("content://"))
                        });
                    if is_switch_saf {
                        let (tree_uri, rel_subpath) = resolve_saf_target_location(
                            req.kind,
                            &req.item_id,
                            &snap_clone,
                            &configured_roots,
                            preferred_profile.as_deref(),
                        )?;
                        Some((tree_uri, rel_subpath, SyncItemStorage::Directory))
                    } else {
                        None
                    }
                };

            if let Some((tree_uri, rel_subpath, saf_storage)) = saf_target {
                let nonce = Utc::now().timestamp_millis();
                let rt = self.app.state::<SyncRuntime>();

                let mut backup_path_str: Option<String> = None;
                if existing_match.is_some() {
                    let existing_cache = self.staging_root.join(format!(
                        "sync_saf_bkp_{}_{nonce}",
                        safe_backup_slug(&req.item_id)
                    ));
                    if rt
                        .request_android_saf_op(
                            &self.app,
                            "export",
                            &tree_uri,
                            &rel_subpath,
                            &existing_cache,
                        )
                        .await
                        .is_ok()
                        && existing_cache.is_dir()
                    {
                        let backups_root = self.backups_root.clone();
                        let kind = req.kind;
                        let item_id = req.item_id.clone();
                        let game_name = req.game_name.clone();
                        let tree_for_meta = tree_uri.clone();
                        let rel_for_meta = rel_subpath.clone();
                        let cache_for_bkp = existing_cache.clone();
                        let db_for_bkp = self.db_path.clone();
                        if let Ok(Ok(Some(bkp))) = tokio::task::spawn_blocking(move || {
                            let res = create_sync_backup(
                                &backups_root,
                                kind,
                                &item_id,
                                &game_name,
                                &cache_for_bkp,
                                Some(&tree_for_meta),
                                Some(&rel_for_meta),
                            );
                            auto_prune_backups(&db_for_bkp, &backups_root);
                            res
                        })
                        .await
                        {
                            backup_path_str = Some(bkp.to_string_lossy().to_string());
                        }
                        let _ = tokio::fs::remove_dir_all(&existing_cache).await;
                    }
                }

                let staged_dir = self.staging_root.join(format!(
                    "sync_saf_in_{}_{nonce}",
                    safe_backup_slug(&req.item_id)
                ));
                let zip_for_unpack = req.zip_path.clone();
                let staged_for_unpack = staged_dir.clone();
                let kind_for_stat = req.kind;
                let id_for_stat = req.item_id.clone();
                let tree_for_stat = tree_uri.clone();
                let rel_for_stat = rel_subpath.clone();
                let prof_for_stat = preferred_profile
                    .clone()
                    .or_else(|| snap_clone.default_profile.clone());
                let is_extra_item = is_extra_emulator_item_id(&req.item_id);
                let extra_game_name = req.game_name.clone();
                let existing_for_stat = existing_match.clone();

                let (files_written, updated_item) = tokio::task::spawn_blocking(move || {
                    let count = unpack_zip_safely(&zip_for_unpack, &staged_for_unpack)?;
                    let item = if is_extra_item {
                        let lower = id_for_stat.to_ascii_lowercase();
                        let platform = if lower.starts_with("ra:") {
                            SyncPlatform::Retroarch
                        } else if lower.starts_with("psp:") {
                            SyncPlatform::Ppsspp
                        } else {
                            SyncPlatform::Ps2
                        };
                        let is_shared = lower.starts_with("ps2:card/");
                        let (size_bytes, file_count, sha256) =
                            if saf_storage == SyncItemStorage::SingleFile {
                                if let Some(fp) = find_single_file_in_dir(&staged_for_unpack) {
                                    let len = std::fs::metadata(&fp).map(|m| m.len()).unwrap_or(0);
                                    let sha = compute_file_sha256(&fp).unwrap_or_default();
                                    (len, 1usize, sha)
                                } else {
                                    (0u64, count, String::new())
                                }
                            } else {
                                let stats = compute_save_dir_stats(&staged_for_unpack)?;
                                (stats.size_bytes, stats.file_count, stats.sha256)
                            };
                        let now_ms = Utc::now().timestamp_millis();
                        Some(SyncItem {
                            id: id_for_stat.clone(),
                            title_id: existing_for_stat
                                .as_ref()
                                .map(|e| e.title_id.clone())
                                .unwrap_or_else(|| id_for_stat.to_ascii_uppercase()),
                            game_name: existing_for_stat
                                .as_ref()
                                .map(|e| e.game_name.clone())
                                .unwrap_or(extra_game_name),
                            mod_name: existing_for_stat.and_then(|e| e.mod_name),
                            kind: kind_for_stat,
                            last_modified: format_ms_rfc3339(now_ms),
                            last_modified_ms: now_ms,
                            size_bytes,
                            file_count,
                            sha256,
                            source_root: tree_for_stat,
                            rel_path: rel_for_stat,
                            local_path: None,
                            profile_id: None,
                            disabled: false,
                            platform,
                            storage: saf_storage,
                            is_shared_memcard: is_shared,
                        })
                    } else {
                        build_sync_item_from_dir(
                            kind_for_stat,
                            &id_for_stat,
                            &staged_for_unpack,
                            tree_for_stat,
                            rel_for_stat,
                            None,
                            prof_for_stat,
                            &title_map,
                        )?
                    };
                    Ok::<_, CoreError>((count, item))
                })
                .await
                .map_err(|e| CoreError::Sync(e.to_string()))??;

                if saf_storage == SyncItemStorage::SingleFile {
                    let single_file = find_single_file_in_dir(&staged_dir).ok_or_else(|| {
                        CoreError::Archive("Unpacked single-file save missing".to_string())
                    })?;
                    rt.request_android_saf_op(
                        &self.app,
                        "push_file",
                        &tree_uri,
                        &rel_subpath,
                        &single_file,
                    )
                    .await?;
                } else {
                    rt.request_android_saf_op(
                        &self.app,
                        "replace",
                        &tree_uri,
                        &rel_subpath,
                        &staged_dir,
                    )
                    .await?;
                }
                let _ = tokio::fs::remove_dir_all(&staged_dir).await;

                if let Some(item) = updated_item {
                    upsert_saf_cached_item(&self.saf_snapshot, item);
                }
                let _ = self.app.emit("sync://inventory-changed", ());

                return Ok(SyncTransferResult {
                    ok: true,
                    conflict: None,
                    backup_path: backup_path_str,
                    target_path: Some(format!("{tree_uri}#{rel_subpath}")),
                    staged_dir: None,
                    staged_file: None,
                    is_single_file: saf_storage == SyncItemStorage::SingleFile,
                    target_source_root: Some(tree_uri),
                    rel_target_subpath: Some(rel_subpath),
                    files_written,
                    sha256: req.zip_sha256,
                    message: "Synced to Android SAF storage".to_string(),
                });
            }

            let staging_root = self.staging_root.clone();
            let backups_root = self.backups_root.clone();
            let zip_path = req.zip_path.clone();
            let kind = req.kind;
            let item_id = req.item_id.clone();
            let game_name = req.game_name.clone();
            let sha = req.zip_sha256.clone();

            let db_for_prune = self.db_path.clone();
            if is_extra_emulator_item_id(&item_id) {
                let (files_written, backup_opt, target_path) =
                    tokio::task::spawn_blocking(move || {
                        let store = StateStore::open(&db_for_prune)?;
                        let emu_roots = load_emulator_roots(&store)?;
                        let (target, storage) = resolve_extra_emulator_target(
                            &item_id,
                            &existing_items,
                            &emu_roots,
                            Some(&zip_path),
                        )?;
                        let (written, bkp) = match storage {
                            SyncItemStorage::SingleFile => apply_zip_to_single_file(
                                &zip_path,
                                &target,
                                &backups_root,
                                &item_id,
                                &game_name,
                            )?,
                            SyncItemStorage::Directory => apply_zip_to_directory(
                                &zip_path,
                                &target,
                                &staging_root,
                                &backups_root,
                                kind,
                                &item_id,
                                &game_name,
                            )?,
                        };
                        auto_prune_backups(&db_for_prune, &backups_root);
                        Ok::<_, CoreError>((written, bkp, target))
                    })
                    .await
                    .map_err(|e| CoreError::Sync(e.to_string()))??;

                if let Ok(mut guard) = self.desktop_cache.write() {
                    *guard = None;
                }
                let _ = self.app.emit("sync://inventory-changed", ());
                return Ok(SyncTransferResult {
                    ok: true,
                    conflict: None,
                    backup_path: backup_opt.map(|p| p.to_string_lossy().to_string()),
                    target_path: Some(target_path.to_string_lossy().to_string()),
                    staged_dir: None,
                    staged_file: None,
                    is_single_file: false,
                    target_source_root: None,
                    rel_target_subpath: None,
                    files_written,
                    sha256: sha,
                    message: "Synced successfully".to_string(),
                });
            }

            let (files_written, backup_opt, target_dir, updated_item) =
                tokio::task::spawn_blocking(move || {
                    let target = resolve_desktop_target_dir(
                        kind,
                        &item_id,
                        &existing_items,
                        &target_fs_roots,
                        preferred_profile.as_deref(),
                    )?;
                    let (written, bkp) = apply_zip_to_directory(
                        &zip_path,
                        &target,
                        &staging_root,
                        &backups_root,
                        kind,
                        &item_id,
                        &game_name,
                    )?;
                    auto_prune_backups(&db_for_prune, &backups_root);
                    let source_root_str = target_fs_roots
                        .first()
                        .map(|p| p.to_string_lossy().to_string())
                        .unwrap_or_default();
                    let rel = target_fs_roots
                        .first()
                        .and_then(|root| target.strip_prefix(root).ok())
                        .map(|r| r.to_string_lossy().replace('\\', "/"))
                        .unwrap_or_default();
                    let item = build_sync_item_from_dir(
                        kind,
                        &item_id,
                        &target,
                        source_root_str,
                        rel,
                        Some(target.to_string_lossy().to_string()),
                        preferred_profile,
                        &title_map,
                    )?;
                    Ok::<_, CoreError>((written, bkp, target, item))
                })
                .await
                .map_err(|e| CoreError::Sync(e.to_string()))??;

            if let Some(item) = updated_item {
                upsert_desktop_cached_item(&self.desktop_cache, item);
            }
            let _ = self.app.emit("sync://inventory-changed", ());

            Ok(SyncTransferResult {
                ok: true,
                conflict: None,
                backup_path: backup_opt.map(|p| p.to_string_lossy().to_string()),
                target_path: Some(target_dir.to_string_lossy().to_string()),
                staged_dir: None,
                staged_file: None,
                is_single_file: false,
                target_source_root: None,
                rel_target_subpath: None,
                files_written,
                sha256: sha,
                message: "Synced successfully".to_string(),
            })
        })
    }
}

fn build_status_payload(
    app: &AppHandle,
    rt: &SyncRuntime,
) -> std::result::Result<SyncStatusPayload, String> {
    let (db_path, _, _) = app_paths(app)?;
    let store = StateStore::open(&db_path).map_err(|e| e.to_string())?;
    let identity = load_or_create_identity(&store).map_err(|e| e.to_string())?;
    rt.sync_identity_cache(&identity);
    let paired_peers = load_paired_peers(&store).map_err(|e| e.to_string())?;
    let paired_ids: Vec<String> = paired_peers.iter().map(|p| p.device_id.clone()).collect();
    let discovered_peers = snapshot_discovered_peers(&rt.discovered_peers, &paired_ids);
    let custom_save_dir = store
        .get_setting(SETTING_CUSTOM_SAVE_DIR)
        .ok()
        .flatten()
        .unwrap_or_default();
    let custom_mod_dir = store
        .get_setting(SETTING_CUSTOM_MOD_DIR)
        .ok()
        .flatten()
        .unwrap_or_default();
    let preferred_profile = store
        .get_setting(SETTING_PREFERRED_PROFILE)
        .ok()
        .flatten()
        .unwrap_or_default();
    let (configured_roots, save_fs_roots, _) = collect_configured_roots(&store);
    let mut detected_profiles = if let Ok(guard) = rt.desktop_cache.read()
        && let Some(cached) = guard.as_ref()
    {
        cached.profiles.clone()
    } else {
        list_switch_profiles(&save_fs_roots)
    };
    if let Ok(snap) = rt.saf_snapshot.read() {
        for p in &snap.profiles {
            if !detected_profiles
                .iter()
                .any(|x| x.profile_id.eq_ignore_ascii_case(&p.profile_id))
            {
                detected_profiles.push(p.clone());
            }
        }
    }

    let configured_port = load_configured_sync_port(&store).unwrap_or(SYNC_DEFAULT_PORT);
    let (backup_max_saves, backup_max_mods) =
        load_backup_retention(&store).unwrap_or((DEFAULT_BACKUP_MAX_SAVES, DEFAULT_BACKUP_MAX_MODS));
    let batch_ignored_ids = load_batch_ignored_ids(&store).unwrap_or_default();
    let emulator_roots = load_emulator_roots(&store).unwrap_or_default();
    let (running, port, pin) = rt
        .server
        .lock()
        .ok()
        .and_then(|g| g.as_ref().map(|s| (true, s.port, s.pin.clone())))
        .unwrap_or((false, configured_port, String::new()));

    Ok(SyncStatusPayload {
        running,
        port,
        pin,
        local_ips: detect_local_lan_ips(),
        identity,
        paired_peers,
        discovered_peers,
        custom_save_dir,
        custom_mod_dir,
        preferred_profile,
        configured_roots,
        detected_profiles,
        backup_max_saves,
        backup_max_mods,
        batch_ignored_ids,
        emulator_roots,
    })
}

#[tauri::command]
pub fn sync_get_status(
    app: AppHandle,
    rt: State<'_, SyncRuntime>,
) -> std::result::Result<SyncStatusPayload, String> {
    build_status_payload(&app, &rt)
}

#[tauri::command]
pub async fn sync_start_server(
    app: AppHandle,
    rt: State<'_, SyncRuntime>,
) -> std::result::Result<SyncStatusPayload, String> {
    let already_running = rt
        .server
        .lock()
        .map_err(|_| "sync state lock poisoned".to_string())?
        .is_some();
    if already_running {
        return build_status_payload(&app, &rt);
    }

    let (db_path, staging_root, backups_root) = app_paths(&app)?;
    let store = StateStore::open(&db_path).map_err(|e| e.to_string())?;
    let identity = load_or_create_identity(&store).map_err(|e| e.to_string())?;
    let configured_port = load_configured_sync_port(&store).map_err(|e| e.to_string())?;
    rt.sync_identity_cache(&identity);

    let pin = generate_pairing_pin();
    let backend = Arc::new(TauriSyncBackend {
        app: app.clone(),
        db_path,
        staging_root,
        backups_root,
        pin: pin.clone(),
        desktop_cache: rt.desktop_cache.clone(),
        saf_snapshot: rt.saf_snapshot.clone(),
    });

    let (shutdown_tx, shutdown_rx) = watch::channel(false);
    let port = start_sync_server(configured_port, backend, shutdown_rx.clone())
        .await
        .map_err(|e| e.to_string())?;

    let app_for_disc = app.clone();
    spawn_lan_discovery(
        rt.identity_cache.clone(),
        port,
        rt.discovered_peers.clone(),
        shutdown_rx,
        Some(Arc::new(move || {
            let _ = app_for_disc.emit("sync://peers-changed", ());
        })),
    );

    {
        let mut guard = rt
            .server
            .lock()
            .map_err(|_| "sync state lock poisoned".to_string())?;
        *guard = Some(RunningServer {
            port,
            pin,
            shutdown_tx,
        });
    }

    build_status_payload(&app, &rt)
}

#[tauri::command]
pub fn sync_stop_server(
    app: AppHandle,
    rt: State<'_, SyncRuntime>,
) -> std::result::Result<SyncStatusPayload, String> {
    if let Ok(mut guard) = rt.server.lock()
        && let Some(srv) = guard.take()
    {
        let _ = srv.shutdown_tx.send(true);
    }
    build_status_payload(&app, &rt)
}

#[tauri::command]
pub fn sync_reroll_device_name(
    app: AppHandle,
    rt: State<'_, SyncRuntime>,
) -> std::result::Result<DeviceIdentity, String> {
    let (db_path, _, _) = app_paths(&app)?;
    let store = StateStore::open(&db_path).map_err(|e| e.to_string())?;
    let fresh = generate_japanese_name();
    store
        .set_setting(SETTING_DEVICE_NAME, &fresh)
        .map_err(|e| e.to_string())?;
    let id = load_or_create_identity(&store).map_err(|e| e.to_string())?;
    rt.sync_identity_cache(&id);
    Ok(id)
}

#[tauri::command]
pub fn sync_set_device_name(
    app: AppHandle,
    rt: State<'_, SyncRuntime>,
    name: String,
) -> std::result::Result<DeviceIdentity, String> {
    let clean = name.trim();
    if clean.is_empty() {
        return Err("Device name cannot be empty".to_string());
    }
    let (db_path, _, _) = app_paths(&app)?;
    let store = StateStore::open(&db_path).map_err(|e| e.to_string())?;
    store
        .set_setting(SETTING_DEVICE_NAME, clean)
        .map_err(|e| e.to_string())?;
    let id = load_or_create_identity(&store).map_err(|e| e.to_string())?;
    rt.sync_identity_cache(&id);
    Ok(id)
}

#[tauri::command]
pub fn sync_set_custom_dir(
    app: AppHandle,
    rt: State<'_, SyncRuntime>,
    kind: SyncKind,
    path: String,
) -> std::result::Result<(), String> {
    let (db_path, _, _) = app_paths(&app)?;
    let store = StateStore::open(&db_path).map_err(|e| e.to_string())?;
    let key = match kind {
        SyncKind::Save => SETTING_CUSTOM_SAVE_DIR,
        SyncKind::Mod => SETTING_CUSTOM_MOD_DIR,
    };
    store
        .set_setting(key, path.trim())
        .map_err(|e| e.to_string())?;
    rt.invalidate_desktop_cache();
    Ok(())
}

#[tauri::command]
pub fn sync_set_preferred_profile(
    app: AppHandle,
    rt: State<'_, SyncRuntime>,
    profile_id: String,
) -> std::result::Result<(), String> {
    let (db_path, _, _) = app_paths(&app)?;
    let store = StateStore::open(&db_path).map_err(|e| e.to_string())?;
    store
        .set_setting(SETTING_PREFERRED_PROFILE, profile_id.trim())
        .map_err(|e| e.to_string())?;
    rt.invalidate_desktop_cache();
    Ok(())
}

#[tauri::command]
pub async fn sync_set_port(
    app: AppHandle,
    rt: State<'_, SyncRuntime>,
    port: u16,
) -> std::result::Result<SyncStatusPayload, String> {
    if port < 1024 {
        return Err("Port must be between 1024 and 65535".to_string());
    }
    let (db_path, _, _) = app_paths(&app)?;
    let store = StateStore::open(&db_path).map_err(|e| e.to_string())?;
    store
        .set_setting(SETTING_SYNC_PORT, &port.to_string())
        .map_err(|e| e.to_string())?;

    let was_running_different_port = {
        let mut guard = rt
            .server
            .lock()
            .map_err(|_| "sync state lock poisoned".to_string())?;
        if let Some(srv) = guard.as_ref()
            && srv.port != port
        {
            if let Some(old) = guard.take() {
                let _ = old.shutdown_tx.send(true);
            }
            true
        } else {
            false
        }
    };

    if was_running_different_port {
        tokio::time::sleep(Duration::from_millis(80)).await;
        return sync_start_server(app, rt).await;
    }

    build_status_payload(&app, &rt)
}

#[tauri::command]
pub async fn sync_pair_peer(
    app: AppHandle,
    rt: State<'_, SyncRuntime>,
    host: String,
    port: u16,
    pin: String,
) -> std::result::Result<PairedPeer, String> {
    let (db_path, _, _) = app_paths(&app)?;
    let store = StateStore::open(&db_path).map_err(|e| e.to_string())?;
    let local_id = load_or_create_identity(&store).map_err(|e| e.to_string())?;
    let configured_port = load_configured_sync_port(&store).unwrap_or(SYNC_DEFAULT_PORT);
    let local_port = rt
        .server
        .lock()
        .ok()
        .and_then(|g| g.as_ref().map(|s| s.port))
        .unwrap_or(configured_port);

    let paired = pair_with_peer(&host, port, &pin, &local_id, local_port)
        .await
        .map_err(|e| e.to_string())?;
    upsert_paired_peer(&store, paired.clone()).map_err(|e| e.to_string())?;
    Ok(paired)
}

#[tauri::command]
pub fn sync_unpair_peer(
    app: AppHandle,
    device_id: String,
) -> std::result::Result<Vec<PairedPeer>, String> {
    let (db_path, _, _) = app_paths(&app)?;
    let store = StateStore::open(&db_path).map_err(|e| e.to_string())?;
    remove_paired_peer(&store, &device_id).map_err(|e| e.to_string())
}

#[tauri::command]
pub async fn sync_list_local_inventory(
    app: AppHandle,
    rt: State<'_, SyncRuntime>,
    force_refresh: Option<bool>,
) -> std::result::Result<SyncLocalInventoryPayload, String> {
    let (db_path, _, _) = app_paths(&app)?;
    let desk_cache = rt.desktop_cache.clone();
    let saf_snap = rt.saf_snapshot.clone();
    let force = force_refresh.unwrap_or(false);
    let db_for_scan = db_path.clone();

    let payload = tokio::task::spawn_blocking(move || {
        let store = StateStore::open(&db_for_scan).map_err(|e| e.to_string())?;
        let (saves, mods, configured_roots, detected_profiles) =
            get_combined_inventory(&store, &desk_cache, &saf_snap, force)
                .map_err(|e| e.to_string())?;
        Ok::<_, String>(SyncLocalInventoryPayload {
            saves,
            mods,
            configured_roots,
            detected_profiles,
        })
    })
    .await
    .map_err(|e| e.to_string())??;

    Ok(payload)
}

#[tauri::command]
pub async fn sync_set_android_saf_inventory(
    app: AppHandle,
    rt: State<'_, SyncRuntime>,
    input: AndroidSafInventoryInput,
) -> std::result::Result<SyncLocalInventoryPayload, String> {
    let (db_path, _, _) = app_paths(&app)?;
    let desk_cache = rt.desktop_cache.clone();
    let saf_snap = rt.saf_snapshot.clone();
    let db_for_task = db_path.clone();

    let payload = tokio::task::spawn_blocking(move || {
        let store = StateStore::open(&db_for_task).map_err(|e| e.to_string())?;
        let title_map: BTreeMap<String, String> = build_catalog_title_map(&store);

        let saves: Vec<SyncItem> = input
            .saves
            .into_iter()
            .map(|raw| {
                let is_switch = raw.platform == SyncPlatform::Switch;
                let tid = raw.title_id.to_ascii_uppercase();
                let item_id = if is_switch { tid.clone() } else { raw.id.clone() };
                let game_name = if is_switch {
                    resolve_game_name(&tid, &title_map, None)
                } else {
                    raw.game_name
                        .clone()
                        .filter(|s| !s.trim().is_empty())
                        .unwrap_or_else(|| raw.title_id.clone())
                };
                SyncItem {
                    id: item_id,
                    title_id: tid,
                    game_name,
                    mod_name: None,
                    kind: SyncKind::Save,
                    last_modified: format_ms_rfc3339(raw.last_modified_ms),
                    last_modified_ms: raw.last_modified_ms,
                    size_bytes: raw.size_bytes,
                    file_count: raw.file_count,
                    sha256: raw.sha256,
                    source_root: raw.source_root,
                    rel_path: raw.rel_path,
                    local_path: None,
                    profile_id: raw.profile_id,
                    disabled: false,
                    platform: raw.platform,
                    storage: raw.storage,
                    is_shared_memcard: raw.is_shared_memcard,
                }
            })
            .collect();

        let mods: Vec<SyncItem> = input
            .mods
            .into_iter()
            .map(|raw| {
                let is_switch = raw.platform == SyncPlatform::Switch;
                let tid = raw.title_id.to_ascii_uppercase();
                let game_name = if is_switch {
                    resolve_game_name(&tid, &title_map, None)
                } else {
                    raw.game_name
                        .clone()
                        .filter(|s| !s.trim().is_empty())
                        .unwrap_or_else(|| raw.title_id.clone())
                };
                SyncItem {
                    id: raw.id,
                    title_id: tid,
                    game_name,
                    mod_name: raw.mod_name,
                    kind: SyncKind::Mod,
                    last_modified: format_ms_rfc3339(raw.last_modified_ms),
                    last_modified_ms: raw.last_modified_ms,
                    size_bytes: raw.size_bytes,
                    file_count: raw.file_count,
                    sha256: raw.sha256,
                    source_root: raw.source_root,
                    rel_path: raw.rel_path,
                    local_path: None,
                    profile_id: None,
                    disabled: raw.disabled,
                    platform: raw.platform,
                    storage: raw.storage,
                    is_shared_memcard: false,
                }
            })
            .collect();

        if let Ok(mut guard) = saf_snap.write() {
            *guard = AndroidSafSnapshot {
                saves,
                mods,
                profiles: input.profiles,
                default_tree_uri: input.default_tree_uri,
                default_profile: input.default_profile,
                default_layout: input.default_layout,
            };
        }

        let (all_saves, all_mods, configured_roots, detected_profiles) =
            get_combined_inventory(&store, &desk_cache, &saf_snap, true)
                .map_err(|e| e.to_string())?;

        Ok::<_, String>(SyncLocalInventoryPayload {
            saves: all_saves,
            mods: all_mods,
            configured_roots,
            detected_profiles,
        })
    })
    .await
    .map_err(|e| e.to_string())??;

    Ok(payload)
}

/// Immediately record a single Android SAF item into `saf_snapshot` from its unpacked staging dir
/// right after `safReplaceTreeSubdirFromStaging` succeeds.
#[tauri::command]
#[allow(clippy::too_many_arguments)]
pub async fn sync_record_saf_applied_item(
    app: AppHandle,
    rt: State<'_, SyncRuntime>,
    kind: SyncKind,
    item_id: String,
    source_root: String,
    rel_path: String,
    staged_dir: String,
    disabled: Option<bool>,
) -> std::result::Result<(), String> {
    let (db_path, _, _) = app_paths(&app)?;
    let saf_snap = rt.saf_snapshot.clone();
    tokio::task::spawn_blocking(move || {
        let store = StateStore::open(&db_path).map_err(|e| e.to_string())?;
        let title_map = build_catalog_title_map(&store);
        let pref = load_preferred_profile(&store).ok().flatten();
        let default_prof = saf_snap
            .read()
            .ok()
            .and_then(|g| g.default_profile.clone());
        if is_extra_emulator_item_id(&item_id) {
            let lower = item_id.to_ascii_lowercase();
            let platform = if lower.starts_with("ra:") {
                SyncPlatform::Retroarch
            } else if lower.starts_with("psp:") {
                SyncPlatform::Ppsspp
            } else {
                SyncPlatform::Ps2
            };
            let is_single = lower.starts_with("ra:") || lower.starts_with("ps2:card/");
            let is_shared = lower.starts_with("ps2:card/");
            let storage = if is_single {
                SyncItemStorage::SingleFile
            } else {
                SyncItemStorage::Directory
            };
            let existing = saf_snap.read().ok().and_then(|g| {
                let list = match kind {
                    SyncKind::Save => &g.saves,
                    SyncKind::Mod => &g.mods,
                };
                list.iter()
                    .find(|i| i.id.eq_ignore_ascii_case(&item_id))
                    .cloned()
            });
            let staged_path = Path::new(&staged_dir);
            let (size_bytes, file_count, sha256) = if is_single {
                if let Some(fp) = find_single_file_in_dir(staged_path) {
                    let len = std::fs::metadata(&fp).map(|m| m.len()).unwrap_or(0);
                    let sha = compute_file_sha256(&fp).unwrap_or_default();
                    (len, 1usize, sha)
                } else {
                    (0u64, 0usize, String::new())
                }
            } else {
                let stats = compute_save_dir_stats(staged_path).map_err(|e| e.to_string())?;
                (stats.size_bytes, stats.file_count, stats.sha256)
            };
            let now_ms = Utc::now().timestamp_millis();
            let fallback_name = Path::new(&rel_path)
                .file_stem()
                .and_then(|s| s.to_str())
                .unwrap_or(&item_id)
                .to_string();
            let item = SyncItem {
                id: item_id.clone(),
                title_id: existing
                    .as_ref()
                    .map(|e| e.title_id.clone())
                    .unwrap_or_else(|| item_id.to_ascii_uppercase()),
                game_name: existing
                    .as_ref()
                    .map(|e| e.game_name.clone())
                    .unwrap_or(fallback_name),
                mod_name: existing.and_then(|e| e.mod_name),
                kind,
                last_modified: format_ms_rfc3339(now_ms),
                last_modified_ms: now_ms,
                size_bytes,
                file_count,
                sha256,
                source_root,
                rel_path,
                local_path: None,
                profile_id: None,
                disabled: disabled.unwrap_or(false),
                platform,
                storage,
                is_shared_memcard: is_shared,
            };
            upsert_saf_cached_item(&saf_snap, item);
            return Ok::<_, String>(());
        }

        if let Some(mut item) = build_sync_item_from_dir(
            kind,
            &item_id,
            Path::new(&staged_dir),
            source_root,
            rel_path,
            None,
            pref.or(default_prof),
            &title_map,
        )
        .map_err(|e| e.to_string())?
        {
            if let Some(is_disabled) = disabled {
                item.disabled = is_disabled;
            }
            upsert_saf_cached_item(&saf_snap, item);
        }
        Ok::<_, String>(())
    })
    .await
    .map_err(|e| e.to_string())?
}

#[tauri::command]
pub fn sync_complete_saf_bridge_request(
    rt: State<'_, SyncRuntime>,
    req_id: String,
    ok: bool,
    error: Option<String>,
) {
    if let Ok(mut guard) = rt.pending_saf_ops.lock()
        && let Some(tx) = guard.remove(&req_id)
    {
        let _ = tx.send(if ok {
            Ok(())
        } else {
            Err(error.unwrap_or_else(|| "Android SAF operation failed".to_string()))
        });
    }
}

fn find_paired_peer_with_live_host(
    store: &StateStore,
    rt: &SyncRuntime,
    device_id: &str,
) -> std::result::Result<PairedPeer, String> {
    let peers = load_paired_peers(store).map_err(|e| e.to_string())?;
    let mut peer = peers
        .into_iter()
        .find(|p| p.device_id == device_id)
        .ok_or_else(|| "Peer is not paired".to_string())?;

    if let Ok(disc) = rt.discovered_peers.read()
        && let Some(live) = disc.get(device_id)
    {
        peer.host = live.host.clone();
        peer.port = live.port;
    }
    Ok(peer)
}

#[tauri::command]
pub async fn sync_fetch_peer_comparison(
    app: AppHandle,
    rt: State<'_, SyncRuntime>,
    device_id: String,
) -> std::result::Result<SyncComparePayload, String> {
    let (db_path, _, _) = app_paths(&app)?;
    let store = StateStore::open(&db_path).map_err(|e| e.to_string())?;
    let peer = find_paired_peer_with_live_host(&store, &rt, &device_id)?;

    let mut remote_inv = fetch_peer_inventory(&peer)
        .await
        .map_err(|e| e.to_string())?;

    let desk_cache = rt.desktop_cache.clone();
    let saf_snap = rt.saf_snapshot.clone();
    let db_for_scan = db_path.clone();
    let (local_saves, local_mods, title_map) = tokio::task::spawn_blocking(move || {
        let store = StateStore::open(&db_for_scan).map_err(|e| e.to_string())?;
        let (saves, mods, _, _) =
            get_combined_inventory(&store, &desk_cache, &saf_snap, false)
                .map_err(|e| e.to_string())?;
        let titles = build_catalog_title_map(&store);
        Ok::<_, String>((saves, mods, titles))
    })
    .await
    .map_err(|e| e.to_string())??;

    enrich_item_titles_offline(&mut remote_inv.saves, &title_map);
    enrich_item_titles_offline(&mut remote_inv.mods, &title_map);

    let saves = compare_item_lists(&local_saves, &remote_inv.saves);
    let mods = compare_item_lists(&local_mods, &remote_inv.mods);

    Ok(SyncComparePayload { peer, saves, mods })
}

#[tauri::command]
pub fn sync_get_temp_dir(app: AppHandle, prefix: String) -> std::result::Result<String, String> {
    let (_, staging_root, _) = app_paths(&app)?;
    let clean = safe_backup_slug(&prefix);
    let dir = staging_root.join(format!("sync_{clean}_{}", Utc::now().timestamp_millis()));
    std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
    Ok(dir.to_string_lossy().to_string())
}

#[tauri::command]
pub fn sync_create_backup_from_dir(
    app: AppHandle,
    kind: SyncKind,
    item_id: String,
    game_name: String,
    dir_path: String,
    source_root: Option<String>,
    rel_path: Option<String>,
) -> std::result::Result<Option<String>, String> {
    let (db_path, _, backups_root) = app_paths(&app)?;
    let bkp = create_sync_backup(
        &backups_root,
        kind,
        &item_id,
        &game_name,
        Path::new(&dir_path),
        source_root.as_deref(),
        rel_path.as_deref(),
    )
    .map_err(|e| e.to_string())?;
    auto_prune_backups(&db_path, &backups_root);
    Ok(bkp.map(|p| p.to_string_lossy().to_string()))
}

#[tauri::command]
pub async fn sync_push_item(
    app: AppHandle,
    rt: State<'_, SyncRuntime>,
    device_id: String,
    kind: SyncKind,
    item_id: String,
    force: bool,
    prepared_local_dir: Option<String>,
) -> std::result::Result<SyncTransferResult, String> {
    let (db_path, staging_root, _) = app_paths(&app)?;
    let store = StateStore::open(&db_path).map_err(|e| e.to_string())?;
    let peer = find_paired_peer_with_live_host(&store, &rt, &device_id)?;

    let desk_cache = rt.desktop_cache.clone();
    let saf_snap = rt.saf_snapshot.clone();
    let item_id_lookup = item_id.clone();
    let local_item = tokio::task::spawn_blocking(move || {
        let store = StateStore::open(&db_path).map_err(|e| e.to_string())?;
        let (saves, mods, _, _) =
            get_combined_inventory(&store, &desk_cache, &saf_snap, false)
                .map_err(|e| e.to_string())?;
        let list = match kind {
            SyncKind::Save => saves,
            SyncKind::Mod => mods,
        };
        list.into_iter()
            .find(|i| i.id.eq_ignore_ascii_case(&item_id_lookup))
            .ok_or_else(|| format!("Local item not found: {item_id_lookup}"))
    })
    .await
    .map_err(|e| e.to_string())??;

    let src_dir = if let Some(prepared) = prepared_local_dir.filter(|s| !s.trim().is_empty()) {
        PathBuf::from(prepared)
    } else if let Some(local) = local_item.local_path.as_deref().filter(|s| !s.is_empty()) {
        PathBuf::from(local)
    } else {
        return Err("Android SAF item must be exported to cache before pushing".to_string());
    };

    let tmp_zip = staging_root.join(format!(
        "sync_push_{}_{}.zip",
        safe_backup_slug(&item_id),
        Utc::now().timestamp_millis()
    ));
    let zip_for_pack = tmp_zip.clone();
    let app_for_pack = app.clone();
    let id_for_pack = local_item.id.clone();
    let name_for_pack = local_item.game_name.clone();
    let is_single_file =
        local_item.storage == SyncItemStorage::SingleFile || src_dir.is_file();
    let zip_sha = tokio::task::spawn_blocking(move || {
        if is_single_file {
            let file_path = find_single_file_in_dir(&src_dir).ok_or_else(|| {
                format!(
                    "Exported single save file missing inside {}",
                    src_dir.display()
                )
            })?;
            pack_single_file_to_zip(&file_path, &zip_for_pack).map_err(|e| e.to_string())
        } else {
            pack_directory_to_zip_with_progress(
                &src_dir,
                &zip_for_pack,
                kind,
                |bytes_done, bytes_total, files_done, files_total| {
                    emit_transfer_progress(
                        &app_for_pack,
                        kind,
                        &id_for_pack,
                        &name_for_pack,
                        "push",
                        "packing",
                        bytes_done,
                        bytes_total,
                        files_done,
                        files_total,
                    );
                },
            )
            .map_err(|e| e.to_string())
        }
    })
    .await
    .map_err(|e| e.to_string())??;

    let app_for_upload = app.clone();
    let id_for_upload = local_item.id.clone();
    let name_for_upload = local_item.game_name.clone();
    let res = push_zip_to_peer_with_progress(
        &peer,
        kind,
        &local_item.id,
        &local_item.game_name,
        &local_item.last_modified,
        local_item.last_modified_ms,
        &tmp_zip,
        &zip_sha,
        force,
        |sent, total| {
            let phase = if total > 0 && sent >= total {
                "applying_remote"
            } else {
                "uploading"
            };
            emit_transfer_progress(
                &app_for_upload,
                kind,
                &id_for_upload,
                &name_for_upload,
                "push",
                phase,
                sent,
                total,
                0,
                0,
            );
        },
    )
    .await
    .map_err(|e| e.to_string());

    let _ = tokio::fs::remove_file(&tmp_zip).await;
    res
}

#[tauri::command]
pub async fn sync_pull_item(
    app: AppHandle,
    rt: State<'_, SyncRuntime>,
    device_id: String,
    kind: SyncKind,
    item_id: String,
    force: bool,
    saf_mode: bool,
) -> std::result::Result<SyncTransferResult, String> {
    let (db_path, staging_root, backups_root) = app_paths(&app)?;
    let store = StateStore::open(&db_path).map_err(|e| e.to_string())?;
    let peer = find_paired_peer_with_live_host(&store, &rt, &device_id)?;

    let desk_cache = rt.desktop_cache.clone();
    let saf_snap = rt.saf_snapshot.clone();
    let item_id_lookup = item_id.clone();
    let db_for_scan = db_path.clone();
    let (existing_items, configured_roots, save_fs_roots, mod_fs_roots, preferred_profile, title_map, emu_roots) =
        tokio::task::spawn_blocking(move || {
            let store = StateStore::open(&db_for_scan).map_err(|e| e.to_string())?;
            let (saves, mods, roots, _) =
                get_combined_inventory(&store, &desk_cache, &saf_snap, false)
                    .map_err(|e| e.to_string())?;
            let (_, save_fs, mod_fs) = collect_configured_roots(&store);
            let pref = load_preferred_profile(&store).map_err(|e| e.to_string())?;
            let titles = build_catalog_title_map(&store);
            let emus = load_emulator_roots(&store).map_err(|e| e.to_string())?;
            let existing = match kind {
                SyncKind::Save => saves,
                SyncKind::Mod => mods,
            };
            Ok::<_, String>((existing, roots, save_fs, mod_fs, pref, titles, emus))
        })
        .await
        .map_err(|e| e.to_string())??;

    let tmp_zip = staging_root.join(format!(
        "sync_pull_{}_{}.zip",
        safe_backup_slug(&item_id_lookup),
        Utc::now().timestamp_millis()
    ));

    let app_for_dl = app.clone();
    let id_for_dl = item_id.clone();
    let display_name = existing_items
        .iter()
        .find(|i| i.id.eq_ignore_ascii_case(&item_id))
        .map(|i| i.game_name.clone())
        .unwrap_or_else(|| item_id.clone());
    let name_for_dl = display_name.clone();
    let pulled = pull_zip_from_peer_with_progress(&peer, kind, &item_id, &tmp_zip, |done, total| {
        emit_transfer_progress(
            &app_for_dl,
            kind,
            &id_for_dl,
            &name_for_dl,
            "pull",
            "downloading",
            done,
            total,
            0,
            0,
        );
    })
    .await
    .map_err(|e| e.to_string())?;

    let existing_match = existing_items
        .iter()
        .find(|i| i.id.eq_ignore_ascii_case(&item_id))
        .cloned();

    if !force
        && let Some(ref local) = existing_match
        && local.last_modified_ms > pulled.last_modified_ms
    {
        let _ = tokio::fs::remove_file(&tmp_zip).await;
        return Ok(SyncTransferResult {
            ok: false,
            conflict: Some(SyncConflictInfo {
                kind,
                id: item_id,
                local_last_modified: local.last_modified.clone(),
                local_last_modified_ms: local.last_modified_ms,
                incoming_last_modified: pulled.last_modified,
                incoming_last_modified_ms: pulled.last_modified_ms,
                message: "Local device already has a newer version".to_string(),
            }),
            backup_path: None,
            target_path: local.local_path.clone(),
            staged_dir: None,
            staged_file: None,
            is_single_file: false,
            target_source_root: None,
            rel_target_subpath: None,
            files_written: 0,
            sha256: pulled.sha256,
            message: "Conflict: local version is newer".to_string(),
        });
    }

    let target_fs_roots = match kind {
        SyncKind::Save => save_fs_roots,
        SyncKind::Mod => mod_fs_roots,
    };
    let snap_clone = rt
        .saf_snapshot
        .read()
        .map(|g| g.clone())
        .unwrap_or_default();
    let snap_has_tree = snap_clone
        .default_tree_uri
        .as_deref()
        .is_some_and(|u| u.starts_with("content://"));

    let saf_target: Option<(String, String, SyncItemStorage)> = if saf_mode {
        if is_extra_emulator_item_id(&item_id) {
            resolve_extra_emulator_saf_target(
                &item_id,
                &existing_items,
                &emu_roots,
                Some(&tmp_zip),
            )
            .map_err(|e| e.to_string())?
        } else {
            let is_switch_saf = existing_match
                .as_ref()
                .map(|m| m.source_root.starts_with("content://"))
                .unwrap_or_else(|| {
                    snap_has_tree || configured_roots.iter().any(|r| r.starts_with("content://"))
                });
            if is_switch_saf {
                let (tree_uri, rel_subpath) = resolve_saf_target_location(
                    kind,
                    &item_id,
                    &snap_clone,
                    &configured_roots,
                    preferred_profile.as_deref(),
                )
                .map_err(|e| e.to_string())?;
                Some((tree_uri, rel_subpath, SyncItemStorage::Directory))
            } else {
                None
            }
        }
    } else {
        None
    };

    if let Some((tree_uri, rel_subpath, saf_storage)) = saf_target {
        let staged_dir = staging_root.join(format!(
            "sync_pull_saf_{}_{}",
            safe_backup_slug(&item_id),
            Utc::now().timestamp_millis()
        ));
        let zip_for_unpack = tmp_zip.clone();
        let staged_for_unpack = staged_dir.clone();
        let app_for_unpack = app.clone();
        let id_for_unpack = item_id.clone();
        let name_for_unpack = pulled.game_name.clone();
        let files_written = tokio::task::spawn_blocking(move || {
            unpack_zip_safely_with_progress(
                &zip_for_unpack,
                &staged_for_unpack,
                |bytes_done, bytes_total, files_done, files_total| {
                    emit_transfer_progress(
                        &app_for_unpack,
                        kind,
                        &id_for_unpack,
                        &name_for_unpack,
                        "pull",
                        "unpacking",
                        bytes_done,
                        bytes_total,
                        files_done,
                        files_total,
                    );
                },
            )
            .map_err(|e| e.to_string())
        })
        .await
        .map_err(|e| e.to_string())??;
        let _ = tokio::fs::remove_file(&tmp_zip).await;

        let is_single_file = saf_storage == SyncItemStorage::SingleFile;
        let staged_file = if is_single_file {
            find_single_file_in_dir(&staged_dir).map(|p| p.to_string_lossy().to_string())
        } else {
            None
        };

        return Ok(SyncTransferResult {
            ok: true,
            conflict: None,
            backup_path: None,
            target_path: None,
            staged_dir: Some(staged_dir.to_string_lossy().to_string()),
            staged_file,
            is_single_file,
            target_source_root: Some(tree_uri),
            rel_target_subpath: Some(rel_subpath),
            files_written,
            sha256: pulled.sha256,
            message: "Ready to sync into Android SAF storage".to_string(),
        });
    }

    let zip_for_apply = tmp_zip.clone();
    let game_name = pulled.game_name.clone();
    let sha = pulled.sha256.clone();
    let app_for_apply = app.clone();
    let db_for_apply_prune = db_path.clone();
    if is_extra_emulator_item_id(&item_id) {
        let (files_written, backup_opt, target_path) =
            tokio::task::spawn_blocking(move || {
                let store = StateStore::open(&db_for_apply_prune).map_err(|e| e.to_string())?;
                let emu_roots = load_emulator_roots(&store).map_err(|e| e.to_string())?;
                let (target, storage) = resolve_extra_emulator_target(
                    &item_id,
                    &existing_items,
                    &emu_roots,
                    Some(&zip_for_apply),
                )
                .map_err(|e| e.to_string())?;
                let (written, bkp) = match storage {
                    SyncItemStorage::SingleFile => apply_zip_to_single_file(
                        &zip_for_apply,
                        &target,
                        &backups_root,
                        &item_id,
                        &game_name,
                    )
                    .map_err(|e| e.to_string())?,
                    SyncItemStorage::Directory => apply_zip_to_directory(
                        &zip_for_apply,
                        &target,
                        &staging_root,
                        &backups_root,
                        kind,
                        &item_id,
                        &game_name,
                    )
                    .map_err(|e| e.to_string())?,
                };
                auto_prune_backups(&db_for_apply_prune, &backups_root);
                Ok::<_, String>((written, bkp, target))
            })
            .await
            .map_err(|e| e.to_string())??;

        let _ = tokio::fs::remove_file(&tmp_zip).await;
        rt.invalidate_desktop_cache();
        return Ok(SyncTransferResult {
            ok: true,
            conflict: None,
            backup_path: backup_opt.map(|p| p.to_string_lossy().to_string()),
            target_path: Some(target_path.to_string_lossy().to_string()),
            staged_dir: None,
            staged_file: None,
            is_single_file: false,
            target_source_root: None,
            rel_target_subpath: None,
            files_written,
            sha256: sha,
            message: "Synced successfully".to_string(),
        });
    }

    let (files_written, backup_opt, target_dir, updated_item) =
        tokio::task::spawn_blocking(move || {
            let target = resolve_desktop_target_dir(
                kind,
                &item_id,
                &existing_items,
                &target_fs_roots,
                preferred_profile.as_deref(),
            )
            .map_err(|e| e.to_string())?;
            let id_for_cb = item_id.clone();
            let name_for_cb = game_name.clone();
            let (written, bkp) = apply_zip_to_directory_with_progress(
                &zip_for_apply,
                &target,
                &staging_root,
                &backups_root,
                kind,
                &item_id,
                &game_name,
                |bytes_done, bytes_total, files_done, files_total| {
                    emit_transfer_progress(
                        &app_for_apply,
                        kind,
                        &id_for_cb,
                        &name_for_cb,
                        "pull",
                        "unpacking",
                        bytes_done,
                        bytes_total,
                        files_done,
                        files_total,
                    );
                },
            )
            .map_err(|e| e.to_string())?;
            auto_prune_backups(&db_for_apply_prune, &backups_root);
            let source_root_str = target_fs_roots
                .first()
                .map(|p| p.to_string_lossy().to_string())
                .unwrap_or_default();
            let rel = target_fs_roots
                .first()
                .and_then(|root| target.strip_prefix(root).ok())
                .map(|r| r.to_string_lossy().replace('\\', "/"))
                .unwrap_or_default();
            let item = build_sync_item_from_dir(
                kind,
                &item_id,
                &target,
                source_root_str,
                rel,
                Some(target.to_string_lossy().to_string()),
                preferred_profile,
                &title_map,
            )
            .map_err(|e| e.to_string())?;
            Ok::<_, String>((written, bkp, target, item))
        })
        .await
        .map_err(|e| e.to_string())??;
    let _ = tokio::fs::remove_file(&tmp_zip).await;

    if let Some(item) = updated_item {
        upsert_desktop_cached_item(&rt.desktop_cache, item);
    }

    Ok(SyncTransferResult {
        ok: true,
        conflict: None,
        backup_path: backup_opt.map(|p| p.to_string_lossy().to_string()),
        target_path: Some(target_dir.to_string_lossy().to_string()),
        staged_dir: None,
        staged_file: None,
        is_single_file: false,
        target_source_root: None,
        rel_target_subpath: None,
        files_written,
        sha256: sha,
        message: "Pulled and applied successfully".to_string(),
    })
}

#[tauri::command]
pub fn sync_list_backups(app: AppHandle) -> std::result::Result<Vec<SyncBackupRecord>, String> {
    let (_, _, backups_root) = app_paths(&app)?;
    list_sync_backups(&backups_root).map_err(|e| e.to_string())
}

#[tauri::command]
pub async fn sync_restore_backup(
    app: AppHandle,
    rt: State<'_, SyncRuntime>,
    zip_path: String,
    saf_mode: bool,
) -> std::result::Result<SyncRestoreResult, String> {
    let (_, staging_root, backups_root) = app_paths(&app)?;
    let desk_cache = rt.desktop_cache.clone();
    tokio::task::spawn_blocking(move || {
        if saf_mode {
            let (rec, staged_dir, files_written) =
                prepare_restore_backup_for_saf(&backups_root, &staging_root, &zip_path)
                    .map_err(|e| e.to_string())?;
            if let (Some(src), Some(rel)) = (rec.source_root.clone(), rec.rel_path.clone())
                && src.starts_with("content://")
            {
                let item_lower = rec.item_id.to_ascii_lowercase();
                let is_single_file = files_written == 1
                    && (item_lower.starts_with("ra:") || item_lower.starts_with("ps2:card/"));
                let staged_file = if is_single_file {
                    find_single_file_in_dir(&staged_dir).map(|p| p.to_string_lossy().to_string())
                } else {
                    None
                };
                return Ok(SyncRestoreResult {
                    ok: true,
                    files_written,
                    target_path: None,
                    staged_dir: Some(staged_dir.to_string_lossy().to_string()),
                    staged_file,
                    is_single_file,
                    source_root: Some(src),
                    rel_path: Some(rel),
                    message: "Prepared backup for Android SAF restore".to_string(),
                });
            }
            let _ = std::fs::remove_dir_all(&staged_dir);
        }

        let (files_written, target_dir) =
            restore_sync_backup_desktop(&backups_root, &staging_root, &zip_path)
                .map_err(|e| e.to_string())?;
        if let Ok(mut guard) = desk_cache.write() {
            *guard = None;
        }
        Ok(SyncRestoreResult {
            ok: true,
            files_written,
            target_path: Some(target_dir.to_string_lossy().to_string()),
            staged_dir: None,
            staged_file: None,
            is_single_file: false,
            source_root: None,
            rel_path: None,
            message: "Backup restored".to_string(),
        })
    })
    .await
    .map_err(|e| e.to_string())?
}

#[tauri::command]
pub fn sync_delete_backup(app: AppHandle, zip_path: String) -> std::result::Result<(), String> {
    let (_, _, backups_root) = app_paths(&app)?;
    delete_sync_backup(&backups_root, &zip_path).map_err(|e| e.to_string())
}

#[derive(Debug, Serialize)]
pub struct SyncPruneResult {
    pub removed: usize,
    pub freed_bytes: u64,
}

#[derive(Debug, Serialize)]
pub struct SyncModActionResult {
    pub ok: bool,
    pub use_saf: bool,
    pub source_root: Option<String>,
    pub old_rel_path: Option<String>,
    pub new_rel_path: Option<String>,
    pub disabled: bool,
    pub game_name: String,
    pub backup_path: Option<String>,
    pub message: String,
}

fn auto_prune_backups(db_path: &Path, backups_root: &Path) {
    if let Ok(store) = StateStore::open(db_path)
        && let Ok((max_saves, max_mods)) = load_backup_retention(&store)
    {
        let _ = prune_sync_backups(backups_root, max_saves, max_mods);
    }
}

#[tauri::command]
pub fn sync_set_backup_retention(
    app: AppHandle,
    max_saves: usize,
    max_mods: usize,
) -> std::result::Result<SyncPruneResult, String> {
    let (db_path, _, backups_root) = app_paths(&app)?;
    let store = StateStore::open(&db_path).map_err(|e| e.to_string())?;
    store
        .set_setting(SETTING_BACKUP_MAX_SAVES, &max_saves.to_string())
        .map_err(|e| e.to_string())?;
    store
        .set_setting(SETTING_BACKUP_MAX_MODS, &max_mods.to_string())
        .map_err(|e| e.to_string())?;
    let (removed, freed_bytes) =
        prune_sync_backups(&backups_root, max_saves, max_mods).map_err(|e| e.to_string())?;
    Ok(SyncPruneResult {
        removed,
        freed_bytes,
    })
}

#[tauri::command]
pub fn sync_prune_backups(app: AppHandle) -> std::result::Result<SyncPruneResult, String> {
    let (db_path, _, backups_root) = app_paths(&app)?;
    let store = StateStore::open(&db_path).map_err(|e| e.to_string())?;
    let (max_saves, max_mods) = load_backup_retention(&store).map_err(|e| e.to_string())?;
    let (removed, freed_bytes) =
        prune_sync_backups(&backups_root, max_saves, max_mods).map_err(|e| e.to_string())?;
    Ok(SyncPruneResult {
        removed,
        freed_bytes,
    })
}

#[tauri::command]
pub fn sync_toggle_batch_ignore(
    app: AppHandle,
    item_key: String,
    ignored: bool,
) -> std::result::Result<Vec<String>, String> {
    let (db_path, _, _) = app_paths(&app)?;
    let store = StateStore::open(&db_path).map_err(|e| e.to_string())?;
    let norm = item_key.trim().to_ascii_uppercase();
    if norm.is_empty() {
        return Err("Item key cannot be empty".to_string());
    }
    let mut list = load_batch_ignored_ids(&store).map_err(|e| e.to_string())?;
    list.retain(|x| !x.eq_ignore_ascii_case(&norm));
    if ignored {
        list.push(norm);
    }
    save_batch_ignored_ids(&store, &list).map_err(|e| e.to_string())?;
    Ok(list)
}

#[tauri::command]
pub fn sync_remove_saf_item(
    rt: State<'_, SyncRuntime>,
    kind: SyncKind,
    item_id: String,
) {
    if let Ok(mut guard) = rt.saf_snapshot.write() {
        match kind {
            SyncKind::Save => guard.saves.retain(|i| !i.id.eq_ignore_ascii_case(&item_id)),
            SyncKind::Mod => guard.mods.retain(|i| !i.id.eq_ignore_ascii_case(&item_id)),
        }
    }
}

#[tauri::command]
pub async fn sync_export_save_zip(
    app: AppHandle,
    rt: State<'_, SyncRuntime>,
    item_id: String,
    dest_zip_path: String,
    prepared_local_dir: Option<String>,
) -> std::result::Result<String, String> {
    let (db_path, _, _) = app_paths(&app)?;
    let desk_cache = rt.desktop_cache.clone();
    let saf_snap = rt.saf_snapshot.clone();
    let id_lookup = item_id.clone();

    let src_dir = if let Some(prepared) = prepared_local_dir.filter(|s| !s.trim().is_empty()) {
        PathBuf::from(prepared)
    } else {
        let local_item = tokio::task::spawn_blocking(move || {
            let store = StateStore::open(&db_path).map_err(|e| e.to_string())?;
            let (saves, _, _, _) =
                get_combined_inventory(&store, &desk_cache, &saf_snap, false)
                    .map_err(|e| e.to_string())?;
            saves
                .into_iter()
                .find(|i| i.id.eq_ignore_ascii_case(&id_lookup))
                .ok_or_else(|| format!("Save not found: {id_lookup}"))
        })
        .await
        .map_err(|e| e.to_string())??;

        let local = local_item
            .local_path
            .as_deref()
            .filter(|s| !s.is_empty())
            .ok_or_else(|| "Android SAF save must be exported to cache first".to_string())?;
        PathBuf::from(local)
    };

    let out_zip = PathBuf::from(dest_zip_path.trim());
    let out_for_pack = out_zip.clone();
    let id_lower = item_id.to_ascii_lowercase();
    let is_single_save =
        src_dir.is_file() || id_lower.starts_with("ra:") || id_lower.starts_with("ps2:card/");
    tokio::task::spawn_blocking(move || {
        if is_single_save
            && let Some(fp) = find_single_file_in_dir(&src_dir)
        {
            return pack_single_file_to_zip(&fp, &out_for_pack).map_err(|e| e.to_string());
        }
        pack_directory_to_zip(&src_dir, &out_for_pack, SyncKind::Save).map_err(|e| e.to_string())
    })
    .await
    .map_err(|e| e.to_string())??;

    Ok(out_zip.to_string_lossy().to_string())
}

#[tauri::command]
pub async fn sync_import_save_zip(
    app: AppHandle,
    rt: State<'_, SyncRuntime>,
    title_id: String,
    zip_path: String,
    saf_mode: bool,
) -> std::result::Result<SyncTransferResult, String> {
    let tid = title_id.trim().to_ascii_uppercase();
    if !is_valid_switch_title_id(&tid) {
        return Err(format!("Invalid Switch TitleID: {title_id}"));
    }
    let zip_file = PathBuf::from(zip_path.trim());
    if !zip_file.is_file() {
        return Err(format!("ZIP archive not found: {}", zip_file.display()));
    }

    let (db_path, staging_root, backups_root) = app_paths(&app)?;
    let desk_cache = rt.desktop_cache.clone();
    let saf_snap = rt.saf_snapshot.clone();
    let db_for_scan = db_path.clone();

    let (existing_saves, configured_roots, save_fs_roots, preferred_profile, title_map) =
        tokio::task::spawn_blocking(move || {
            let store = StateStore::open(&db_for_scan).map_err(|e| e.to_string())?;
            let (saves, _, roots, _) =
                get_combined_inventory(&store, &desk_cache, &saf_snap, false)
                    .map_err(|e| e.to_string())?;
            let (_, save_fs, _) = collect_configured_roots(&store);
            let pref = load_preferred_profile(&store).map_err(|e| e.to_string())?;
            let titles = build_catalog_title_map(&store);
            Ok::<_, String>((saves, roots, save_fs, pref, titles))
        })
        .await
        .map_err(|e| e.to_string())??;

    let existing_match = existing_saves
        .iter()
        .find(|i| i.id.eq_ignore_ascii_case(&tid))
        .cloned();
    let game_name = resolve_game_name(&tid, &title_map, None);

    let snap_has_tree = rt
        .saf_snapshot
        .read()
        .ok()
        .and_then(|g| g.default_tree_uri.clone())
        .is_some_and(|u| u.starts_with("content://"));
    let use_saf = saf_mode
        && existing_match
            .as_ref()
            .map(|m| m.source_root.starts_with("content://"))
            .unwrap_or_else(|| {
                snap_has_tree || configured_roots.iter().any(|r| r.starts_with("content://"))
            });

    if use_saf {
        let snap_clone = rt
            .saf_snapshot
            .read()
            .map(|g| g.clone())
            .unwrap_or_default();
        let (tree_uri, rel_subpath) = resolve_saf_target_location(
            SyncKind::Save,
            &tid,
            &snap_clone,
            &configured_roots,
            preferred_profile.as_deref(),
        )
        .map_err(|e| e.to_string())?;
        let staged_dir = staging_root.join(format!(
            "sync_import_saf_{}_{}",
            safe_backup_slug(&tid),
            Utc::now().timestamp_millis()
        ));
        let staged_clone = staged_dir.clone();
        let files_written = tokio::task::spawn_blocking(move || {
            unpack_zip_safely(&zip_file, &staged_clone).map_err(|e| e.to_string())
        })
        .await
        .map_err(|e| e.to_string())??;

        return Ok(SyncTransferResult {
            ok: true,
            conflict: None,
            backup_path: None,
            target_path: None,
            staged_dir: Some(staged_dir.to_string_lossy().to_string()),
            staged_file: None,
            is_single_file: false,
            target_source_root: Some(tree_uri),
            rel_target_subpath: Some(rel_subpath),
            files_written,
            sha256: String::new(),
            message: "Ready to import save into Android SAF".to_string(),
        });
    }

    let db_for_prune = db_path.clone();
    let backups_for_prune = backups_root.clone();
    let (files_written, backup_opt, target_dir, updated_item) =
        tokio::task::spawn_blocking(move || {
            let target = resolve_desktop_target_dir(
                SyncKind::Save,
                &tid,
                &existing_saves,
                &save_fs_roots,
                preferred_profile.as_deref(),
            )
            .map_err(|e| e.to_string())?;
            let (written, bkp) = apply_zip_to_directory(
                &zip_file,
                &target,
                &staging_root,
                &backups_root,
                SyncKind::Save,
                &tid,
                &game_name,
            )
            .map_err(|e| e.to_string())?;
            auto_prune_backups(&db_for_prune, &backups_for_prune);
            let source_root_str = save_fs_roots
                .first()
                .map(|p| p.to_string_lossy().to_string())
                .unwrap_or_default();
            let rel = save_fs_roots
                .first()
                .and_then(|root| target.strip_prefix(root).ok())
                .map(|r| r.to_string_lossy().replace('\\', "/"))
                .unwrap_or_default();
            let item = build_sync_item_from_dir(
                SyncKind::Save,
                &tid,
                &target,
                source_root_str,
                rel,
                Some(target.to_string_lossy().to_string()),
                preferred_profile,
                &title_map,
            )
            .map_err(|e| e.to_string())?;
            Ok::<_, String>((written, bkp, target, item))
        })
        .await
        .map_err(|e| e.to_string())??;

    if let Some(item) = updated_item {
        upsert_desktop_cached_item(&rt.desktop_cache, item);
    }

    Ok(SyncTransferResult {
        ok: true,
        conflict: None,
        backup_path: backup_opt.map(|p| p.to_string_lossy().to_string()),
        target_path: Some(target_dir.to_string_lossy().to_string()),
        staged_dir: None,
        staged_file: None,
        is_single_file: false,
        target_source_root: None,
        rel_target_subpath: None,
        files_written,
        sha256: String::new(),
        message: "Save imported successfully".to_string(),
    })
}

#[tauri::command]
pub async fn sync_toggle_mod_disabled(
    app: AppHandle,
    rt: State<'_, SyncRuntime>,
    item_id: String,
) -> std::result::Result<SyncModActionResult, String> {
    if is_extra_emulator_item_id(&item_id) {
        return Err("Disabling mods is supported for Switch / Switch 2 mods only".to_string());
    }
    let (db_path, _, _) = app_paths(&app)?;
    let desk_cache = rt.desktop_cache.clone();
    let saf_snap = rt.saf_snapshot.clone();
    let id_lookup = item_id.clone();

    let (item, default_layout) = tokio::task::spawn_blocking(move || {
        let store = StateStore::open(&db_path).map_err(|e| e.to_string())?;
        let (_, mods, _, _) = get_combined_inventory(&store, &desk_cache, &saf_snap, false)
            .map_err(|e| e.to_string())?;
        let found = mods
            .into_iter()
            .find(|i| i.id.eq_ignore_ascii_case(&id_lookup))
            .ok_or_else(|| format!("Local mod not found: {id_lookup}"))?;
        let layout = saf_snap.read().ok().and_then(|g| g.default_layout.clone());
        Ok::<_, String>((found, layout))
    })
    .await
    .map_err(|e| e.to_string())??;

    let mod_folder = item
        .mod_name
        .clone()
        .filter(|s| !s.is_empty())
        .or_else(|| item.id.split_once('/').map(|(_, m)| m.to_string()))
        .ok_or_else(|| format!("Cannot resolve mod folder name for {}", item.id))?;

    if item.source_root.starts_with("content://") {
        let new_rel = if item.disabled {
            match default_layout.as_deref() {
                Some("ryujinx_family") => format!("mods/contents/{}/{mod_folder}", item.title_id),
                Some("atmosphere_sd") => format!("atmosphere/contents/{}", item.title_id),
                Some("direct_mod_root") => format!("{}/{mod_folder}", item.title_id),
                _ => format!("load/{}/{mod_folder}", item.title_id),
            }
        } else {
            format!("{DISABLED_MODS_DIR_NAME}/{}/{mod_folder}", item.title_id)
        };
        return Ok(SyncModActionResult {
            ok: true,
            use_saf: true,
            source_root: Some(item.source_root),
            old_rel_path: Some(item.rel_path),
            new_rel_path: Some(new_rel),
            disabled: !item.disabled,
            game_name: item.game_name,
            backup_path: None,
            message: "Ready to move mod in Android SAF".to_string(),
        });
    }

    let local_path = item
        .local_path
        .as_deref()
        .filter(|s| !s.is_empty())
        .ok_or_else(|| "Mod has no local filesystem path".to_string())?;
    let current_dir = PathBuf::from(local_path);
    let source_root = PathBuf::from(&item.source_root);
    let tid = item.title_id.clone();
    let was_disabled = item.disabled;
    let game_name = item.game_name.clone();
    let desk_for_update = rt.desktop_cache.clone();

    let source_root_for_rel = source_root.clone();
    let new_dir = tokio::task::spawn_blocking(move || {
        toggle_mod_disabled_desktop(&current_dir, &source_root, &tid, &mod_folder, was_disabled)
            .map_err(|e| e.to_string())
    })
    .await
    .map_err(|e| e.to_string())??;

    if let Ok(mut guard) = desk_for_update.write()
        && let Some(cached) = guard.as_mut()
        && let Some(slot) = cached
            .mods
            .iter_mut()
            .find(|m| m.id.eq_ignore_ascii_case(&item_id))
    {
        slot.disabled = !was_disabled;
        if let Ok(rel) = new_dir.strip_prefix(&source_root_for_rel) {
            slot.rel_path = rel.to_string_lossy().replace('\\', "/");
        }
        slot.local_path = Some(new_dir.to_string_lossy().to_string());
    }

    Ok(SyncModActionResult {
        ok: true,
        use_saf: false,
        source_root: None,
        old_rel_path: None,
        new_rel_path: None,
        disabled: !was_disabled,
        game_name,
        backup_path: None,
        message: if was_disabled {
            "Mod enabled".to_string()
        } else {
            "Mod disabled".to_string()
        },
    })
}

#[tauri::command]
pub async fn sync_delete_mod(
    app: AppHandle,
    rt: State<'_, SyncRuntime>,
    item_id: String,
) -> std::result::Result<SyncModActionResult, String> {
    let (db_path, _, backups_root) = app_paths(&app)?;
    let desk_cache = rt.desktop_cache.clone();
    let saf_snap = rt.saf_snapshot.clone();
    let id_lookup = item_id.clone();
    let db_for_scan = db_path.clone();

    let item = tokio::task::spawn_blocking(move || {
        let store = StateStore::open(&db_for_scan).map_err(|e| e.to_string())?;
        let (_, mods, _, _) = get_combined_inventory(&store, &desk_cache, &saf_snap, false)
            .map_err(|e| e.to_string())?;
        mods.into_iter()
            .find(|i| i.id.eq_ignore_ascii_case(&id_lookup))
            .ok_or_else(|| format!("Local mod not found: {id_lookup}"))
    })
    .await
    .map_err(|e| e.to_string())??;

    if item.source_root.starts_with("content://") {
        return Ok(SyncModActionResult {
            ok: true,
            use_saf: true,
            source_root: Some(item.source_root),
            old_rel_path: Some(item.rel_path),
            new_rel_path: None,
            disabled: item.disabled,
            game_name: item.game_name,
            backup_path: None,
            message: "Ready to delete mod from Android SAF".to_string(),
        });
    }

    let local_path = item
        .local_path
        .as_deref()
        .filter(|s| !s.is_empty())
        .ok_or_else(|| "Mod has no local filesystem path".to_string())?;
    let target_dir = PathBuf::from(local_path);
    let game_name = item.game_name.clone();
    let id_for_bkp = item.id.clone();
    let game_for_bkp = game_name.clone();
    let db_for_prune = db_path.clone();
    let backups_for_prune = backups_root.clone();

    let bkp_opt = tokio::task::spawn_blocking(move || {
        let bkp = delete_mod_desktop(&target_dir, &backups_root, &id_for_bkp, &game_for_bkp)
            .map_err(|e| e.to_string())?;
        auto_prune_backups(&db_for_prune, &backups_for_prune);
        Ok::<_, String>(bkp)
    })
    .await
    .map_err(|e| e.to_string())??;

    if let Ok(mut guard) = rt.desktop_cache.write()
        && let Some(cached) = guard.as_mut()
    {
        cached.mods.retain(|m| !m.id.eq_ignore_ascii_case(&item_id));
    }

    Ok(SyncModActionResult {
        ok: true,
        use_saf: false,
        source_root: None,
        old_rel_path: None,
        new_rel_path: None,
        disabled: false,
        game_name,
        backup_path: bkp_opt.map(|p| p.to_string_lossy().to_string()),
        message: "Mod deleted (backup saved)".to_string(),
    })
}

#[derive(Debug, Clone, Serialize)]
pub struct SavedBundleInfo {
    pub zip_path: String,
    pub file_name: String,
    pub size_bytes: u64,
    pub manifest: EmulatorBackupBundleManifest,
}

#[tauri::command]
pub fn sync_detect_extra_emulators() -> Vec<EmulatorSyncRoot> {
    #[allow(unused_mut)]
    let mut found = detect_extra_emulator_roots();
    #[cfg(target_os = "android")]
    {
        let android_candidates = [
            (SyncPlatform::Retroarch, "RetroArch", "/storage/emulated/0/RetroArch"),
            (SyncPlatform::Ppsspp, "PPSSPP", "/storage/emulated/0/PSP"),
            (SyncPlatform::Ps2, "ARMSX2", "/storage/emulated/0/ARMSX2"),
            (SyncPlatform::Ps2, "NetherSX2", "/storage/emulated/0/NetherSX2"),
            (SyncPlatform::Ps2, "PCSX2", "/storage/emulated/0/PCSX2"),
            (
                SyncPlatform::Ps2,
                "AetherSX2 / NetherSX2",
                "/storage/emulated/0/Android/media/xyz.aethersx2.android",
            ),
        ];
        for (platform, label, path) in android_candidates {
            if Path::new(path).is_dir() && !found.iter().any(|x| x.path == path) {
                found.push(EmulatorSyncRoot {
                    platform,
                    label: label.to_string(),
                    path: path.to_string(),
                });
            }
        }
    }
    found
}

fn decode_percent_uri_component(input: &str) -> String {
    let bytes = input.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%'
            && i + 2 < bytes.len()
            && let (Some(hi), Some(lo)) = (
                (bytes[i + 1] as char).to_digit(16),
                (bytes[i + 2] as char).to_digit(16),
            )
        {
            out.push(((hi << 4) | lo) as u8);
            i += 3;
            continue;
        }
        out.push(bytes[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).to_string()
}

fn normalize_emulator_root_path(raw: &str) -> String {
    let trimmed = raw.trim();
    const PREFIX: &str = "content://com.android.externalstorage.documents/tree/";
    let Some(rest) = trimmed.strip_prefix(PREFIX) else {
        return trimmed.to_string();
    };
    let tree_segment = rest.split("/document/").next().unwrap_or(rest);
    let decoded = decode_percent_uri_component(tree_segment);
    if let Some((vol, rel)) = decoded.split_once(':') {
        let rel_clean = rel.trim_start_matches('/');
        if vol.eq_ignore_ascii_case("primary") {
            return if rel_clean.is_empty() {
                "/storage/emulated/0".to_string()
            } else {
                format!("/storage/emulated/0/{rel_clean}")
            };
        }
        if !vol.is_empty() && !vol.contains('/') && !vol.contains("..") {
            return if rel_clean.is_empty() {
                format!("/storage/{vol}")
            } else {
                format!("/storage/{vol}/{rel_clean}")
            };
        }
    }
    trimmed.to_string()
}

#[tauri::command]
pub fn sync_set_emulator_roots(
    app: AppHandle,
    rt: State<'_, SyncRuntime>,
    roots: Vec<EmulatorSyncRoot>,
) -> std::result::Result<(), String> {
    let (db_path, _, _) = app_paths(&app)?;
    let store = StateStore::open(&db_path).map_err(|e| e.to_string())?;
    let cleaned: Vec<EmulatorSyncRoot> = roots
        .into_iter()
        .filter(|r| !r.path.trim().is_empty() && r.platform != SyncPlatform::Switch)
        .map(|mut r| {
            r.path = normalize_emulator_root_path(&r.path);
            r.label = r.label.trim().to_string();
            r
        })
        .collect();
    save_emulator_roots(&store, &cleaned).map_err(|e| e.to_string())?;
    rt.invalidate_desktop_cache();
    Ok(())
}

#[tauri::command]
pub async fn sync_scan_bundle_sections(
    platform: SyncPlatform,
    root_path: String,
) -> std::result::Result<Vec<BundleSectionSummary>, String> {
    tokio::task::spawn_blocking(move || {
        scan_available_bundle_sections(platform, Path::new(root_path.trim()))
            .map_err(|e| e.to_string())
    })
    .await
    .map_err(|e| e.to_string())?
}

#[tauri::command]
pub async fn sync_create_backup_bundle(
    app: AppHandle,
    platform: SyncPlatform,
    root_path: String,
    dest_zip: Option<String>,
    sections: Vec<String>,
) -> std::result::Result<SavedBundleInfo, String> {
    let (db_path, _, backups_root) = app_paths(&app)?;
    tokio::task::spawn_blocking(move || {
        let store = StateStore::open(&db_path).map_err(|e| e.to_string())?;
        let identity = load_or_create_identity(&store).map_err(|e| e.to_string())?;
        let ts = Utc::now().format("%Y%m%dT%H%M%SZ");
        let slug = safe_backup_slug(&identity.name);
        let default_dir = backups_root.join("portable_bundles").join(platform.as_str());
        let target_zip = match dest_zip.filter(|s| !s.trim().is_empty()) {
            Some(p) => PathBuf::from(p.trim()),
            None => default_dir.join(format!("{ts}_{slug}.zip")),
        };
        let manifest = create_emulator_backup_bundle(
            platform,
            Path::new(root_path.trim()),
            &target_zip,
            &sections,
            &identity.name,
        )
        .map_err(|e| e.to_string())?;
        let size_bytes = std::fs::metadata(&target_zip).map(|m| m.len()).unwrap_or(0);
        let file_name = target_zip
            .file_name()
            .and_then(|s| s.to_str())
            .unwrap_or("backup.zip")
            .to_string();
        Ok(SavedBundleInfo {
            zip_path: target_zip.to_string_lossy().to_string(),
            file_name,
            size_bytes,
            manifest,
        })
    })
    .await
    .map_err(|e| e.to_string())?
}

#[tauri::command]
pub async fn sync_list_saved_bundles(
    app: AppHandle,
    platform: Option<SyncPlatform>,
) -> std::result::Result<Vec<SavedBundleInfo>, String> {
    let (_, _, backups_root) = app_paths(&app)?;
    tokio::task::spawn_blocking(move || {
        let base = backups_root.join("portable_bundles");
        if !base.is_dir() {
            return Ok(Vec::new());
        }
        let dirs: Vec<PathBuf> = match platform {
            Some(p) => vec![base.join(p.as_str())],
            None => vec![
                base.join("retroarch"),
                base.join("ppsspp"),
                base.join("ps2"),
            ],
        };
        let mut out = Vec::new();
        for dir in dirs {
            let Ok(entries) = std::fs::read_dir(&dir) else {
                continue;
            };
            for entry in entries.flatten() {
                let path = entry.path();
                if path.extension().and_then(|s| s.to_str()) != Some("zip") {
                    continue;
                }
                if let Ok(manifest) = inspect_emulator_backup_bundle(&path) {
                    let size_bytes = std::fs::metadata(&path).map(|m| m.len()).unwrap_or(0);
                    let file_name = entry.file_name().to_string_lossy().to_string();
                    out.push(SavedBundleInfo {
                        zip_path: path.to_string_lossy().to_string(),
                        file_name,
                        size_bytes,
                        manifest,
                    });
                }
            }
        }
        out.sort_by(|a, b| b.manifest.created_at.cmp(&a.manifest.created_at));
        Ok(out)
    })
    .await
    .map_err(|e| e.to_string())?
}

#[tauri::command]
pub fn sync_delete_saved_bundle(
    app: AppHandle,
    zip_path: String,
) -> std::result::Result<(), String> {
    let (_, _, backups_root) = app_paths(&app)?;
    let allowed_root = backups_root.join("portable_bundles");
    let target = PathBuf::from(zip_path.trim());
    let canon_root = std::fs::canonicalize(&allowed_root).map_err(|e| e.to_string())?;
    let canon_target = std::fs::canonicalize(&target).map_err(|e| e.to_string())?;
    if !canon_target.starts_with(&canon_root) {
        return Err("Refusing to delete file outside portable_bundles directory".to_string());
    }
    std::fs::remove_file(&canon_target).map_err(|e| e.to_string())
}

#[tauri::command]
pub async fn sync_inspect_backup_bundle(
    zip_path: String,
) -> std::result::Result<EmulatorBackupBundleManifest, String> {
    tokio::task::spawn_blocking(move || {
        inspect_emulator_backup_bundle(Path::new(zip_path.trim())).map_err(|e| e.to_string())
    })
    .await
    .map_err(|e| e.to_string())?
}

#[tauri::command]
pub async fn sync_restore_backup_bundle(
    app: AppHandle,
    rt: State<'_, SyncRuntime>,
    zip_path: String,
    target_root: String,
    selected_sections: Vec<String>,
    expected_platform: Option<SyncPlatform>,
) -> std::result::Result<BundleRestoreResult, String> {
    let (_, _, backups_root) = app_paths(&app)?;
    let res = tokio::task::spawn_blocking(move || {
        if let Some(expected) = expected_platform {
            let manifest =
                inspect_emulator_backup_bundle(Path::new(zip_path.trim())).map_err(|e| e.to_string())?;
            if manifest.platform != expected {
                return Err(format!(
                    "Bundle platform mismatch: archive is for {} but active emulator tab is {}",
                    manifest.platform.as_str(),
                    expected.as_str()
                ));
            }
        }
        restore_emulator_backup_bundle(
            Path::new(zip_path.trim()),
            Path::new(target_root.trim()),
            &selected_sections,
            &backups_root,
        )
        .map_err(|e| e.to_string())
    })
    .await
    .map_err(|e| e.to_string())??;
    rt.invalidate_desktop_cache();
    Ok(res)
}

#[tauri::command]
pub async fn sync_push_bundle_to_peer(
    app: AppHandle,
    rt: State<'_, SyncRuntime>,
    device_id: String,
    zip_path: String,
) -> std::result::Result<SyncTransferResult, String> {
    let (db_path, _, _) = app_paths(&app)?;
    let store = StateStore::open(&db_path).map_err(|e| e.to_string())?;
    let peer = find_paired_peer_with_live_host(&store, &rt, &device_id)?;
    let zip_file = PathBuf::from(zip_path.trim());
    if !zip_file.is_file() {
        return Err(format!("Bundle archive not found: {}", zip_file.display()));
    }
    let zip_for_meta = zip_file.clone();
    let (manifest, sha256) = tokio::task::spawn_blocking(move || {
        let m = inspect_emulator_backup_bundle(&zip_for_meta).map_err(|e| e.to_string())?;
        let sha = compute_file_sha256(&zip_for_meta).map_err(|e| e.to_string())?;
        Ok::<_, String>((m, sha))
    })
    .await
    .map_err(|e| e.to_string())??;

    let bundle_id = format!("bundle:{}", manifest.platform.as_str());
    let game_name = format!("{} Portable Config Bundle", manifest.platform.as_str());
    let now = Utc::now();
    let now_iso = now.to_rfc3339();
    let now_ms = now.timestamp_millis();
    let app_for_up = app.clone();
    let id_for_up = bundle_id.clone();
    let name_for_up = game_name.clone();
    push_zip_to_peer_with_progress(
        &peer,
        SyncKind::Save,
        &bundle_id,
        &game_name,
        &now_iso,
        now_ms,
        &zip_file,
        &sha256,
        true,
        move |sent, total| {
            emit_transfer_progress(
                &app_for_up,
                SyncKind::Save,
                &id_for_up,
                &name_for_up,
                "push",
                "uploading",
                sent,
                total,
                0,
                0,
            );
        },
    )
    .await
    .map_err(|e| e.to_string())
}
