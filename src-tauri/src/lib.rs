mod sync_bridge;

use std::collections::BTreeMap;
use std::path::PathBuf;

use mod_core::archive::extract_archive;
use mod_core::binary_patch::{
    apply_optional_patch, inspect_optional_patch, restore_optional_patch, OptionalPatchStatus,
};
use mod_core::catalog::{
    CatalogIndex, CatalogService, GameEntry, OptionalPatchSpec, OptionalPatchVariant,
    ResolvedAsset, SwitchMeta, TargetEntry,
};
#[cfg(not(target_os = "android"))]
use mod_core::detect::{detect_pc_game_dir, discover_switch_emulators};
use mod_core::detect::{detect_untracked_catalog_mods, DetectedLocation, UntrackedCatalogMod};
use mod_core::disc::{compute_disc_hashes, DiscHashes};
use mod_core::download::DownloadManager;
use mod_core::installer::{
    prepare_saf_payload_with_progress, recover_interrupted_installation, run_install_pipeline,
    uninstall_installation, InstallRequest, InstallResult, SafPreparedPayload,
};
use mod_core::state::{
    InstallationRecord, InstalledFileRecord, NewInstallation, SavedLocation, StateStore,
};
use mod_core::switch::{inspect_switch_directory, SwitchInspection};
use mod_core::update::{check_updates, UpdateSummary};
use serde::{Deserialize, Serialize};
use tauri::{AppHandle, Emitter, Manager};

#[derive(Debug, Serialize)]
pub struct HostInfo {
    pub os: String,
    pub arch: String,
    pub host_key: String,
    pub app_version: String,
    pub is_android: bool,
    pub db_path: String,
}

#[derive(Debug, Serialize)]
pub struct CatalogSyncPayload {
    pub index: CatalogIndex,
    pub from_cache: bool,
    pub offline: bool,
    pub updates: UpdateSummary,
    pub installations: Vec<InstallationRecord>,
}

#[derive(Debug, Clone, Serialize)]
struct DownloadProgressEvent {
    game_id: String,
    target_id: String,
    downloaded_bytes: u64,
    total_bytes: Option<u64>,
}

#[derive(Debug, Clone, Serialize)]
struct InstallLogEvent {
    game_id: String,
    target_id: String,
    line: String,
}

#[derive(Debug, Clone, Serialize)]
struct StageProgressEvent {
    game_id: String,
    target_id: String,
    stage: String,
    current: usize,
    total: usize,
    detail: String,
}

#[derive(Debug, Serialize)]
struct AppSelfUpdateResult {
    mode: String,
    path: String,
}

#[derive(Debug, Deserialize)]
pub struct InstallCommandInput {
    pub game: GameEntry,
    pub target: TargetEntry,
    pub target_dir: String,
    pub source_disc_path: Option<String>,
    pub output_disc_dir: Option<String>,
    pub explicit_title_id: Option<String>,
    #[serde(default)]
    pub bundled_bin_dir: Option<String>,
    #[serde(default)]
    pub extra_cli_args: Vec<String>,
}

#[derive(Debug, Deserialize)]
pub struct TrackExternalInput {
    pub game_id: String,
    pub target_id: String,
    pub tag: String,
    pub version: String,
    pub sha256: Option<String>,
}

fn app_paths(app: &AppHandle) -> Result<(PathBuf, PathBuf, PathBuf), String> {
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

fn current_host_key() -> &'static str {
    #[cfg(all(target_os = "windows", target_arch = "x86_64"))]
    {
        "windows-x64"
    }
    #[cfg(all(target_os = "linux", target_arch = "x86_64"))]
    {
        "linux-x64"
    }
    #[cfg(all(target_os = "android", target_arch = "aarch64"))]
    {
        "android-arm64"
    }
    #[cfg(not(any(
        all(target_os = "windows", target_arch = "x86_64"),
        all(target_os = "linux", target_arch = "x86_64"),
        all(target_os = "android", target_arch = "aarch64")
    )))]
    {
        "any"
    }
}

