use std::fs;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::catalog::schema::{CatalogIndex, PlatformBadge, TargetKind};
use crate::state::InstallationRecord;
use crate::switch::{detect_switch_layout, SwitchLayoutKind};

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DetectedLocation {
    pub kind: String,
    pub label: String,
    pub path: PathBuf,
}

pub fn discover_switch_emulators() -> Vec<DetectedLocation> {
    let mut results = Vec::new();
    let mut candidates: Vec<(&str, PathBuf)> = Vec::new();

    if let Some(config_dir) = dirs::config_dir() {
        candidates.push(("Ryujinx", config_dir.join("Ryujinx")));
        candidates.push(("Ryubing", config_dir.join("Ryubing")));
        candidates.push(("Eden", config_dir.join("eden")));
        candidates.push(("Citron", config_dir.join("citron")));
        candidates.push(("Sudachi", config_dir.join("sudachi")));
        candidates.push(("Yuzu", config_dir.join("yuzu")));
    }

    if let Some(data_dir) = dirs::data_dir() {
        candidates.push(("Ryujinx", data_dir.join("Ryujinx")));
        candidates.push(("Eden", data_dir.join("eden")));
        candidates.push(("Citron", data_dir.join("citron")));
        candidates.push(("Sudachi", data_dir.join("sudachi")));
        candidates.push(("Yuzu", data_dir.join("yuzu")));
    }

    // Linux / Steam Deck Flatpak sandboxes (~/.var/app/<app_id>/...)
    #[cfg(target_os = "linux")]
    if let Some(home_dir) = dirs::home_dir() {
        let flatpak_root = home_dir.join(".var").join("app");
        let flatpak_entries = [
            ("Ryujinx (Flatpak)", "org.ryujinx.Ryujinx", "config/Ryujinx"),
            ("Ryubing (Flatpak)", "io.github.ryubing.Ryujinx", "config/Ryujinx"),
            ("Eden (Flatpak)", "dev.eden_emu.eden", "data/eden"),
            ("Eden (Flatpak)", "org.eden_emu.eden", "data/eden"),
            ("Citron (Flatpak)", "org.citron_emu.citron", "data/citron"),
            ("Sudachi (Flatpak)", "org.sudachi_emu.sudachi", "data/sudachi"),
            ("Yuzu (Flatpak)", "org.yuzu_emu.yuzu", "data/yuzu"),
        ];
        for (label, app_id, subpath) in flatpak_entries {
            candidates.push((label, flatpak_root.join(app_id).join(subpath)));
        }
    }

    let mut seen = std::collections::BTreeSet::new();
    for (label, path) in candidates {
        if !path.is_dir() {
            continue;
        }
        if let Some((norm, layout)) = detect_switch_layout(&path)
            && seen.insert(norm.clone())
        {
            let suffix = match layout {
                SwitchLayoutKind::RyujinxFamily => "Ryujinx",
                SwitchLayoutKind::YuzuFamily => "Yuzu/Eden",
                SwitchLayoutKind::AtmosphereSd => "Atmosphere SD",
                SwitchLayoutKind::DirectModRoot => "Custom Mod Dir",
            };
            results.push(DetectedLocation {
                kind: layout.install_kind_str().to_string(),
                label: format!("{label} ({suffix})"),
                path: norm,
            });
        }
    }

    results
}

pub fn parse_steam_library_paths(vdf_content: &str) -> Vec<PathBuf> {
    let mut paths = Vec::new();
    for line in vdf_content.lines() {
        let trimmed = line.trim();
        let parts: Vec<&str> = trimmed.split('"').collect();
        if parts.len() >= 4 && parts[1].eq_ignore_ascii_case("path") {
            let unescaped = parts[3].replace("\\\\", "\\");
            if !unescaped.is_empty() {
                paths.push(PathBuf::from(unescaped));
            }
        }
    }
    paths
}

pub fn parse_steam_installdir(acf_content: &str) -> Option<String> {
    for line in acf_content.lines() {
        let trimmed = line.trim();
        let parts: Vec<&str> = trimmed.split('"').collect();
        if parts.len() >= 4 && parts[1].eq_ignore_ascii_case("installdir") {
            return Some(parts[3].to_string());
        }
    }
    None
}

