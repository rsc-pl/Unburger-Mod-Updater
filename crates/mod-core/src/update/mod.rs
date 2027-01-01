use serde::{Deserialize, Serialize};

use crate::catalog::schema::{AppLatest, CatalogIndex};
use crate::state::InstallationRecord;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum UpdateKind {
    UpToDate,
    UpdateAvailable,
    Ignored,
    Orphaned,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct UpdateCheckItem {
    pub installation_id: i64,
    pub game_id: String,
    pub target_id: String,
    pub install_path: String,
    pub installed_tag: String,
    pub latest_tag: Option<String>,
    pub latest_version: Option<String>,
    pub kind: UpdateKind,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct UpdateSummary {
    pub items: Vec<UpdateCheckItem>,
    pub available_count: usize,
    pub app_update: Option<AppLatest>,
}

fn parse_semver_tuple(raw: &str) -> Option<(u64, u64, u64)> {
    let cleaned = raw.trim().trim_start_matches(['v', 'V']);
    let core = cleaned.split(['-', '+']).next().unwrap_or(cleaned);
    let mut parts = core.split('.');
    let major = parts.next()?.parse::<u64>().ok()?;
    let minor = parts.next().unwrap_or("0").parse::<u64>().ok()?;
    let patch = parts.next().unwrap_or("0").parse::<u64>().ok()?;
    Some((major, minor, patch))
}

pub fn is_newer_app_version(latest: &str, current: &str) -> bool {
    match (parse_semver_tuple(latest), parse_semver_tuple(current)) {
        (Some(l), Some(c)) => l > c,
        _ => latest.trim().trim_start_matches(['v', 'V']) != current.trim().trim_start_matches(['v', 'V']),
    }
}

pub fn check_updates(
    catalog: &CatalogIndex,
    installations: &[InstallationRecord],
    host_asset_key: &str,
    current_app_version: &str,
) -> UpdateSummary {
    let mut items = Vec::with_capacity(installations.len());
    let mut available_count = 0usize;

    for inst in installations {
        if inst.status != "installed" && inst.status != "external_tracked" {
            continue;
        }

        let game = catalog.games.iter().find(|g| g.id == inst.game_id);
        let target = game.and_then(|g| g.targets.iter().find(|t| t.id == inst.target_id));

        let (Some(game), Some(target)) = (game, target) else {
            items.push(UpdateCheckItem {
                installation_id: inst.id,
                game_id: inst.game_id.clone(),
                target_id: inst.target_id.clone(),
                install_path: inst.install_path.clone(),
                installed_tag: inst.installed_tag.clone(),
                latest_tag: None,
                latest_version: None,
                kind: UpdateKind::Orphaned,
            });
            continue;
        };

        let latest_tag = &game.latest_release.tag;
        let latest_sha = target
            .asset_for_host(host_asset_key)
            .map(|a| a.sha256.as_str());

        let tag_changed = latest_tag != &inst.installed_tag;
        let hash_changed = match (latest_sha, inst.installed_sha256.as_deref()) {
            (Some(l), Some(i)) => !l.eq_ignore_ascii_case(i),
            _ => false,
        };

        let kind = if !tag_changed && !hash_changed {
            UpdateKind::UpToDate
        } else if inst.ignored_update_tag.as_deref() == Some(latest_tag.as_str()) {
            UpdateKind::Ignored
        } else {
            available_count += 1;
            UpdateKind::UpdateAvailable
        };

        items.push(UpdateCheckItem {
            installation_id: inst.id,
            game_id: inst.game_id.clone(),
            target_id: inst.target_id.clone(),
            install_path: inst.install_path.clone(),
            installed_tag: inst.installed_tag.clone(),
            latest_tag: Some(latest_tag.clone()),
            latest_version: Some(game.latest_release.version.clone()),
            kind,
        });
    }

    let app_update = catalog
        .app_latest
        .as_ref()
        .filter(|latest| is_newer_app_version(&latest.version, current_app_version))
        .cloned();

    UpdateSummary {
        items,
        available_count,
        app_update,
    }
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;

    use super::*;
    use crate::catalog::schema::*;

    fn test_catalog() -> CatalogIndex {
        let mut assets = BTreeMap::new();
        assets.insert(
            "any".to_string(),
            ResolvedAsset {
                name: "mod_v1.2.zip".to_string(),
                url: "https://github.com/unburger/g/releases/download/v1.2/mod_v1.2.zip".to_string(),
                size_bytes: 100,
                sha256: "b".repeat(64),
            },
        );

        CatalogIndex {
            schema_version: 1,
            generated_at: "2026-12-28T12:00:00Z".to_string(),
            app_latest: Some(AppLatest {
                version: "0.2.0".to_string(),
                tag: "v0.2.0".to_string(),
                release_url: "https://github.com/unburger/updater/releases/tag/v0.2.0".to_string(),
                assets: BTreeMap::new(),
            }),
            games: vec![GameEntry {
                id: "game-a".to_string(),
                title: "Game A".to_string(),
                sort_title: None,
                cover_url: None,
                tags: vec![],
                summary: LocalizedText::default(),
                description: LocalizedText::default(),
                homepage_url: None,
                latest_release: ReleaseInfo {
                    tag: "v1.2".to_string(),
                    version: "1.2".to_string(),
                    published_at: "2026-12-28T00:00:00Z".to_string(),
                    release_url: "https://github.com/unburger/g/releases/tag/v1.2".to_string(),
                    changelog: LocalizedText::default(),
                },
                targets: vec![TargetEntry {
                    id: "t1".to_string(),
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
                    pipeline: vec![],
                }],
            }],
        }
    }

    fn make_inst(id: i64, game: &str, tag: &str, sha: &str, ignored: Option<&str>) -> InstallationRecord {
        InstallationRecord {
            id,
            game_id: game.to_string(),
            target_id: "t1".to_string(),
            install_path: format!("/p/{id}"),
            install_kind: "pc_dir".to_string(),
            status: "installed".to_string(),
            installed_tag: tag.to_string(),
            installed_version: tag.trim_start_matches('v').to_string(),
            installed_asset: None,
            installed_sha256: Some(sha.to_string()),
            title_id: None,
            mod_folder_name: None,
            source_disc_path: None,
            output_disc_path: None,
            ignored_update_tag: ignored.map(str::to_string),
            installed_at: String::new(),
            updated_at: String::new(),
        }
    }

    #[test]
    fn classifies_all_update_states() {
        let cat = test_catalog();
        let installs = vec![
            make_inst(1, "game-a", "v1.1", &"a".repeat(64), None),
            make_inst(2, "game-a", "v1.2", &"b".repeat(64), None),
            make_inst(3, "game-a", "v1.1", &"a".repeat(64), Some("v1.2")),
            make_inst(4, "removed-game", "v1.0", &"c".repeat(64), None),
        ];

        let summary = check_updates(&cat, &installs, "linux-x64", "0.1.0");
        assert_eq!(summary.available_count, 1);
        assert!(summary.app_update.is_some());
        assert_eq!(summary.items[0].kind, UpdateKind::UpdateAvailable);
        assert_eq!(summary.items[1].kind, UpdateKind::UpToDate);
        assert_eq!(summary.items[2].kind, UpdateKind::Ignored);
        assert_eq!(summary.items[3].kind, UpdateKind::Orphaned);

        let newer_local = check_updates(&cat, &installs, "linux-x64", "0.2.1");
        assert!(newer_local.app_update.is_none());

        let equal_local = check_updates(&cat, &installs, "linux-x64", "0.2.0");
        assert!(equal_local.app_update.is_none());

        assert!(!is_newer_app_version("0.1.4", "0.2.0"));
        assert!(is_newer_app_version("0.2.0", "0.1.4"));
        assert!(is_newer_app_version("0.10.0", "0.2.0"));
    }
}
