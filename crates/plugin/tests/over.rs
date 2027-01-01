// SPDX-License-Identifier: GPL-3.0-or-later
//! A route over the boat's wind or wave limit says so wherever it is shown
//! (routing method design §6). Made-up weather, empty charts, short trips.

mod common;

use common::*;
use dhruva_plugin_sdk::dhruva::plugin::fields::{FieldLevel, FieldQuantity};
use routing_plugin::drafts::route_draft;
use routing_plugin::job::{RunSpec, Summary, run_batch, run_compute};

const WARN_OVER: &str = "Over your limits for ";

fn spec(extra: &str) -> RunSpec {
    serde_json::from_str(&uniform_w_spec(extra)).unwrap()
}

fn run(h: &FakeHost, extra: &str) -> Summary {
    run_compute(h, &uniform_w_spec(extra)).unwrap().summary
}

const GALE: &str = r#","wind":{"hand":{"tws_kn":35.0,"from_deg":225.0}},"max_wind_kn":30.0"#;

/// Waves of one height everywhere, as the wind field is laid out.
fn add_waves(h: &mut FakeHost, height_m: f32) {
    let (wind, set) = (h.fields[0].clone(), h.sets[0].1.clone());
    for (id, quantity, value) in [
        ("hs", FieldQuantity::WaveHeightM, height_m),
        ("dir", FieldQuantity::WaveDirMeanFromDeg, 225.0),
    ] {
        let mut info = wind.clone();
        info.id = id.into();
        info.meta.quantity = quantity;
        info.meta.level = FieldLevel::Surface;
        let mut set = set.clone();
        for g in &mut set.grids {
            g.values = vec![value; (g.columns * g.rows) as usize];
        }
        h.fields.push(info);
        h.sets.push((id.into(), set));
    }
}

