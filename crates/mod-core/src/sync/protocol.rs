use serde::{Deserialize, Serialize};

use crate::error::Result;
use crate::state::StateStore;

use super::names::{generate_device_id, generate_japanese_name};

pub const SYNC_DEFAULT_PORT: u16 = 39445;
pub const SYNC_DISCOVERY_PORT: u16 = 39445;

pub const SETTING_DEVICE_ID: &str = "sync_device_id";
pub const SETTING_DEVICE_NAME: &str = "sync_device_name";
pub const SETTING_PAIRED_PEERS: &str = "sync_paired_peers_json";
pub const SETTING_CUSTOM_SAVE_DIR: &str = "sync_custom_save_dir";
pub const SETTING_CUSTOM_MOD_DIR: &str = "sync_custom_mod_dir";
pub const SETTING_PREFERRED_PROFILE: &str = "sync_preferred_profile";
pub const SETTING_SYNC_PORT: &str = "sync_port";
pub const SETTING_SAVE_HASH_CACHE: &str = "sync_save_hash_cache_json";
pub const SETTING_BACKUP_MAX_SAVES: &str = "sync_backup_max_saves";
pub const SETTING_BACKUP_MAX_MODS: &str = "sync_backup_max_mods";
pub const SETTING_BATCH_IGNORED_IDS: &str = "sync_batch_ignored_ids_json";
pub const SETTING_EMU_ROOTS: &str = "sync_emulator_roots_json";

pub const DEFAULT_BACKUP_MAX_SAVES: usize = 5;
pub const DEFAULT_BACKUP_MAX_MODS: usize = 2;

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SyncPlatform {
    #[default]
    Switch,
    Retroarch,
    Ppsspp,
    Ps2,
}