pub fn find_steam_game_in_libraries(
    library_roots: &[PathBuf],
    steam_app_ids: &[u32],
    marker_files: &[String],
) -> Option<PathBuf> {
    for lib in library_roots {
        let steamapps = lib.join("steamapps");
        for app_id in steam_app_ids {
            let acf_path = steamapps.join(format!("appmanifest_{app_id}.acf"));
            let Ok(acf_text) = fs::read_to_string(&acf_path) else {
                continue;
            };
            if let Some(install_dir) = parse_steam_installdir(&acf_text) {
                let game_path = steamapps.join("common").join(install_dir);
                if game_path.is_dir() && verify_marker_files(&game_path, marker_files) {
                    return Some(game_path);
                }
            }
        }
    }
    None
}

pub fn verify_marker_files(dir: &Path, marker_files: &[String]) -> bool {
    marker_files.iter().all(|rel| dir.join(rel).exists())
}

pub fn discover_steam_libraries() -> Vec<PathBuf> {
    let mut roots = Vec::new();
    #[allow(unused_mut)]
    let mut candidates: Vec<PathBuf> = Vec::new();

    #[cfg(target_os = "windows")]
    {
        candidates.push(PathBuf::from(r"C:\Program Files (x86)\Steam"));
        candidates.push(PathBuf::from(r"C:\Program Files\Steam"));
    }

    #[cfg(target_os = "linux")]
    {
        if let Some(data_dir) = dirs::data_dir() {
            candidates.push(data_dir.join("Steam"));
        }
        if let Some(home) = dirs::home_dir() {
            candidates.push(home.join(".steam").join("steam"));
            candidates.push(
                home.join(".var")
                    .join("app")
                    .join("com.valvesoftware.Steam")
                    .join(".local")
                    .join("share")
                    .join("Steam"),
            );
        }
    }

    let mut seen = std::collections::BTreeSet::new();
    for steam_root in candidates {
        if !steam_root.is_dir() {
            continue;
        }
        if seen.insert(steam_root.clone()) {
            roots.push(steam_root.clone());
        }
        let vdf = steam_root.join("steamapps").join("libraryfolders.vdf");
        if let Ok(content) = fs::read_to_string(&vdf) {
            for extra in parse_steam_library_paths(&content) {
                if extra.is_dir() && seen.insert(extra.clone()) {
                    roots.push(extra);
                }
            }
        }
    }

    roots
}

