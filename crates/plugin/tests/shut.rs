// SPDX-License-Identifier: GPL-3.0-or-later
//! A destination that cannot be reached is never "Route found", and no
//! draft leg crosses land to get to it. Places are nautical miles from
//! 50°N 5°W, x east, y north.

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

/// A basin round (0, y), walls 0.6 nm from it, with a mouth `mouth_nm`
/// wide in the north wall (none for 0): each wall as (x0, y0, x1, y1).
fn walls(y: f64, mouth_nm: f64) -> Vec<[f64; 4]> {
    let half = mouth_nm / 2.0;
    let mut v = vec![
        [-0.8, y - 0.8, 0.8, y - 0.6],
        [-0.8, y - 0.8, -0.6, y + 0.8],
        [0.6, y - 0.8, 0.8, y + 0.8],
    ];
    if mouth_nm > 0.0 {
        v.push([-0.8, y + 0.6, -half, y + 0.8]);
        v.push([half, y + 0.6, 0.8, y + 0.8]);
    } else {
        v.push([-0.8, y + 0.6, 0.8, y + 0.8]);
    }
    v
}

fn basin(y: f64, mouth_nm: f64) -> Vec<Value> {
    walls(y, mouth_nm)
        .into_iter()
        .map(|[x0, y0, x1, y1]| land(x0, y0, x1, y1))
        .collect()
}

/// Measured here, not by the chart code: every place on every leg is at
/// least the clearance (0.1 nm, less 5 m of rounding) off every wall.
fn keeps_off(places: &[(f64, f64)], walls: &[[f64; 4]]) {
    let flat = |(lat, lon): (f64, f64)| {
        (
            (lon + 5.0) * 60.0 * 50f64.to_radians().cos(),
            (lat - 50.0) * 60.0,
        )
    };
    assert!(places.len() > 1);
    for leg in places.windows(2) {
        let ((ax, ay), (bx, by)) = (flat(leg[0]), flat(leg[1]));
        let n = ((bx - ax).hypot(by - ay) / 0.002).ceil().max(1.0) as u32;
        for k in 0..=n {
            let f = f64::from(k) / f64::from(n);
            let (x, y) = (ax + f * (bx - ax), ay + f * (by - ay));
            for &[x0, y0, x1, y1] in walls {
                let off = (x0 - x).max(x - x1).max(0.0);
                let off = off.hypot((y0 - y).max(y - y1).max(0.0));
                assert!(off > 0.097, "{off} nm off a wall at ({x}, {y})");
            }
        }
    }
}

const SAIL: &str = r#""boat":{"file":"flat-6kn.pol"}"#;
const MOTOR: &str = r#""boat":{"motor":{"cruise_kn":6.0}},"wind":"none""#;

fn run(h: &FakeHost, boat: &str, end: (f64, f64), extra: &str) -> Summary {
    let ((sa, so), (ea, eo)) = (lat_lon(0.0, 0.0), lat_lon(end.0, end.1));
    let spec = format!(
        r#"{{"start":{{"lat_deg":{sa},"lon_deg":{so}}},"end":{{"lat_deg":{ea},"lon_deg":{eo}}},
            "departure_ms":{T0},{boat},"clearance_m":185.2{extra}}}"#
    );
    run_compute(h, &spec).unwrap().summary
}

fn not_found(s: &Summary) {
    assert!(
        matches!(s.status.as_str(), "no-way" | "blocked"),
        "{}: {}",
        s.status,
        s.message
    );
    assert!(!s.is_offered(), "{}", s.message);
}

/// No mouth, or one narrower than the clearance on both sides: never
/// "reached" through a wall.
#[test]
fn a_shut_destination_is_not_reached_under_sail() {
    for mouth in [0.0, 0.18] {
        let h = host(basin(10.0, mouth));
        not_found(&run(&h, SAIL, (0.0, 10.0), ""));
        not_found(&run(&h, SAIL, (0.0, 10.0), r#","delta_time_s":3600"#));
    }
}

/// A mouth that leaves 0.05 nm of water between the clearances, facing
/// away: a route there goes through the mouth and keeps off every wall.
#[test]
fn a_destination_behind_a_narrow_mouth_is_reached_through_it_only() {
    let h = host(basin(10.0, 0.25));
    let s = run(&h, SAIL, (0.0, 10.0), "");
    assert_eq!(s.status, "reached", "{}", s.message);
    let walls = walls(10.0, 0.25);
    let route: Vec<_> = s.route.iter().map(|p| (p.lat_deg, p.lon_deg)).collect();
    keeps_off(&route, &walls);
    let draft: Vec<_> = s
        .draft
        .points
        .iter()
        .map(|p| (p.lat_deg, p.lon_deg))
        .collect();
    keeps_off(&draft, &walls);
    // it came in from the north of the basin
    assert!(route.iter().any(|p| p.0 > lat_lon(0.0, 10.6).0));
}

#[test]
fn a_shut_destination_is_not_reached_under_power() {
    let h = host(basin(10.0, 0.0));
    not_found(&run(&h, MOTOR, (0.0, 10.0), ""));
}

#[test]
fn a_shut_stop_followed_by_a_leg_is_not_reached() {
    let (lat, lon) = lat_lon(0.0, 10.0);
    let stop = format!(
        r#","waypoints":[{{"kind":"stop","at":{{"lat_deg":{lat},"lon_deg":{lon}}},"stay_h":1}}]"#
    );
    for boat in [SAIL, MOTOR] {
        let h = host(basin(10.0, 0.0));
        not_found(&run(&h, boat, (6.0, 10.0), &stop));
    }
}
