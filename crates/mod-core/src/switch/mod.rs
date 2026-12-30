use std::collections::BTreeSet;
use std::fs;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use walkdir::WalkDir;

use crate::catalog::schema::{is_valid_switch_title_id, SwitchMeta, SwitchTitleId};
use crate::error::{CoreError, Result};
use crate::state::InstalledFileRecord;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SwitchLayoutKind {
    YuzuFamily,
    RyujinxFamily,
    AtmosphereSd,
    DirectModRoot,
}

impl SwitchLayoutKind {
    pub fn install_kind_str(self) -> &'static str {
        match self {
            Self::YuzuFamily => "switch_emu_yuzu",
            Self::RyujinxFamily => "switch_emu_ryujinx",
            Self::AtmosphereSd => "switch_sd",
            Self::DirectModRoot => "switch_emu_custom",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SwitchInspection {
    pub normalized_root: PathBuf,
    pub layout: SwitchLayoutKind,
    pub matched_title_ids: Vec<SwitchTitleId>,
    pub all_found_title_ids: Vec<String>,
}

#[derive(Debug, Clone)]
pub struct SwitchPayloadRoot {
    pub contents_root: PathBuf,
    pub exefs_patches_dir: Option<PathBuf>,
}

#[derive(Debug, Clone)]
pub struct SwitchInstallOutput {
    pub layout: SwitchLayoutKind,
    pub title_id: String,
    pub mod_root_path: PathBuf,
    pub files: Vec<InstalledFileRecord>,
}

pub fn detect_switch_layout(selected_path: &Path) -> Option<(PathBuf, SwitchLayoutKind)> {
    let name_lower = selected_path
        .file_name()
        .and_then(|s| s.to_str())
        .unwrap_or("")
        .to_ascii_lowercase();

    if name_lower == "contents"
        && let Some(parent) = selected_path.parent()
    {
        let parent_name = parent
            .file_name()
            .and_then(|s| s.to_str())
            .unwrap_or("")
            .to_ascii_lowercase();
        if parent_name == "atmosphere"
            && let Some(sd_root) = parent.parent()
        {
            return Some((sd_root.to_path_buf(), SwitchLayoutKind::AtmosphereSd));
        }
        if parent_name == "mods"
            && let Some(ryu_root) = parent.parent()
        {
            return Some((ryu_root.to_path_buf(), SwitchLayoutKind::RyujinxFamily));
        }
    }

    if name_lower == "atmosphere"
        && let Some(sd_root) = selected_path.parent()
    {
        return Some((sd_root.to_path_buf(), SwitchLayoutKind::AtmosphereSd));
    }

    if name_lower == "load"
        && let Some(emu_root) = selected_path.parent()
    {
        return Some((emu_root.to_path_buf(), SwitchLayoutKind::YuzuFamily));
    }

    if selected_path.join("atmosphere").is_dir() {
        return Some((selected_path.to_path_buf(), SwitchLayoutKind::AtmosphereSd));
    }

    if selected_path.join("mods").join("contents").is_dir()
        || selected_path.join("Config.json").is_file()
        || (selected_path.join("bis").is_dir() && selected_path.join("games").is_dir())
    {
        return Some((selected_path.to_path_buf(), SwitchLayoutKind::RyujinxFamily));
    }

    if selected_path.join("load").is_dir()
        || selected_path.join("nand").is_dir()
        || selected_path.join("sdmc").is_dir()
        || selected_path.join("config").join("qt-config.ini").is_file()
    {
        return Some((selected_path.to_path_buf(), SwitchLayoutKind::YuzuFamily));
    }

    let portable_user = selected_path.join("user");
    if portable_user.is_dir()
        && let Some(found) = detect_switch_layout(&portable_user)
    {
        return Some(found);
    }

    if selected_path.is_dir() {
        return Some((selected_path.to_path_buf(), SwitchLayoutKind::DirectModRoot));
    }

    None
}

pub fn inspect_switch_directory(
    selected_path: &Path,
    meta: &SwitchMeta,
) -> Result<SwitchInspection> {
    let (normalized_root, layout) = detect_switch_layout(selected_path).ok_or_else(|| {
        CoreError::SwitchTarget(format!(
            "directory '{}' does not match a known Switch emulator or Atmosphere SD layout",
            selected_path.display()
        ))
    })?;

    let found_ids = scan_title_ids(&normalized_root, layout);
    let matched_title_ids: Vec<SwitchTitleId> = meta
        .title_ids
        .iter()
        .filter(|tid| found_ids.contains(&tid.id.to_ascii_uppercase()))
        .cloned()
        .collect();

    Ok(SwitchInspection {
        normalized_root,
        layout,
        matched_title_ids,
        all_found_title_ids: found_ids.into_iter().collect(),
    })
}

fn scan_title_ids(root: &Path, layout: SwitchLayoutKind) -> BTreeSet<String> {
    let mut found = BTreeSet::new();
    let candidate_dirs: Vec<PathBuf> = match layout {
        SwitchLayoutKind::YuzuFamily => vec![
            root.join("load"),
            root.join("sdmc").join("atmosphere").join("contents"),
            root.join("shader"),
            root.join("cache").join("game_list"),
        ],
        SwitchLayoutKind::RyujinxFamily => vec![
            root.join("games"),
            root.join("mods").join("contents"),
            root.join("sdcard").join("atmosphere").join("contents"),
        ],
        SwitchLayoutKind::AtmosphereSd => vec![root.join("atmosphere").join("contents")],
        SwitchLayoutKind::DirectModRoot => vec![root.to_path_buf()],
    };

    for dir in candidate_dirs {
        let Ok(entries) = fs::read_dir(&dir) else {
            continue;
        };
        for entry in entries.flatten() {
            let name = entry.file_name();
            let raw = name.to_string_lossy();
            let stem = raw.split('.').next().unwrap_or(&raw);
            if is_valid_switch_title_id(stem) {
                found.insert(stem.to_ascii_uppercase());
            }
        }
    }

    found
}

pub fn normalize_mod_payload(staging_dir: &Path, source_subdir: Option<&str>) -> Result<SwitchPayloadRoot> {
    let search_root = match source_subdir {
        Some(sub) => {
            let direct = staging_dir.join(sub);
            if direct.exists() {
                direct
            } else if sub.contains('*') || sub.contains('?') {
                let matcher = globset::Glob::new(sub)
                    .map_err(|e| CoreError::InvalidCatalog(e.to_string()))?
                    .compile_matcher();
                let mut found: Option<PathBuf> = None;
                for entry in WalkDir::new(staging_dir).max_depth(3).into_iter().flatten() {
                    if !entry.file_type().is_dir() {
                        continue;
                    }
                    let rel = entry.path().strip_prefix(staging_dir).unwrap_or(entry.path());
                    if matcher.is_match(rel)
                        || entry
                            .file_name()
                            .to_str()
                            .is_some_and(|n| matcher.is_match(n))
                    {
                        found = Some(entry.path().to_path_buf());
                        break;
                    }
                }
                found.unwrap_or(direct)
            } else {
                direct
            }
        }
        None => staging_dir.to_path_buf(),
    };

    if !search_root.exists() {
        return Err(CoreError::SwitchTarget(format!(
            "mod payload path not found in staging: {}",
            search_root.display()
        )));
    }

    let mut exefs_patches_dir: Option<PathBuf> = None;
    let mut contents_root: Option<PathBuf> = None;

    for entry in WalkDir::new(&search_root).max_depth(6).into_iter().flatten() {
        if !entry.file_type().is_dir() {
            continue;
        }
        let name = entry.file_name().to_string_lossy();
        if name.eq_ignore_ascii_case("exefs_patches") && exefs_patches_dir.is_none() {
            exefs_patches_dir = Some(entry.path().to_path_buf());
        }
        if (name.eq_ignore_ascii_case("romfs") || name.eq_ignore_ascii_case("exefs"))
            && let Some(parent) = entry.path().parent()
            && contents_root.is_none()
        {
            contents_root = Some(parent.to_path_buf());
        }
    }

    let contents_root = contents_root.ok_or_else(|| {
        CoreError::SwitchTarget(
            "archive does not contain a romfs or exefs directory".to_string(),
        )
    })?;

    Ok(SwitchPayloadRoot {
        contents_root,
        exefs_patches_dir,
    })
}

pub fn install_switch_mod(
    selected_path: &Path,
    meta: &SwitchMeta,
    explicit_title_id: Option<&str>,
    staging_dir: &Path,
    source_subdir: Option<&str>,
    backup_root: &Path,
    previous_receipt: &[InstalledFileRecord],
) -> Result<SwitchInstallOutput> {
    let inspection = inspect_switch_directory(selected_path, meta)?;
    let chosen_title_id = resolve_title_id(&inspection, meta, explicit_title_id)?;
    let payload = normalize_mod_payload(staging_dir, source_subdir)?;

    match inspection.layout {
        SwitchLayoutKind::YuzuFamily
        | SwitchLayoutKind::RyujinxFamily
        | SwitchLayoutKind::DirectModRoot => {
            let mods_base = match inspection.layout {
                SwitchLayoutKind::YuzuFamily => inspection.normalized_root.join("load"),
                SwitchLayoutKind::RyujinxFamily => {
                    inspection.normalized_root.join("mods").join("contents")
                }
                SwitchLayoutKind::DirectModRoot => inspection.normalized_root.clone(),
                SwitchLayoutKind::AtmosphereSd => unreachable!(),
            };
            let title_dir = mods_base.join(&chosen_title_id);
            fs::create_dir_all(&title_dir)?;

            let target_mod_dir = title_dir.join(&meta.mod_folder_name);
            fs::create_dir_all(&target_mod_dir)?;

            let mut files = Vec::new();
            copy_dir_tree(
                &payload.contents_root,
                &target_mod_dir,
                &target_mod_dir,
                None,
                &mut files,
            )?;

            if let Some(patches_dir) = &payload.exefs_patches_dir {
                copy_dir_tree(
                    patches_dir,
                    &target_mod_dir.join("exefs"),
                    &target_mod_dir,
                    None,
                    &mut files,
                )?;
            }

            let new_set: BTreeSet<&str> = files.iter().map(|f| f.rel_path.as_str()).collect();
            for old in previous_receipt {
                if !new_set.contains(old.rel_path.as_str()) {
                    let old_path = target_mod_dir.join(&old.rel_path);
                    if old_path.is_file() {
                        let _ = fs::remove_file(&old_path);
                    }
                }
            }

            Ok(SwitchInstallOutput {
                layout: inspection.layout,
                title_id: chosen_title_id,
                mod_root_path: target_mod_dir,
                files,
            })
        }
        SwitchLayoutKind::AtmosphereSd => {
            let title_dir = inspection
                .normalized_root
                .join("atmosphere")
                .join("contents")
                .join(&chosen_title_id);
            fs::create_dir_all(&title_dir)?;

            let mut new_files = Vec::new();
            copy_switch_sd_payload(
                &payload.contents_root,
                &inspection.normalized_root,
                &title_dir,
                &meta.mod_folder_name,
                Some(backup_root),
                &mut new_files,
            )?;

            if let Some(patches_dir) = &payload.exefs_patches_dir {
                let sd_patches = inspection
                    .normalized_root
                    .join("atmosphere")
                    .join("exefs_patches")
                    .join(&meta.mod_folder_name);
                fs::create_dir_all(&sd_patches)?;
                copy_dir_tree(
                    patches_dir,
                    &sd_patches,
                    &inspection.normalized_root,
                    Some(backup_root),
                    &mut new_files,
                )?;
            }

            let new_set: BTreeSet<&str> = new_files.iter().map(|f| f.rel_path.as_str()).collect();
            for old in previous_receipt {
                if !new_set.contains(old.rel_path.as_str()) {
                    let old_path = title_dir.join(&old.rel_path);
                    if old_path.is_file() {
                        let _ = fs::remove_file(&old_path);
                    }
                }
            }

            Ok(SwitchInstallOutput {
                layout: inspection.layout,
                title_id: chosen_title_id,
                mod_root_path: title_dir,
                files: new_files,
            })
        }
    }
}

fn resolve_title_id(
    inspection: &SwitchInspection,
    meta: &SwitchMeta,
    explicit_title_id: Option<&str>,
) -> Result<String> {
    if let Some(tid) = explicit_title_id {
        let upper = tid.to_ascii_uppercase();
        if !is_valid_switch_title_id(&upper) {
            return Err(CoreError::SwitchTarget(format!(
                "invalid explicit TitleID: {tid}"
            )));
        }
        return Ok(upper);
    }

    if inspection.matched_title_ids.len() == 1 {
        return Ok(inspection.matched_title_ids[0].id.to_ascii_uppercase());
    }

    if inspection.matched_title_ids.len() > 1 {
        return Err(CoreError::SwitchTarget(format!(
            "multiple matching TitleIDs found in emulator ({}); explicit selection required",
            inspection
                .matched_title_ids
                .iter()
                .map(|t| format!("{} ({})", t.id, t.region))
                .collect::<Vec<_>>()
                .join(", ")
        )));
    }

    if let Some(default_tid) = meta.title_ids.iter().find(|t| t.default) {
        return Ok(default_tid.id.to_ascii_uppercase());
    }

    if meta.title_ids.len() == 1 {
        return Ok(meta.title_ids[0].id.to_ascii_uppercase());
    }

    Err(CoreError::SwitchTarget(
        "no matching TitleID found in emulator and recipe defines multiple regions without a default"
            .to_string(),
    ))
}

fn copy_switch_sd_payload(
    src_contents_root: &Path,
    sd_root: &Path,
    title_dir: &Path,
    mod_folder_name: &str,
    backup_root: Option<&Path>,
    out_files: &mut Vec<InstalledFileRecord>,
) -> Result<()> {
    let romfs_src = src_contents_root.join("romfs");
    if romfs_src.is_dir() {
        copy_dir_tree(
            &romfs_src,
            &title_dir.join("romfs"),
            title_dir,
            backup_root,
            out_files,
        )?;
    }

    let exefs_src = src_contents_root.join("exefs");
    if exefs_src.is_dir() {
        for entry in WalkDir::new(&exefs_src).into_iter().filter_map(|e| e.ok()) {
            if !entry.file_type().is_file() {
                continue;
            }
            let rel = entry.path().strip_prefix(&exefs_src).unwrap_or(entry.path());
            let is_ips = entry
                .path()
                .extension()
                .and_then(|s| s.to_str())
                .is_some_and(|e| e.eq_ignore_ascii_case("ips"));

            let (dest_path, receipt_base) = if is_ips {
                let p = sd_root
                    .join("atmosphere")
                    .join("exefs_patches")
                    .join(mod_folder_name)
                    .join(rel);
                (p, sd_root)
            } else {
                (title_dir.join("exefs").join(rel), title_dir)
            };

            if let Some(parent) = dest_path.parent() {
                fs::create_dir_all(parent)?;
            }
            let rel_receipt = dest_path
                .strip_prefix(receipt_base)
                .unwrap_or(&dest_path)
                .to_string_lossy()
                .replace('\\', "/");

            let (action, backup_relpath) = if dest_path.exists() {
                let b_rel = if let Some(b_root) = backup_root {
                    let backup_file = b_root.join(&rel_receipt);
                    if let Some(parent) = backup_file.parent() {
                        fs::create_dir_all(parent)?;
                    }
                    if !backup_file.exists() {
                        fs::copy(&dest_path, &backup_file)?;
                    }
                    Some(rel_receipt.clone())
                } else {
                    None
                };
                ("overwritten".to_string(), b_rel)
            } else {
                ("created".to_string(), None)
            };

            fs::copy(entry.path(), &dest_path)?;
            let hash = sha256_file_sync(&dest_path)?;
            out_files.push(InstalledFileRecord {
                rel_path: rel_receipt,
                action,
                file_sha256: Some(hash),
                backup_relpath,
            });
        }
    }

    for entry in fs::read_dir(src_contents_root)?.flatten() {
        let p = entry.path();
        if p.is_file() {
            let fname = entry.file_name();
            let dest = title_dir.join(&fname);
            fs::copy(&p, &dest)?;
            let hash = sha256_file_sync(&dest)?;
            out_files.push(InstalledFileRecord {
                rel_path: fname.to_string_lossy().to_string(),
                action: "created".to_string(),
                file_sha256: Some(hash),
                backup_relpath: None,
            });
        }
    }

    Ok(())
}

fn copy_dir_tree(
    src_dir: &Path,
    dest_dir: &Path,
    receipt_base: &Path,
    backup_root: Option<&Path>,
    out_files: &mut Vec<InstalledFileRecord>,
) -> Result<()> {
    for entry in WalkDir::new(src_dir).into_iter().filter_map(|e| e.ok()) {
        let rel_from_src = entry.path().strip_prefix(src_dir).unwrap_or(entry.path());
        let dest_path = dest_dir.join(rel_from_src);

        if entry.file_type().is_dir() {
            fs::create_dir_all(&dest_path)?;
            continue;
        }
        if !entry.file_type().is_file() {
            continue;
        }
        if let Some(parent) = dest_path.parent() {
            fs::create_dir_all(parent)?;
        }

        let rel_receipt = dest_path
            .strip_prefix(receipt_base)
            .unwrap_or(&dest_path)
            .to_string_lossy()
            .replace('\\', "/");

        let (action, backup_relpath) = if dest_path.exists() {
            let b_rel = if let Some(b_root) = backup_root {
                let backup_file = b_root.join(&rel_receipt);
                if let Some(parent) = backup_file.parent() {
                    fs::create_dir_all(parent)?;
                }
                if !backup_file.exists() {
                    fs::copy(&dest_path, &backup_file)?;
                }
                Some(rel_receipt.clone())
            } else {
                None
            };
            ("overwritten".to_string(), b_rel)
        } else {
            ("created".to_string(), None)
        };

        fs::copy(entry.path(), &dest_path)?;
        let hash = sha256_file_sync(&dest_path)?;
        out_files.push(InstalledFileRecord {
            rel_path: rel_receipt,
            action,
            file_sha256: Some(hash),
            backup_relpath,
        });
    }
    Ok(())
}

fn sha256_file_sync(path: &Path) -> Result<String> {
    let data = fs::read(path)?;
    Ok(hex::encode(Sha256::digest(&data)))
}

#[cfg(test)]
mod tests {
    use tempfile::tempdir;

    use super::*;

    fn sample_meta() -> SwitchMeta {
        SwitchMeta {
            mod_folder_name: "Unburger-PL".to_string(),
            title_ids: vec![
                SwitchTitleId {
                    id: "0100E95004038000".to_string(),
                    region: "EU/US".to_string(),
                    default: true,
                },
                SwitchTitleId {
                    id: "0100F3400332C000".to_string(),
                    region: "JP".to_string(),
                    default: false,
                },
            ],
            supported_game_versions: vec!["2.1.0".to_string()],
        }
    }

    #[test]
    fn detects_yuzu_title_id_and_preserves_sibling_mods_on_update() {
        let dir = tempdir().unwrap();
        let emu = dir.path().join("eden");
        let jp_tid = "0100F3400332C000";
        let sibling_mod = emu.join("load").join(jp_tid).join("60fps-mod");
        fs::create_dir_all(&sibling_mod).unwrap();
        fs::write(sibling_mod.join("keep.txt"), b"do not touch").unwrap();

        let staging_v1 = dir.path().join("staging_v1");
        fs::create_dir_all(
            staging_v1
                .join("atmosphere/contents")
                .join(jp_tid)
                .join("romfs"),
        )
        .unwrap();
        fs::write(
            staging_v1
                .join("atmosphere/contents")
                .join(jp_tid)
                .join("romfs/old.bdat"),
            b"v1",
        )
        .unwrap();

        let backups = dir.path().join("backups");
        let out_v1 = install_switch_mod(
            &emu,
            &sample_meta(),
            None,
            &staging_v1,
            None,
            &backups,
            &[],
        )
        .unwrap();

        assert_eq!(out_v1.layout, SwitchLayoutKind::YuzuFamily);
        assert_eq!(out_v1.title_id, jp_tid);
        assert!(out_v1.mod_root_path.join("romfs/old.bdat").is_file());

        let staging_v2 = dir.path().join("staging_v2");
        fs::create_dir_all(staging_v2.join("romfs")).unwrap();
        fs::write(staging_v2.join("romfs/new.bdat"), b"v2").unwrap();

        let out_v2 = install_switch_mod(
            &emu,
            &sample_meta(),
            None,
            &staging_v2,
            None,
            &backups,
            &out_v1.files,
        )
        .unwrap();

        assert!(out_v2.mod_root_path.join("romfs/new.bdat").is_file());
        assert!(!out_v2.mod_root_path.join("romfs/old.bdat").exists());
        assert_eq!(
            fs::read(sibling_mod.join("keep.txt")).unwrap(),
            b"do not touch"
        );
    }

    #[test]
    fn detects_ryujinx_games_folder_and_creates_mod_dir() {
        let dir = tempdir().unwrap();
        let ryu = dir.path().join("Ryujinx");
        fs::create_dir_all(ryu.join("games/0100E95004038000")).unwrap();
        fs::write(ryu.join("Config.json"), b"{}").unwrap();

        let staging = dir.path().join("staging");
        fs::create_dir_all(staging.join("romfs")).unwrap();
        fs::write(staging.join("romfs/msg.bin"), b"pl").unwrap();

        let out = install_switch_mod(
            &ryu,
            &sample_meta(),
            None,
            &staging,
            None,
            &dir.path().join("backups"),
            &[],
        )
        .unwrap();

        assert_eq!(out.layout, SwitchLayoutKind::RyujinxFamily);
        assert_eq!(out.title_id, "0100E95004038000");
        assert!(
            ryu.join("mods/contents/0100E95004038000/Unburger-PL/romfs/msg.bin")
                .is_file()
        );
    }

    #[test]
    fn custom_mod_root_preserves_config_and_user_addon_on_update() {
        let dir = tempdir().unwrap();
        let custom_sw2 = dir.path().join("my-sw2-mods");
        fs::create_dir_all(custom_sw2.join("0400E95004038001")).unwrap();

        let meta = SwitchMeta {
            mod_folder_name: "Xenoblade 2 Unburger SW2".into(),
            title_ids: vec![SwitchTitleId {
                id: "0400E95004038001".into(),
                region: "Switch 2".into(),
                default: true,
            }],
            supported_game_versions: vec!["3.0.1".into()],
        };

        let staging_v1 = dir.path().join("s1");
        fs::create_dir_all(staging_v1.join("romfs")).unwrap();
        fs::write(staging_v1.join("config.ini"), b"enabled=1").unwrap();
        fs::write(staging_v1.join("romfs/old.bdat"), b"v1").unwrap();

        let out1 = install_switch_mod(
            &custom_sw2,
            &meta,
            None,
            &staging_v1,
            None,
            &dir.path().join("backups"),
            &[],
        )
        .unwrap();
        assert_eq!(out1.layout, SwitchLayoutKind::DirectModRoot);
        assert!(out1.mod_root_path.join("config.ini").is_file());

        let user_video = out1.mod_root_path.join("romfs/stream/movie/ending.webm");
        fs::create_dir_all(user_video.parent().unwrap()).unwrap();
        fs::write(&user_video, b"user-addon-video").unwrap();

        let staging_v2 = dir.path().join("s2");
        fs::create_dir_all(staging_v2.join("romfs")).unwrap();
        fs::write(staging_v2.join("config.ini"), b"enabled=2").unwrap();
        fs::write(staging_v2.join("romfs/new.bdat"), b"v2").unwrap();

        let out2 = install_switch_mod(
            &custom_sw2,
            &meta,
            None,
            &staging_v2,
            None,
            &dir.path().join("backups"),
            &out1.files,
        )
        .unwrap();
        assert!(out2.mod_root_path.join("romfs/new.bdat").is_file());
        assert!(!out2.mod_root_path.join("romfs/old.bdat").exists());
        assert_eq!(fs::read(&user_video).unwrap(), b"user-addon-video");
    }
}
