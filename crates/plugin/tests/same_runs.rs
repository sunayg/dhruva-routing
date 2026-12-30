// SPDX-License-Identifier: GPL-3.0-or-later
//! Asking the charts about many points at once changes nothing but the
//! number of calls (dhruva-nav #293). Every expected value below was made
//! by the code that asked once a point: the whole result, what was said on
//! the way, and every leg the charts were asked about, in order. Places are
//! nautical miles from 50°N 5°W, x east, y north.
//!
//! `DHRUVA_PRINT_SAME=1` prints the values instead of checking them, and
//! the chart calls and time of each case (`--nocapture`).

mod common;

use common::*;
use dhruva_plugin_testkit::ChartSet;
use routing_plugin::digest::Digest;
use routing_plugin::job::run_compute;
use serde_json::{Value, json};
use std::fmt::Write;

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

const SAIL: &str = r#""boat":{"file":"flat-6kn.pol"}"#;
const MOTOR: &str = r#""boat":{"motor":{"cruise_kn":6.0}},"wind":"none""#;

fn spec(end: (f64, f64), boat: &str, extra: &str) -> String {
    let ((sa, so), (ea, eo)) = (lat_lon(0.0, 0.0), lat_lon(end.0, end.1));
    format!(
        r#"{{"start":{{"lat_deg":{sa},"lon_deg":{so}}},"end":{{"lat_deg":{ea},"lon_deg":{eo}}},
            "departure_ms":{T0},{boat},"clearance_m":185.2{extra}}}"#
    )
}

/// A basin round the start with a mouth `mouth` wide in the north wall.
fn basin(mouth: f64) -> Vec<Value> {
    let half = mouth / 2.0;
    vec![
        land(-0.8, -0.8, 0.8, -0.6),
        land(-0.8, -0.8, -0.6, 0.8),
        land(0.6, -0.8, 0.8, 0.8),
        land(-0.8, 0.6, -half, 0.8),
        land(half, 0.6, 0.8, 0.8),
    ]
}

/// A coast with a pocket too narrow to enter: the second run hits its cap.
fn pocket() -> Vec<Value> {
    vec![
        land(-90.0, 9.0, -0.6, 30.0),
        land(0.6, 9.0, 90.0, 30.0),
        land(-0.6, 10.6, 0.6, 30.0),
        land(-0.6, 9.0, -0.08, 9.4),
        land(0.08, 9.0, 0.6, 9.4),
    ]
}

/// A channel 0.9 nm wide with a dog-leg.
fn channel() -> Vec<Value> {
    vec![
        land(-6.0, 3.0, -0.3, 8.0),
        land(0.6, 3.0, 6.0, 8.0),
        land(-6.0, 8.0, 0.4, 12.0),
        land(1.3, 8.0, 6.0, 12.0),
    ]
}