#[tauri::command]
fn get_host_info(app: AppHandle) -> HostInfo {
    let db_path = app_paths(&app)
        .map(|(db, _, _)| db.to_string_lossy().to_string())
        .unwrap_or_default();
    HostInfo {
        os: std::env::consts::OS.to_string(),
        arch: std::env::consts::ARCH.to_string(),
        host_key: current_host_key().to_string(),
        app_version: env!("CARGO_PKG_VERSION").to_string(),
        is_android: cfg!(target_os = "android"),
        db_path,
    }
}

#[tauri::command]
async fn sync_catalog(app: AppHandle, catalog_url: String) -> Result<CatalogSyncPayload, String> {
    let (db_path, _, _) = app_paths(&app)?;
    let store = StateStore::open(&db_path).map_err(|e| e.to_string())?;
    let _ = store.mark_interrupted_installations();

    let service = CatalogService::new().map_err(|e| e.to_string())?;
    let fetched = service
        .fetch_or_cached(&catalog_url, &store)
        .await
        .map_err(|e| e.to_string())?;

    let installations = store.list_installations().map_err(|e| e.to_string())?;
    let updates = check_updates(
        &fetched.index,
        &installations,
        current_host_key(),
        env!("CARGO_PKG_VERSION"),
    );

    Ok(CatalogSyncPayload {
        index: fetched.index,
        from_cache: fetched.from_cache,
        offline: fetched.offline,
        updates,
        installations,
    })
}

#[tauri::command]
fn list_installations(app: AppHandle) -> Result<Vec<InstallationRecord>, String> {
    let (db_path, _, _) = app_paths(&app)?;
    let store = StateStore::open(&db_path).map_err(|e| e.to_string())?;
    store.list_installations().map_err(|e| e.to_string())
}

#[tauri::command]
fn ignore_update(
    app: AppHandle,
    installation_id: i64,
    tag: Option<String>,
) -> Result<(), String> {
    let (db_path, _, _) = app_paths(&app)?;
    let store = StateStore::open(&db_path).map_err(|e| e.to_string())?;
    store
        .set_ignored_update_tag(installation_id, tag.as_deref())
        .map_err(|e| e.to_string())
}

#[tauri::command]
fn uninstall_mod(app: AppHandle, installation_id: i64) -> Result<(), String> {
    let (db_path, _, backups_root) = app_paths(&app)?;
    let store = StateStore::open(&db_path).map_err(|e| e.to_string())?;
    uninstall_installation(installation_id, &store, &backups_root).map_err(|e| e.to_string())
}

#[tauri::command]
fn recover_interrupted(app: AppHandle, installation_id: i64) -> Result<(), String> {
    let (db_path, _, backups_root) = app_paths(&app)?;
    let store = StateStore::open(&db_path).map_err(|e| e.to_string())?;
    recover_interrupted_installation(installation_id, &store, &backups_root)
        .map_err(|e| e.to_string())
}

#[tauri::command]
fn track_external_version(app: AppHandle, input: TrackExternalInput) -> Result<i64, String> {
    let (db_path, _, _) = app_paths(&app)?;
    let store = StateStore::open(&db_path).map_err(|e| e.to_string())?;
    store
        .upsert_installation(&NewInstallation {
            game_id: input.game_id,
            target_id: input.target_id,
            install_path: "external://tracked".to_string(),
            install_kind: "external_tracked".to_string(),
            status: "external_tracked".to_string(),
            installed_tag: input.tag,
            installed_version: input.version,
            installed_asset: None,
            installed_sha256: input.sha256,
            title_id: None,
            mod_folder_name: None,
            source_disc_path: None,
            output_disc_path: None,
        })
        .map_err(|e| e.to_string())
}

#[tauri::command]
fn detect_switch_locations() -> Vec<DetectedLocation> {
    #[cfg(not(target_os = "android"))]
    {
        discover_switch_emulators()
    }
    #[cfg(target_os = "android")]
    {
        Vec::new()
    }
}

#[tauri::command]
fn detect_pc_game(steam_app_ids: Vec<u32>, marker_files: Vec<String>) -> Option<String> {
    #[cfg(not(target_os = "android"))]
    {
        detect_pc_game_dir(&steam_app_ids, &marker_files)
            .map(|p| p.to_string_lossy().to_string())
    }
    #[cfg(target_os = "android")]
    {
        let _ = (steam_app_ids, marker_files);
        None
    }
}

