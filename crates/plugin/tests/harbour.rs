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

/// The mouth leaves 0.05 nm of water between the clearances.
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

// An end too close to land or in shallow water (#271). A block of land
// from x = 0.05 to 0.3 is 0.05 nm east of (0, 0).

fn block_by(x: f64, y: f64) -> Value {
    land(x + 0.05, y - 0.2, x + 0.3, y + 0.2)
}

fn end_is_named(s: &Summary, status: &str, who: &str) {
    assert_eq!(
        (s.status.as_str(), s.message.as_str()),
        (
            status,
            format!("{who} is closer than 0.1 nm to land, or in shallow water").as_str()
        )
    );
    assert!(s.route.is_empty());
    assert_eq!(s.isochrones, 0, "nothing was searched");
}

#[test]
fn a_boat_in_its_berth_is_named_not_the_destination() {
    let h = host(vec![block_by(0.0, 0.0)]);
    let s = run(&h, &spec((0.0, 0.0), (0.0, 3.0), r#","from_boat":true"#));
    end_is_named(&s, "bad-start", "The boat");
    let s = run(&h, &spec((0.0, 0.0), (0.0, 3.0), ""));
    end_is_named(&s, "bad-start", "The start");
}

#[test]
fn a_destination_by_land_is_named() {
    let h = host(vec![block_by(0.0, 3.0)]);
    let s = run(
        &h,
        &spec((0.0, 0.0), (0.0, 3.0), r#","end_name":"Roscoff""#),
    );
    end_is_named(&s, "bad-end", "Roscoff");
    let s = run(&h, &spec((0.0, 0.0), (0.0, 3.0), ""));
    end_is_named(&s, "bad-end", "The destination");
}

#[test]
fn a_destination_in_shallow_water_is_named() {
    let (lat, lon) = lat_lon(0.0, 3.0);
    let (w, s_, e, n) = (lon - 0.005, lat - 0.003, lon + 0.005, lat + 0.003);
    let shoal = json!({"type":"Feature",
        "properties":{"kind":"depth-area","chart":"enc","depth_m":1.0},
        "geometry":{"type":"Polygon","coordinates":[[[w,s_],[e,s_],[e,n],[w,n],[w,s_]]]}});
    let h = host(vec![shoal]);
    let s = run(&h, &spec((0.0, 0.0), (0.0, 3.0), r#","min_depth_m":3"#));
    end_is_named(&s, "bad-end", "The destination");
}

#[test]
fn a_stop_by_land_is_named_by_its_name_or_number() {
    let h = host(vec![block_by(0.0, 2.0)]);
    let (lat, lon) = lat_lon(0.0, 2.0);
    let stops = |name: &str| {
        format!(
            r#","waypoints":[{{"kind":"stop","at":{{"lat_deg":{lat},"lon_deg":{lon}}},"stay_h":1{name}}}]"#
        )
    };
    let s = run(&h, &spec((0.0, 0.0), (0.0, 4.0), &stops("")));
    end_is_named(&s, "bad-stop-0", "Stop 1");
    let s = run(
        &h,
        &spec((0.0, 0.0), (0.0, 4.0), &stops(r#","name":"Fowey""#)),
    );
    end_is_named(&s, "bad-stop-0", "Fowey");
}

/// A mark to round is often a rock or a buoy off one: it is not an end.
#[test]
fn a_mark_to_round_on_land_is_not_an_end() {
    let h = host(vec![land(-0.05, 1.95, 0.05, 2.05)]);
    let (lat, lon) = lat_lon(0.0, 2.0);
    let mark = format!(
        r#","waypoints":[{{"kind":"round","at":{{"lat_deg":{lat},"lon_deg":{lon}}},"side":"port"}}]"#
    );
    let s = run(&h, &spec((0.0, 0.0), (0.0, 4.0), &mark));
    assert!(!s.status.starts_with("bad-"), "{}", s.message);
}

#[test]
fn charts_that_do_not_answer_about_the_ends_are_still_the_problem_said() {
    let mut h = host(vec![block_by(0.0, 0.0)]);
    h.busy_after_depth = true;
    let s = run(&h, &spec((0.0, 0.0), (0.0, 3.0), ""));
    assert_eq!(s.status, "charts-failed", "{}", s.message);
}

/// The world map's coast is kept 2 nm off, so the setting is not the reason.
#[test]
fn an_end_by_the_world_map_coast_is_not_said_to_be_within_the_setting() {
    let mut h = host(vec![block_by(0.0, 3.0)]);
    h.base_map_only = true;
    let s = run(&h, &spec((0.0, 0.0), (0.0, 3.0), ""));
    assert_eq!(
        s.message,
        "The destination is too close to the rough coastline"
    );
}

/// A short way round a wall is found in one search: a few mask blocks and
/// the checks of the route, not a call for every step.
#[test]
fn a_short_way_round_costs_few_chart_calls() {
    let h = host(vec![land(-0.5, 3.0, 0.5, 3.5)]);
    let s = run(&h, &spec((0.0, 0.0), (0.0, 8.0), ""));
    assert_eq!(s.status, "reached", "{}", s.message);
    assert!(h.chart_calls.get() <= 30, "{}", h.chart_calls.get());
}

/// Old plans may carry a step length. The search picks its own steps, so it
/// changes nothing: a narrow gap is still found.
#[test]
fn a_step_kept_in_an_old_plan_changes_nothing() {
    let h = host(basin(0.25));
    let plain = run(&h, &spec((0.0, 0.0), (0.0, 3.0), ""));
    let asked = run(&h, &spec((0.0, 0.0), (0.0, 3.0), r#","delta_time_s":3600"#));
    assert_eq!(asked.status, "reached", "{}", asked.message);
    assert_eq!(asked.route, plain.route);
}

/// A mouth 4 m wide once the distance off is kept, dead downwind: with no
/// room to gybe, only the motor gets through. Never with Use motor off.
#[test]
fn only_a_boat_that_may_motor_leaves_dead_downwind() {
    let half = 0.101;
    let h = host(vec![
        land(-0.8, -0.8, 0.8, -0.6),
        land(-0.8, 0.6, 0.8, 0.8),
        land(-0.8, -0.8, -0.6, 0.8),
        land(0.6, -0.8, 0.8, -half),
        land(0.6, half, 0.8, 0.8),
    ]);
    let s = run(&h, &spec((0.0, 0.0), (3.0, 0.0), ""));
    assert_eq!(s.status, "needs-motor", "{}", s.message);
    assert!(s.route.is_empty() && s.draft.points.is_empty());
    let at = s.needs_motor_at.expect("where");
    let (_, east) = lat_lon(1.0, 0.0);
    assert!(at.lon_deg > -5.0 && at.lon_deg < east, "{at:?}");

    let motor = r#","motor":{"below_kn":3.0,"kn":5.0}"#;
    let s = run(&h, &spec((0.0, 0.0), (3.0, 0.0), motor));
    assert_eq!(s.status, "reached", "{}", s.message);
    assert!(s.route.iter().any(|p| p.motor_needed && p.motor));
    let sailed = s.route.iter().skip(1).filter(|p| !p.motor).count();
    assert!(sailed > 0, "the rest is sailed");
}
