//! The four status colours (danger, warning, waiting, success): the two new tokens, the contrast
//! check that falls back one colour at a time, and what an existing person's own skin keeps.

use skins::contrast::{self, ratio, StatusColour, MARK_RATIO, MIN_RATIO};
use skins::palette::{default_palette, load_palettes, parse_palette, Token, Variant};
use skins::repair::all_pairs;
use skins::{whimbrel_default, Palette, UserSkinStore};
use std::path::PathBuf;

fn repo() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../..")
}

fn built_in_palettes() -> Vec<Palette> {
    let fallback = default_palette();
    let mut all = load_palettes(&repo().join("themes"), &fallback);
    all.extend(
        load_palettes(&repo().join("skins/palettes"), &fallback)
            .into_iter()
            .skip(1),
    );
    all
}

#[test]
fn every_built_in_sets_danger_and_waiting_in_its_file() {
    let mut missing = Vec::new();
    for dir in ["themes", "skins/palettes"] {
        for entry in std::fs::read_dir(repo().join(dir)).unwrap() {
            let path = entry.unwrap().path();
            if path.extension().is_none_or(|x| x != "json") {
                continue;
            }
            let file: serde_json::Value =
                serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
            for mode in ["light", "dark"] {
                let Some(v) = file.get(mode) else { continue };
                for token in ["danger", "waiting"] {
                    if v.get(token).is_none() {
                        missing.push(format!("{} {mode} {token}", path.display()));
                    }
                }
            }
        }
    }
    assert!(missing.is_empty(), "{missing:#?}");
}

#[test]
fn every_built_in_status_colour_reads_as_words_on_page_and_card() {
    let mut failures = Vec::new();
    for p in built_in_palettes() {
        for (mode, v) in [("light", &p.light), ("dark", &p.dark)] {
            for status in StatusColour::ALL {
                let colour = status.source(v, &default_palette().light);
                for bg in [Token::BackgroundPage, Token::BackgroundCard] {
                    let r = ratio(colour, v.get(bg).unwrap());
                    if r < MIN_RATIO {
                        failures.push(format!(
                            "{} {mode} {status:?} #{colour:06X} on {} = {r:.2}",
                            p.id,
                            bg.name()
                        ));
                    }
                }
            }
        }
    }
    assert!(failures.is_empty(), "{failures:#?}");
}

/// A person's own palette from before these tokens: its red is not Default's, and its amber and
/// green are too faint on white.
const OLD: &str = r##"{"id":"user-mine-p1","name":"Mine","author":"","light":{
"accentHighlight":"#FFD400","accentPrimary":"#0A3D91","accentSecondary":"#444444",
"backgroundCard":"#FFFFFF","backgroundPage":"#FAFAFA","border":"#CCCCCC","error":"#8A0F5C",
"highlight":"#FFF2A8","link":"#0000CC","selection":"#E0E0E0","success":"#66BB6A",
"textOnAccent":"#FFFFFF","textPrimary":"#111111","textSecondary":"#333333","warning":"#FFB300"}}"##;

const OLD_COLOURS: [(Token, u32); 15] = [
    (Token::BackgroundPage, 0xFAFAFA),
    (Token::BackgroundCard, 0xFFFFFF),
    (Token::Border, 0xCCCCCC),
    (Token::TextPrimary, 0x111111),
    (Token::TextSecondary, 0x333333),
    (Token::AccentPrimary, 0x0A3D91),
    (Token::AccentSecondary, 0x444444),
    (Token::AccentHighlight, 0xFFD400),
    (Token::Error, 0x8A0F5C),
    (Token::Warning, 0xFFB300),
    (Token::Success, 0x66BB6A),
    (Token::Link, 0x0000CC),
    (Token::Selection, 0xE0E0E0),
    (Token::Highlight, 0xFFF2A8),
    (Token::TextOnAccent, 0xFFFFFF),
];

fn old() -> Palette {
    parse_palette(OLD.as_bytes(), &default_palette()).unwrap()
}

fn assert_old_colours(v: &Variant) {
    for (token, colour) in OLD_COLOURS {
        assert_eq!(v.get(token), Some(colour), "{token:?}");
    }
    assert_eq!(v.get(Token::Danger), None, "nothing is added");
    assert_eq!(v.get(Token::Waiting), None, "nothing is added");
}

