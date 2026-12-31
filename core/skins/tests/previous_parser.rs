//! A palette written by this build (with `danger` and `waiting`) must still load on the build before
//! them: a synced skin reaches computers that have not updated. `previous` is that build's palette
//! parser, frozen here (15 tokens, the required pairs, unknown keys ignored).

use skins::contrast::ratio;
use skins::palette::{default_palette, parse_palette};
use skins::{whimbrel_default, UserSkinStore};
use serde_json::{json, Value};

const PREVIOUS_TOKENS: [&str; 15] = [
    "backgroundPage",
    "backgroundCard",
    "border",
    "textPrimary",
    "textSecondary",
    "accentPrimary",
    "accentSecondary",
    "accentHighlight",
    "error",
    "warning",
    "success",
    "link",
    "selection",
    "highlight",
    "textOnAccent",
];

const PREVIOUS_PAIRS: [(&str, &str); 7] = [
    ("textPrimary", "backgroundPage"),
    ("textPrimary", "backgroundCard"),
    ("textSecondary", "backgroundPage"),
    ("textSecondary", "backgroundCard"),
    ("textPrimary", "selection"),
    ("textPrimary", "highlight"),
    ("textOnAccent", "accentPrimary"),
];

/// The colours the previous build read from one variant, or `None` when it would not have loaded it
/// (a known token that is not `#rrggbb`, or a variant it would have replaced for contrast).
fn previous(variant: &Value) -> Option<Vec<(&'static str, u32)>> {
    let raw = variant.as_object()?;
    let mut out = Vec::new();
    for token in PREVIOUS_TOKENS {
        let s = raw.get(token)?.as_str()?;
        out.push((token, u32::from_str_radix(s.strip_prefix('#')?, 16).ok()?));
    }
    let get = |name: &str| out.iter().find(|(t, _)| *t == name).map(|&(_, c)| c);
    for (fg, bg) in PREVIOUS_PAIRS {
        if ratio(get(fg)?, get(bg)?) < 4.5 {
            return None;
        }
    }
    Some(out)
}

fn synced_palette() -> Value {
    let variant = json!({
        "backgroundPage": "#FFFFFF", "backgroundCard": "#FFFFFF", "border": "#CCCCCC",
        "textPrimary": "#111111", "textSecondary": "#333333", "accentPrimary": "#0A3D91",
        "accentSecondary": "#444444", "accentHighlight": "#FFD400", "error": "#B00020",
        "warning": "#7A4B00", "success": "#0B6B2B", "link": "#0000CC", "selection": "#E0E0E0",
        "highlight": "#FFF2A8", "textOnAccent": "#FFFFFF",
        "danger": "#8C0E08", "waiting": "#2B59B0"
    });
    json!({ "id": "user-new-p1", "name": "New", "light": variant })
}

#[test]
fn a_palette_with_the_new_tokens_loads_on_the_previous_parser() {
    let palette = synced_palette();
    let colours = previous(&palette["light"]).expect("the previous build loads it");
    assert_eq!(colours.len(), 15);
    assert!(colours.contains(&("error", 0xB00020)));
    assert!(colours.contains(&("warning", 0x7A4B00)));
}

/// What this build writes for a synced skin, read by the previous rules.
#[test]
fn a_skin_this_build_saves_loads_on_the_previous_parser() {
    let palette = parse_palette(
        &serde_json::to_vec(&synced_palette()).unwrap(),
        &default_palette(),
    )
    .unwrap();
    let dir = tempfile::tempdir().unwrap();
    let store = UserSkinStore::new(dir.path());
    let mut skin = whimbrel_default();
    skin.id = "user-new".into();
    skin.palettes = vec!["user-new-p1".into()];
    store.save(&skin, &[palette], &[]).unwrap();
    let files = store.palette_files("user-new");
    let written: Value = serde_json::from_slice(&files[0].1).unwrap();
    assert_eq!(written["light"]["danger"], "#8C0E08");
    assert_eq!(written["light"]["waiting"], "#2B59B0");
    let colours = previous(&written["light"]).expect("the previous build loads it");
    assert!(colours.contains(&("warning", 0x7A4B00)));
}

#[test]
fn every_built_in_palette_loads_on_the_previous_parser() {
    let repo = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../..");
    let mut count = 0;
    for dir in ["themes", "skins/palettes"] {
        for entry in std::fs::read_dir(repo.join(dir)).unwrap() {
            let path = entry.unwrap().path();
            if path.extension().is_none_or(|x| x != "json") {
                continue;
            }
            let file: Value = serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
            for mode in ["light", "dark"] {
                if let Some(variant) = file.get(mode) {
                    assert!(previous(variant).is_some(), "{} {mode}", path.display());
                    count += 1;
                }
            }
        }
    }
    assert!(count > 20, "{count} variants");
}
