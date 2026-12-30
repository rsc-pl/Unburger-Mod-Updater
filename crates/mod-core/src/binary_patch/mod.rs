use std::fs;
use std::path::{Path, PathBuf};

use globset::Glob;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use walkdir::WalkDir;

use crate::catalog::schema::{BinaryPatchFormat, ByteHunk, OptionalPatchSpec, OptionalPatchVariant};
use crate::disc::apply_binary_patch;
use crate::error::{CoreError, Result};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum OptionalPatchState {
    MissingTarget,
    Clean,
    Applied,
    Legacy,
    Unknown,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct OptionalPatchStatus {
    pub id: String,
    pub target_file: String,
    pub state: OptionalPatchState,
    pub edition: Option<String>,
    pub file_sha256: Option<String>,
    pub backup_present: bool,
    pub needs_archive: bool,
}

fn sha256_bytes(data: &[u8]) -> String {
    hex::encode(Sha256::digest(data))
}

fn sha256_file(path: &Path) -> Result<String> {
    Ok(sha256_bytes(&fs::read(path)?))
}

fn decode_hex_strict(s: &str) -> Result<Vec<u8>> {
    let cleaned: String = s.chars().filter(|c| !c.is_whitespace()).collect();
    hex::decode(&cleaned)
        .map_err(|e| CoreError::Patch(format!("invalid hex sequence '{s}': {e}")))
}

fn slice_matches(buf: &[u8], offset: u64, expected: &[u8]) -> bool {
    let start = offset as usize;
    let end = start.saturating_add(expected.len());
    end <= buf.len() && &buf[start..end] == expected
}

fn write_slice(buf: &mut [u8], offset: u64, payload: &[u8]) -> Result<()> {
    let start = offset as usize;
    let end = start.saturating_add(payload.len());
    if end > buf.len() {
        return Err(CoreError::Patch(format!(
            "patch offset 0x{offset:x}..0x{end:x} exceeds file length {}",
            buf.len()
        )));
    }
    buf[start..end].copy_from_slice(payload);
    Ok(())
}

fn backup_path_for(target_path: &Path, suffix: &str) -> PathBuf {
    let mut os = target_path.as_os_str().to_os_string();
    os.push(suffix);
    PathBuf::from(os)
}

fn atomic_write_bytes(target_path: &Path, data: &[u8]) -> Result<()> {
    let parent = target_path
        .parent()
        .ok_or_else(|| CoreError::Patch("target path has no parent directory".to_string()))?;
    fs::create_dir_all(parent)?;
    let tmp = parent.join(format!(
        ".{}.unburger-tmp",
        target_path
            .file_name()
            .and_then(|s| s.to_str())
            .unwrap_or("patch")
    ));
    fs::write(&tmp, data)?;
    if let Ok(meta) = fs::metadata(target_path) {
        let _ = fs::set_permissions(&tmp, meta.permissions());
    }
    if target_path.exists() {
        let _ = fs::remove_file(target_path);
    }
    fs::rename(&tmp, target_path)?;
    Ok(())
}

fn find_patch_file_in_dir(root: &Path, pattern: &str) -> Result<PathBuf> {
    let matcher = Glob::new(pattern)
        .map_err(|e| CoreError::InvalidCatalog(format!("invalid patch glob '{pattern}': {e}")))?
        .compile_matcher();
    for entry in WalkDir::new(root).into_iter().filter_map(|e| e.ok()) {
        if !entry.file_type().is_file() {
            continue;
        }
        let rel = entry.path().strip_prefix(root).unwrap_or(entry.path());
        if matcher.is_match(rel)
            || entry
                .path()
                .file_name()
                .is_some_and(|n| matcher.is_match(n))
        {
            return Ok(entry.path().to_path_buf());
        }
    }
    Err(CoreError::NotFound(format!(
        "optional patch asset matching '{pattern}' not found in {}",
        root.display()
    )))
}

fn hunks_match_original(buf: &[u8], hunks: &[ByteHunk]) -> Result<bool> {
    for h in hunks {
        let orig = decode_hex_strict(&h.original_hex)?;
        if !slice_matches(buf, h.offset, &orig) {
            return Ok(false);
        }
    }
    Ok(true)
}

fn hunks_match_patched(buf: &[u8], hunks: &[ByteHunk]) -> Result<bool> {
    for h in hunks {
        let patched = decode_hex_strict(&h.patched_hex)?;
        if !slice_matches(buf, h.offset, &patched) {
            return Ok(false);
        }
    }
    Ok(true)
}

fn matches_any_hash(actual: &str, allowed: &[String]) -> bool {
    allowed.iter().any(|h| h.eq_ignore_ascii_case(actual))
}

pub fn inspect_optional_patch(
    target_dir: &Path,
    spec: &OptionalPatchSpec,
) -> Result<OptionalPatchStatus> {
    let target_path = target_dir.join(&spec.target_file);
    let backup_present = spec
        .backup_suffix
        .as_deref()
        .is_some_and(|suf| backup_path_for(&target_path, suf).is_file());

    if !target_path.is_file() {
        return Ok(OptionalPatchStatus {
            id: spec.id.clone(),
            target_file: spec.target_file.clone(),
            state: OptionalPatchState::MissingTarget,
            edition: None,
            file_sha256: None,
            backup_present,
            needs_archive: false,
        });
    }

    let bytes = fs::read(&target_path)?;
    let file_hash = sha256_bytes(&bytes);
    let backup_hash = spec
        .backup_suffix
        .as_deref()
        .map(|suf| backup_path_for(&target_path, suf))
        .filter(|p| p.is_file())
        .and_then(|p| sha256_file(&p).ok());

    for variant in &spec.variants {
        match variant {
            OptionalPatchVariant::HexBytes {
                edition_label,
                clean_hashes,
                applied_hashes,
                legacy_hashes,
                hunks,
                legacy_reset_hunks,
                ..
            } => {
                if !legacy_hashes.is_empty() && matches_any_hash(&file_hash, legacy_hashes) {
                    return Ok(OptionalPatchStatus {
                        id: spec.id.clone(),
                        target_file: spec.target_file.clone(),
                        state: OptionalPatchState::Legacy,
                        edition: Some(edition_label.clone()),
                        file_sha256: Some(file_hash),
                        backup_present,
                        needs_archive: false,
                    });
                }
                if !clean_hashes.is_empty() && matches_any_hash(&file_hash, clean_hashes) {
                    return Ok(OptionalPatchStatus {
                        id: spec.id.clone(),
                        target_file: spec.target_file.clone(),
                        state: OptionalPatchState::Clean,
                        edition: Some(edition_label.clone()),
                        file_sha256: Some(file_hash),
                        backup_present,
                        needs_archive: false,
                    });
                }
                if !applied_hashes.is_empty() && matches_any_hash(&file_hash, applied_hashes) {
                    return Ok(OptionalPatchStatus {
                        id: spec.id.clone(),
                        target_file: spec.target_file.clone(),
                        state: OptionalPatchState::Applied,
                        edition: Some(edition_label.clone()),
                        file_sha256: Some(file_hash),
                        backup_present,
                        needs_archive: false,
                    });
                }
                if applied_hashes.is_empty()
                    && hunks_match_patched(&bytes, hunks)?
                    && (legacy_reset_hunks.is_empty()
                        || hunks_match_original(&bytes, legacy_reset_hunks)?)
                {
                    let backup_matches_clean = clean_hashes.is_empty()
                        || backup_hash
                            .as_deref()
                            .is_some_and(|bh| matches_any_hash(bh, clean_hashes));
                    if backup_matches_clean {
                        return Ok(OptionalPatchStatus {
                            id: spec.id.clone(),
                            target_file: spec.target_file.clone(),
                            state: OptionalPatchState::Applied,
                            edition: Some(edition_label.clone()),
                            file_sha256: Some(file_hash),
                            backup_present,
                            needs_archive: false,
                        });
                    }
                }
            }
            OptionalPatchVariant::Xdelta3FromArchive {
                edition_label,
                clean_sha256,
                applied_sha256,
                ..
            } => {
                if file_hash.eq_ignore_ascii_case(clean_sha256) {
                    return Ok(OptionalPatchStatus {
                        id: spec.id.clone(),
                        target_file: spec.target_file.clone(),
                        state: OptionalPatchState::Clean,
                        edition: Some(edition_label.clone()),
                        file_sha256: Some(file_hash),
                        backup_present,
                        needs_archive: true,
                    });
                }
                if applied_sha256
                    .as_deref()
                    .is_some_and(|h| file_hash.eq_ignore_ascii_case(h))
                {
                    return Ok(OptionalPatchStatus {
                        id: spec.id.clone(),
                        target_file: spec.target_file.clone(),
                        state: OptionalPatchState::Applied,
                        edition: Some(edition_label.clone()),
                        file_sha256: Some(file_hash),
                        backup_present,
                        needs_archive: false,
                    });
                }
                if backup_hash
                    .as_deref()
                    .is_some_and(|bh| bh.eq_ignore_ascii_case(clean_sha256))
                    && !file_hash.eq_ignore_ascii_case(clean_sha256)
                {
                    return Ok(OptionalPatchStatus {
                        id: spec.id.clone(),
                        target_file: spec.target_file.clone(),
                        state: OptionalPatchState::Applied,
                        edition: Some(edition_label.clone()),
                        file_sha256: Some(file_hash),
                        backup_present: true,
                        needs_archive: false,
                    });
                }
            }
        }
    }

    Ok(OptionalPatchStatus {
        id: spec.id.clone(),
        target_file: spec.target_file.clone(),
        state: OptionalPatchState::Unknown,
        edition: None,
        file_sha256: Some(file_hash),
        backup_present,
        needs_archive: false,
    })
}

pub fn apply_optional_patch(
    target_dir: &Path,
    spec: &OptionalPatchSpec,
    extracted_archive_dir: Option<&Path>,
) -> Result<OptionalPatchStatus> {
    let target_path = target_dir.join(&spec.target_file);
    if !target_path.is_file() {
        return Err(CoreError::NotFound(format!(
            "target file not found: {}",
            target_path.display()
        )));
    }

    let current_bytes = fs::read(&target_path)?;
    let current_hash = sha256_bytes(&current_bytes);

    for variant in &spec.variants {
        match variant {
            OptionalPatchVariant::HexBytes {
                clean_hashes,
                applied_hashes,
                legacy_hashes,
                hunks,
                legacy_reset_hunks,
                expected_apply_hash,
                ..
            } => {
                let is_clean = !clean_hashes.is_empty()
                    && matches_any_hash(&current_hash, clean_hashes);
                let is_legacy = !legacy_hashes.is_empty()
                    && matches_any_hash(&current_hash, legacy_hashes);
                let is_applied = (!applied_hashes.is_empty()
                    && matches_any_hash(&current_hash, applied_hashes))
                    || (applied_hashes.is_empty()
                        && hunks_match_patched(&current_bytes, hunks)?
                        && (legacy_reset_hunks.is_empty()
                            || hunks_match_original(&current_bytes, legacy_reset_hunks)?));

                if is_applied {
                    return inspect_optional_patch(target_dir, spec);
                }
                if !is_clean && !is_legacy {
                    continue;
                }

                let mut working = current_bytes.clone();
                if is_legacy {
                    for h in hunks {
                        let orig = decode_hex_strict(&h.original_hex)?;
                        write_slice(&mut working, h.offset, &orig)?;
                    }
                    for h in legacy_reset_hunks {
                        let orig = decode_hex_strict(&h.original_hex)?;
                        write_slice(&mut working, h.offset, &orig)?;
                    }
                    let reconstructed_hash = sha256_bytes(&working);
                    if !clean_hashes.is_empty()
                        && !matches_any_hash(&reconstructed_hash, clean_hashes)
                    {
                        return Err(CoreError::Patch(format!(
                            "reconstructed clean EXE hash mismatch: got {reconstructed_hash}"
                        )));
                    }
                }

                if let Some(suffix) = spec.backup_suffix.as_deref() {
                    let backup = backup_path_for(&target_path, suffix);
                    if !backup.is_file() {
                        fs::write(&backup, &working)?;
                    }
                }

                if !hunks_match_original(&working, hunks)? {
                    return Err(CoreError::Patch(
                        "original byte context mismatch before applying hex patch".to_string(),
                    ));
                }
                for h in hunks {
                    let patched = decode_hex_strict(&h.patched_hex)?;
                    write_slice(&mut working, h.offset, &patched)?;
                }

                let new_hash = sha256_bytes(&working);
                if let Some(expected) = expected_apply_hash.get(&current_hash)
                    && !new_hash.eq_ignore_ascii_case(expected)
                {
                    return Err(CoreError::Patch(format!(
                        "patched file hash mismatch: expected {expected}, got {new_hash}"
                    )));
                }

                atomic_write_bytes(&target_path, &working)?;
                return inspect_optional_patch(target_dir, spec);
            }
            OptionalPatchVariant::Xdelta3FromArchive {
                clean_sha256,
                applied_sha256,
                patch_glob,
                ..
            } => {
                if applied_sha256
                    .as_deref()
                    .is_some_and(|h| current_hash.eq_ignore_ascii_case(h))
                {
                    return inspect_optional_patch(target_dir, spec);
                }

                let backup_opt = spec
                    .backup_suffix
                    .as_deref()
                    .map(|suf| backup_path_for(&target_path, suf));

                let source_for_xdelta = if current_hash.eq_ignore_ascii_case(clean_sha256) {
                    if let Some(ref backup) = backup_opt
                        && !backup.is_file()
                    {
                        fs::copy(&target_path, backup)?;
                    }
                    backup_opt
                        .as_deref()
                        .filter(|p| p.is_file())
                        .unwrap_or(&target_path)
                        .to_path_buf()
                } else if let Some(ref backup) = backup_opt
                    && backup.is_file()
                    && sha256_file(backup)?.eq_ignore_ascii_case(clean_sha256)
                {
                    backup.clone()
                } else {
                    continue;
                };

                let staging = extracted_archive_dir.ok_or_else(|| {
                    CoreError::Patch(
                        "this optional patch requires the downloaded mod archive".to_string(),
                    )
                })?;
                let patch_file = find_patch_file_in_dir(staging, patch_glob)?;
                let tmp_out = target_dir.join(format!(".{}.unburger-xdelta-tmp", spec.target_file));
                if tmp_out.exists() {
                    let _ = fs::remove_file(&tmp_out);
                }

                apply_binary_patch(
                    BinaryPatchFormat::Xdelta3,
                    &source_for_xdelta,
                    &patch_file,
                    &tmp_out,
                )?;

                if let Some(expected) = applied_sha256.as_deref() {
                    let got = sha256_file(&tmp_out)?;
                    if !got.eq_ignore_ascii_case(expected) {
                        let _ = fs::remove_file(&tmp_out);
                        return Err(CoreError::Patch(format!(
                            "xdelta3 patched EXE hash mismatch: expected {expected}, got {got}"
                        )));
                    }
                }

                let patched_bytes = fs::read(&tmp_out)?;
                let _ = fs::remove_file(&tmp_out);
                atomic_write_bytes(&target_path, &patched_bytes)?;
                return inspect_optional_patch(target_dir, spec);
            }
        }
    }

    Err(CoreError::Patch(format!(
        "unsupported or modified {} (SHA-256: {}); refusing to patch",
        spec.target_file, current_hash
    )))
}

pub fn restore_optional_patch(
    target_dir: &Path,
    spec: &OptionalPatchSpec,
) -> Result<OptionalPatchStatus> {
    let target_path = target_dir.join(&spec.target_file);
    if !target_path.is_file() {
        return Err(CoreError::NotFound(format!(
            "target file not found: {}",
            target_path.display()
        )));
    }

    let current_bytes = fs::read(&target_path)?;
    let current_hash = sha256_bytes(&current_bytes);

    if let Some(suffix) = spec.backup_suffix.as_deref() {
        let backup = backup_path_for(&target_path, suffix);
        if backup.is_file() {
            let backup_bytes = fs::read(&backup)?;
            atomic_write_bytes(&target_path, &backup_bytes)?;
            let _ = fs::remove_file(&backup);
            return inspect_optional_patch(target_dir, spec);
        }
    }

    for variant in &spec.variants {
        if let OptionalPatchVariant::HexBytes {
            clean_hashes,
            applied_hashes,
            hunks,
            expected_restore_hash,
            ..
        } = variant
        {
            if !clean_hashes.is_empty() && matches_any_hash(&current_hash, clean_hashes) {
                return inspect_optional_patch(target_dir, spec);
            }
            let is_applied = (!applied_hashes.is_empty()
                && matches_any_hash(&current_hash, applied_hashes))
                || (applied_hashes.is_empty() && hunks_match_patched(&current_bytes, hunks)?);
            if !is_applied {
                continue;
            }

            let mut working = current_bytes.clone();
            for h in hunks {
                let orig = decode_hex_strict(&h.original_hex)?;
                write_slice(&mut working, h.offset, &orig)?;
            }
            let new_hash = sha256_bytes(&working);
            if let Some(expected) = expected_restore_hash.get(&current_hash)
                && !new_hash.eq_ignore_ascii_case(expected)
            {
                return Err(CoreError::Patch(format!(
                    "restored file hash mismatch: expected {expected}, got {new_hash}"
                )));
            }
            atomic_write_bytes(&target_path, &working)?;
            return inspect_optional_patch(target_dir, spec);
        }
    }

    Err(CoreError::Patch(format!(
        "cannot restore {} (SHA-256: {}): no backup and no matching reversible state",
        spec.target_file, current_hash
    )))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::catalog::schema::LocalizedText;
    use std::collections::BTreeMap;
    use tempfile::tempdir;

    #[test]
    fn composable_hex_patches_apply_and_restore_independently() {
        let dir = tempdir().unwrap();
        let exe_path = dir.path().join("Game.exe");
        let mut clean = vec![0xAAu8; 64];
        clean[8..12].copy_from_slice(&[0x04, 0x00, 0x00, 0x00]);
        clean[24..28].copy_from_slice(&[0x33, 0xC0, 0x0F, 0x94]);
        let clean_sha = sha256_bytes(&clean);

        let mut logos = clean.clone();
        logos[8..12].copy_from_slice(&[0x08, 0x00, 0x00, 0x00]);
        let logos_sha = sha256_bytes(&logos);

        let mut prompts = clean.clone();
        prompts[24..28].copy_from_slice(&[0xB8, 0x01, 0x90, 0x90]);
        let prompts_sha = sha256_bytes(&prompts);

        let mut both = logos.clone();
        both[24..28].copy_from_slice(&[0xB8, 0x01, 0x90, 0x90]);
        let both_sha = sha256_bytes(&both);

        fs::write(&exe_path, &clean).unwrap();

        let logos_spec = OptionalPatchSpec {
            id: "logos".into(),
            label: LocalizedText(BTreeMap::from([("en".into(), "Skip Logos".into())])),
            description: LocalizedText(BTreeMap::new()),
            target_file: "Game.exe".into(),
            backup_suffix: None,
            variants: vec![OptionalPatchVariant::HexBytes {
                edition_label: "PC".into(),
                clean_hashes: vec![clean_sha.clone(), prompts_sha.clone()],
                applied_hashes: vec![logos_sha.clone(), both_sha.clone()],
                legacy_hashes: vec![],
                hunks: vec![ByteHunk {
                    offset: 8,
                    original_hex: "04000000".into(),
                    patched_hex: "08000000".into(),
                }],
                legacy_reset_hunks: vec![],
                expected_apply_hash: BTreeMap::from([
                    (clean_sha.clone(), logos_sha.clone()),
                    (prompts_sha.clone(), both_sha.clone()),
                ]),
                expected_restore_hash: BTreeMap::from([
                    (logos_sha.clone(), clean_sha.clone()),
                    (both_sha.clone(), prompts_sha.clone()),
                ]),
            }],
        };

        let prompts_spec = OptionalPatchSpec {
            id: "prompts".into(),
            label: LocalizedText(BTreeMap::from([("en".into(), "PS Prompts".into())])),
            description: LocalizedText(BTreeMap::new()),
            target_file: "Game.exe".into(),
            backup_suffix: None,
            variants: vec![OptionalPatchVariant::HexBytes {
                edition_label: "PC".into(),
                clean_hashes: vec![clean_sha.clone(), logos_sha.clone()],
                applied_hashes: vec![prompts_sha.clone(), both_sha.clone()],
                legacy_hashes: vec![],
                hunks: vec![ByteHunk {
                    offset: 24,
                    original_hex: "33c00f94".into(),
                    patched_hex: "b8019090".into(),
                }],
                legacy_reset_hunks: vec![],
                expected_apply_hash: BTreeMap::from([
                    (clean_sha.clone(), prompts_sha.clone()),
                    (logos_sha.clone(), both_sha.clone()),
                ]),
                expected_restore_hash: BTreeMap::from([
                    (prompts_sha.clone(), clean_sha.clone()),
                    (both_sha.clone(), logos_sha.clone()),
                ]),
            }],
        };

        assert_eq!(
            inspect_optional_patch(dir.path(), &logos_spec).unwrap().state,
            OptionalPatchState::Clean
        );
        let st1 = apply_optional_patch(dir.path(), &logos_spec, None).unwrap();
        assert_eq!(st1.state, OptionalPatchState::Applied);
        assert_eq!(st1.file_sha256.as_deref(), Some(logos_sha.as_str()));

        let st2 = apply_optional_patch(dir.path(), &prompts_spec, None).unwrap();
        assert_eq!(st2.state, OptionalPatchState::Applied);
        assert_eq!(st2.file_sha256.as_deref(), Some(both_sha.as_str()));

        let st3 = restore_optional_patch(dir.path(), &logos_spec).unwrap();
        assert_eq!(st3.state, OptionalPatchState::Clean);
        assert_eq!(st3.file_sha256.as_deref(), Some(prompts_sha.as_str()));

        let st4 = restore_optional_patch(dir.path(), &prompts_spec).unwrap();
        assert_eq!(st4.state, OptionalPatchState::Clean);
        assert_eq!(st4.file_sha256.as_deref(), Some(clean_sha.as_str()));
    }

    #[test]
    fn refuses_unknown_exe_hash() {
        let dir = tempdir().unwrap();
        fs::write(dir.path().join("Game.exe"), b"corrupted").unwrap();
        let spec = OptionalPatchSpec {
            id: "logos".into(),
            label: LocalizedText(BTreeMap::new()),
            description: LocalizedText(BTreeMap::new()),
            target_file: "Game.exe".into(),
            backup_suffix: None,
            variants: vec![OptionalPatchVariant::HexBytes {
                edition_label: "PC".into(),
                clean_hashes: vec!["0".repeat(64)],
                applied_hashes: vec!["1".repeat(64)],
                legacy_hashes: vec![],
                hunks: vec![ByteHunk {
                    offset: 0,
                    original_hex: "00".into(),
                    patched_hex: "01".into(),
                }],
                legacy_reset_hunks: vec![],
                expected_apply_hash: BTreeMap::new(),
                expected_restore_hash: BTreeMap::new(),
            }],
        };

        assert_eq!(
            inspect_optional_patch(dir.path(), &spec).unwrap().state,
            OptionalPatchState::Unknown
        );
        assert!(apply_optional_patch(dir.path(), &spec, None).is_err());
    }
}
