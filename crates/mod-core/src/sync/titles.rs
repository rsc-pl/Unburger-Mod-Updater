use std::collections::BTreeMap;
use std::time::Duration;

use crate::catalog::schema::is_valid_switch_title_id;
use crate::error::Result;
use crate::state::StateStore;

pub const SETTING_SWITCH_TITLE_CACHE: &str = "sync_switch_title_cache_json";
const SWITCH_CHEATS_DB_VERSIONS_BASE: &str =
    "https://raw.githubusercontent.com/HamletDuFromage/switch-cheats-db/master/versions";

/// Clean trademarks and whitespace from upstream Switch title metadata.
pub fn clean_switch_title(raw: &str) -> String {
    let cleaned = raw
        .replace(['\u{2122}', '\u{00AE}', '\u{00A9}'], "")
        .replace(['\u{2013}', '\u{2014}'], "-");
    cleaned.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// Verified offline Switch title lookup covering major first-party and RPG titles.
/// Catalog titles and Ryujinx metadata always take precedence over this fallback table.
pub fn builtin_switch_title(title_id: &str) -> Option<&'static str> {
    match title_id {
        "0100000000010000" => Some("Super Mario Odyssey"),
        "010003F003A34000" => Some("Pokemon: Let's Go, Pikachu!"),
        "010012101468C000" => Some("Metroid Prime Remastered"),
        "010015100B514000" => Some("Super Mario 3D World + Bowser's Fury"),
        "0100152000022000" => Some("Mario Kart 8 Deluxe"),
        "0100187003A36000" => Some("Pokemon: Let's Go, Eevee!"),
        "01001F5010DFA000" => Some("Pokemon Legends: Arceus"),
        "01002570084BC000" => Some("Hollow Knight"),
        "010028600EBDA000" => Some("Super Mario 3D All-Stars"),
        "01002B301136E000" => Some("Bravely Default II"),
        "0100453019AA8000" => Some("Xenoblade X: Definitive Edition"),
        "010049900F546000" => Some("Super Mario Bros. Wonder"),
        "0100535012974000" => Some("Hades"),
        "010055D009F78000" => Some("Fire Emblem: Three Houses"),
        "01005CA01580E000" => Some("Persona 5 Royal"),
        "0100602016F94000" => Some("Unicorn Overlord"),
        "01006A800016E000" => Some("Super Smash Bros. Ultimate"),
        "01006BB00C6F0000" => Some("The Legend of Zelda: Link's Awakening"),
        "01006C300E9F0000" => Some("Dragon Quest XI S: Echoes of an Elusive Age"),
        "01006D0017F7A000" => Some("Mario & Luigi: Brothership"),
        "01006F8002326000" => Some("Animal Crossing: New Horizons"),
        "01006FE013472000" => Some("Mario Party Superstars"),
        "01007300020FA000" => Some("Astral Chain"),
        "010074F013262000" => Some("Xenoblade 3"),
        "010076F0049A2000" => Some("Bayonetta"),
        "01007960049A0000" => Some("Bayonetta 2"),
        "01007A3009184000" => Some("Princess Peach: Showtime!"),
        "01007E3006DDA000" => Some("Kirby Star Allies"),
        "01007EF00011E000" => Some("The Legend of Zelda: Breath of the Wild"),
        "010080D00AE02000" => Some("Bayonetta 3"),
        "01008CF01BAAC000" => Some("The Legend of Zelda: Echoes of Wisdom"),
        "01008DB008C2C000" => Some("Pokemon Shield"),
        "01008F6008C5E000" => Some("Pokemon Violet"),
        "010093801237C000" => Some("Metroid Dread"),
        "0100965017338000" => Some("Super Mario Party Jamboree"),
        "01009B90006DC000" => Some("Octopath Traveler"),
        "01009D901BC56000" => Some("Donkey Kong Country Returns HD"),
        "0100A00019DE0000" => Some("Hades II"),
        "0100A3501946E000" => Some("Octopath Traveler II"),
        "0100A3900C3E2000" => Some("Paper Mario: The Origami King"),
        "0100A3D008C5C000" => Some("Pokemon Scarlet"),
        "0100A5C00D162000" => Some("Cuphead"),
        "0100A6301214E000" => Some("Fire Emblem Engage"),
        "0100ABF008968000" => Some("Pokemon Sword"),
        "0100B04011742000" => Some("Monster Hunter Rise"),
        "0100B7C00933A000" => Some("Pikmin 4"),
        "0100C2500FC20000" => Some("Splatoon 3"),
        "0100CD8011B5C000" => Some("Luigi's Mansion 3"),
        "0100D8701881C000" => Some("Shin Megami Tensei V: Vengeance"),
        "0100E65002BB8000" => Some("Stardew Valley"),
        "0100E95004038000" => Some("Xenoblade 2"),
        "0100F2C0115B6000" => Some("The Legend of Zelda: Tears of the Kingdom"),
        "0100FF500E34A000" => Some("Xenoblade Definitive Edition"),
        _ => None,
    }
}