#[tauri::command]
fn inspect_switch_target(
    selected_path: String,
    switch_meta: SwitchMeta,
) -> Result<SwitchInspection, String> {
    inspect_switch_directory(PathBuf::from(selected_path).as_path(), &switch_meta)
        .map_err(|e| e.to_string())
}

#[tauri::command]
async fn inspect_disc_image(path: String) -> Result<DiscHashes, String> {
    tokio::task::spawn_blocking(move || compute_disc_hashes(PathBuf::from(path).as_path()))
        .await
        .map_err(|e| e.to_string())?
        .map_err(|e| e.to_string())
}

#[tauri::command]
async fn download_verified_only(
    app: AppHandle,
    game: GameEntry,
    target: TargetEntry,
    dest_dir: String,
) -> Result<String, String> {
    let host_key = current_host_key();
    let asset = target
        .asset_for_host(host_key)
        .or_else(|| target.resolved_assets.values().next())
        .ok_or_else(|| "no release asset defined for this target".to_string())?;

    let downloader = DownloadManager::new().map_err(|e| e.to_string())?;
    let game_id = game.id.clone();
    let target_id = target.id.clone();
    let app_for_dl = app.clone();

    let out = downloader
        .download_verified(
            &asset.url,
            &asset.sha256,
            PathBuf::from(dest_dir).as_path(),
            &asset.name,
            move |p| {
                let _ = app_for_dl.emit(
                    "mod://download-progress",
                    DownloadProgressEvent {
                        game_id: game_id.clone(),
                        target_id: target_id.clone(),
                        downloaded_bytes: p.downloaded_bytes,
                        total_bytes: p.total_bytes,
                    },
                );
            },
        )
        .await
        .map_err(|e| e.to_string())?;

    Ok(out.to_string_lossy().to_string())
}

#[tauri::command]
async fn install_or_update_mod(
    app: AppHandle,
    input: InstallCommandInput,
) -> Result<InstallResult, String> {
    let (db_path, staging_root, backups_root) = app_paths(&app)?;
    let store = StateStore::open(&db_path).map_err(|e| e.to_string())?;
    let host_key = current_host_key();

    let asset = input
        .target
        .asset_for_host(host_key)
        .ok_or_else(|| format!("no release asset available for host '{host_key}'"))?;

    let downloads_dir = staging_root.join("downloads");
    let downloader = DownloadManager::new().map_err(|e| e.to_string())?;

    let game_id = input.game.id.clone();
    let target_id = input.target.id.clone();
    let app_for_dl = app.clone();

    let archive_path = downloader
        .download_verified(
            &asset.url,
            &asset.sha256,
            &downloads_dir,
            &asset.name,
            move |p| {
                let _ = app_for_dl.emit(
                    "mod://download-progress",
                    DownloadProgressEvent {
                        game_id: game_id.clone(),
                        target_id: target_id.clone(),
                        downloaded_bytes: p.downloaded_bytes,
                        total_bytes: p.total_bytes,
                    },
                );
            },
        )
        .await
        .map_err(|e| e.to_string())?;

    let wine_command = store.get_setting("wine_command").ok().flatten();
    let req = InstallRequest {
        archive_path,
        asset_name: asset.name.clone(),
        asset_sha256: asset.sha256.clone(),
        target_dir: PathBuf::from(&input.target_dir),
        source_disc_path: input.source_disc_path.map(PathBuf::from),
        output_disc_dir: input.output_disc_dir.map(PathBuf::from),
        explicit_title_id: input.explicit_title_id,
        host_key: host_key.to_string(),
        wine_command,
        bundled_bin_dir: input.bundled_bin_dir.filter(|s| !s.trim().is_empty()).map(PathBuf::from),
        extra_cli_args: input.extra_cli_args,
    };

    let game_id_log = input.game.id.clone();
    let target_id_log = input.target.id.clone();
    let app_for_log = app.clone();

    let result = run_install_pipeline(
        &input.game,
        &input.target,
        &req,
        &store,
        &staging_root,
        &backups_root,
        move |line| {
            let _ = app_for_log.emit(
                "mod://install-log",
                InstallLogEvent {
                    game_id: game_id_log.clone(),
                    target_id: target_id_log.clone(),
                    line,
                },
            );
        },
    )
    .await
    .map_err(|e| e.to_string())?;

    if !input.target_dir.trim().is_empty() {
        let _ = store.upsert_saved_location(
            &format!("{:?}", input.target.target_kind).to_ascii_lowercase(),
            &input.game.title,
            &input.target_dir,
        );
    }

    Ok(result)
}

