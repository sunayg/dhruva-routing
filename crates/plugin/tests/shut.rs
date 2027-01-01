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
/// wide in the north wall (none for 0).
fn basin(y: f64, mouth_nm: f64) -> Vec<Value> {
    let half = mouth_nm / 2.0;
    let mut v = vec![
        land(-0.8, y - 0.8, 0.8, y - 0.6),
        land(-0.8, y - 0.8, -0.6, y + 0.8),
        land(0.6, y - 0.8, 0.8, y + 0.8),
    ];
    if mouth_nm > 0.0 {
        v.push(land(-0.8, y + 0.6, -half, y + 0.8));
        v.push(land(half, y + 0.6, 0.8, y + 0.8));
    } else {
        v.push(land(-0.8, y + 0.6, 0.8, y + 0.8));
    }
    v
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

/// No mouth, or one that faces away and is too narrow or just wide enough
/// for one step to miss: none may be "reached" through a wall.
#[test]
fn a_shut_destination_is_not_reached_under_sail() {
    let h = host(basin(10.0, 0.0));
    not_found(&run(&h, SAIL, (0.0, 10.0), ""));
    let h = host(basin(10.0, 0.0));
    not_found(&run(&h, SAIL, (0.0, 10.0), r#","delta_time_s":3600"#));
    // 0.25 nm less the clearance each side leaves 90 m: a way in, and the
    // only one
    let h = host(basin(10.0, 0.25));
    let s = run(&h, SAIL, (0.0, 10.0), r#","delta_time_s":3600"#);
    if s.status == "reached" {
        through_the_mouth(&s, 10.0, 0.25);
    } else {
        not_found(&s);
    }
}

/// No leg passes the north wall of [`basin`] but through its mouth, the
/// clearance kept.
fn through_the_mouth(s: &Summary, y: f64, mouth_nm: f64) {
    let nm = |lat: f64, lon: f64| {
        let x = (lon + 5.0) * 60.0 * 50f64.to_radians().cos();
        (x, (lat - 50.0) * 60.0 - y)
    };
    let mut in_the_wall = 0;
    for w in s.route.windows(2) {
        let (a, b) = (
            nm(w[0].lat_deg, w[0].lon_deg),
            nm(w[1].lat_deg, w[1].lon_deg),
        );
        for k in 0..=1000 {
            let f = f64::from(k) / 1000.0;
            let (x, up) = (a.0 + (b.0 - a.0) * f, a.1 + (b.1 - a.1) * f);
            if (0.6..=0.8).contains(&up) && x.abs() <= 0.8 {
                in_the_wall += 1;
                assert!(x.abs() <= mouth_nm / 2.0 - 0.1 + 0.002, "x {x} up {up}");
            }
        }
    }
    assert!(in_the_wall > 0, "the route goes round the wall");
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
