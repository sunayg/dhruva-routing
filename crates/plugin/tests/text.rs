// SPDX-License-Identifier: GPL-3.0-or-later
//! The user's rule: every text is as short as possible. Phrases, not
//! sentences. This counts the words of one sample of every text.

use routing_plugin::text::{catalogue, word_count};

/// The longest text, in words (the progress line is the longest).
const MAX_WORDS: usize = 10;

/// Sentences the design gives word for word: the check line (§5), which is
/// read before a route is trusted, and a few on the panel that say what to
/// do (§3).
fn from_the_design(name: &str) -> bool {
    name.to_ascii_lowercase().starts_with("way_")
        || [
            "new_trip",
            "SAVED_FORECASTS",
            "TYPICAL_SPEEDS",
            "NO_WIND_HERE",
            "ROUTES_FULL",
            "ON_LAND_PICK",
            "ON_LAND_MOVE",
            "WIND_ENDS_FIRST",
            "OTHER_CHANGES",
            "no_way_to",
        ]
        .contains(&name)
}

#[test]
fn every_text_is_short() {
    let all = catalogue();
    assert!(all.len() > 100);
    for (name, t) in all.iter().filter(|(name, _)| !from_the_design(name)) {
        let n = word_count(t);
        assert!((1..=MAX_WORDS).contains(&n), "{name}: {n} words: {t}");
        assert!(!t.ends_with('.'), "{name}: no full stop: {t}");
    }
}

#[test]
fn no_text_is_a_sentence_with_a_comma_and_a_clause() {
    for (name, t) in catalogue() {
        assert!(from_the_design(name) || !t.contains(". "), "{name}: {t}");
    }
}

/// Writes the list of texts with their word counts when asked:
/// `UI_STRINGS_OUT=path cargo test -p routing-plugin --test text`.
#[test]
fn the_list_of_texts_can_be_written() {
    let Some(path) = std::env::var_os("UI_STRINGS_OUT") else {
        return;
    };
    let mut out = String::from("# Every user-visible text, with its word count\n\n");
    out.push_str("| Words | Name | Text |\n|---|---|---|\n");
    for (name, t) in catalogue() {
        out.push_str(&format!("| {} | {name} | {t} |\n", word_count(&t)));
    }
    std::fs::write(path, out).unwrap();
}

/// A job's answer and a draft's note carry their times as words.
const JOB_AND_DRAFT: [&str; 9] = [
    "arrive",
    "forecast_ends",
    "forecast_ends_short",
    "forecast_starts",
    "night_arrival",
    "night_departure",
    "legs_past",
    "draft_note",
    "draft_note_short",
];

#[test]
fn text_names_no_plugin_and_no_utc() {
    for (name, t) in catalogue() {
        // "a weather plugin", as a kind, is fine; a name is not
        for other in ["Weather", "GRIB plugin", "OpenCPN"] {
            assert!(!t.contains(other), "{name}: {t}");
        }
        assert!(
            JOB_AND_DRAFT.contains(&name) || !t.contains("UTC"),
            "{name}: {t}"
        );
    }
}
