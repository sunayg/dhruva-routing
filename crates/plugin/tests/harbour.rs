// SPDX-License-Identifier: GPL-3.0-or-later
//! Short trips among walls, as in a harbour (dhruva-nav #270, #271), run as
//! the panel asks: no fixed step. Places are nautical miles from 50°N 5°W,
//! x east, y north.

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
    h.files
        .insert("flat-6kn.pol".into(), read("testdata/polars/flat-6kn.pol"));
    h.charts = Some(
        ChartSet::from_geojson(
            &json!({"type":"FeatureCollection","features":features}).to_string(),
        )
        .unwrap(),
    );
    h
}

fn spec(start: (f64, f64), end: (f64, f64), extra: &str) -> String {
    let ((sa, so), (ea, eo)) = (lat_lon(start.0, start.1), lat_lon(end.0, end.1));
    format!(
        r#"{{"start":{{"lat_deg":{sa},"lon_deg":{so}}},"end":{{"lat_deg":{ea},"lon_deg":{eo}}},
            "departure_ms":{T0},"boat":{{"file":"flat-6kn.pol"}},"clearance_m":185.2{extra}}}"#
    )
}

fn run(h: &FakeHost, spec: &str) -> Summary {
    run_compute(h, spec).unwrap().summary
}

/// A basin, walls 0.6 nm from (0, 0), with a mouth `mouth_nm` wide in the
/// north wall.
fn basin(mouth_nm: f64) -> Vec<Value> {
    let half = mouth_nm / 2.0;
    vec![
        land(-0.8, -0.8, 0.8, -0.6),
        land(-0.8, -0.8, -0.6, 0.8),
        land(0.6, -0.8, 0.8, 0.8),
        land(-0.8, 0.6, -half, 0.8),
        land(half, 0.6, 0.8, 0.8),
    ]
}

/// The mouth leaves 0.05 nm of water between the clearances: an hour's step
/// cannot find it.
#[test]
fn a_narrow_gap_is_found_with_the_step_the_panel_asks_for() {
    let h = host(basin(0.25));
    let s = run(&h, &spec((0.0, 0.0), (0.0, 3.0), ""));
    assert_eq!(s.status, "reached", "{}", s.message);
}
/// The mouth faces away from the destination.
#[test]
fn a_basin_that_opens_away_from_the_destination_is_left() {
    let h = host(basin(0.5));
    let s = run(&h, &spec((0.0, 0.0), (3.0, -4.0), ""));
    assert_eq!(s.status, "reached", "{}", s.message);
}
