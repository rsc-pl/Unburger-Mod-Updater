use rand::rngs::OsRng;
use rand::seq::SliceRandom;
use rand::Rng;

const ADJECTIVES: &[&str] = &[
    "Midnight",
    "Neon",
    "Golden",
    "Crimson",
    "Silent",
    "Sakura",
    "Shadow",
    "Velvet",
    "Lucky",
    "Astral",
    "Silver",
    "Electric",
    "Stormy",
    "Frozen",
    "Amber",
    "Cobalt",
    "Scarlet",
    "Lunar",
    "Misty",
    "Solar",
];

const NOUNS: &[&str] = &[
    "Onigiri",
    "Kitsune",
    "Tanuki",
    "Ramen",
    "Ronin",
    "Mochi",
    "Shiba",
    "Daruma",
    "Taiyaki",
    "Tengu",
    "Katana",
    "Bento",
    "Matcha",
    "Torii",
    "Bonsai",
    "Koi",
    "Shogun",
    "Yuzu",
    "Kappa",
    "Origami",
];

/// Generate an editable English-adjective + Japanese-noun LAN device name.
pub fn generate_japanese_name() -> String {
    let mut rng = OsRng;
    let adj = ADJECTIVES.choose(&mut rng).copied().unwrap_or("Midnight");
    let noun = NOUNS.choose(&mut rng).copied().unwrap_or("Kitsune");
    format!("{adj} {noun}")
}

/// Generate a persistent random 128-bit hex device identifier.
pub fn generate_device_id() -> String {
    let mut bytes = [0u8; 16];
    OsRng.fill(&mut bytes);
    hex::encode(bytes)
}

/// Generate a 256-bit random hex Bearer token for a paired peer.
pub fn generate_auth_token() -> String {
    let mut bytes = [0u8; 32];
    OsRng.fill(&mut bytes);
    hex::encode(bytes)
}

/// Generate a one-time 6-digit numeric pairing PIN.
pub fn generate_pairing_pin() -> String {
    let n: u32 = OsRng.gen_range(0..1_000_000);
    format!("{n:06}")
}