fn mark(kind: &str, x: f64, y: f64, more: &str) -> String {
    let (lat, lon) = lat_lon(x, y);
    format!(r#"{{"kind":"{kind}","at":{{"lat_deg":{lat},"lon_deg":{lon}}}{more}}}"#)
}

struct Case {
    name: &'static str,
    walls: Vec<Value>,
    spec: String,
    cancel_at: Option<f32>,
}

fn case(name: &'static str, walls: Vec<Value>, spec: String) -> Case {
    Case {
        name,
        walls,
        spec,
        cancel_at: None,
    }
}

fn cases() -> Vec<Case> {
    let mut coast = basin(0.25);
    coast.push(land(-60.0, -20.0, 60.0, -3.0));
    let island = vec![land(-2.0, 9.0, 1.0, 11.0)];
    let trip = format!(
        r#","via":[{{"lat_deg":{},"lon_deg":{}}}],"waypoints":[{},{}]"#,
        lat_lon(3.0, 5.0).0,
        lat_lon(3.0, 5.0).1,
        mark("round", -1.0, 14.0, r#","side":"port""#),
        mark("stop", 2.0, 20.0, r#","stay_h":1"#),
    );
    let mut out = vec![
        case("open water sail", vec![], spec((8.0, 25.0), SAIL, "")),
        case("island, sail", island.clone(), spec((0.0, 22.0), SAIL, "")),
        case(
            "island, short fixed step",
            island.clone(),
            spec((0.0, 22.0), SAIL, r#","delta_time_s":900"#),
        ),
        case("narrow channel", channel(), spec((0.5, 16.0), SAIL, "")),
        case(
            "narrow channel, motor",
            channel(),
            spec((0.5, 16.0), MOTOR, ""),
        ),
        case("harbour retry", basin(0.25), spec((0.0, 3.0), SAIL, "")),
        case("opens away", basin(0.5), spec((3.0, -4.0), SAIL, "")),
        case("harbour then coast", coast, spec((40.0, 0.0), MOTOR, "")),
        case("capped retry", pocket(), spec((0.0, 10.0), MOTOR, "")),
        case(
            "gate and via trip",
            island.clone(),
            spec((0.0, 26.0), SAIL, &trip),
        ),
    ];
    let mut cancelled = case("cancelled", island, spec((0.0, 22.0), SAIL, ""));
    cancelled.cancel_at = Some(0.4);
    out.push(cancelled);
    out
}

/// What must not change, and the chart calls (which may).
fn run(c: Case) -> (String, u32) {
    let h = host(c.walls);
    h.cancel_at_fraction.set(c.cancel_at);
    let t = std::time::Instant::now();
    let s = run_compute(&h, &c.spec).unwrap().summary;
    let secs = t.elapsed().as_secs_f64();
    let mut all = Digest::new();
    write!(all, "{s:?}").unwrap();
    let mut said = Digest::new();
    write!(said, "{:?}{}", h.said.borrow(), h.layers.borrow().len()).unwrap();
    let got = format!(
        "{} run {} summary {} said {} legs {} {:016x}",
        s.status,
        s.digest,
        all.hex(),
        said.hex(),
        h.legs_asked.get(),
        h.legs_hash.get()
    );
    println!(
        "{}: calls {} time {secs:.2}s\n    {got}",
        c.name,
        h.chart_calls.get()
    );
    (got, h.chart_calls.get())
}

const EXPECTED: &[(&str, &str)] = &[
    (
        "open water sail",
        "reached run ef57b5c1d8188b96 summary d6a99e6fedd41b5c said 991cc7f77ec7d911 legs 50 d90e4d57f1d6844b",
    ),
    (
        "island, sail",
        "reached run 3d11e3cf8b22709b summary 97ec80189c8be7b2 said 4b07289684fe8f99 legs 782 b861c0cb3303c9d0",
    ),
    (
        "island, short fixed step",
        "reached run 8eaaea5559b41008 summary 8b6d0bbd416e978d said 742c77a0d87f371c legs 6565 d44fb7c2d5f92ac0",
    ),
    (
        "narrow channel",
        "reached run 4b1935d0c177578f summary 551dc7d69894bdff said 57a24da4cf710522 legs 3355 31732459aeb525ba",
    ),
    (
        "narrow channel, motor",
        "reached run 87e523b66b398aa3 summary 148dba8a4b650427 said c3b8c7fbc49a05fe legs 4861 11e5190f06726e17",
    ),
    (
        "harbour retry",
        "reached run a559cb8dc2b856f2 summary 4d294ab76a8fb0c8 said 8cabb0a1df4ee36c legs 4793 93ba033fae6d7299",
    ),
    (
        "opens away",
        "reached run f46f90f2b3830e9e summary fc594935195e1cc0 said 2325d410c8fef46d legs 6415 917715c2da5d9097",
    ),
    (
        "harbour then coast",
        "reached run 38380e274f3f92fd summary 707cb1395584d654 said 7259965fb094f7bf legs 451882 703835360cfc0cdb",
    ),
    (
        "capped retry",
        "blocked run 5e60a796f1cab228 summary b37f264cbbd8e093 said 2bcdd31bd93b8471 legs 799228 b81b8939fd31c101",
    ),
    (
        "gate and via trip",
        "reached run ba56779c4c3e5e79 summary ddb3b783b1353532 said 71b31094e8e9077c legs 4688 9ea8e34560c5add7",
    ),
    (
        "cancelled",
        "cancelled run 440c7a2869a7cfc0 summary 4708b13d57bea8f6 said e496b40c1c7605ab legs 376 62277197a640e8a1",
    ),
];

#[test]
fn runs_are_the_same_as_when_each_point_asked_alone() {
    let print = std::env::var_os("DHRUVA_PRINT_SAME").is_some();
    let cases = cases();
    assert!(print || cases.len() == EXPECTED.len());
    for c in cases {
        let name = c.name;
        let (got, _) = run(c);
        if !print {
            let want = EXPECTED.iter().find(|e| e.0 == name).expect(name).1;
            assert_eq!(got, want, "{name}");
        }
    }
}
