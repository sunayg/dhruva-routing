// SPDX-License-Identifier: GPL-3.0-or-later
//! Review item 1: the settings page (currents, waves, depth, clearance,
//! unknown depth) is offered, read and put in the request. The kit tests
//! in `kit_panel.rs` check the same through the component.

use routing_plugin::job::{BoatSpec, WindSpec};
use routing_plugin::settings::{Settings, schema};
use routing_plugin::text::catalogue;
use serde_json::{Value, json};

/// Metres in a nautical mile.
const M_PER_NM: f64 = 1852.0;

#[test]
fn nothing_set_gives_the_defaults() {
    let d = Settings::default();
    assert!(!d.currents && !d.waves && !d.avoid_unknown);
    assert_eq!(d.min_depth_m, 0.0, "0 is the chart's own safety depth");
    assert_eq!(d.clearance_nm, 0.1);
    assert_eq!(Settings::parse("{}"), d);
    assert_eq!(Settings::parse("not json"), d);
    assert_eq!(Settings::parse(""), d);
}

#[test]
fn values_are_read() {
    let s = Settings::parse(
        r#"{"currents":true,"waves":true,"min_depth_m":3.5,
            "clearance_nm":0.5,"avoid_unknown":true}"#,
    );
    assert_eq!(
        s,
        Settings {
            currents: true,
            waves: true,
            min_depth_m: 3.5,
            clearance_nm: 0.5,
            avoid_unknown: true,
        }
    );
}

#[test]
fn numbers_are_held_inside_the_ranges_and_a_wrong_type_is_the_default() {
    let s = Settings::parse(r#"{"min_depth_m":-4,"clearance_nm":99}"#);
    assert_eq!(s.min_depth_m, 0.0);
    assert_eq!(s.clearance_nm, 5.0);
    let s = Settings::parse(r#"{"currents":"yes","min_depth_m":"deep","clearance_nm":0.3}"#);
    assert!(!s.currents, "a wrong type is the default for that field");
    assert_eq!(s.min_depth_m, 0.0);
    assert_eq!(s.clearance_nm, 0.3, "the other fields are kept");
}

#[test]
fn the_settings_go_into_the_request() {
    use routing_plugin::job::{Pos, RunSpec};
    let mut spec = RunSpec {
        start: Pos {
            lat_deg: 50.0,
            lon_deg: -5.0,
        },
        end: Pos {
            lat_deg: 50.0,
            lon_deg: -4.0,
        },
        departure_ms: 0,
        boat: BoatSpec::File("p.pol".into()),
        via: vec![],
        waypoints: vec![],
        delta_time_s: None,
        currents: false,
        waves: false,
        wind: WindSpec::Best,
        min_depth_m: None,
        clearance_m: None,
        avoid_unknown: false,
        end_name: None,
    };
    Settings {
        currents: true,
        waves: true,
        min_depth_m: 3.5,
        clearance_nm: 0.5,
        avoid_unknown: true,
    }
    .apply(&mut spec);
    assert!(spec.currents, "currents");
    assert!(spec.waves, "waves");
    assert_eq!(spec.min_depth_m, Some(3.5), "min depth");
    assert_eq!(
        spec.clearance_m,
        Some(0.5 * M_PER_NM),
        "clearance in metres"
    );
    assert!(spec.avoid_unknown, "avoid unknown");
    // 0 m means the chart's own safety depth: the request says none
    Settings::default().apply(&mut spec);
    assert!(!spec.currents && !spec.waves && !spec.avoid_unknown);
    assert_eq!(spec.min_depth_m, None);
    assert_eq!(spec.clearance_m, Some(0.1 * M_PER_NM));
}

#[test]
fn the_schema_is_the_allowed_subset_with_short_titles_and_sane_defaults() {
    const KEYS: [&str; 8] = [
        "type",
        "title",
        "description",
        "default",
        "minimum",
        "maximum",
        "multipleOf",
        "x-unit",
    ];
    const UNITS: [&str; 7] = ["nm", "kn", "deg_true", "m", "hPa", "degC", "h"];
    let v: Value = serde_json::from_str(&schema()).expect("the schema is JSON");
    assert_eq!(v["type"], "object");
    let props = v["properties"].as_object().expect("properties");
    let mut names: Vec<_> = props.keys().map(String::as_str).collect();
    names.sort();
    assert_eq!(
        names,
        [
            "avoid_unknown",
            "clearance_nm",
            "currents",
            "min_depth_m",
            "waves"
        ]
    );
    let texts: Vec<String> = catalogue().into_iter().map(|(_, t)| t).collect();
    for (name, f) in props {
        for k in f.as_object().unwrap().keys() {
            assert!(KEYS.contains(&k.as_str()), "{name}: key {k}");
        }
        for k in ["title", "description"] {
            if let Some(t) = f.get(k).and_then(Value::as_str) {
                assert!(
                    texts.iter().any(|x| x == t),
                    "{name}.{k} {t:?} is not in text.rs"
                );
            }
        }
        assert!(f.get("title").is_some(), "{name} has a title");
        if let Some(u) = f.get("x-unit").and_then(Value::as_str) {
            assert!(UNITS.contains(&u), "{name}: unit {u}");
        }
        if let (Some(d), Some(lo), Some(hi)) = (
            f["default"].as_f64(),
            f["minimum"].as_f64(),
            f["maximum"].as_f64(),
        ) {
            assert!(lo <= d && d <= hi, "{name}: default {d} outside {lo}..{hi}");
        }
    }
    assert_eq!(props["clearance_nm"]["x-unit"], json!("nm"));
    assert_eq!(props["min_depth_m"]["x-unit"], json!("m"));
    // the defaults in the schema are the defaults of `Settings`
    let d = Settings::default();
    assert_eq!(props["currents"]["default"], json!(d.currents));
    assert_eq!(props["min_depth_m"]["default"], json!(d.min_depth_m));
    assert_eq!(props["clearance_nm"]["default"], json!(d.clearance_nm));
}