#[tauri::command]
fn list_saved_locations(app: AppHandle) -> Result<Vec<SavedLocation>, String> {
    let (db_path, _, _) = app_paths(&app)?;
    let store = StateStore::open(&db_path).map_err(|e| e.to_string())?;
    store.list_saved_locations().map_err(|e| e.to_string())
}

#[tauri::command]
fn get_settings_map(app: AppHandle, keys: Vec<String>) -> Result<BTreeMap<String, String>, String> {
    let (db_path, _, _) = app_paths(&app)?;
    let store = StateStore::open(&db_path).map_err(|e| e.to_string())?;
    let mut out = BTreeMap::new();
    for k in keys {
        if let Some(v) = store.get_setting(&k).map_err(|e| e.to_string())? {
            out.insert(k, v);
        }
    }
    Ok(out)
}

#[derive(Debug, Serialize)]
pub struct SafPreparedResponse {
    pub payload: SafPreparedPayload,
    pub asset_name: String,
    pub asset_sha256: String,
}

#[derive(Debug, Deserialize)]
pub struct RecordSafInstallInput {
    pub game_id: String,
    pub target_id: String,
    pub tree_uri: String,
    pub install_kind: String,
    pub tag: String,
    pub version: String,
    pub asset_name: String,
    pub asset_sha256: String,
    pub title_id: Option<String>,
    pub mod_folder_name: Option<String>,
    pub installed_rel_paths: Vec<String>,
}

#[tauri::command]
fn inspect_optional_patches(
    target_dir: String,
    specs: Vec<OptionalPatchSpec>,
) -> Result<Vec<OptionalPatchStatus>, String> {
    let dir = PathBuf::from(target_dir);
    let mut out = Vec::with_capacity(specs.len());
    for spec in &specs {
        out.push(inspect_optional_patch(&dir, spec).map_err(|e| e.to_string())?);
    }
    Ok(out)
}

#[tauri::command]
async fn apply_optional_patch_cmd(
    app: AppHandle,
    game: GameEntry,
    target: TargetEntry,
    patch_id: String,
    target_dir: String,
) -> Result<OptionalPatchStatus, String> {
    let spec = target
        .optional_patches
        .iter()
        .find(|p| p.id == patch_id)
        .cloned()
        .ok_or_else(|| format!("optional patch '{patch_id}' not found"))?;

    let needs_archive = spec
        .variants
        .iter()
        .any(|v| matches!(v, OptionalPatchVariant::Xdelta3FromArchive { .. }));

    let extracted_dir = if needs_archive {
        let (_, staging_root, _) = app_paths(&app)?;
        let host_key = current_host_key();
        let asset = target
            .asset_for_host(host_key)
            .or_else(|| target.resolved_assets.values().next())
            .ok_or_else(|| "no release asset available for optional patch".to_string())?;
        let downloads_dir = staging_root.join("downloads");
        let downloader = DownloadManager::new().map_err(|e| e.to_string())?;
        let archive_path = downloader
            .download_verified(&asset.url, &asset.sha256, &downloads_dir, &asset.name, |_| {})
            .await
            .map_err(|e| e.to_string())?;
        let opt_staging = staging_root.join(format!("opt_{}_{}", game.id, target.id));
        if opt_staging.exists() {
            let _ = std::fs::remove_dir_all(&opt_staging);
        }
        std::fs::create_dir_all(&opt_staging).map_err(|e| e.to_string())?;
        extract_archive(&archive_path, &opt_staging, 0).map_err(|e| e.to_string())?;
        Some(opt_staging)
    } else {
        None
    };

    tokio::task::spawn_blocking(move || {
        apply_optional_patch(
            PathBuf::from(target_dir).as_path(),
            &spec,
            extracted_dir.as_deref(),
        )
    })
    .await
    .map_err(|e| e.to_string())?
    .map_err(|e| e.to_string())
}

