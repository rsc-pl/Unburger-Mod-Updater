use std::collections::BTreeSet;
use std::fs;
use std::path::{Path, PathBuf};
use std::time::Duration;

use globset::{Glob, GlobSetBuilder};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use tokio::io::{AsyncBufReadExt, BufReader};
use tokio::process::Command;
use walkdir::WalkDir;

use crate::archive::{ensure_executable, extract_archive_with_progress};
use crate::catalog::schema::{GameEntry, StepSpec, TargetEntry, TargetKind};
use crate::disc::{
    apply_binary_patch, compute_disc_hashes, decompress_cso, parse_cue_files, rewrite_cue_sheet,
    verify_source_disc,
};
use crate::error::{CoreError, Result};
use crate::state::{InstalledFileRecord, NewInstallation, StateStore};
use crate::switch::install_switch_mod;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct InstallRequest {
    pub archive_path: PathBuf,
    pub asset_name: String,
    pub asset_sha256: String,
    pub target_dir: PathBuf,
    pub source_disc_path: Option<PathBuf>,
    pub output_disc_dir: Option<PathBuf>,
    pub explicit_title_id: Option<String>,
    pub host_key: String,
    pub wine_command: Option<String>,
    #[serde(default)]
    pub bundled_bin_dir: Option<PathBuf>,
    #[serde(default)]
    pub extra_cli_args: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct InstallResult {
    pub installation_id: i64,
    pub install_path: PathBuf,
    pub output_disc_path: Option<PathBuf>,
    pub title_id: Option<String>,
    pub files_written: usize,
    pub logs: Vec<String>,
}

struct RollbackJournal {
    target_dir: PathBuf,
    backup_dir: PathBuf,
    records: Vec<InstalledFileRecord>,
}

impl RollbackJournal {
    fn new(target_dir: PathBuf, backup_dir: PathBuf) -> Self {
        Self {
            target_dir,
            backup_dir,
            records: Vec::new(),
        }
    }

    fn rollback(&self) {
        for rec in self.records.iter().rev() {
            let dest = self.target_dir.join(&rec.rel_path);
            if rec.action == "overwritten" {
                if let Some(b_rel) = &rec.backup_relpath {
                    let backup = self.backup_dir.join(b_rel);
                    if backup.is_file() {
                        let _ = fs::copy(&backup, &dest);
                    }
                }
            } else if dest.is_file() {
                let _ = fs::remove_file(&dest);
            }
        }
    }
}

pub async fn run_install_pipeline<F>(
    game: &GameEntry,
    target: &TargetEntry,
    req: &InstallRequest,
    store: &StateStore,
    staging_root: &Path,
    backups_root: &Path,
    mut on_log: F,
) -> Result<InstallResult>
where
    F: FnMut(String),
{
    let mut logs = Vec::new();
    let mut emit = |msg: String| {
        on_log(msg.clone());
        logs.push(msg);
    };

    let staging_dir = staging_root.join(format!("{}_{}", game.id, target.id));
    if staging_dir.exists() {
        fs::remove_dir_all(&staging_dir)?;
    }
    fs::create_dir_all(&staging_dir)?;

    let existing_install = store.list_installations()?.into_iter().find(|i| {
        if i.game_id != game.id || i.target_id != target.id {
            return false;
        }
        if i.install_path == req.target_dir.to_string_lossy() {
            return true;
        }
        matches!(target.target_kind, TargetKind::DiscImage | TargetKind::RomFile)
            && req
                .source_disc_path
                .as_ref()
                .is_some_and(|p| i.source_disc_path.as_deref() == Some(&p.to_string_lossy()))
    });
    let previous_receipt = match &existing_install {
        Some(prev) => store.list_installed_files(prev.id)?,
        None => Vec::new(),
    };

    let backup_dir = backups_root.join(format!("{}_{}", game.id, target.id));
    let mut journal = RollbackJournal::new(req.target_dir.clone(), backup_dir.clone());
    let mut prepared_disc_path = req.source_disc_path.clone();
    let mut source_cue_path: Option<PathBuf> = None;
    let mut output_disc_path: Option<PathBuf> = None;
    let mut resolved_title_id = req.explicit_title_id.clone();
    let mut resolved_install_path = req.target_dir.clone();
    let mut resolved_install_kind = default_install_kind(target.target_kind).to_string();

    let in_progress_id = store.upsert_installation(&NewInstallation {
        game_id: game.id.clone(),
        target_id: target.id.clone(),
        install_path: req.target_dir.to_string_lossy().to_string(),
        install_kind: resolved_install_kind.clone(),
        status: "in_progress".to_string(),
        installed_tag: game.latest_release.tag.clone(),
        installed_version: game.latest_release.version.clone(),
        installed_asset: Some(req.asset_name.clone()),
        installed_sha256: Some(req.asset_sha256.clone()),
        title_id: resolved_title_id.clone(),
        mod_folder_name: target
            .switch_meta
            .as_ref()
            .map(|m| m.mod_folder_name.clone()),
        source_disc_path: req
            .source_disc_path
            .as_ref()
            .map(|p| p.to_string_lossy().to_string()),
        output_disc_path: None,
    })?;

    let execution: Result<()> = async {
        for step in &target.pipeline {
            match step {
                StepSpec::PreflightCheck {
                    require_files,
                    min_free_bytes: _,
                } => {
                    for rel in require_files {
                        let check_path = req.target_dir.join(rel);
                        if !check_path.exists() {
                            return Err(CoreError::PreflightFailed(format!(
                                "required file missing: {}",
                                check_path.display()
                            )));
                        }
                    }
                    emit("Preflight check passed.".to_string());
                }
                StepSpec::BackupFiles { paths } => {
                    for rel in paths {
                        let src = req.target_dir.join(rel);
                        if !src.is_file() {
                            continue;
                        }
                        let dst = backup_dir.join(rel);
                        if let Some(parent) = dst.parent() {
                            fs::create_dir_all(parent)?;
                        }
                        if !dst.exists() {
                            fs::copy(&src, &dst)?;
                        }
                        let normalized = rel.replace('\\', "/");
                        journal.records.push(InstalledFileRecord {
                            rel_path: normalized.clone(),
                            action: "overwritten".to_string(),
                            file_sha256: None,
                            backup_relpath: Some(normalized),
                        });
                    }
                    emit("Backup completed.".to_string());
                }
                StepSpec::ExtractToStaging { strip_components } => {
                    let mut last_pct = 0usize;
                    let count = extract_archive_with_progress(
                        &req.archive_path,
                        &staging_dir,
                        *strip_components,
                        |cur, total, name| {
                            if total > 0 {
                                let pct = (cur * 100) / total;
                                if pct >= last_pct + 4 || cur == total || cur == 1 {
                                    last_pct = pct;
                                    emit(format!("[progress:extract:{cur}/{total}] {name}"));
                                }
                            } else if cur == 1 || cur % 10 == 0 {
                                emit(format!("[progress:extract:{cur}/0] {name}"));
                            }
                        },
                    )?
                    .len();
                    emit(format!("Extracted {count} files to staging."));
                }
                StepSpec::CopyTree {
                    source_subdir,
                    dest_subdir,
                    exclude_globs,
                } => {
                    let src_root = match source_subdir {
                        Some(sub) => staging_dir.join(sub),
                        None => staging_dir.clone(),
                    };
                    let dest_root = match dest_subdir {
                        Some(sub) => req.target_dir.join(sub),
                        None => req.target_dir.clone(),
                    };
                    let mut glob_builder = GlobSetBuilder::new();
                    for pat in exclude_globs {
                        if let Ok(g) = Glob::new(pat) {
                            glob_builder.add(g);
                        }
                    }
                    let excludes = glob_builder
                        .build()
                        .map_err(|e| CoreError::InvalidCatalog(e.to_string()))?;

                    let mut new_rels = BTreeSet::new();
                    for entry in WalkDir::new(&src_root).into_iter().filter_map(|e| e.ok()) {
                        let rel = entry.path().strip_prefix(&src_root).unwrap_or(entry.path());
                        if rel.as_os_str().is_empty() || excludes.is_match(rel) {
                            continue;
                        }
                        let dest = dest_root.join(rel);
                        if entry.file_type().is_dir() {
                            fs::create_dir_all(&dest)?;
                            continue;
                        }
                        if !entry.file_type().is_file() {
                            continue;
                        }
                        if let Some(parent) = dest.parent() {
                            fs::create_dir_all(parent)?;
                        }

                        let receipt_rel = dest
                            .strip_prefix(&req.target_dir)
                            .unwrap_or(&dest)
                            .to_string_lossy()
                            .replace('\\', "/");
                        new_rels.insert(receipt_rel.clone());

                        let (action, backup_rel) = if dest.exists() {
                            let b_path = backup_dir.join(&receipt_rel);
                            if let Some(parent) = b_path.parent() {
                                fs::create_dir_all(parent)?;
                            }
                            if !b_path.exists() {
                                fs::copy(&dest, &b_path)?;
                            }
                            ("overwritten".to_string(), Some(receipt_rel.clone()))
                        } else {
                            ("created".to_string(), None)
                        };

                        fs::copy(entry.path(), &dest)?;
                        let hash = hex::encode(Sha256::digest(fs::read(&dest)?));
                        journal.records.push(InstalledFileRecord {
                            rel_path: receipt_rel,
                            action,
                            file_sha256: Some(hash),
                            backup_relpath: backup_rel,
                        });
                    }

                    for old in &previous_receipt {
                        if !new_rels.contains(&old.rel_path) {
                            let old_path = req.target_dir.join(&old.rel_path);
                            if old.action == "overwritten" {
                                if let Some(b_rel) = &old.backup_relpath {
                                    let b_file = backup_dir.join(b_rel);
                                    if b_file.is_file() {
                                        let _ = fs::copy(&b_file, &old_path);
                                    }
                                }
                            } else if old_path.is_file() {
                                let _ = fs::remove_file(&old_path);
                            }
                        }
                    }
                    emit(format!("Copied {} files to target.", new_rels.len()));
                }
                StepSpec::SwitchLayeredfsInstall { source_subdir } => {
                    let meta = target.switch_meta.as_ref().ok_or_else(|| {
                        CoreError::InvalidCatalog("switch step missing switch_meta".to_string())
                    })?;
                    let sw_out = install_switch_mod(
                        &req.target_dir,
                        meta,
                        req.explicit_title_id.as_deref(),
                        &staging_dir,
                        source_subdir.as_deref(),
                        &backup_dir,
                        &previous_receipt,
                    )?;
                    resolved_install_kind = sw_out.layout.install_kind_str().to_string();
                    resolved_title_id = Some(sw_out.title_id.clone());
                    resolved_install_path = sw_out.mod_root_path.clone();
                    journal.records = sw_out.files;
                    emit(format!(
                        "Installed Switch mod for TitleID {} at {}",
                        sw_out.title_id,
                        sw_out.mod_root_path.display()
                    ));
                }
                StepSpec::PrepareDiscImage { decompress_cso: flag } => {
                    let src = prepared_disc_path.as_ref().ok_or_else(|| {
                        CoreError::PreflightFailed("no source disc image selected".to_string())
                    })?;
                    let ext = src
                        .extension()
                        .and_then(|s| s.to_str())
                        .unwrap_or("")
                        .to_ascii_lowercase();

                    if ext == "cso" && (*flag || target.disc_meta.as_ref().is_some_and(|d| d.decompress_cso)) {
                        let iso_path = staging_dir.join("source_decompressed.iso");
                        let bytes = decompress_cso(src, &iso_path)?;
                        emit(format!("Decompressed CSO to ISO ({bytes} bytes)."));
                        prepared_disc_path = Some(iso_path);
                    } else if ext == "cue" {
                        let tracks = parse_cue_files(src)?;
                        let track_idx = target
                            .disc_meta
                            .as_ref()
                            .and_then(|d| d.patch_track_index)
                            .unwrap_or(1);
                        let track = tracks
                            .iter()
                            .find(|t| t.index == track_idx)
                            .ok_or_else(|| {
                                CoreError::Patch(format!("track {track_idx} not found in CUE"))
                            })?;
                        let cue_parent = src.parent().unwrap_or_else(|| Path::new("."));
                        source_cue_path = Some(src.clone());
                        prepared_disc_path = Some(cue_parent.join(&track.filename));
                        emit(format!("Resolved CUE track {track_idx}: {}", track.filename));
                    }
                }
                StepSpec::VerifySourceDisc { allow_override } => {
                    let meta = target.disc_meta.as_ref().ok_or_else(|| {
                        CoreError::InvalidCatalog("verify_source_disc missing disc_meta".to_string())
                    })?;
                    let src = prepared_disc_path.as_ref().ok_or_else(|| {
                        CoreError::PreflightFailed("no source disc image selected".to_string())
                    })?;
                    let hashes = compute_disc_hashes(src)?;
                    match verify_source_disc(&hashes, meta) {
                        Ok(matched) => emit(format!("Verified source disc: {}", matched.label)),
                        Err(err) if *allow_override => {
                            emit(format!("Warning (override enabled): {err}"));
                        }
                        Err(err) => return Err(err),
                    }
                }
                StepSpec::ApplyBinaryPatch { format, patch_glob } => {
                    let meta = target.disc_meta.as_ref().ok_or_else(|| {
                        CoreError::InvalidCatalog("apply_binary_patch missing disc_meta".to_string())
                    })?;
                    let src = prepared_disc_path.as_ref().ok_or_else(|| {
                        CoreError::PreflightFailed("no source disc image selected".to_string())
                    })?;
                    let patch_file = find_first_matching_file(&staging_dir, patch_glob)?;
                    let out_dir = req
                        .output_disc_dir
                        .clone()
                        .or_else(|| req.source_disc_path.as_ref().and_then(|p| p.parent().map(Path::to_path_buf)))
                        .unwrap_or_else(|| req.target_dir.clone());

                    let out_name = meta
                        .output_naming
                        .replace("{title}", &game.title)
                        .replace("{version}", &game.latest_release.version);
                    let out_file = out_dir.join(&out_name);
                    apply_binary_patch(*format, src, &patch_file, &out_file)?;

                    if let Some(ref expected_out) = meta.expected_output_sha256 {
                        let out_hashes = compute_disc_hashes(&out_file)?;
                        if !out_hashes.sha256.eq_ignore_ascii_case(expected_out) {
                            let _ = fs::remove_file(&out_file);
                            return Err(CoreError::ChecksumMismatch {
                                asset: out_name,
                                expected: expected_out.clone(),
                                actual: out_hashes.sha256,
                            });
                        }
                    }

                    if let Some(ref cue_in) = source_cue_path {
                        let cue_out = out_file.with_extension("cue");
                        let track_idx = meta.patch_track_index.unwrap_or(1);
                        let bin_name = out_file
                            .file_name()
                            .and_then(|s| s.to_str())
                            .unwrap_or(&out_name);
                        if let Ok(tracks) = parse_cue_files(cue_in) {
                            let src_parent = cue_in.parent().unwrap_or_else(|| Path::new("."));
                            let dst_parent = cue_out.parent().unwrap_or_else(|| Path::new("."));
                            for tr in tracks {
                                if tr.index == track_idx {
                                    continue;
                                }
                                let src_track = src_parent.join(&tr.filename);
                                let dst_track = dst_parent.join(&tr.filename);
                                if src_track.is_file() && src_track != dst_track && !dst_track.exists() {
                                    fs::copy(&src_track, &dst_track)?;
                                    emit(format!("Copied companion CUE track: {}", tr.filename));
                                }
                            }
                        }
                        rewrite_cue_sheet(cue_in, &cue_out, track_idx, bin_name)?;
                        emit(format!("Generated CUE sheet: {}", cue_out.display()));
                    }

                    if let Some(prev) = &existing_install
                        && let Some(prev_out) = &prev.output_disc_path
                    {
                        let prev_out_path = Path::new(prev_out);
                        if prev_out_path != out_file
                            && Some(prev_out_path) != req.source_disc_path.as_deref()
                            && prev_out_path.is_file()
                        {
                            let _ = fs::remove_file(prev_out_path);
                            let prev_cue = prev_out_path.with_extension("cue");
                            if prev_cue.is_file() {
                                let _ = fs::remove_file(prev_cue);
                            }
                            emit(format!("Removed superseded output image: {}", prev_out_path.display()));
                        }
                    }

                    output_disc_path = Some(out_file.clone());
                    resolved_install_path = out_file.clone();
                    emit(format!("Patched output written to {}", out_file.display()));
                }
                StepSpec::RunExternalPatcher {
                    executable,
                    args,
                    cwd,
                    allow_wine_fallback,
                    timeout_secs,
                } => {
                    let (prog, mut final_args) = resolve_patcher_command(
                        &staging_dir,
                        executable,
                        &req.host_key,
                        *allow_wine_fallback,
                        req.wine_command.as_deref(),
                        req.bundled_bin_dir.as_deref(),
                    )?;

                    let out_disc_str = output_disc_path
                        .as_ref()
                        .map(|p| p.to_string_lossy().to_string())
                        .unwrap_or_default();
                    let src_disc_str = prepared_disc_path
                        .as_ref()
                        .map(|p| p.to_string_lossy().to_string())
                        .unwrap_or_default();
                    let tid_str = resolved_title_id.clone().unwrap_or_default();

                    for arg in args.iter().chain(req.extra_cli_args.iter()) {
                        let expanded = arg
                            .replace("{target_dir}", &req.target_dir.to_string_lossy())
                            .replace("{staging_dir}", &staging_dir.to_string_lossy())
                            .replace("{source_disc}", &src_disc_str)
                            .replace("{output_disc}", &out_disc_str)
                            .replace("{title_id}", &tid_str)
                            .replace("{title}", &game.title)
                            .replace("{version}", &game.latest_release.version);
                        final_args.push(expanded);
                    }

                    let work_dir = match cwd {
                        Some(sub) => {
                            let expanded = sub
                                .replace("{staging_dir}", &staging_dir.to_string_lossy())
                                .replace("{target_dir}", &req.target_dir.to_string_lossy());
                            let candidate = PathBuf::from(&expanded);
                            if candidate.is_absolute() {
                                candidate
                            } else {
                                staging_dir.join(candidate)
                            }
                        }
                        None => staging_dir.clone(),
                    };

                    emit(format!("Running external patcher: {}", prog.display()));
                    run_process_logged(
                        &prog,
                        &final_args,
                        &work_dir,
                        Duration::from_secs(timeout_secs.unwrap_or(1800)),
                        &mut emit,
                    )
                    .await?;
                }
                StepSpec::VerifyPostInstall {
                    expect_files,
                    expected_sha256,
                } => {
                    for rel in expect_files {
                        let p = resolved_install_path.join(rel);
                        if !p.exists() {
                            return Err(CoreError::PreflightFailed(format!(
                                "post-install file missing: {}",
                                p.display()
                            )));
                        }
                    }
                    if let Some(expected) = expected_sha256
                        && let Some(ref out_file) = output_disc_path
                    {
                        let hashes = compute_disc_hashes(out_file)?;
                        if !hashes.sha256.eq_ignore_ascii_case(expected) {
                            return Err(CoreError::ChecksumMismatch {
                                asset: out_file.display().to_string(),
                                expected: expected.clone(),
                                actual: hashes.sha256,
                            });
                        }
                    }
                    emit("Post-install verification passed.".to_string());
                }
            }
        }
        Ok(())
    }
    .await;

    let _ = fs::remove_dir_all(&staging_dir);

    if let Err(err) = execution {
        journal.rollback();
        if let Some(prev) = existing_install {
            let _ = store.upsert_installation(&NewInstallation {
                game_id: prev.game_id,
                target_id: prev.target_id,
                install_path: prev.install_path,
                install_kind: prev.install_kind,
                status: prev.status,
                installed_tag: prev.installed_tag,
                installed_version: prev.installed_version,
                installed_asset: prev.installed_asset,
                installed_sha256: prev.installed_sha256,
                title_id: prev.title_id,
                mod_folder_name: prev.mod_folder_name,
                source_disc_path: prev.source_disc_path,
                output_disc_path: prev.output_disc_path,
            });
        } else {
            let _ = store.delete_installation(in_progress_id);
        }
        return Err(err);
    }

    if resolved_install_path != req.target_dir {
        let _ = store.delete_installation(in_progress_id);
        if let Some(prev) = &existing_install
            && prev.install_path != resolved_install_path.to_string_lossy()
        {
            let _ = store.delete_installation(prev.id);
        }
    }

    let final_id = store.upsert_installation(&NewInstallation {
        game_id: game.id.clone(),
        target_id: target.id.clone(),
        install_path: resolved_install_path.to_string_lossy().to_string(),
        install_kind: resolved_install_kind,
        status: "installed".to_string(),
        installed_tag: game.latest_release.tag.clone(),
        installed_version: game.latest_release.version.clone(),
        installed_asset: Some(req.asset_name.clone()),
        installed_sha256: Some(req.asset_sha256.clone()),
        title_id: resolved_title_id.clone(),
        mod_folder_name: target
            .switch_meta
            .as_ref()
            .map(|m| m.mod_folder_name.clone()),
        source_disc_path: req
            .source_disc_path
            .as_ref()
            .map(|p| p.to_string_lossy().to_string()),
        output_disc_path: output_disc_path
            .as_ref()
            .map(|p| p.to_string_lossy().to_string()),
    })?;

    store.replace_installed_files(final_id, &journal.records)?;

    Ok(InstallResult {
        installation_id: final_id,
        install_path: resolved_install_path,
        output_disc_path,
        title_id: resolved_title_id,
        files_written: journal.records.len(),
        logs,
    })
}

pub fn uninstall_installation(
    installation_id: i64,
    store: &StateStore,
    backups_root: &Path,
) -> Result<()> {
    let record = store
        .list_installations()?
        .into_iter()
        .find(|i| i.id == installation_id)
        .ok_or_else(|| CoreError::NotFound(format!("installation {installation_id}")))?;

    let backup_dir = backups_root.join(format!("{}_{}", record.game_id, record.target_id));
    let install_path = PathBuf::from(&record.install_path);

    match record.install_kind.as_str() {
        "switch_emu_yuzu" | "switch_emu_ryujinx" | "switch_emu_custom" => {
            if install_path.is_dir() {
                fs::remove_dir_all(&install_path)?;
            }
        }
        "switch_saf" | "pc_dir_saf" => {}
        "disc_image" | "rom_file" => {
            if let Some(out) = &record.output_disc_path {
                let out_path = Path::new(out);
                if out_path.is_file() {
                    fs::remove_file(out_path)?;
                }
                let cue_path = out_path.with_extension("cue");
                if cue_path.is_file() {
                    let _ = fs::remove_file(cue_path);
                }
            }
        }
        _ => {
            let files = store.list_installed_files(installation_id)?;
            for f in files.iter().rev() {
                let target_file = install_path.join(&f.rel_path);
                if f.action == "overwritten" {
                    if let Some(b_rel) = &f.backup_relpath {
                        let backup_file = backup_dir.join(b_rel);
                        if backup_file.is_file() {
                            fs::copy(&backup_file, &target_file)?;
                        }
                    }
                } else if target_file.is_file() {
                    let _ = fs::remove_file(&target_file);
                }
            }
            if backup_dir.is_dir() {
                let _ = fs::remove_dir_all(&backup_dir);
            }
        }
    }

    store.delete_installation(installation_id)?;
    Ok(())
}

pub fn recover_interrupted_installation(
    installation_id: i64,
    store: &StateStore,
    backups_root: &Path,
) -> Result<()> {
    let record = store
        .list_installations()?
        .into_iter()
        .find(|i| i.id == installation_id)
        .ok_or_else(|| CoreError::NotFound(format!("installation {installation_id}")))?;

    if record.status != "rollback_needed" && record.status != "in_progress" {
        return Ok(());
    }

    let backup_dir = backups_root.join(format!("{}_{}", record.game_id, record.target_id));
    let install_path = PathBuf::from(&record.install_path);
    let files = store.list_installed_files(installation_id)?;

    for f in files.iter().rev() {
        let target_file = install_path.join(&f.rel_path);
        if f.action == "overwritten" {
            if let Some(b_rel) = &f.backup_relpath {
                let backup_file = backup_dir.join(b_rel);
                if backup_file.is_file() {
                    let _ = fs::copy(&backup_file, &target_file);
                }
            }
        } else if target_file.is_file() {
            let _ = fs::remove_file(&target_file);
        }
    }

    if backup_dir.is_dir() {
        let _ = fs::remove_dir_all(&backup_dir);
    }
    store.delete_installation(installation_id)?;
    Ok(())
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SafPreparedPayload {
    pub payload_dir: PathBuf,
    pub require_files: Vec<String>,
    pub dest_subdir: Option<String>,
    pub mod_folder_name: Option<String>,
    pub previous_rel_paths: Vec<String>,
    pub new_rel_paths: Vec<String>,
}

pub fn prepare_saf_payload(
    game: &GameEntry,
    target: &TargetEntry,
    archive_path: &Path,
    tree_uri: &str,
    store: &StateStore,
    staging_root: &Path,
) -> Result<SafPreparedPayload> {
    prepare_saf_payload_with_progress(
        game,
        target,
        archive_path,
        tree_uri,
        store,
        staging_root,
        |_, _, _| {},
    )
}

pub fn prepare_saf_payload_with_progress<F>(
    game: &GameEntry,
    target: &TargetEntry,
    archive_path: &Path,
    tree_uri: &str,
    store: &StateStore,
    staging_root: &Path,
    mut on_extract_progress: F,
) -> Result<SafPreparedPayload>
where
    F: FnMut(usize, usize, &str),
{
    let raw_staging = staging_root.join(format!("saf_raw_{}_{}", game.id, target.id));
    let out_staging = staging_root.join(format!("saf_out_{}_{}", game.id, target.id));
    if raw_staging.exists() {
        fs::remove_dir_all(&raw_staging)?;
    }
    if out_staging.exists() {
        fs::remove_dir_all(&out_staging)?;
    }
    fs::create_dir_all(&raw_staging)?;
    fs::create_dir_all(&out_staging)?;

    let mut require_files = Vec::new();
    let mut strip_components = 0usize;
    let mut copy_source_subdir: Option<String> = None;
    let mut copy_dest_subdir: Option<String> = None;
    let mut copy_excludes: Vec<String> = Vec::new();
    let mut switch_source_subdir: Option<String> = None;

    for step in &target.pipeline {
        match step {
            StepSpec::PreflightCheck {
                require_files: reqs,
                ..
            } => require_files.extend(reqs.iter().cloned()),
            StepSpec::ExtractToStaging { strip_components: sc } => strip_components = *sc,
            StepSpec::CopyTree {
                source_subdir,
                dest_subdir,
                exclude_globs,
            } => {
                copy_source_subdir = source_subdir.clone();
                copy_dest_subdir = dest_subdir.clone();
                copy_excludes = exclude_globs.clone();
            }
            StepSpec::SwitchLayeredfsInstall { source_subdir } => {
                switch_source_subdir = source_subdir.clone();
            }
            _ => {}
        }
    }

    extract_archive_with_progress(
        archive_path,
        &raw_staging,
        strip_components,
        &mut on_extract_progress,
    )?;

    let mut new_rel_paths = Vec::new();
    match target.target_kind {
        TargetKind::SwitchLayeredfs => {
            let payload =
                crate::switch::normalize_mod_payload(&raw_staging, switch_source_subdir.as_deref())?;
            for entry in WalkDir::new(&payload.contents_root)
                .into_iter()
                .filter_map(|e| e.ok())
            {
                if !entry.file_type().is_file() {
                    continue;
                }
                let rel = entry
                    .path()
                    .strip_prefix(&payload.contents_root)
                    .unwrap_or(entry.path());
                let dest = out_staging.join(rel);
                if let Some(parent) = dest.parent() {
                    fs::create_dir_all(parent)?;
                }
                fs::copy(entry.path(), &dest)?;
                new_rel_paths.push(rel.to_string_lossy().replace('\\', "/"));
            }
            if let Some(patches_dir) = &payload.exefs_patches_dir {
                for entry in WalkDir::new(patches_dir).into_iter().filter_map(|e| e.ok()) {
                    if !entry.file_type().is_file() {
                        continue;
                    }
                    let rel = entry.path().strip_prefix(patches_dir).unwrap_or(entry.path());
                    let rel_exefs = PathBuf::from("exefs").join(rel);
                    let dest = out_staging.join(&rel_exefs);
                    if let Some(parent) = dest.parent() {
                        fs::create_dir_all(parent)?;
                    }
                    fs::copy(entry.path(), &dest)?;
                    new_rel_paths.push(rel_exefs.to_string_lossy().replace('\\', "/"));
                }
            }
        }
        TargetKind::PcDir => {
            let src_root = match &copy_source_subdir {
                Some(sub) => raw_staging.join(sub),
                None => raw_staging.clone(),
            };
            let mut glob_builder = GlobSetBuilder::new();
            for pat in &copy_excludes {
                if let Ok(g) = Glob::new(pat) {
                    glob_builder.add(g);
                }
            }
            let excludes = glob_builder
                .build()
                .map_err(|e| CoreError::InvalidCatalog(e.to_string()))?;

            for entry in WalkDir::new(&src_root).into_iter().filter_map(|e| e.ok()) {
                let rel = entry.path().strip_prefix(&src_root).unwrap_or(entry.path());
                if rel.as_os_str().is_empty() || excludes.is_match(rel) || !entry.file_type().is_file() {
                    continue;
                }
                let dest = out_staging.join(rel);
                if let Some(parent) = dest.parent() {
                    fs::create_dir_all(parent)?;
                }
                fs::copy(entry.path(), &dest)?;
                let rel_str = match &copy_dest_subdir {
                    Some(sub) => format!("{}/{}", sub.trim_matches('/'), rel.to_string_lossy().replace('\\', "/")),
                    None => rel.to_string_lossy().replace('\\', "/"),
                };
                new_rel_paths.push(rel_str);
            }
        }
        _ => {
            return Err(CoreError::InvalidCatalog(
                "SAF directory sync is only supported for Switch and PC drop-in targets".to_string(),
            ));
        }
    }

    let previous_rel_paths = store
        .list_installations()?
        .into_iter()
        .find(|i| i.game_id == game.id && i.target_id == target.id && i.install_path == tree_uri)
        .map(|prev| {
            store
                .list_installed_files(prev.id)
                .unwrap_or_default()
                .into_iter()
                .map(|f| f.rel_path)
                .collect::<Vec<_>>()
        })
        .unwrap_or_default();

    Ok(SafPreparedPayload {
        payload_dir: out_staging,
        require_files,
        dest_subdir: copy_dest_subdir,
        mod_folder_name: target.switch_meta.as_ref().map(|m| m.mod_folder_name.clone()),
        previous_rel_paths,
        new_rel_paths,
    })
}

fn default_install_kind(kind: TargetKind) -> &'static str {
    match kind {
        TargetKind::SwitchLayeredfs => "switch_emu_yuzu",
        TargetKind::DiscImage => "disc_image",
        TargetKind::RomFile => "rom_file",
        TargetKind::PcDir => "pc_dir",
    }
}

fn find_first_matching_file(root: &Path, pattern: &str) -> Result<PathBuf> {
    let matcher = Glob::new(pattern)
        .map_err(|e| CoreError::InvalidCatalog(e.to_string()))?
        .compile_matcher();

    for entry in WalkDir::new(root).into_iter().filter_map(|e| e.ok()) {
        if !entry.file_type().is_file() {
            continue;
        }
        let rel = entry.path().strip_prefix(root).unwrap_or(entry.path());
        if matcher.is_match(rel)
            || entry
                .file_name()
                .to_str()
                .is_some_and(|name| matcher.is_match(name))
        {
            return Ok(entry.path().to_path_buf());
        }
    }

    Err(CoreError::NotFound(format!(
        "no file matching '{pattern}' in {}",
        root.display()
    )))
}

fn resolve_patcher_command(
    staging_dir: &Path,
    executable_map: &std::collections::BTreeMap<String, String>,
    host_key: &str,
    allow_wine_fallback: bool,
    wine_command: Option<&str>,
    bundled_bin_dir: Option<&Path>,
) -> Result<(PathBuf, Vec<String>)> {
    if let Some(pattern) = executable_map.get(host_key) {
        if let Some(bundled_name) = pattern.strip_prefix("bundled:") {
            let dir = bundled_bin_dir.ok_or_else(|| {
                CoreError::UnsupportedHost(format!(
                    "bundled helper '{bundled_name}' is unavailable on this build"
                ))
            })?;
            let bin = dir.join(bundled_name);
            if !bin.is_file() {
                return Err(CoreError::NotFound(format!(
                    "bundled helper '{bundled_name}' was not included in this build"
                )));
            }
            return Ok((bin, Vec::new()));
        }
        let bin = find_first_matching_file(staging_dir, pattern)?;
        ensure_executable(&bin)?;
        return Ok((bin, Vec::new()));
    }

    if host_key.starts_with("linux")
        && allow_wine_fallback
        && let Some(win_pattern) = executable_map.get("windows-x64")
    {
        let exe = find_first_matching_file(staging_dir, win_pattern)?;
        let wine = wine_command
            .filter(|s| !s.trim().is_empty())
            .unwrap_or("wine");
        return Ok((PathBuf::from(wine), vec![exe.to_string_lossy().to_string()]));
    }

    Err(CoreError::UnsupportedHost(format!(
        "no external patcher executable configured for host '{host_key}'"
    )))
}

async fn run_process_logged<F>(
    program: &Path,
    args: &[String],
    cwd: &Path,
    timeout: Duration,
    emit: &mut F,
) -> Result<()>
where
    F: FnMut(String),
{
    let mut cmd = Command::new(program);
    cmd.args(args)
        .current_dir(cwd)
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped());
    if std::env::var_os("HOME").is_none_or(|v| v.is_empty()) {
        cmd.env("HOME", cwd);
        cmd.env("XDG_STATE_HOME", cwd);
    }
    let tmp_missing = std::env::var_os("TMPDIR")
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
        .is_none_or(|p| !p.is_dir());
    if tmp_missing {
        cmd.env("TMPDIR", cwd);
    }
    let mut child = cmd.spawn().map_err(|e| CoreError::ExternalPatcherFailed {
        exit_code: None,
        message: format!(
            "failed to launch '{}' (cwd '{}'): {e}",
            program.display(),
            cwd.display()
        ),
    })?;

    let stdout = child.stdout.take();
    let stderr = child.stderr.take();

    let wait_future = async {
        let out_task = async {
            let mut lines = Vec::new();
            if let Some(out) = stdout {
                let mut reader = BufReader::new(out).lines();
                while let Ok(Some(line)) = reader.next_line().await {
                    lines.push(line);
                }
            }
            lines
        };
        let err_task = async {
            let mut lines = Vec::new();
            if let Some(err) = stderr {
                let mut reader = BufReader::new(err).lines();
                while let Ok(Some(line)) = reader.next_line().await {
                    lines.push(line);
                }
            }
            lines
        };
        let (out_lines, err_lines) = tokio::join!(out_task, err_task);
        let status = child.wait().await?;
        Ok::<_, std::io::Error>((status, out_lines, err_lines))
    };

    let (status, out_lines, err_lines) = tokio::time::timeout(timeout, wait_future)
        .await
        .map_err(|_| CoreError::ExternalPatcherFailed {
            exit_code: None,
            message: format!("timed out after {}s", timeout.as_secs()),
        })??;

    for line in out_lines {
        emit(line);
    }
    for line in &err_lines {
        emit(format!("[stderr] {line}"));
    }

    if !status.success() {
        return Err(CoreError::ExternalPatcherFailed {
            exit_code: status.code(),
            message: err_lines.join("\n"),
        });
    }

    Ok(())
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;
    use std::io::Write;

    use tempfile::tempdir;
    use zip::write::SimpleFileOptions;

    use super::*;
    use crate::catalog::schema::*;

    #[tokio::test]
    async fn pc_copy_upgrades_rolls_back_and_uninstalls_cleanly() {
        let dir = tempdir().unwrap();
        let game_dir = dir.path().join("game");
        fs::create_dir_all(&game_dir).unwrap();
        fs::write(game_dir.join("base.pak"), b"ORIGINAL").unwrap();

        let zip_v1 = dir.path().join("v1.zip");
        {
            let mut zw = zip::ZipWriter::new(fs::File::create(&zip_v1).unwrap());
            zw.start_file("base.pak", SimpleFileOptions::default()).unwrap();
            zw.write_all(b"MOD_V1").unwrap();
            zw.start_file("only_v1.txt", SimpleFileOptions::default()).unwrap();
            zw.write_all(b"temp").unwrap();
            zw.finish().unwrap();
        }

        let mut assets = BTreeMap::new();
        assets.insert(
            "any".to_string(),
            ResolvedAsset {
                name: "v1.zip".to_string(),
                url: "https://github.com/u/g/releases/download/v1/v1.zip".to_string(),
                size_bytes: 10,
                sha256: "a".repeat(64),
            },
        );

        let game = GameEntry {
            id: "pc-game".to_string(),
            title: "PC Game".to_string(),
            sort_title: None,
            cover_url: None,
            tags: vec![],
            summary: LocalizedText::default(),
            description: LocalizedText::default(),
            homepage_url: None,
            latest_release: ReleaseInfo {
                tag: "v1.0".to_string(),
                version: "1.0".to_string(),
                published_at: String::new(),
                release_url: String::new(),
                changelog: LocalizedText::default(),
            },
            targets: vec![TargetEntry {
                id: "pc".to_string(),
                target_kind: TargetKind::PcDir,
                platform_badge: PlatformBadge::Pc,
                label: LocalizedText::default(),
                supported_hosts: vec![HostOs::Linux],
                resolved_assets: assets,
                switch_meta: None,
                disc_meta: None,
                pc_meta: None,
                android_notes: None,
                optional_patches: vec![],
                cli_options: vec![],
                pipeline: vec![
                    StepSpec::PreflightCheck {
                        require_files: vec!["base.pak".to_string()],
                        min_free_bytes: None,
                    },
                    StepSpec::ExtractToStaging { strip_components: 0 },
                    StepSpec::CopyTree {
                        source_subdir: None,
                        dest_subdir: None,
                        exclude_globs: vec![],
                    },
                ],
            }],
        };

        let store = StateStore::open_in_memory().unwrap();
        let req = InstallRequest {
            archive_path: zip_v1,
            asset_name: "v1.zip".to_string(),
            asset_sha256: "a".repeat(64),
            target_dir: game_dir.clone(),
            source_disc_path: None,
            output_disc_dir: None,
            explicit_title_id: None,
            host_key: "linux-x64".to_string(),
            wine_command: None,
            bundled_bin_dir: None,
            extra_cli_args: vec![],
        };

        let res = run_install_pipeline(
            &game,
            &game.targets[0],
            &req,
            &store,
            &dir.path().join("staging"),
            &dir.path().join("backups"),
            |_| {},
        )
        .await
        .unwrap();

        assert_eq!(fs::read(game_dir.join("base.pak")).unwrap(), b"MOD_V1");
        assert!(game_dir.join("only_v1.txt").is_file());

        uninstall_installation(res.installation_id, &store, &dir.path().join("backups")).unwrap();
        assert_eq!(fs::read(game_dir.join("base.pak")).unwrap(), b"ORIGINAL");
        assert!(!game_dir.join("only_v1.txt").exists());
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn runs_external_cli_patcher_from_archive() {
        let dir = tempdir().unwrap();
        let game_dir = dir.path().join("game");
        fs::create_dir_all(&game_dir).unwrap();

        let zip_path = dir.path().join("cli_mod.zip");
        {
            let mut zw = zip::ZipWriter::new(fs::File::create(&zip_path).unwrap());
            zw.start_file("patcher.sh", SimpleFileOptions::default()).unwrap();
            zw.write_all(b"#!/bin/sh\necho patched > \"$2/result.txt\"\necho PATCH_OK\n")
                .unwrap();
            zw.finish().unwrap();
        }

        let mut exec_map = BTreeMap::new();
        exec_map.insert("linux-x64".to_string(), "patcher.sh".to_string());

        let mut assets = BTreeMap::new();
        assets.insert(
            "any".to_string(),
            ResolvedAsset {
                name: "cli_mod.zip".to_string(),
                url: "https://github.com/u/g/releases/download/v1/cli_mod.zip".to_string(),
                size_bytes: 10,
                sha256: "b".repeat(64),
            },
        );

        let game = GameEntry {
            id: "cli-game".to_string(),
            title: "CLI Game".to_string(),
            sort_title: None,
            cover_url: None,
            tags: vec![],
            summary: LocalizedText::default(),
            description: LocalizedText::default(),
            homepage_url: None,
            latest_release: ReleaseInfo {
                tag: "v1.0".to_string(),
                version: "1.0".to_string(),
                published_at: String::new(),
                release_url: String::new(),
                changelog: LocalizedText::default(),
            },
            targets: vec![TargetEntry {
                id: "pc".to_string(),
                target_kind: TargetKind::PcDir,
                platform_badge: PlatformBadge::Pc,
                label: LocalizedText::default(),
                supported_hosts: vec![HostOs::Linux],
                resolved_assets: assets,
                switch_meta: None,
                disc_meta: None,
                pc_meta: None,
                android_notes: None,
                optional_patches: vec![],
                cli_options: vec![],
                pipeline: vec![
                    StepSpec::ExtractToStaging { strip_components: 0 },
                    StepSpec::RunExternalPatcher {
                        executable: exec_map,
                        args: vec!["--dir".to_string(), "{target_dir}".to_string()],
                        cwd: None,
                        allow_wine_fallback: false,
                        timeout_secs: Some(30),
                    },
                    StepSpec::VerifyPostInstall {
                        expect_files: vec!["result.txt".to_string()],
                        expected_sha256: None,
                    },
                ],
            }],
        };

        let store = StateStore::open_in_memory().unwrap();
        let req = InstallRequest {
            archive_path: zip_path,
            asset_name: "cli_mod.zip".to_string(),
            asset_sha256: "b".repeat(64),
            target_dir: game_dir.clone(),
            source_disc_path: None,
            output_disc_dir: None,
            explicit_title_id: None,
            host_key: "linux-x64".to_string(),
            wine_command: None,
            bundled_bin_dir: None,
            extra_cli_args: vec![],
        };

        let res = run_install_pipeline(
            &game,
            &game.targets[0],
            &req,
            &store,
            &dir.path().join("staging"),
            &dir.path().join("backups"),
            |_| {},
        )
        .await
        .unwrap();

        assert!(res.logs.iter().any(|l| l.contains("PATCH_OK")));
        assert_eq!(
            fs::read_to_string(game_dir.join("result.txt")).unwrap().trim(),
            "patched"
        );
    }

    #[tokio::test]
    async fn psp_disc_xdelta_install_upgrade_and_uninstall_preserves_original() {
        use oxidelta::compress::encoder::{self, CompressOptions};

        let dir = tempdir().unwrap();
        let src_dir = dir.path().join("isos");
        let out_dir = dir.path().join("patched");
        fs::create_dir_all(&src_dir).unwrap();
        fs::create_dir_all(&out_dir).unwrap();

        let orig_iso = src_dir.join("sol.iso");
        let mut orig_bytes = vec![0u8; 4096];
        orig_bytes[64..74].copy_from_slice(b"NPJH-50636");
        orig_bytes[512..520].copy_from_slice(b"ORIGTEXT");
        fs::write(&orig_iso, &orig_bytes).unwrap();
        let orig_sha = hex::encode(Sha256::digest(&orig_bytes));

        let mut v1_bytes = orig_bytes.clone();
        v1_bytes[512..520].copy_from_slice(b"PL_VER_1");
        let mut delta_v1 = Vec::new();
        encoder::encode_all(&mut delta_v1, &orig_bytes, &v1_bytes, CompressOptions::default())
            .unwrap();
        let zip_v1 = dir.path().join("sol_v1.zip");
        {
            let mut zw = zip::ZipWriter::new(fs::File::create(&zip_v1).unwrap());
            zw.start_file("sol_v1.xdelta", SimpleFileOptions::default()).unwrap();
            zw.write_all(&delta_v1).unwrap();
            zw.finish().unwrap();
        }

        let mut v2_bytes = orig_bytes.clone();
        v2_bytes[512..520].copy_from_slice(b"PL_VER_2");
        let mut delta_v2 = Vec::new();
        encoder::encode_all(&mut delta_v2, &orig_bytes, &v2_bytes, CompressOptions::default())
            .unwrap();
        let zip_v2 = dir.path().join("sol_v2.zip");
        {
            let mut zw = zip::ZipWriter::new(fs::File::create(&zip_v2).unwrap());
            zw.start_file("sol_v2.xdelta", SimpleFileOptions::default()).unwrap();
            zw.write_all(&delta_v2).unwrap();
            zw.finish().unwrap();
        }

        let make_game = |ver: &str, sha: &str| {
            let mut assets = BTreeMap::new();
            assets.insert(
                "any".to_string(),
                ResolvedAsset {
                    name: format!("sol_{ver}.zip"),
                    url: format!("https://github.com/u/s/releases/download/v{ver}/sol_{ver}.zip"),
                    size_bytes: 100,
                    sha256: sha.to_string(),
                },
            );
            GameEntry {
                id: "example-psp".to_string(),
                title: "Example PSP Game".to_string(),
                sort_title: None,
                cover_url: None,
                tags: vec![],
                summary: LocalizedText::default(),
                description: LocalizedText::default(),
                homepage_url: None,
                latest_release: ReleaseInfo {
                    tag: format!("v{ver}"),
                    version: ver.to_string(),
                    published_at: String::new(),
                    release_url: String::new(),
                    changelog: LocalizedText::default(),
                },
                targets: vec![TargetEntry {
                    id: "psp-iso".to_string(),
                    target_kind: TargetKind::DiscImage,
                    platform_badge: PlatformBadge::Psp,
                    label: LocalizedText::default(),
                    supported_hosts: vec![HostOs::Linux, HostOs::Android],
                    resolved_assets: assets,
                    switch_meta: None,
                    disc_meta: Some(DiscMeta {
                        console: "psp".to_string(),
                        accepted_extensions: vec![".iso".to_string()],
                        decompress_cso: false,
                        cue_mode: None,
                        patch_track_index: None,
                        valid_dumps: vec![ValidDump {
                            label: "JP Redump".to_string(),
                            disc_id: Some("NPJH-50636".to_string()),
                            sha256: Some(orig_sha.clone()),
                            md5: None,
                            crc32: None,
                        }],
                        output_naming: "{title} [PL {version}].iso".to_string(),
                        expected_output_sha256: None,
                    }),
                    pc_meta: None,
                    android_notes: None,
                    optional_patches: vec![],
                    cli_options: vec![],
                    pipeline: vec![
                        StepSpec::ExtractToStaging { strip_components: 0 },
                        StepSpec::PrepareDiscImage { decompress_cso: false },
                        StepSpec::VerifySourceDisc { allow_override: false },
                        StepSpec::ApplyBinaryPatch {
                            format: BinaryPatchFormat::Xdelta3,
                            patch_glob: "*.xdelta".to_string(),
                        },
                    ],
                }],
            }
        };

        let store = StateStore::open_in_memory().unwrap();
        let g1 = make_game("1.0", &"1".repeat(64));
        let res1 = run_install_pipeline(
            &g1,
            &g1.targets[0],
            &InstallRequest {
                archive_path: zip_v1,
                asset_name: "sol_1.0.zip".to_string(),
                asset_sha256: "1".repeat(64),
                target_dir: out_dir.clone(),
                source_disc_path: Some(orig_iso.clone()),
                output_disc_dir: Some(out_dir.clone()),
                explicit_title_id: None,
                host_key: "linux-x64".to_string(),
                wine_command: None,
                bundled_bin_dir: None,
            extra_cli_args: vec![],
            },
            &store,
            &dir.path().join("staging"),
            &dir.path().join("backups"),
            |_| {},
        )
        .await
        .unwrap();

        let out_v1 = res1.output_disc_path.unwrap();
        assert_eq!(fs::read(&out_v1).unwrap(), v1_bytes);
        assert_eq!(fs::read(&orig_iso).unwrap(), orig_bytes);

        let g2 = make_game("1.1", &"2".repeat(64));
        let res2 = run_install_pipeline(
            &g2,
            &g2.targets[0],
            &InstallRequest {
                archive_path: zip_v2,
                asset_name: "sol_1.1.zip".to_string(),
                asset_sha256: "2".repeat(64),
                target_dir: out_dir.clone(),
                source_disc_path: Some(orig_iso.clone()),
                output_disc_dir: Some(out_dir.clone()),
                explicit_title_id: None,
                host_key: "linux-x64".to_string(),
                wine_command: None,
                bundled_bin_dir: None,
            extra_cli_args: vec![],
            },
            &store,
            &dir.path().join("staging"),
            &dir.path().join("backups"),
            |_| {},
        )
        .await
        .unwrap();

        let out_v2 = res2.output_disc_path.unwrap();
        assert_eq!(fs::read(&out_v2).unwrap(), v2_bytes);
        assert!(!out_v1.exists());
        assert_eq!(store.list_installations().unwrap().len(), 1);

        uninstall_installation(res2.installation_id, &store, &dir.path().join("backups")).unwrap();
        assert!(!out_v2.exists());
        assert!(orig_iso.is_file());
    }

    #[tokio::test]
    async fn ps1_multitrack_cue_patches_track1_and_copies_audio_track() {
        let dir = tempdir().unwrap();
        let src_dir = dir.path().join("ps1_orig");
        let out_dir = dir.path().join("ps1_out");
        fs::create_dir_all(&src_dir).unwrap();
        fs::create_dir_all(&out_dir).unwrap();

        let track1 = b"DATA_TRACK_ORIG!".to_vec();
        let track2 = b"AUDIO_TRACK_2_PCM".to_vec();
        fs::write(src_dir.join("game (Track 1).bin"), &track1).unwrap();
        fs::write(src_dir.join("game (Track 2).bin"), &track2).unwrap();
        let cue_path = src_dir.join("game.cue");
        fs::write(
            &cue_path,
            "FILE \"game (Track 1).bin\" BINARY\n  TRACK 01 MODE2/2352\n    INDEX 01 00:00:00\nFILE \"game (Track 2).bin\" BINARY\n  TRACK 02 AUDIO\n    INDEX 01 00:00:00\n",
        )
        .unwrap();

        let mut ips = b"PATCH".to_vec();
        ips.extend_from_slice(&[0x00, 0x00, 0x0B, 0x00, 0x04]);
        ips.extend_from_slice(b"PL__");
        ips.extend_from_slice(b"EOF");
        let zip_path = dir.path().join("ps1_patch.zip");
        {
            let mut zw = zip::ZipWriter::new(fs::File::create(&zip_path).unwrap());
            zw.start_file("tr.ips", SimpleFileOptions::default()).unwrap();
            zw.write_all(&ips).unwrap();
            zw.finish().unwrap();
        }

        let mut assets = BTreeMap::new();
        assets.insert(
            "any".to_string(),
            ResolvedAsset {
                name: "ps1_patch.zip".to_string(),
                url: "https://github.com/u/p/releases/download/v1/ps1_patch.zip".to_string(),
                size_bytes: 50,
                sha256: "3".repeat(64),
            },
        );
        let game = GameEntry {
            id: "ps1-test".to_string(),
            title: "PS1 Game".to_string(),
            sort_title: None,
            cover_url: None,
            tags: vec![],
            summary: LocalizedText::default(),
            description: LocalizedText::default(),
            homepage_url: None,
            latest_release: ReleaseInfo {
                tag: "v1.0".to_string(),
                version: "1.0".to_string(),
                published_at: String::new(),
                release_url: String::new(),
                changelog: LocalizedText::default(),
            },
            targets: vec![TargetEntry {
                id: "ps1-cue".to_string(),
                target_kind: TargetKind::DiscImage,
                platform_badge: PlatformBadge::Ps1,
                label: LocalizedText::default(),
                supported_hosts: vec![HostOs::Linux, HostOs::Android],
                resolved_assets: assets,
                switch_meta: None,
                disc_meta: Some(DiscMeta {
                    console: "ps1".to_string(),
                    accepted_extensions: vec![".cue".to_string(), ".bin".to_string()],
                    decompress_cso: false,
                    cue_mode: Some(CueMode::MultiTrack),
                    patch_track_index: Some(1),
                    valid_dumps: vec![ValidDump {
                        label: "Track 1".to_string(),
                        disc_id: None,
                        sha256: Some(hex::encode(Sha256::digest(&track1))),
                        md5: None,
                        crc32: None,
                    }],
                    output_naming: "{title} [PL {version}].bin".to_string(),
                    expected_output_sha256: None,
                }),
                pc_meta: None,
                android_notes: None,
                optional_patches: vec![],
                cli_options: vec![],
                pipeline: vec![
                    StepSpec::ExtractToStaging { strip_components: 0 },
                    StepSpec::PrepareDiscImage { decompress_cso: false },
                    StepSpec::VerifySourceDisc { allow_override: false },
                    StepSpec::ApplyBinaryPatch {
                        format: BinaryPatchFormat::Ips,
                        patch_glob: "*.ips".to_string(),
                    },
                ],
            }],
        };

        let store = StateStore::open_in_memory().unwrap();
        let res = run_install_pipeline(
            &game,
            &game.targets[0],
            &InstallRequest {
                archive_path: zip_path,
                asset_name: "ps1_patch.zip".to_string(),
                asset_sha256: "3".repeat(64),
                target_dir: out_dir.clone(),
                source_disc_path: Some(cue_path),
                output_disc_dir: Some(out_dir.clone()),
                explicit_title_id: None,
                host_key: "linux-x64".to_string(),
                wine_command: None,
                bundled_bin_dir: None,
            extra_cli_args: vec![],
            },
            &store,
            &dir.path().join("staging"),
            &dir.path().join("backups"),
            |_| {},
        )
        .await
        .unwrap();

        let out_bin = res.output_disc_path.unwrap();
        assert_eq!(fs::read(&out_bin).unwrap(), b"DATA_TRACK_PL__!");
        assert_eq!(fs::read(out_dir.join("game (Track 2).bin")).unwrap(), track2);
        let out_cue = fs::read_to_string(out_bin.with_extension("cue")).unwrap();
        assert!(out_cue.contains("FILE \"PS1 Game [PL 1.0].bin\" BINARY"));
        assert!(out_cue.contains("FILE \"game (Track 2).bin\" BINARY"));
    }

    #[test]
    fn recovers_interrupted_installation_from_backup() {
        let dir = tempdir().unwrap();
        let target_dir = dir.path().join("game");
        let backups_root = dir.path().join("backups");
        let b_dir = backups_root.join("g1_pc");
        fs::create_dir_all(&target_dir).unwrap();
        fs::create_dir_all(&b_dir).unwrap();

        fs::write(target_dir.join("orig.bin"), b"CORRUPTED_PARTIAL").unwrap();
        fs::write(target_dir.join("extra.bin"), b"NEW_PARTIAL").unwrap();
        fs::write(b_dir.join("orig.bin"), b"CLEAN_ORIGINAL").unwrap();

        let store = StateStore::open_in_memory().unwrap();
        let id = store
            .upsert_installation(&NewInstallation {
                game_id: "g1".to_string(),
                target_id: "pc".to_string(),
                install_path: target_dir.to_string_lossy().to_string(),
                install_kind: "pc_dir".to_string(),
                status: "in_progress".to_string(),
                installed_tag: "v1".to_string(),
                installed_version: "1".to_string(),
                installed_asset: None,
                installed_sha256: None,
                title_id: None,
                mod_folder_name: None,
                source_disc_path: None,
                output_disc_path: None,
            })
            .unwrap();
        store
            .replace_installed_files(
                id,
                &[
                    InstalledFileRecord {
                        rel_path: "orig.bin".to_string(),
                        action: "overwritten".to_string(),
                        file_sha256: None,
                        backup_relpath: Some("orig.bin".to_string()),
                    },
                    InstalledFileRecord {
                        rel_path: "extra.bin".to_string(),
                        action: "created".to_string(),
                        file_sha256: None,
                        backup_relpath: None,
                    },
                ],
            )
            .unwrap();

        assert_eq!(store.mark_interrupted_installations().unwrap(), 1);
        recover_interrupted_installation(id, &store, &backups_root).unwrap();

        assert_eq!(fs::read(target_dir.join("orig.bin")).unwrap(), b"CLEAN_ORIGINAL");
        assert!(!target_dir.join("extra.bin").exists());
        assert!(store.list_installations().unwrap().is_empty());
    }

    #[test]
    fn resolves_bundled_helper_binary() {
        let dir = tempdir().unwrap();
        let bundled_dir = dir.path().join("jniLibs");
        fs::create_dir_all(&bundled_dir).unwrap();
        let helper = bundled_dir.join("libms_updater.so");
        fs::write(&helper, b"ELF").unwrap();

        let mut map = std::collections::BTreeMap::new();
        map.insert(
            "android-arm64".to_string(),
            "bundled:libms_updater.so".to_string(),
        );

        let (prog, extra) = resolve_patcher_command(
            dir.path(),
            &map,
            "android-arm64",
            false,
            None,
            Some(&bundled_dir),
        )
        .unwrap();
        assert_eq!(prog, helper);
        assert!(extra.is_empty());

        let missing = resolve_patcher_command(
            dir.path(),
            &map,
            "android-arm64",
            false,
            None,
            None,
        );
        assert!(missing.is_err());
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn expands_staging_dir_placeholder_in_patcher_cwd() {
        let dir = tempdir().unwrap();
        let archive = dir.path().join("mod.zip");
        let target_dir = dir.path().join("game");
        fs::create_dir_all(&target_dir).unwrap();

        let script = "#!/bin/sh\npwd > \"$1/cwd.txt\"\n";
        let file = fs::File::create(&archive).unwrap();
        let mut zip = zip::ZipWriter::new(file);
        let opts = zip::write::SimpleFileOptions::default().unix_permissions(0o755);
        zip.start_file("patcher.sh", opts).unwrap();
        std::io::Write::write_all(&mut zip, script.as_bytes()).unwrap();
        zip.finish().unwrap();

        let game = GameEntry {
            id: "cwd-test".to_string(),
            title: "Cwd Test".to_string(),
            sort_title: None,
            tags: vec!["pc".to_string()],
            summary: LocalizedText::default(),
            description: LocalizedText::default(),
            cover_url: None,
            homepage_url: None,
            latest_release: ReleaseInfo {
                tag: "v1.0.0".to_string(),
                version: "1.0.0".to_string(),
                published_at: "2026-01-01T00:00:00Z".to_string(),
                release_url: "https://github.com/example/repo/releases/tag/v1.0.0".to_string(),
                changelog: LocalizedText::default(),
            },
            targets: vec![TargetEntry {
                id: "pc".to_string(),
                target_kind: TargetKind::PcDir,
                platform_badge: PlatformBadge::Pc,
                label: LocalizedText::default(),
                supported_hosts: vec![HostOs::Linux],
                resolved_assets: BTreeMap::new(),
                switch_meta: None,
                disc_meta: None,
                pc_meta: None,
                android_notes: None,
                optional_patches: vec![],
                cli_options: vec![],
                pipeline: vec![
                    StepSpec::ExtractToStaging {
                        strip_components: 0,
                    },
                    StepSpec::RunExternalPatcher {
                        executable: BTreeMap::from([("linux-x64".to_string(), "patcher.sh".to_string())]),
                        args: vec!["{target_dir}".to_string()],
                        cwd: Some("{staging_dir}".to_string()),
                        allow_wine_fallback: false,
                        timeout_secs: Some(30),
                    },
                ],
            }],
        };

        let store = StateStore::open(&dir.path().join("state.db")).unwrap();
        let res = run_install_pipeline(
            &game,
            &game.targets[0],
            &InstallRequest {
                archive_path: archive,
                asset_name: "mod.zip".to_string(),
                asset_sha256: "00".repeat(32),
                target_dir: target_dir.clone(),
                source_disc_path: None,
                output_disc_dir: None,
                explicit_title_id: None,
                host_key: "linux-x64".to_string(),
                wine_command: None,
                bundled_bin_dir: None,
                extra_cli_args: vec![],
            },
            &store,
            &dir.path().join("staging"),
            &dir.path().join("backups"),
            |_| {},
        )
        .await;
        assert!(res.is_ok(), "expected patcher with cwd={{staging_dir}} to succeed: {res:?}");
        assert!(target_dir.join("cwd.txt").is_file());
    }
}
