use std::fs;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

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