#[tauri::command]
async fn restore_optional_patch_cmd(
    target_dir: String,
    spec: OptionalPatchSpec,
) -> Result<OptionalPatchStatus, String> {
    tokio::task::spawn_blocking(move || {
        restore_optional_patch(PathBuf::from(target_dir).as_path(), &spec)
    })
    .await
    .map_err(|e| e.to_string())?
    .map_err(|e| e.to_string())
}

#[tauri::command]
async fn prepare_android_saf_install(
    app: AppHandle,
    game: GameEntry,
    target: TargetEntry,
    tree_uri: String,
) -> Result<SafPreparedResponse, String> {
    let (db_path, staging_root, _) = app_paths(&app)?;
    let store = StateStore::open(&db_path).map_err(|e| e.to_string())?;
    let host_key = current_host_key();
    let asset = target
        .asset_for_host(host_key)
        .or_else(|| target.resolved_assets.values().next())
        .ok_or_else(|| format!("no release asset available for host '{host_key}'"))?;

    let downloads_dir = staging_root.join("downloads");
    let downloader = DownloadManager::new().map_err(|e| e.to_string())?;
    let game_id = game.id.clone();
    let target_id = target.id.clone();
    let app_for_dl = app.clone();

    let archive_path = downloader
        .download_verified(
            &asset.url,
            &asset.sha256,
            &downloads_dir,
            &asset.name,
            move |p| {
                let _ = app_for_dl.emit(
                    "mod://download-progress",
                    DownloadProgressEvent {
                        game_id: game_id.clone(),
                        target_id: target_id.clone(),
                        downloaded_bytes: p.downloaded_bytes,
                        total_bytes: p.total_bytes,
                    },
                );
            },
        )
        .await
        .map_err(|e| e.to_string())?;

    let game_id_ex = game.id.clone();
    let target_id_ex = target.id.clone();
    let app_for_ex = app.clone();
    let db_path_ex = db_path.clone();
    let staging_root_ex = staging_root.clone();
    let archive_path_ex = archive_path.clone();
    let game_ex = game.clone();
    let target_ex = target.clone();
    let tree_uri_ex = tree_uri.clone();

    let payload = tokio::task::spawn_blocking(move || {
        let store = StateStore::open(&db_path_ex).map_err(|e| e.to_string())?;
        let mut last_pct = 0usize;
        prepare_saf_payload_with_progress(
            &game_ex,
            &target_ex,
            &archive_path_ex,
            &tree_uri_ex,
            &store,
            &staging_root_ex,
            |cur, total, name| {
                let emit_now = if total > 0 {
                    let pct = (cur * 100) / total;
                    if pct >= last_pct + 2 || cur == total || cur == 1 {
                        last_pct = pct;
                        true
                    } else {
                        false
                    }
                } else {
                    cur == 1 || cur % 10 == 0
                };
                if emit_now {
                    let _ = app_for_ex.emit(
                        "mod://stage-progress",
                        StageProgressEvent {
                            game_id: game_id_ex.clone(),
                            target_id: target_id_ex.clone(),
                            stage: "extracting".to_string(),
                            current: cur,
                            total,
                            detail: name.to_string(),
                        },
                    );
                }
            },
        )
        .map_err(|e| e.to_string())
    })
    .await
    .map_err(|e| e.to_string())??;
    drop(store);

    Ok(SafPreparedResponse {
        payload,
        asset_name: asset.name.clone(),
        asset_sha256: asset.sha256.clone(),
    })
}

