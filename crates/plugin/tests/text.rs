// SPDX-License-Identifier: GPL-3.0-or-later
//! The user's rule: every text is as short as possible. Phrases, not
//! sentences. This counts the words of one sample of every text.

use routing_plugin::text::{catalogue, word_count};

/// The longest text, in words (the progress line is the longest).
const MAX_WORDS: usize = 10;

/// The check line is whole sentences (design §5): it is read before a route
/// is trusted.
fn checked_way(name: &str) -> bool {
    name.to_ascii_lowercase().starts_with("way_")
}

#[test]
fn every_text_is_short() {
    let all = catalogue();
    assert!(all.len() > 100);
    for (name, t) in all.iter().filter(|(name, _)| !checked_way(name)) {
        let n = word_count(t);
        assert!((1..=MAX_WORDS).contains(&n), "{name}: {n} words: {t}");
        assert!(!t.ends_with('.'), "{name}: no full stop: {t}");
    }
}

#[test]
fn no_text_is_a_sentence_with_a_comma_and_a_clause() {
    for (name, t) in catalogue() {
        assert!(checked_way(name) || !t.contains(". "), "{name}: {t}");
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
