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
            // the approved design of waiting at anchor
            "ANCHOR_CHECK",
            "MOTOR_NEEDED_WHY",
            "ONLY_BY_MOTOR_HOW",
            "NO_WIND_HERE",
            // the words of the marks and forecast design (§3)
            "ADD_WEATHER",
            "WEATHER_BUSY",
            "ROUTES_FULL",
            "ON_LAND_PICK",
            "ON_LAND_MOVE",
            "TOO_SHALLOW_PICK",
            "TOO_SHALLOW_MOVE",
            "WIND_ENDS_FIRST",
            // the approved wording table of the review before 1.0
            // the design's over-limit line (routing method §6)
            "over_line",
            "over_line_wind",
            "over_line_waves",
            "TOO_BIG",
            "NO_ROUTE_TRY_AGAIN",
            "not_found_again",
            "OTHER_CHANGES",
            "WORLD_MAP_COAST",
            "LIMITS_UNREADABLE",
            "STATE_STALE",
            "no_way_to",
            "end_bad",
            // the approved clickable version of the route list
            "all_share",
            // the table of the GRIB files design (§2)
            "NOT_OPENED",
            "file_damaged",
            "file_too_big",
            "file_nothing_useful",
            "file_too_much",
            "file_not_saved",
            "file_not_read",
            "file_not_allowed",
            "file_not_usable",
            // the ends of lines around a time cell
            "BEFORE_YOU_ARRIVE",
            "THEN_NOT_OPENED",
            "file_copy_damaged",
            "file_waves_currents",
            "file_waves_currents_wind",
            "file_no_room",
            "file_device_full",
            "file_parts_unread",
            "file_only_waves",
            "file_only_waves_wind",
            "file_only_currents",
            "file_only_currents_wind",
            // the approved clickable version of the opened files
            "NOT_IN_USE_NO_ROOM",
            "REMOVE_KEEPS_YOURS",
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

/// The wording approved in the review before 1.0.
#[test]
fn the_approved_wording() {
    use routing_plugin::text as t;
    assert_eq!(t::IN_DRAFTS, "Waiting for your yes");
    assert_eq!(t::ISOCHRONES, "Isochrones");
    assert_eq!(t::LAYER_LIMITS, "Stops");
    assert_eq!(t::TOO_BIG, "Trip too long. Try a shorter one.");
    assert_eq!(t::GATE_FAILED, "Could not pass one of your stops");
    // a missing forecast (marks and forecast design §3)
    assert_eq!(t::NO_FORECAST, "No wind forecast for this trip");
    assert_eq!(t::forecast_ends("GFS"), "GFS ends");
    assert_eq!(t::BEFORE_LEAVE, "before you leave");
    assert_eq!(t::BEFORE_ARRIVE, "before you arrive");
    assert_eq!(t::covers_part("GFS"), "GFS covers only part of this trip");
    assert_eq!(
        t::ADD_WEATHER,
        "Open a GRIB file, or add a weather plugin to download one."
    );
    assert_eq!(
        t::WEATHER_BUSY,
        "The weather plugin is busy. Try again soon."
    );
    assert_eq!(
        t::WAY_CLEAR,
        "Clear of land and shallow water on your charts. Not for primary navigation."
    );
}

