// SPDX-License-Identifier: GPL-3.0-or-later
//! The second run of a leg is bounded: a destination in a pocket of a long
//! coast ends in "no way" in minutes, not after most of an hour. Places are
//! nautical miles from 50°N 5°W, x east, y north.

mod common;

use common::*;
use dhruva_plugin_testkit::ChartSet;
use routing_plugin::job::{Summary, run_compute};
use serde_json::{Value, json};

fn lat_lon(x_nm: f64, y_nm: f64) -> (f64, f64) {
    (
        50.0 + y_nm / 60.0,
        -5.0 + x_nm / (60.0 * 50f64.to_radians().cos()),
    )
}

fn land(x0: f64, y0: f64, x1: f64, y1: f64) -> Value {
    let (s, w) = lat_lon(x0, y0);
    let (n, e) = lat_lon(x1, y1);
    json!({"type":"Feature","properties":{"kind":"land","chart":"enc"},
           "geometry":{"type":"Polygon","coordinates":[[[w,s],[e,s],[e,n],[w,n],[w,s]]]}})
}

fn host(walls: Vec<Value>) -> FakeHost {
    let mut features = vec![json!({"type":"Feature",
        "properties":{"kind":"coverage","chart":"enc","finest":5},
        "geometry":{"type":"Polygon","coordinates":
            [[[-8.0,48.0],[-2.0,48.0],[-2.0,52.0],[-8.0,52.0],[-8.0,48.0]]]}})];
    features.extend(walls);
    let mut h = FakeHost::uniform_w();
    h.charts = Some(
        ChartSet::from_geojson(
            &json!({"type":"FeatureCollection","features":features}).to_string(),
        )
        .unwrap(),
    );
    h
}

fn run(h: &FakeHost, end: (f64, f64)) -> Summary {
    let ((sa, so), (ea, eo)) = (lat_lon(0.0, 0.0), lat_lon(end.0, end.1));
    let spec = format!(
        r#"{{"start":{{"lat_deg":{sa},"lon_deg":{so}}},"end":{{"lat_deg":{ea},"lon_deg":{eo}}},
            "departure_ms":{T0},"boat":{{"motor":{{"cruise_kn":6.0}}}},"wind":"none",
            "clearance_m":185.2}}"#
    );
    run_compute(h, &spec).unwrap().summary
}

/// A coast from y 9 to y 30 with a pocket round (0, 10), 1.2 nm wide, its
/// mouth 0.16 nm wide: too narrow for the clearance.
fn pocket() -> Vec<Value> {
    vec![
        land(-90.0, 9.0, -0.6, 30.0),
        land(0.6, 9.0, 90.0, 30.0),
        land(-0.6, 10.6, 0.6, 30.0),
        land(-0.6, 9.0, -0.08, 9.4),
        land(0.08, 9.0, 0.6, 9.4),
    ]
}

/// The second run's 18,000 questions and the first run, in legs (799,228
/// for the pocket; without the cap it asks over ten times that).
const MOST_LEGS: u64 = 1_000_000;
/// And they go many to a call: 990 calls, where each point once had its own.
const MOST_CALLS: u32 = 2_000;

#[test]
fn a_pocket_in_a_long_coast_is_given_up_in_minutes() {
    let h = host(pocket());
    let s = run(&h, (0.0, 10.0));
    println!("{} {} calls {}", s.status, s.message, h.chart_calls.get());
    assert!(
        matches!(s.status.as_str(), "no-way" | "blocked"),
        "{}",
        s.message
    );
    assert!(h.chart_calls.get() <= MOST_CALLS, "{}", h.chart_calls.get());
    assert!(h.legs_asked.get() <= MOST_LEGS, "{}", h.legs_asked.get());
}

/// A harbour that needs the second run, then 40 nm along a coast.
#[test]
fn a_long_coastal_run_out_of_a_harbour_still_succeeds() {
    let mut walls = vec![
        land(-0.8, -0.8, 0.8, -0.6),
        land(-0.8, -0.8, -0.6, 0.8),
        land(0.6, -0.8, 0.8, 0.8),
        land(-0.8, 0.6, -0.125, 0.8),
        land(0.125, 0.6, 0.8, 0.8),
    ];
    walls.push(land(-60.0, -20.0, 60.0, -3.0));
    let h = host(walls);
    let s = run(&h, (40.0, 0.0));
    println!("{} {} calls {}", s.status, s.message, h.chart_calls.get());
    assert_eq!(s.status, "reached", "{}", s.message);
    assert!(h.chart_calls.get() <= MOST_CALLS, "{}", h.chart_calls.get());
    assert!(h.legs_asked.get() <= MOST_LEGS, "{}", h.legs_asked.get());
}