impl SyncPlatform {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Switch => "switch",
            Self::Retroarch => "retroarch",
            Self::Ppsspp => "ppsspp",
            Self::Ps2 => "ps2",
        }
    }
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SyncItemStorage {
    #[default]
    Directory,
    SingleFile,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct EmulatorSyncRoot {
    pub platform: SyncPlatform,
    pub label: String,
    pub path: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SyncKind {
    Save,
    Mod,
}

impl SyncKind {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Save => "save",
            Self::Mod => "mod",
        }
    }

    pub fn parse(raw: &str) -> Option<Self> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "save" | "saves" => Some(Self::Save),
            "mod" | "mods" => Some(Self::Mod),
            _ => None,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SyncItem {
    /// Unique identifier: TitleID for saves, or "<TITLE_ID>/<mod_folder>" for mods.
    pub id: String,
    pub title_id: String,
    pub game_name: String,
    #[serde(default)]
    pub mod_name: Option<String>,
    pub kind: SyncKind,
    /// RFC3339 UTC timestamp of the newest file inside this save or mod.
    pub last_modified: String,
    /// Unix timestamp in milliseconds for chronological comparison.
    pub last_modified_ms: i64,
    pub size_bytes: u64,
    pub file_count: usize,
    /// Content SHA-256 for saves, or deterministic manifest SHA-256 for mods.
    pub sha256: String,
    /// Source root (filesystem path or Android content:// tree URI).
    #[serde(default)]
    pub source_root: String,
    /// Relative path inside source_root (used by Android SAF and backup restore).
    #[serde(default)]
    pub rel_path: String,
    /// Absolute local path on desktop (None for Android SAF items).
    #[serde(default)]
    pub local_path: Option<String>,
    /// Switch user profile directory name (32 hex chars) when known.
    #[serde(default)]
    pub profile_id: Option<String>,
    /// Whether this mod is currently parked in the disabled-mods folder.
    #[serde(default)]
    pub disabled: bool,
    /// Target emulator platform (`switch` by default for backward compatibility).
    #[serde(default)]
    pub platform: SyncPlatform,
    /// Whether this item represents a directory tree or a single file (e.g. `.srm`, `.ps2`).
    #[serde(default)]
    pub storage: SyncItemStorage,
    /// True for shared memory cards that hold saves for multiple games (e.g. `Mcd001.ps2`).
    #[serde(default)]
    pub is_shared_memcard: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SwitchProfileInfo {
    pub profile_id: String,
    pub save_count: usize,
    pub source_root: String,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct SyncInventory {
    pub device_id: String,
    pub device_name: String,
    pub os: String,
    pub saves: Vec<SyncItem>,
    pub mods: Vec<SyncItem>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SyncCompareStatus {
    InSync,
    LocalNewer,
    RemoteNewer,
    Differs,
    OnlyLocal,
    OnlyRemote,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SyncItemComparison {
    pub id: String,
    pub title_id: String,
    pub game_name: String,
    pub mod_name: Option<String>,
    pub kind: SyncKind,
    #[serde(default)]
    pub platform: SyncPlatform,
    #[serde(default)]
    pub storage: SyncItemStorage,
    #[serde(default)]
    pub is_shared_memcard: bool,
    pub status: SyncCompareStatus,
    pub local: Option<SyncItem>,
    pub remote: Option<SyncItem>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DeviceIdentity {
    pub device_id: String,
    pub name: String,
    pub os: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DiscoveredPeer {
    pub device_id: String,
    pub name: String,
    pub os: String,
    pub host: String,
    pub port: u16,
    pub last_seen_ms: i64,
    pub paired: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PairedPeer {
    pub device_id: String,
    pub name: String,
    pub os: String,
    pub host: String,
    pub port: u16,
    pub token: String,
    pub paired_at: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PairRequest {
    pub pin: String,
    pub device_id: String,
    pub name: String,
    pub os: String,
    pub port: u16,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PairResponse {
    pub device_id: String,
    pub name: String,
    pub os: String,
    pub token: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ServerInfoResponse {
    pub device_id: String,
    pub name: String,
    pub os: String,
    pub app_version: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SyncConflictInfo {
    pub kind: SyncKind,
    pub id: String,
    pub local_last_modified: String,
    pub local_last_modified_ms: i64,
    pub incoming_last_modified: String,
    pub incoming_last_modified_ms: i64,
    pub message: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SyncTransferResult {
    pub ok: bool,
    pub conflict: Option<SyncConflictInfo>,
    pub backup_path: Option<String>,
    pub target_path: Option<String>,
    pub staged_dir: Option<String>,
    #[serde(default)]
    pub staged_file: Option<String>,
    #[serde(default)]
    pub is_single_file: bool,
    pub target_source_root: Option<String>,
    pub rel_target_subpath: Option<String>,
    pub files_written: usize,
    pub sha256: String,
    pub message: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SyncBackupRecord {
    pub id: String,
    pub kind: SyncKind,
    pub item_id: String,
    pub game_name: String,
    pub created_at: String,
    pub size_bytes: u64,
    pub zip_path: String,
    #[serde(default)]
    pub target_dir: Option<String>,
    #[serde(default)]
    pub source_root: Option<String>,
    #[serde(default)]
    pub rel_path: Option<String>,
}

pub fn load_or_create_identity(store: &StateStore) -> Result<DeviceIdentity> {
    let device_id = match store.get_setting(SETTING_DEVICE_ID)? {
        Some(v) if !v.trim().is_empty() => v.trim().to_string(),
        _ => {
            let fresh = generate_device_id();
            store.set_setting(SETTING_DEVICE_ID, &fresh)?;
            fresh
        }
    };
    let name = match store.get_setting(SETTING_DEVICE_NAME)? {
        Some(v) if !v.trim().is_empty() => v.trim().to_string(),
        _ => {
            let fresh = generate_japanese_name();
            store.set_setting(SETTING_DEVICE_NAME, &fresh)?;
            fresh
        }
    };
    Ok(DeviceIdentity {
        device_id,
        name,
        os: std::env::consts::OS.to_string(),
    })
}

pub fn load_paired_peers(store: &StateStore) -> Result<Vec<PairedPeer>> {
    let Some(raw) = store.get_setting(SETTING_PAIRED_PEERS)? else {
        return Ok(Vec::new());
    };
    if raw.trim().is_empty() {
        return Ok(Vec::new());
    }
    Ok(serde_json::from_str::<Vec<PairedPeer>>(&raw).unwrap_or_default())
}

pub fn save_paired_peers(store: &StateStore, peers: &[PairedPeer]) -> Result<()> {
    let encoded = serde_json::to_string(peers)?;
    store.set_setting(SETTING_PAIRED_PEERS, &encoded)
}

pub fn upsert_paired_peer(store: &StateStore, peer: PairedPeer) -> Result<Vec<PairedPeer>> {
    let mut peers = load_paired_peers(store)?;
    if let Some(existing) = peers.iter_mut().find(|p| p.device_id == peer.device_id) {
        *existing = peer;
    } else {
        peers.push(peer);
    }
    save_paired_peers(store, &peers)?;
    Ok(peers)
}

pub fn remove_paired_peer(store: &StateStore, device_id: &str) -> Result<Vec<PairedPeer>> {
    let mut peers = load_paired_peers(store)?;
    peers.retain(|p| p.device_id != device_id);
    save_paired_peers(store, &peers)?;
    Ok(peers)
}

pub fn load_preferred_profile(store: &StateStore) -> Result<Option<String>> {
    let raw = store.get_setting(SETTING_PREFERRED_PROFILE)?;
    Ok(raw.and_then(|s| {
        let trimmed = s.trim();
        if trimmed.is_empty() || trimmed.eq_ignore_ascii_case("auto") {
            None
        } else {
            Some(trimmed.to_string())
        }
    }))
}

pub fn load_configured_sync_port(store: &StateStore) -> Result<u16> {
    let raw = store.get_setting(SETTING_SYNC_PORT)?;
    let port = raw
        .and_then(|s| s.trim().parse::<u16>().ok())
        .filter(|&p| p >= 1024)
        .unwrap_or(SYNC_DEFAULT_PORT);
    Ok(port)
}

/// Load per-item backup retention limits `(max_saves, max_mods)`. `0` means unlimited.
pub fn load_backup_retention(store: &StateStore) -> Result<(usize, usize)> {
    let max_saves = store
        .get_setting(SETTING_BACKUP_MAX_SAVES)?
        .and_then(|s| s.trim().parse::<usize>().ok())
        .unwrap_or(DEFAULT_BACKUP_MAX_SAVES);
    let max_mods = store
        .get_setting(SETTING_BACKUP_MAX_MODS)?
        .and_then(|s| s.trim().parse::<usize>().ok())
        .unwrap_or(DEFAULT_BACKUP_MAX_MODS);
    Ok((max_saves, max_mods))
}

pub fn load_batch_ignored_ids(store: &StateStore) -> Result<Vec<String>> {
    let Some(raw) = store.get_setting(SETTING_BATCH_IGNORED_IDS)? else {
        return Ok(Vec::new());
    };
    if raw.trim().is_empty() {
        return Ok(Vec::new());
    }
    Ok(serde_json::from_str::<Vec<String>>(&raw).unwrap_or_default())
}

pub fn save_batch_ignored_ids(store: &StateStore, ids: &[String]) -> Result<()> {
    let encoded = serde_json::to_string(ids)?;
    store.set_setting(SETTING_BATCH_IGNORED_IDS, &encoded)
}

pub fn load_emulator_roots(store: &StateStore) -> Result<Vec<EmulatorSyncRoot>> {
    let Some(raw) = store.get_setting(SETTING_EMU_ROOTS)? else {
        return Ok(Vec::new());
    };
    if raw.trim().is_empty() {
        return Ok(Vec::new());
    }
    Ok(serde_json::from_str::<Vec<EmulatorSyncRoot>>(&raw).unwrap_or_default())
}

pub fn save_emulator_roots(store: &StateStore, roots: &[EmulatorSyncRoot]) -> Result<()> {
    let encoded = serde_json::to_string(roots)?;
    store.set_setting(SETTING_EMU_ROOTS, &encoded)
}