#[test]
fn over_limit_is_never_a_plain_result() {
    let h = FakeHost::uniform_w();
    let s = run(&h, GALE);
    assert_eq!(s.status, "reached", "{}", s.message);
    assert!(s.over.is_some());
    assert!(
        s.message.starts_with(WARN_OVER) && s.message.ends_with(", up to 35 kn"),
        "{}",
        s.message
    );
    // the saved route says it too, first, and the way line is still there
    let note = route_draft(&s, &spec(GALE)).unwrap().note;
    assert!(note.starts_with(&s.message), "{note}");
    assert!(note.ends_with("Not for primary navigation."), "{note}");

    // several routes: the job's one line says it
    let batch = format!(
        r#"{{"runs":[{},{}]}}"#,
        uniform_w_spec(GALE),
        uniform_w_spec(&format!(r#"{GALE},"end_name":"x""#))
    );
    let done = run_batch(&h, &batch, &mut |_, _| {}).unwrap().done;
    assert_eq!(done.len(), 2);
    assert!(done.iter().all(|d| d.1.summary.over.is_some()));
}

#[test]
fn no_way_under_the_limit_says_where() {
    let h = FakeHost::uniform_w();
    let s = run(&h, GALE);
    let over = s.over.expect("over");
    // it is over from the start
    assert!((over.at.lat_deg - 50.0).abs() < 0.2 && (over.at.lon_deg + 5.0).abs() < 0.2);
    assert_eq!(over.at_ms, T0);
    assert!(s.route.iter().skip(1).all(|p| p.over));
}

#[test]
fn no_wave_forecast_is_said() {
    let h = FakeHost::uniform_w();
    // "Use waves" off: nothing about waves but that the limit was not checked
    let s = run(&h, r#","max_waves_m":4.0"#);
    assert_eq!(s.status, "reached", "{}", s.message);
    assert!(s.waves_unchecked);
    assert!(!s.notes.iter().any(|n| n.contains("wave")), "{:?}", s.notes);
    assert!(
        !s.warnings.iter().any(|w| w.text.contains("wave")),
        "{:?}",
        s.warnings
    );
    // "Use waves" on: its own note stays
    let s = run(&h, r#","max_waves_m":4.0,"waves":true"#);
    assert!(s.waves_unchecked);
    assert!(s.notes.iter().any(|n| n == "No wave data"), "{:?}", s.notes);
}

#[test]
fn use_waves_off_still_keeps_the_limit() {
    let mut h = FakeHost::uniform_w();
    add_waves(&mut h, 5.0);
    let s = run(&h, r#","max_waves_m":4.0,"max_wind_kn":60.0"#);
    assert_eq!(s.status, "reached", "{}", s.message);
    assert!(!s.waves_unchecked);
    assert!(
        s.message.starts_with(WARN_OVER) && s.message.ends_with(", waves up to 5 m"),
        "{}",
        s.message
    );
}

/// A patch of 40 kn across the straight line: the route goes round it and is
/// an ordinary one.
#[test]
fn goes_round_the_storm_under_30() {
    let mut h = FakeHost::uniform_w();
    let storm = |lat: f64, lon: f64| (49.85..=50.15).contains(&lat) && (-4.4..=-4.0).contains(&lon);
    for g in &mut h.sets[0].1.grids {
        let (cols, rows) = (g.columns as usize, g.rows as usize);
        let a = g.area;
        for r in 0..rows {
            let lat = a.north_deg - r as f64 * (a.north_deg - a.south_deg) / (rows - 1) as f64;
            for c in 0..cols {
                let lon = a.west_deg + c as f64 * (a.east_deg - a.west_deg) / (cols - 1) as f64;
                if storm(lat, lon) {
                    g.values[r * cols + c] = 20.6; // 40 kn, from the west
                    g.values[cols * rows + r * cols + c] = 0.0;
                }
            }
        }
    }
    let s = run(&h, r#","max_wind_kn":30.0"#);
    assert_eq!(s.status, "reached", "{}", s.message);
    assert!(s.over.is_none(), "{:?}", s.over);
    assert!(!s.message.contains("Over your"), "{}", s.message);
    // off the straight line, to where the wind is under the limit
    assert!(s.route.iter().any(|p| (p.lat_deg - 50.0).abs() > 0.08));
    assert!(s.route.iter().all(|p| p.tws_kn.is_none_or(|kn| kn <= 30.0)));
}

/// A gale over the end of the trip and a forecast that ends while the boat
/// could still be waiting for it to go: over the limits, and said.
#[test]
fn a_short_forecast_does_not_hide_the_limits() {
    for hours in [14, 18, 24, 36] {
        let mut h = FakeHost::uniform_w();
        let end = T0 + hours * 3_600_000;
        h.fields[0].meta.valid_times_ms = vec![T0, end];
        h.sets[0].1.valid_times_ms = vec![T0, end];
        for g in &mut h.sets[0].1.grids {
            let (cols, rows) = (g.columns as usize, g.rows as usize);
            let a = g.area;
            for r in 0..rows {
                for c in 0..cols {
                    let lon = a.west_deg + c as f64 * (a.east_deg - a.west_deg) / (cols - 1) as f64;
                    if lon > -4.4 {
                        g.values[r * cols + c] = 19.5; // 38 kn, from the west
                        g.values[cols * rows + r * cols + c] = 0.0;
                    }
                }
            }
        }
        let s = run(&h, r#","max_wind_kn":30.0"#);
        assert_eq!(s.status, "reached", "{hours} h: {}", s.message);
        assert!(s.over.is_some(), "{hours} h: {}", s.message);
        assert!(s.message.starts_with(WARN_OVER), "{}", s.message);
    }
}

/// Wind too light to sail in: the motor takes the boat there sooner, and the
/// route says which of it was motored.
#[test]
fn in_very_light_wind_the_motor_arrives_sooner() {
    let h = FakeHost::uniform_w();
    const CALM: &str = r#","wind":{"hand":{"tws_kn":2.0,"from_deg":225.0}}"#;
    let sailed = run(&h, CALM);
    let motored = run(
        &h,
        &format!(r#"{CALM},"motor":{{"below_kn":3.0,"kn":5.0}}"#),
    );
    assert_eq!(motored.status, "reached", "{}", motored.message);
    assert!(motored.route.iter().skip(1).all(|p| p.motor));
    assert!(!motored.route[0].motor);
    assert!(sailed.route.iter().all(|p| !p.motor));
    assert_eq!(sailed.status, "reached");
    let (a, b) = (motored.arrival_ms.unwrap(), sailed.arrival_ms.unwrap());
    assert!(a < b, "{a} {b}");
}