#[test]
fn an_old_palette_loads_unchanged_and_saves_without_the_new_tokens() {
    let p = old();
    assert_old_colours(&p.light);
    let written = p.to_json();
    let original: serde_json::Value = serde_json::from_str(OLD).unwrap();
    assert_eq!(written, original);
    let again = parse_palette(&serde_json::to_vec(&written).unwrap(), &default_palette()).unwrap();
    assert_eq!(again, p);
}

#[test]
fn an_old_users_skin_saves_and_loads_with_the_same_colours() {
    let dir = tempfile::tempdir().unwrap();
    let store = UserSkinStore::new(dir.path());
    let mut skin = whimbrel_default();
    skin.id = "user-mine".into();
    skin.palettes = vec!["user-mine-p1".into()];
    store.save(&skin, &[old()], &[]).unwrap();
    let files = store.palette_files("user-mine");
    assert_eq!(files.len(), 1);
    let loaded = parse_palette(&files[0].1, &default_palette()).unwrap();
    assert_old_colours(&loaded.light);
}

#[test]
fn danger_is_the_palettes_own_red_when_it_sets_none() {
    let v = old().light;
    assert_eq!(StatusColour::Danger.source(&v, &default_palette().light), 0x8A0F5C);
}

#[test]
fn a_palette_without_waiting_takes_the_fallbacks() {
    let d = default_palette().light;
    assert_eq!(
        Some(StatusColour::Waiting.source(&old().light, &d)),
        d.get(Token::Waiting)
    );
}

#[test]
fn a_set_danger_and_waiting_are_kept() {
    let json = OLD.replace(
        r##""border""##,
        r##""danger":"#8C0E08","waiting":"#123456","border""##,
    );
    let p = parse_palette(json.as_bytes(), &default_palette()).unwrap();
    assert_eq!(p.light.get(Token::Danger), Some(0x8C0E08));
    assert_eq!(p.light.get(Token::Waiting), Some(0x123456));
    assert_eq!(p.to_json()["light"]["waiting"], "#123456");
}

#[test]
fn a_bad_new_value_is_dropped_and_the_palette_still_loads() {
    let json = OLD.replace(
        r##""border""##,
        r##""danger":"red","waiting":7,"border""##,
    );
    let p = parse_palette(json.as_bytes(), &default_palette()).unwrap();
    assert_old_colours(&p.light);
}

#[test]
fn a_failing_status_colour_falls_back_alone_to_the_text_colour() {
    let v = old().light;
    let d = default_palette().light;
    let word = |s| contrast::status_word_colour(&v, &d, s);
    assert_eq!(word(StatusColour::Warning), 0x111111);
    assert_eq!(word(StatusColour::Success), 0x111111);
    assert_eq!(word(StatusColour::Danger), 0x8A0F5C);
    assert_eq!(Some(word(StatusColour::Waiting)), d.get(Token::Waiting));
    assert_eq!(v.get(Token::Warning), Some(0xFFB300), "the palette is not rewritten");
}

#[test]
fn a_mark_needs_only_three_to_one() {
    let mut v = old().light;
    // 3.9:1 on white: enough for a mark, not for words.
    v.set(Token::Warning, 0x808080);
    let d = default_palette().light;
    let r = ratio(0x808080, 0xFAFAFA);
    assert!((MARK_RATIO..MIN_RATIO).contains(&r), "{r}");
    assert_eq!(contrast::status_mark_colour(&v, &d, StatusColour::Warning), 0x808080);
    assert_eq!(contrast::status_word_colour(&v, &d, StatusColour::Warning), 0x111111);
}

#[test]
fn a_status_colour_must_read_on_both_the_page_and_the_card() {
    let mut v = old().light;
    v.set(Token::BackgroundCard, 0x8A0F5C);
    let d = default_palette().light;
    assert_eq!(contrast::status_word_colour(&v, &d, StatusColour::Danger), 0x111111);
}

#[test]
fn the_new_tokens_never_replace_or_repair_a_palette() {
    for token in [Token::Danger, Token::Waiting] {
        assert!(contrast::REQUIRED_PAIRS
            .iter()
            .all(|&(fg, bg)| fg != token && bg != token));
        assert!(all_pairs().iter().all(|p| p.text != token && p.base != token));
    }
}