#[tauri::command]
fn record_android_saf_install(
    app: AppHandle,
    input: RecordSafInstallInput,
) -> Result<i64, String> {
    let (db_path, _, _) = app_paths(&app)?;
    let store = StateStore::open(&db_path).map_err(|e| e.to_string())?;
    let id = store
        .upsert_installation(&NewInstallation {
            game_id: input.game_id,
            target_id: input.target_id,
            install_path: input.tree_uri,
            install_kind: input.install_kind,
            status: "installed".to_string(),
            installed_tag: input.tag,
            installed_version: input.version,
            installed_asset: Some(input.asset_name),
            installed_sha256: Some(input.asset_sha256),
            title_id: input.title_id,
            mod_folder_name: input.mod_folder_name,
            source_disc_path: None,
            output_disc_path: None,
        })
        .map_err(|e| e.to_string())?;

    let files: Vec<InstalledFileRecord> = input
        .installed_rel_paths
        .into_iter()
        .map(|rel_path| InstalledFileRecord {
            rel_path,
            action: "created".to_string(),
            file_sha256: None,
            backup_relpath: None,
        })
        .collect();
    store
        .replace_installed_files(id, &files)
        .map_err(|e| e.to_string())?;
    Ok(id)
}

#[tauri::command]
fn get_saf_patch_workdir(
    app: AppHandle,
    game_id: String,
    target_id: String,
) -> Result<String, String> {
    let (_, staging_root, _) = app_paths(&app)?;
    let dir = staging_root.join(format!("saf_exe_{game_id}_{target_id}"));
    if dir.exists() {
        let _ = std::fs::remove_dir_all(&dir);
    }
    std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
    Ok(dir.to_string_lossy().to_string())
}

#[tauri::command]
fn parse_cue_track_files(cue_path: String) -> Result<Vec<String>, String> {
    let tracks = mod_core::disc::parse_cue_files(PathBuf::from(cue_path).as_path())
        .map_err(|e| e.to_string())?;
    Ok(tracks.into_iter().map(|t| t.filename).collect())
}

#[tauri::command]
fn list_local_files(dir_path: String) -> Result<Vec<String>, String> {
    let mut out = Vec::new();
    for entry in std::fs::read_dir(&dir_path).map_err(|e| e.to_string())?.flatten() {
        if entry.path().is_file() {
            out.push(entry.file_name().to_string_lossy().to_string());
        }
    }
    out.sort();
    Ok(out)
}

#[tauri::command]
fn cleanup_local_dir(dir_path: String) -> Result<(), String> {
    let p = PathBuf::from(dir_path);
    if p.exists() {
        let _ = std::fs::remove_dir_all(&p);
    }
    Ok(())
}

#[tauri::command]
async fn download_and_apply_app_update(
    app: AppHandle,
    asset: ResolvedAsset,
) -> Result<AppSelfUpdateResult, String> {
    let (_, staging_root, _) = app_paths(&app)?;
    let update_dir = staging_root.join("self_update");
    std::fs::create_dir_all(&update_dir).map_err(|e| e.to_string())?;

    let downloader = DownloadManager::new().map_err(|e| e.to_string())?;
    let app_for_dl = app.clone();
    let downloaded = downloader
        .download_verified(
            &asset.url,
            &asset.sha256,
            &update_dir,
            &asset.name,
            move |p| {
                let _ = app_for_dl.emit(
                    "mod://app-update-progress",
                    DownloadProgressEvent {
                        game_id: "__app__".to_string(),
                        target_id: "self".to_string(),
                        downloaded_bytes: p.downloaded_bytes,
                        total_bytes: p.total_bytes,
                    },
                );
            },
        )
        .await
        .map_err(|e| e.to_string())?;

    #[cfg(target_os = "android")]
    {
        return Ok(AppSelfUpdateResult {
            mode: "android_apk".to_string(),
            path: downloaded.to_string_lossy().to_string(),
        });
    }

    #[cfg(not(target_os = "android"))]
    {
        let current_exe = std::env::current_exe().map_err(|e| e.to_string())?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&downloaded, std::fs::Permissions::from_mode(0o755))
                .map_err(|e| e.to_string())?;
        }
        let backup_exe = current_exe.with_extension("old");
        let _ = std::fs::remove_file(&backup_exe);
        if std::fs::rename(&current_exe, &backup_exe).is_ok() {
            if let Err(err) = std::fs::copy(&downloaded, &current_exe) {
                let _ = std::fs::rename(&backup_exe, &current_exe);
                return Err(format!("failed to replace executable: {err}"));
            }
            #[cfg(unix)]
            {
                use std::os::unix::fs::PermissionsExt;
                let _ = std::fs::set_permissions(
                    &current_exe,
                    std::fs::Permissions::from_mode(0o755),
                );
            }
            let _ = std::fs::remove_file(&backup_exe);
            return Ok(AppSelfUpdateResult {
                mode: "replaced_restart".to_string(),
                path: current_exe.to_string_lossy().to_string(),
            });
        }
        Ok(AppSelfUpdateResult {
            mode: "downloaded_only".to_string(),
            path: downloaded.to_string_lossy().to_string(),
        })
    }
}

