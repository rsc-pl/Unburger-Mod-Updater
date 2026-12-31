use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};
use url::Url;

use crate::error::{CoreError, Result};

pub const SUPPORTED_SCHEMA_VERSION: u32 = 1;

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct LocalizedText(pub BTreeMap<String, String>);

impl LocalizedText {
    pub fn resolve<'a>(&'a self, lang: &str) -> &'a str {
        let normalized = lang
            .split(['-', '_'])
            .next()
            .unwrap_or(lang)
            .to_ascii_lowercase();

        if let Some(val) = self.0.get(&normalized) {
            return val.as_str();
        }
        if let Some(val) = self.0.get("en") {
            return val.as_str();
        }
        if let Some(val) = self.0.get("pl") {
            return val.as_str();
        }
        self.0.values().next().map(String::as_str).unwrap_or("")
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CatalogIndex {
    pub schema_version: u32,
    pub generated_at: String,
    #[serde(default)]
    pub app_latest: Option<AppLatest>,
    pub games: Vec<GameEntry>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AppLatest {
    pub version: String,
    pub tag: String,
    pub release_url: String,
    #[serde(default)]
    pub assets: BTreeMap<String, ResolvedAsset>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct GameEntry {
    pub id: String,
    pub title: String,
    #[serde(default)]
    pub sort_title: Option<String>,
    #[serde(default)]
    pub cover_url: Option<String>,
    #[serde(default)]
    pub tags: Vec<String>,
    pub summary: LocalizedText,
    #[serde(default)]
    pub description: LocalizedText,
    #[serde(default)]
    pub homepage_url: Option<String>,
    pub latest_release: ReleaseInfo,
    pub targets: Vec<TargetEntry>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ReleaseInfo {
    pub tag: String,
    pub version: String,
    pub published_at: String,
    pub release_url: String,
    #[serde(default)]
    pub changelog: LocalizedText,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TargetKind {
    SwitchLayeredfs,
    DiscImage,
    RomFile,
    PcDir,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PlatformBadge {
    Switch,
    Switch2,
    Psp,
    Ps1,
    Ps2,
    Pc,
    Gba,
    Nds,
    #[serde(rename = "3ds")]
    ThreeDs,
    Other,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum HostOs {
    Windows,
    Linux,
    Android,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TargetEntry {
    pub id: String,
    pub target_kind: TargetKind,
    pub platform_badge: PlatformBadge,
    pub label: LocalizedText,
    pub supported_hosts: Vec<HostOs>,
    pub resolved_assets: BTreeMap<String, ResolvedAsset>,
    #[serde(default)]
    pub switch_meta: Option<SwitchMeta>,
    #[serde(default)]
    pub disc_meta: Option<DiscMeta>,
    #[serde(default)]
    pub pc_meta: Option<PcMeta>,
    #[serde(default)]
    pub android_notes: Option<AndroidNotes>,
    #[serde(default)]
    pub optional_patches: Vec<OptionalPatchSpec>,
    #[serde(default)]
    pub cli_options: Vec<CliOptionSpec>,
    pub pipeline: Vec<StepSpec>,
}

impl TargetEntry {
    pub fn asset_for_host(&self, host_key: &str) -> Option<&ResolvedAsset> {
        self.resolved_assets
            .get(host_key)
            .or_else(|| self.resolved_assets.get("any"))
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ResolvedAsset {
    pub name: String,
    pub url: String,
    pub size_bytes: u64,
    pub sha256: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SwitchMeta {
    pub mod_folder_name: String,
    pub title_ids: Vec<SwitchTitleId>,
    #[serde(default)]
    pub supported_game_versions: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SwitchTitleId {
    pub id: String,
    pub region: String,
    #[serde(default)]
    pub default: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CueMode {
    SingleTrack,
    MultiTrack,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DiscMeta {
    pub console: String,
    pub accepted_extensions: Vec<String>,
    #[serde(default)]
    pub decompress_cso: bool,
    #[serde(default)]
    pub cue_mode: Option<CueMode>,
    #[serde(default)]
    pub patch_track_index: Option<u8>,
    pub valid_dumps: Vec<ValidDump>,
    pub output_naming: String,
    #[serde(default)]
    pub expected_output_sha256: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ValidDump {
    pub label: String,
    #[serde(default)]
    pub disc_id: Option<String>,
    #[serde(default)]
    pub sha256: Option<String>,
    #[serde(default)]
    pub md5: Option<String>,
    #[serde(default)]
    pub crc32: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PcMeta {
    #[serde(default)]
    pub steam_app_ids: Vec<u32>,
    #[serde(default)]
    pub marker_files: Vec<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AndroidMode {
    Native,
    DownloadAndDroiddeck,
    DownloadOnly,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AndroidNotes {
    pub mode: AndroidMode,
    #[serde(default)]
    pub droiddeck_hint: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ByteHunk {
    pub offset: u64,
    pub original_hex: String,
    pub patched_hex: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum OptionalPatchVariant {
    HexBytes {
        edition_label: String,
        #[serde(default)]
        clean_hashes: Vec<String>,
        #[serde(default)]
        applied_hashes: Vec<String>,
        #[serde(default)]
        legacy_hashes: Vec<String>,
        hunks: Vec<ByteHunk>,
        #[serde(default)]
        legacy_reset_hunks: Vec<ByteHunk>,
        #[serde(default)]
        expected_apply_hash: BTreeMap<String, String>,
        #[serde(default)]
        expected_restore_hash: BTreeMap<String, String>,
    },
    Xdelta3FromArchive {
        edition_label: String,
        clean_sha256: String,
        #[serde(default)]
        applied_sha256: Option<String>,
        patch_glob: String,
    },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct OptionalPatchSpec {
    pub id: String,
    pub label: LocalizedText,
    #[serde(default)]
    pub description: LocalizedText,
    pub target_file: String,
    #[serde(default)]
    pub backup_suffix: Option<String>,
    pub variants: Vec<OptionalPatchVariant>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CliOptionSpec {
    pub id: String,
    pub label: LocalizedText,
    #[serde(default)]
    pub description: LocalizedText,
    #[serde(default)]
    pub default_enabled: bool,
    #[serde(default)]
    pub args_when_enabled: Vec<String>,
    #[serde(default)]
    pub args_when_disabled: Vec<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum BinaryPatchFormat {
    Xdelta3,
    Ppf,
    Bps,
    Ips,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "step", rename_all = "snake_case")]
pub enum StepSpec {
    PreflightCheck {
        #[serde(default)]
        require_files: Vec<String>,
        #[serde(default)]
        min_free_bytes: Option<u64>,
    },
    BackupFiles {
        paths: Vec<String>,
    },
    ExtractToStaging {
        #[serde(default)]
        strip_components: usize,
    },
    CopyTree {
        #[serde(default)]
        source_subdir: Option<String>,
        #[serde(default)]
        dest_subdir: Option<String>,
        #[serde(default)]
        exclude_globs: Vec<String>,
    },
    SwitchLayeredfsInstall {
        #[serde(default)]
        source_subdir: Option<String>,
    },
    PrepareDiscImage {
        #[serde(default)]
        decompress_cso: bool,
    },
    VerifySourceDisc {
        #[serde(default)]
        allow_override: bool,
    },
    ApplyBinaryPatch {
        format: BinaryPatchFormat,
        patch_glob: String,
    },
    RunExternalPatcher {
        executable: BTreeMap<String, String>,
        #[serde(default)]
        args: Vec<String>,
        #[serde(default)]
        cwd: Option<String>,
        #[serde(default)]
        allow_wine_fallback: bool,
        #[serde(default)]
        timeout_secs: Option<u64>,
    },
    VerifyPostInstall {
        #[serde(default)]
        expect_files: Vec<String>,
        #[serde(default)]
        expected_sha256: Option<String>,
    },
}

pub fn is_valid_sha256(value: &str) -> bool {
    value.len() == 64 && value.bytes().all(|b| b.is_ascii_hexdigit())
}

pub fn is_valid_switch_title_id(value: &str) -> bool {
    value.len() == 16 && value.bytes().all(|b| b.is_ascii_hexdigit())
}

pub fn is_allowed_download_url(raw_url: &str) -> bool {
    let Ok(parsed) = Url::parse(raw_url) else {
        return false;
    };
    if parsed.scheme() != "https" {
        return false;
    }
    matches!(
        parsed.host_str(),
        Some("github.com")
            | Some("objects.githubusercontent.com")
            | Some("release-assets.githubusercontent.com")
    )
}

pub fn validate_catalog(index: &CatalogIndex) -> Result<()> {
    if index.schema_version != SUPPORTED_SCHEMA_VERSION {
        return Err(CoreError::UnsupportedSchemaVersion {
            found: index.schema_version,
            supported: SUPPORTED_SCHEMA_VERSION,
        });
    }

    for game in &index.games {
        if game.id.trim().is_empty() || game.title.trim().is_empty() {
            return Err(CoreError::InvalidCatalog(
                "game id and title must not be empty".to_string(),
            ));
        }
        if game.targets.is_empty() {
            return Err(CoreError::InvalidCatalog(format!(
                "game '{}' defines no targets",
                game.id
            )));
        }

        for target in &game.targets {
            if target.resolved_assets.is_empty() {
                return Err(CoreError::InvalidCatalog(format!(
                    "target '{}/{}' defines no resolved assets",
                    game.id, target.id
                )));
            }

            for (key, asset) in &target.resolved_assets {
                if !is_valid_sha256(&asset.sha256) {
                    return Err(CoreError::InvalidCatalog(format!(
                        "invalid SHA-256 for '{}/{}/{}'",
                        game.id, target.id, key
                    )));
                }
                if !is_allowed_download_url(&asset.url) {
                    return Err(CoreError::InvalidDownloadUrl(asset.url.clone()));
                }
            }

            if let Some(sw) = &target.switch_meta {
                if sw.mod_folder_name.trim().is_empty()
                    || sw.mod_folder_name.contains('/')
                    || sw.mod_folder_name.contains('\\')
                    || sw.mod_folder_name.contains("..")
                {
                    return Err(CoreError::InvalidCatalog(format!(
                        "invalid switch mod_folder_name in '{}/{}'",
                        game.id, target.id
                    )));
                }
                for tid in &sw.title_ids {
                    if !is_valid_switch_title_id(&tid.id) {
                        return Err(CoreError::InvalidCatalog(format!(
                            "invalid switch TitleID '{}' in '{}/{}'",
                            tid.id, game.id, target.id
                        )));
                    }
                }
            }
        }
    }

    Ok(())
}

pub fn parse_sha256sums(content: &str) -> Result<BTreeMap<String, String>> {
    let mut map = BTreeMap::new();
    for (idx, raw_line) in content.lines().enumerate() {
        let line = raw_line.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let mut parts = line.splitn(2, char::is_whitespace);
        let hash = parts.next().unwrap_or("").trim();
        let rest = parts.next().unwrap_or("").trim();
        let filename = rest.strip_prefix('*').unwrap_or(rest).trim();

        if !is_valid_sha256(hash) || filename.is_empty() {
            return Err(CoreError::InvalidCatalog(format!(
                "malformed checksum line {}",
                idx + 1
            )));
        }
        map.insert(filename.to_string(), hash.to_ascii_lowercase());
    }
    Ok(map)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample_index() -> CatalogIndex {
        let raw = r#"{
            "schema_version": 1,
            "generated_at": "2026-12-28T12:00:00Z",
            "games": [
                {
                    "id": "example-psp-mod",
                    "title": "Example PSP Game",
                    "summary": { "en": "PSP localization fix", "pl": "Poprawka PSP" },
                    "latest_release": {
                        "tag": "v1.0.0",
                        "version": "1.0.0",
                        "published_at": "2026-12-20T18:00:00Z",
                        "release_url": "https://github.com/example/example-psp/releases/tag/v1.0.0"
                    },
                    "targets": [
                        {
                            "id": "psp-iso",
                            "target_kind": "disc_image",
                            "platform_badge": "psp",
                            "label": { "pl": "PSP", "en": "PSP" },
                            "supported_hosts": ["windows", "linux", "android"],
                            "resolved_assets": {
                                "any": {
                                    "name": "example-psp_v1.0.0.zip",
                                    "url": "https://github.com/example/example-psp/releases/download/v1.0.0/example-psp_v1.0.0.zip",
                                    "size_bytes": 1024,
                                    "sha256": "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef"
                                }
                            },
                            "pipeline": [
                                { "step": "extract_to_staging" },
                                { "step": "apply_binary_patch", "format": "xdelta3", "patch_glob": "*.xdelta" }
                            ]
                        }
                    ]
                }
            ]
        }"#;
        serde_json::from_str(raw).unwrap()
    }

    #[test]
    fn validates_valid_catalog() {
        let index = sample_index();
        assert!(validate_catalog(&index).is_ok());
    }

    #[test]
    fn rejects_unsupported_schema_version() {
        let mut index = sample_index();
        index.schema_version = 99;
        assert!(matches!(
            validate_catalog(&index),
            Err(CoreError::UnsupportedSchemaVersion {
                found: 99,
                supported: 1
            })
        ));
    }

    #[test]
    fn rejects_non_github_asset_url() {
        let mut index = sample_index();
        index.games[0].targets[0]
            .resolved_assets
            .get_mut("any")
            .unwrap()
            .url = "https://evil.example.com/mod.zip".to_string();
        assert!(matches!(
            validate_catalog(&index),
            Err(CoreError::InvalidDownloadUrl(_))
        ));
    }

    #[test]
    fn localized_text_falls_back_cleanly() {
        let mut map = BTreeMap::new();
        map.insert("en".to_string(), "Hello".to_string());
        map.insert("pl".to_string(), "Cześć".to_string());
        let text = LocalizedText(map);

        assert_eq!(text.resolve("pl-PL"), "Cześć");
        assert_eq!(text.resolve("de"), "Hello");
    }

    #[test]
    fn parses_standard_sha256sums() {
        let body = "\
# comment
0123456789ABCDEF0123456789abcdef0123456789abcdef0123456789abcdef  game_v1.zip
fedcba9876543210fedcba9876543210fedcba9876543210fedcba9876543210 *patch.7z
";
        let parsed = parse_sha256sums(body).unwrap();
        assert_eq!(parsed.len(), 2);
        assert_eq!(
            parsed.get("game_v1.zip").unwrap(),
            "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef"
        );
        assert!(parsed.contains_key("patch.7z"));
    }
}