pub fn detect_pc_game_dir(steam_app_ids: &[u32], marker_files: &[String]) -> Option<PathBuf> {
    if steam_app_ids.is_empty() {
        return None;
    }
    let libs = discover_steam_libraries();
    find_steam_game_in_libraries(&libs, steam_app_ids, marker_files)
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct UntrackedCatalogMod {
    pub game_id: String,
    pub game_title: String,
    pub target_id: String,
    pub platform_badge: PlatformBadge,
    pub latest_version: String,
    pub install_kind: String,
    pub install_path: String,
    pub title_id: Option<String>,
    pub mod_folder_name: Option<String>,
}

/// Detect mods from the catalog that already exist on disk (installed manually outside the updater)
/// and are not yet tracked in `installations`.
pub fn detect_untracked_catalog_mods(
    catalog: &CatalogIndex,
    installations: &[InstallationRecord],
    switch_roots: &[PathBuf],
) -> Vec<UntrackedCatalogMod> {
    let mut found = Vec::new();
    let mut seen_keys = std::collections::BTreeSet::new();

    let mut norm_switch_roots: Vec<(PathBuf, SwitchLayoutKind)> = Vec::new();
    for root in switch_roots {
        if !root.is_dir() {
            continue;
        }
        if let Some((norm, layout)) = detect_switch_layout(root)
            && !norm_switch_roots.iter().any(|(p, _)| p == &norm)
        {
            norm_switch_roots.push((norm, layout));
        }
    }

    let steam_libs = discover_steam_libraries();

    for game in &catalog.games {
        for target in &game.targets {
            let already_tracked = installations.iter().any(|i| {
                i.game_id == game.id && i.target_id == target.id && i.status == "installed"
            });
            if already_tracked {
                continue;
            }
            let dedupe_key = format!("{}:{}", game.id, target.id);
            if seen_keys.contains(&dedupe_key) {
                continue;
            }

            match target.target_kind {
                TargetKind::SwitchLayeredfs => {
                    let Some(sw) = &target.switch_meta else {
                        continue;
                    };
                    let want_folder = sw.mod_folder_name.trim();
                    if want_folder.is_empty() {
                        continue;
                    }
                    let mut matched: Option<(PathBuf, SwitchLayoutKind, String, String)> = None;
                    'root_loop: for (norm, layout) in &norm_switch_roots {
                        let mods_base = match layout {
                            SwitchLayoutKind::YuzuFamily => norm.join("load"),
                            SwitchLayoutKind::RyujinxFamily => norm.join("mods").join("contents"),
                            SwitchLayoutKind::DirectModRoot => norm.clone(),
                            SwitchLayoutKind::AtmosphereSd => continue,
                        };
                        if !mods_base.is_dir() {
                            continue;
                        }
                        for tid_entry in &sw.title_ids {
                            let tid = tid_entry.id.trim().to_ascii_uppercase();
                            let tid_dir = mods_base.join(&tid);
                            let Ok(rd) = fs::read_dir(&tid_dir) else {
                                continue;
                            };
                            for entry in rd.flatten() {
                                if !entry.path().is_dir() {
                                    continue;
                                }
                                let actual_name = entry.file_name().to_string_lossy().to_string();
                                if actual_name.eq_ignore_ascii_case(want_folder) {
                                    matched = Some((norm.clone(), *layout, tid, actual_name));
                                    break 'root_loop;
                                }
                            }
                        }
                    }
                    if let Some((root_path, layout, tid, actual_folder)) = matched {
                        seen_keys.insert(dedupe_key);
                        found.push(UntrackedCatalogMod {
                            game_id: game.id.clone(),
                            game_title: game.title.clone(),
                            target_id: target.id.clone(),
                            platform_badge: target.platform_badge,
                            latest_version: game.latest_release.version.clone(),
                            install_kind: layout.install_kind_str().to_string(),
                            install_path: root_path.to_string_lossy().to_string(),
                            title_id: Some(tid),
                            mod_folder_name: Some(actual_folder),
                        });
                    }
                }
                TargetKind::PcDir => {
                    let Some(pc) = &target.pc_meta else {
                        continue;
                    };
                    if pc.steam_app_ids.is_empty() {
                        continue;
                    }
                    if let Some(game_dir) =
                        find_steam_game_in_libraries(&steam_libs, &pc.steam_app_ids, &pc.marker_files)
                    {
                        // Require an explicit Unburger readme/marker so clean unmodded Steam installs are not flagged.
                        let has_unburger_marker = game_dir.join("README-Unburger.txt").is_file()
                            || game_dir.join("README_Unburger.txt").is_file();
                        if has_unburger_marker {
                            seen_keys.insert(dedupe_key);
                            found.push(UntrackedCatalogMod {
                                game_id: game.id.clone(),
                                game_title: game.title.clone(),
                                target_id: target.id.clone(),
                                platform_badge: target.platform_badge,
                                latest_version: game.latest_release.version.clone(),
                                install_kind: "pc_dir".to_string(),
                                install_path: game_dir.to_string_lossy().to_string(),
                                title_id: None,
                                mod_folder_name: None,
                            });
                        }
                    }
                }
                _ => {}
            }
        }
    }

    found
}

#[cfg(test)]
mod tests {
    use tempfile::tempdir;

    use super::*;

    #[test]
    fn parses_steam_vdf_and_finds_game() {
        let dir = tempdir().unwrap();
        let lib = dir.path().join("SteamLibrary");
        let game = lib.join("steamapps/common/MarySkelter2");
        fs::create_dir_all(&game).unwrap();
        fs::write(game.join("Game.exe"), b"mz").unwrap();
        fs::write(
            lib.join("steamapps/appmanifest_1496250.acf"),
            "\"AppState\" {\n  \"installdir\" \"MarySkelter2\"\n}\n",
        )
        .unwrap();

        let vdf = format!(
            "\"libraryfolders\" {{\n  \"0\" {{\n    \"path\" \"{}\"\n  }}\n}}\n",
            lib.display()
        );
        let libs = parse_steam_library_paths(&vdf);
        assert_eq!(libs, vec![lib]);

        let found =
            find_steam_game_in_libraries(&libs, &[1496250], &["Game.exe".to_string()]).unwrap();
        assert_eq!(found, game);
    }
}