/// Load persisted online-resolved TitleID -> game title cache from SQLite settings.
pub fn load_persisted_title_cache(store: &StateStore) -> BTreeMap<String, String> {
    let Ok(Some(raw)) = store.get_setting(SETTING_SWITCH_TITLE_CACHE) else {
        return BTreeMap::new();
    };
    serde_json::from_str::<BTreeMap<String, String>>(&raw).unwrap_or_default()
}

/// Merge newly resolved TitleID -> game title pairs into SQLite settings.
pub fn merge_persisted_title_cache(
    store: &StateStore,
    additions: &BTreeMap<String, String>,
) -> Result<()> {
    if additions.is_empty() {
        return Ok(());
    }
    let mut existing = load_persisted_title_cache(store);
    let mut changed = false;
    for (tid, name) in additions {
        let clean_tid = tid.trim().to_ascii_uppercase();
        let clean_name = name.trim().to_string();
        if is_valid_switch_title_id(&clean_tid)
            && !clean_name.is_empty()
            && existing.get(&clean_tid) != Some(&clean_name)
        {
            existing.insert(clean_tid, clean_name);
            changed = true;
        }
    }
    if changed {
        let encoded = serde_json::to_string(&existing)?;
        store.set_setting(SETTING_SWITCH_TITLE_CACHE, &encoded)?;
    }
    Ok(())
}

/// Fetch official game names for a small set of unresolved Switch/Switch 2 TitleIDs
/// from the lightweight per-TitleID metadata files (~300 bytes each) on raw.githubusercontent.com.
pub async fn fetch_remote_switch_titles(title_ids: &[String]) -> BTreeMap<String, String> {
    let mut unique: Vec<String> = Vec::new();
    for tid in title_ids {
        let up = tid.trim().to_ascii_uppercase();
        if is_valid_switch_title_id(&up) && !unique.contains(&up) {
            unique.push(up);
        }
    }
    if unique.is_empty() {
        return BTreeMap::new();
    }

    let Ok(client) = reqwest::Client::builder()
        .connect_timeout(Duration::from_secs(4))
        .timeout(Duration::from_secs(6))
        .build()
    else {
        return BTreeMap::new();
    };

    let sem = std::sync::Arc::new(tokio::sync::Semaphore::new(6));
    let mut handles = Vec::with_capacity(unique.len());
    for tid in unique {
        let c = client.clone();
        let permit_sem = sem.clone();
        handles.push(tokio::spawn(async move {
            let Ok(_permit) = permit_sem.acquire_owned().await else {
                return None;
            };
            let url = format!("{SWITCH_CHEATS_DB_VERSIONS_BASE}/{tid}.json");
            let resp = c.get(&url).send().await.ok()?;
            if !resp.status().is_success() {
                return None;
            }
            let val = resp.json::<serde_json::Value>().await.ok()?;
            let raw_title = val.get("title").and_then(|v| v.as_str())?;
            let cleaned = clean_switch_title(raw_title);
            if cleaned.is_empty() {
                None
            } else {
                Some((tid, cleaned))
            }
        }));
    }

    let mut resolved = BTreeMap::new();
    for h in handles {
        if let Ok(Some((tid, name))) = h.await {
            resolved.insert(tid, name);
        }
    }
    resolved
}