#[tauri::command]
fn open_path_in_file_manager(path: String) -> Result<(), String> {
    let target = PathBuf::from(path.trim());
    if !target.exists() {
        return Err(format!("Path does not exist: {}", target.display()));
    }
    let dir = if target.is_dir() {
        target
    } else {
        target
            .parent()
            .map(PathBuf::from)
            .ok_or_else(|| "Cannot resolve parent directory".to_string())?
    };

    #[cfg(target_os = "android")]
    {
        let _ = dir;
        Err("Opening local folders is not supported on Android".to_string())
    }
    #[cfg(not(target_os = "android"))]
    {
        #[cfg(target_os = "windows")]
        {
            std::process::Command::new("explorer")
                .arg(&dir)
                .spawn()
                .map_err(|e| e.to_string())?;
        }
        #[cfg(target_os = "macos")]
        {
            std::process::Command::new("open")
                .arg(&dir)
                .spawn()
                .map_err(|e| e.to_string())?;
        }
        #[cfg(all(unix, not(target_os = "macos")))]
        {
            std::process::Command::new("xdg-open")
                .arg(&dir)
                .spawn()
                .map_err(|e| e.to_string())?;
        }
        Ok(())
    }
}

#[derive(Debug, Deserialize)]
struct AdoptDetectedModInput {
    game_id: String,
    target_id: String,
    install_path: String,
    install_kind: String,
    tag: String,
    version: String,
    title_id: Option<String>,
    mod_folder_name: Option<String>,
}

#[tauri::command]
fn adopt_detected_mod(app: AppHandle, input: AdoptDetectedModInput) -> Result<i64, String> {
    let (db_path, _, _) = app_paths(&app)?;
    let store = StateStore::open(&db_path).map_err(|e| e.to_string())?;
    store
        .upsert_installation(&NewInstallation {
            game_id: input.game_id,
            target_id: input.target_id,
            install_path: input.install_path,
            install_kind: input.install_kind,
            status: "installed".to_string(),
            installed_tag: input.tag,
            installed_version: input.version,
            installed_asset: None,
            installed_sha256: None,
            source_disc_path: None,
            output_disc_path: None,
            title_id: input.title_id,
            mod_folder_name: input.mod_folder_name,
        })
        .map_err(|e| e.to_string())
}

#[tauri::command]
fn detect_untracked_mods(
    app: AppHandle,
    catalog: CatalogIndex,
    extra_switch_dirs: Vec<String>,
) -> Result<Vec<UntrackedCatalogMod>, String> {
    let (db_path, _, _) = app_paths(&app)?;
    let store = StateStore::open(&db_path).map_err(|e| e.to_string())?;
    let installations = store.list_installations().map_err(|e| e.to_string())?;

    let mut roots: Vec<PathBuf> = Vec::new();
    for raw in extra_switch_dirs {
        let trimmed = raw.trim();
        if !trimmed.is_empty() && !trimmed.starts_with("content://") {
            let p = PathBuf::from(trimmed);
            if !roots.contains(&p) {
                roots.push(p);
            }
        }
    }
    #[cfg(not(target_os = "android"))]
    for det in discover_switch_emulators() {
        if !roots.contains(&det.path) {
            roots.push(det.path);
        }
    }

    Ok(detect_untracked_catalog_mods(&catalog, &installations, &roots))
}

