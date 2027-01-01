use std::collections::HashMap;
use std::io::Read;
use std::sync::OnceLock;

use flate2::read::GzDecoder;

const EMBEDDED_SWITCH_TITLES_GZ: &[u8] = include_bytes!("../../data/switch_titles.tsv.gz");

static TITLE_DB: OnceLock<HashMap<String, String>> = OnceLock::new();

/// Clean trademarks and whitespace from upstream Switch title metadata.
pub fn clean_switch_title(raw: &str) -> String {
    let cleaned = raw
        .replace(['\u{2122}', '\u{00AE}', '\u{00A9}'], "")
        .replace(['\u{2013}', '\u{2014}'], "-");
    cleaned.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn load_embedded_title_db() -> HashMap<String, String> {
    let mut decoder = GzDecoder::new(EMBEDDED_SWITCH_TITLES_GZ);
    let mut text = String::new();
    if decoder.read_to_string(&mut text).is_err() {
        return HashMap::new();
    }
    let mut map = HashMap::with_capacity(26_500);
    for line in text.lines() {
        if let Some((tid, name)) = line.split_once('\t') {
            let tid_trim = tid.trim();
            let name_trim = name.trim();
            if tid_trim.len() == 16 && !name_trim.is_empty() {
                map.insert(tid_trim.to_ascii_uppercase(), name_trim.to_string());
            }
        }
    }
    map
}

/// Offline lookup against the embedded Nintendo Switch TitleDB (25,000+ US/EU/JP titles).
/// Catalog titles and local Ryujinx metadata still take precedence when present.
pub fn builtin_switch_title(title_id: &str) -> Option<&'static str> {
    let db = TITLE_DB.get_or_init(load_embedded_title_db);
    let upper = title_id.trim().to_ascii_uppercase();
    db.get(&upper).map(String::as_str)
}