/// The wording approved in the review of vague and long phrases.
#[test]
fn the_shorter_wording() {
    use routing_plugin::text as t;
    for (got, want) in [
        (t::ROUTE_HERE, "Find route"),
        (t::ADD_STOP, "Add stop"),
        (t::CHART_DEPTH, "your chart's safety depth"),
        (
            t::LEAVE_BEFORE_WIND_ENDS,
            "Leave sooner, or pick a longer forecast",
        ),
        (t::SAME_SPEED, "One steady speed"),
        (
            t::TYPICAL_SPEEDS,
            "These are typical speeds. For your own boat, open its polar file.",
        ),
        (t::OPEN_POLAR, "Open polar file"),
        (t::WIND_BY_HAND, "Set by hand"),
        (t::DOWNLOAD, "Download"),
        (t::GET_FORECAST, "Get forecast"),
        (t::TRY_AGAIN, "Try again"),
        (
            t::SAVED_FORECASTS,
            "All forecasts on this device, shown on the chart or not.",
        ),
        (t::MOTOR_WITHOUT, "Not needed for a motor boat"),
        (t::USES_HAND_WIND, "Wind set by hand"),
        (t::WIND_NOT_LOOKED, "Wind not checked"),
        (t::PAST_FORECAST, "Forecast ends before some legs"),
        (t::NEWER_WIND, "Newer wind forecast available"),
        (t::USED_OLDER, "This route used the older one"),
        (t::WORLD_MAP_COAST, "Rough coastline only. Keep well off."),
        (t::COMPARE_TIMES, "Compare leaving times"),
        (
            t::OTHER_CHANGES,
            "Use Change to add a route with another boat, stop or limit.",
        ),
        (
            t::NO_ROOM_FOR_MORE,
            "No later times: the wind forecast ends",
        ),
        (t::HOUR_WIND, "wind"),
        (t::WIND, "Wind"),
        (t::ROUTE_PART_WAY, "Route stops short"),
        (t::QUICKEST, "Quickest"),
        (t::ARRIVES_FIRST, "Arrives first"),
        (t::LEAST_WIND, "Least wind"),
        (
            t::LIMITS_UNREADABLE,
            "Limits could not be read. Using the defaults.",
        ),
        (t::STATE_STALE, "Newer forecast. Find again."),
        (t::BACKGROUND_STOP, "Stopped when you left Dhruva"),
        (t::POLAR_NOT_KEPT, "Boat not saved"),
        (t::BUSY, "Already finding a route"),
    ] {
        assert_eq!(got, want);
    }
    assert_eq!(t::routes_part_way(4, 'B'), "4 routes, B stops short");
    assert_eq!(
        t::end_by_world_map(t::THE_BOAT),
        "The boat is too close to the rough coastline"
    );
    assert_eq!(t::at_least_deep(8.0), "at least 8 m deep");
    assert_eq!(
        t::stops_short_of(47.0),
        "Stops 47 nm short, wind forecast ends"
    );
}

#[test]
fn text_names_no_plugin_and_no_utc() {
    for (name, t) in catalogue() {
        // "a weather plugin", as a kind, is fine; a name is not
        for other in ["Weather", "GRIB plugin", "OpenCPN"] {
            assert!(!t.contains(other), "{name}: {t}");
        }
        // a saved route's name is stored as written, in no one's zone, so
        // its time says which it is
        assert!(name == "route_to" || !t.contains("UTC"), "{name}: {t}");
    }
}

/// The table of the GRIB files design (§2). A time is a cell of its own, so
/// "ended" is the text before it and the text after it.
#[test]
fn the_wording_of_opened_files() {
    use routing_plugin::text as t;
    for (got, want) in [
        (
            t::file_damaged("damaged.grb2"),
            "damaged.grb2 is damaged, or not a GRIB file. Not opened.",
        ),
        (t::file_ended("last-week.grb2"), "last-week.grb2 ended"),
        (t::NOT_OPENED.to_string(), "Not opened."),
        (
            t::file_too_big("world.grb2"),
            "world.grb2 is too big. 48 MB is the most.",
        ),
        (
            t::file_nothing_useful("rain.grb2"),
            "rain.grb2 has no wind at 10 m, waves or currents. Not opened.",
        ),
        (
            t::file_no_room("gfs.grb2"),
            "No room for gfs.grb2. Remove a file first.",
        ),
        (
            t::file_device_full("gfs.grb2"),
            "No room on this device for gfs.grb2. Not opened.",
        ),
        (
            t::file_parts_unread(3, 40, "gfs.grb2"),
            "3 of 40 parts of gfs.grb2 can't be read.",
        ),
        (
            t::file_only_waves("waves.grb2", false),
            "waves.grb2 has only waves. Open one with wind too.",
        ),
        (
            t::file_only_waves("waves.grb2", true),
            "waves.grb2 has only waves. Used with the wind you picked.",
        ),
        (
            t::file_only_currents("tide.grb2", false),
            "tide.grb2 has only currents. Open one with wind too.",
        ),
        (
            t::file_only_currents("tide.grb2", true),
            "tide.grb2 has only currents. Used with the wind you picked.",
        ),
        (
            t::file_not_at_start("biscay.grb2"),
            "biscay.grb2 does not cover your start",
        ),
    ] {
        assert_eq!(got, want);
    }
}

#[test]
fn no_way_with_no_distance_off_names_none() {
    assert_eq!(
        routing_plugin::text::no_way_to("Roscoff", 0.0),
        "No way found to Roscoff. The routes tried crossed land or shallow water."
    );
}

#[test]
fn a_files_model_is_named_as_the_others_are() {
    use routing_plugin::text::short_model;
    assert_eq!(short_model("NCEP GFS"), "GFS");
    assert_eq!(short_model("NCEP"), "NCEP");
    assert_eq!(short_model("ICON · DWD"), "ICON");
}