#[tauri::command]
fn open_external_url(url: String) -> Result<(), String> {
    if !url.starts_with("https://") && !url.starts_with("http://") {
        return Err("Only http/https URLs are allowed".to_string());
    }
    #[cfg(target_os = "windows")]
    {
        std::process::Command::new("cmd")
            .args(["/C", "start", "", &url])
            .spawn()
            .map_err(|e| e.to_string())?;
    }
    #[cfg(target_os = "macos")]
    {
        std::process::Command::new("open")
            .arg(&url)
            .spawn()
            .map_err(|e| e.to_string())?;
    }
    #[cfg(all(unix, not(target_os = "macos"), not(target_os = "android")))]
    {
        std::process::Command::new("xdg-open")
            .arg(&url)
            .spawn()
            .map_err(|e| e.to_string())?;
    }
    Ok(())
}

#[tauri::command]
fn set_setting(
    app: AppHandle,
    rt: tauri::State<'_, sync_bridge::SyncRuntime>,
    key: String,
    value: String,
) -> Result<(), String> {
    let (db_path, _, _) = app_paths(&app)?;
    let store = StateStore::open(&db_path).map_err(|e| e.to_string())?;
    store
        .set_setting(&key, &value)
        .map_err(|e| e.to_string())?;
    if key.starts_with("switch")
        || key.starts_with("default_switch")
        || key.starts_with("sync_")
    {
        rt.invalidate_desktop_cache();
    }
    Ok(())
}

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    tauri::Builder::default()
        .manage(sync_bridge::SyncRuntime::new())
        .plugin(tauri_plugin_dialog::init())
        .plugin(tauri_plugin_notification::init())
        .invoke_handler(tauri::generate_handler![
            get_host_info,
            sync_catalog,
            list_installations,
            ignore_update,
            uninstall_mod,
            recover_interrupted,
            track_external_version,
            detect_switch_locations,
            detect_pc_game,
            inspect_switch_target,
            inspect_disc_image,
            download_verified_only,
            install_or_update_mod,
            inspect_optional_patches,
            apply_optional_patch_cmd,
            restore_optional_patch_cmd,
            prepare_android_saf_install,
            record_android_saf_install,
            get_saf_patch_workdir,
            parse_cue_track_files,
            list_local_files,
            cleanup_local_dir,
            download_and_apply_app_update,
            open_external_url,
            open_path_in_file_manager,
            adopt_detected_mod,
            detect_untracked_mods,
            list_saved_locations,
            get_settings_map,
            set_setting,
            sync_bridge::sync_get_status,
            sync_bridge::sync_start_server,
            sync_bridge::sync_stop_server,
            sync_bridge::sync_reroll_device_name,
            sync_bridge::sync_set_device_name,
            sync_bridge::sync_set_custom_dir,
            sync_bridge::sync_set_preferred_profile,
            sync_bridge::sync_set_port,
            sync_bridge::sync_set_backup_retention,
            sync_bridge::sync_prune_backups,
            sync_bridge::sync_toggle_batch_ignore,
            sync_bridge::sync_pair_peer,
            sync_bridge::sync_unpair_peer,
            sync_bridge::sync_list_local_inventory,
            sync_bridge::sync_set_android_saf_inventory,
            sync_bridge::sync_record_saf_applied_item,
            sync_bridge::sync_remove_saf_item,
            sync_bridge::sync_complete_saf_bridge_request,
            sync_bridge::sync_fetch_peer_comparison,
            sync_bridge::sync_get_temp_dir,
            sync_bridge::sync_create_backup_from_dir,
            sync_bridge::sync_push_item,
            sync_bridge::sync_pull_item,
            sync_bridge::sync_export_save_zip,
            sync_bridge::sync_import_save_zip,
            sync_bridge::sync_toggle_mod_disabled,
            sync_bridge::sync_delete_mod,
            sync_bridge::sync_detect_extra_emulators,
            sync_bridge::sync_set_emulator_roots,
            sync_bridge::sync_scan_bundle_sections,
            sync_bridge::sync_create_backup_bundle,
            sync_bridge::sync_list_saved_bundles,
            sync_bridge::sync_delete_saved_bundle,
            sync_bridge::sync_inspect_backup_bundle,
            sync_bridge::sync_restore_backup_bundle,
            sync_bridge::sync_push_bundle_to_peer,
            sync_bridge::sync_list_backups,
            sync_bridge::sync_restore_backup,
            sync_bridge::sync_delete_backup
        ])
        .run(tauri::generate_context!())
        .expect("error while running tauri application");
}
