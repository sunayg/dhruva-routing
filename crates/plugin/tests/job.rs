// SPDX-License-Identifier: GPL-3.0-or-later
//! B2: the Compute job, natively, against an in-memory host (fields, charts,
//! storage, progress). What it says, what it refuses, what it never does.

mod common;

use common::*;
use dhruva_plugin_testkit::ChartSet;
use dhruva_plugin_testkit::chart_query as kq;
use routing_plugin::job::{Summary, run_compute};
use serde_json::json;

fn island_charts() -> ChartSet {
    // Charted deep water all round, with an island across the direct route.
    let feats = vec![common_cov(), common_land()];
    ChartSet::from_geojson(&json!({"type":"FeatureCollection","features":feats}).to_string())
        .unwrap()
}

fn rect(lon0: f64, lat0: f64, lon1: f64, lat1: f64) -> serde_json::Value {
    json!({"type":"Polygon","coordinates":[[[lon0,lat0],[lon1,lat0],[lon1,lat1],[lon0,lat1],[lon0,lat0]]]})
}

fn common_cov() -> serde_json::Value {
    json!({"type":"Feature","properties":{"kind":"coverage","chart":"enc","finest":5},
           "geometry": rect(-8.0, 48.0, -2.0, 52.0)})
}

fn common_land() -> serde_json::Value {
    json!({"type":"Feature","properties":{"kind":"land","chart":"enc"},
           "geometry": rect(-4.4, 49.9, -4.2, 50.1)})
}

fn run(host: &FakeHost, spec: &str) -> Result<Summary, String> {
    run_compute(host, spec).map(|d| d.summary)
}

#[test]
fn the_stage_lines_come_first_then_time_and_distance() {
    let h = FakeHost::uniform_w();
    run(&h, &uniform_w_spec("")).unwrap();
    let t = h.texts();
    assert_eq!(t[0], "Loading weather…");
    assert_eq!(t[1], "Checking charts…");
    assert!(
        t[2].contains(" UTC · ") && t[2].ends_with(" nm to go"),
        "{t:?}"
    );
    // the stage lines have no fraction, the steps do
    let said = h.said.borrow();
    assert!(said[0].0.is_none() && said[1].0.is_none() && said[2].0.is_some());
}

#[test]
fn a_uniform_wind_run_reaches_the_end_and_says_which_forecast_it_used() {
    let h = FakeHost::uniform_w();
    let s = run(&h, &uniform_w_spec("")).unwrap();
    assert_eq!(s.status, "reached", "{}", s.message);
    assert!(s.isochrones > 10, "{}", s.isochrones);
    let last = s.route.last().unwrap();
    assert!(
        (last.lat_deg - 49.989615385).abs() < 1e-6 && (last.lon_deg + 3.445548393).abs() < 1e-6
    );
    assert_eq!(s.arrival_ms, Some(last.time_ms));
    assert_eq!(s.wind.field_id, "w1");
    assert_eq!(s.wind.model, "GFS test");
    assert_eq!(s.forecasts.len(), 1);
    assert_eq!(s.digest.len(), 16);
}

#[test]
fn the_weather_is_copied_once_for_the_whole_run() {
    let h = FakeHost::uniform_w();
    run(&h, &uniform_w_spec("")).unwrap();
    assert_eq!(h.reads.get(), 1);
}

#[test]
fn the_run_reports_which_fields_it_read() {
    let h = FakeHost::uniform_w();
    let d = run_compute(&h, &uniform_w_spec("")).unwrap();
    assert_eq!(d.used, ["w1"]);
    assert!(d.text.starts_with('{') && d.text.contains("\"status\":\"reached\""));
}

#[test]
fn the_same_run_twice_gives_the_same_fingerprint() {
    let a = run(&FakeHost::uniform_w(), &uniform_w_spec("")).unwrap();
    let b = run(&FakeHost::uniform_w(), &uniform_w_spec("")).unwrap();
    assert_eq!(a, b);
}

#[test]
fn no_wind_forecast_is_a_plain_sentence_and_no_chart_call_is_made() {
    let mut h = FakeHost::uniform_w();
    h.fields.clear();
    let e = run(&h, &uniform_w_spec("")).unwrap_err();
    assert_eq!(e, "Routing needs a wind forecast for this area.");
    assert_eq!(h.chart_calls.get(), 0);
}

#[test]
fn without_chart_query_the_run_does_not_start_and_says_why() {
    let mut h = FakeHost::uniform_w();
    h.charts = None;
    let e = run(&h, &uniform_w_spec("")).unwrap_err();
    assert!(e.contains("charts cannot be checked"), "{e}");
}

#[test]
fn a_bad_request_is_a_sentence_not_a_panic() {
    let h = FakeHost::uniform_w();
    let e = run(&h, "{").unwrap_err();
    assert!(e.starts_with("The request is not usable"), "{e}");
    let e = run(&h, &uniform_w_spec(r#","speed":3"#)).unwrap_err();
    assert!(e.contains("speed"), "{e}");
}

#[test]
fn a_missing_or_bad_polar_is_named() {
    let mut h = FakeHost::uniform_w();
    h.files.remove("cruiser-35ft.pol");
    let e = run(&h, &uniform_w_spec("")).unwrap_err();
    assert!(e.contains("cruiser-35ft.pol"), "{e}");
    h.files
        .insert("cruiser-35ft.pol".into(), b"nonsense".to_vec());
    let e = run(&h, &uniform_w_spec("")).unwrap_err();
    assert!(
        e.contains("cruiser-35ft.pol") && e.contains("cannot be used"),
        "{e}"
    );
}

#[test]
fn cancel_stops_the_run_and_keeps_what_was_made() {
    let h = FakeHost::uniform_w();
    h.cancel.set(true);
    let s = run(&h, &uniform_w_spec("")).unwrap();
    assert_eq!(s.status, "cancelled");
    assert!(s.route.is_empty());
}

#[test]
fn a_chart_service_that_stays_busy_gives_no_route_never_an_unchecked_one() {
    let mut h = FakeHost::uniform_w();
    h.always_busy = true;
    // the safety depth is asked first and is busy too: no start
    let e = run(&h, &uniform_w_spec("")).unwrap_err();
    assert!(e.contains("busy"), "{e}");
}

#[test]
fn land_on_the_way_is_gone_round_and_every_leg_checks_clear() {
    let mut h = FakeHost::uniform_w();
    h.charts = Some(island_charts());
    let s = run(&h, &uniform_w_spec("")).unwrap();
    assert_eq!(s.status, "reached", "{}", s.message);
    assert_eq!(s.unchecked_legs, 0, "all charted");
    let cs = island_charts();
    let legs: Vec<kq::Segment> = s
        .route
        .windows(2)
        .map(|w| kq::Segment {
            from: k_point(w[0].lat_deg, w[0].lon_deg),
            to: k_point(w[1].lat_deg, w[1].lon_deg),
        })
        .collect();
    let r = cs
        .check_segments(
            &legs,
            kq::CheckOptions {
                min_depth_m: 0.0,
                clearance_m: 0.0,
            },
        )
        .unwrap();
    assert!(
        r.iter().all(|r| r.class == kq::SegmentClass::Clear),
        "{r:?}"
    );
    // and it did not go straight: the direct run is shorter
    let direct = run(&FakeHost::uniform_w(), &uniform_w_spec("")).unwrap();
    assert!(s.arrival_ms.unwrap() > direct.arrival_ms.unwrap());
    assert!(h.chart_calls.get() > 1);
}

#[test]
fn uncharted_water_keeps_the_legs_and_lists_them() {
    // no charts at all: every leg is unknown depth, kept (design §6.2)
    let h = FakeHost::uniform_w();
    let s = run(&h, &uniform_w_spec("")).unwrap();
    assert_eq!(s.status, "reached");
    assert!(s.unchecked_legs > 0, "{}", s.unchecked_legs);
    let h2 = FakeHost::uniform_w();
    let s2 = run(&h2, &uniform_w_spec(r#","avoid_unknown":true"#)).unwrap();
    assert_ne!(
        s2.status, "reached",
        "avoiding unknown depth blocks every leg"
    );
}

#[test]
fn a_via_point_is_passed_through() {
    let h = FakeHost::uniform_w();
    let via = r#","via":[{"lat_deg":50.05,"lon_deg":-4.3}]"#;
    let s = run(&h, &uniform_w_spec(via)).unwrap();
    assert_eq!(s.status, "reached", "{}", s.message);
    assert!(
        s.route
            .iter()
            .any(|p| (p.lat_deg - 50.05).abs() < 1e-9 && (p.lon_deg + 4.3).abs() < 1e-9),
        "the route goes through the via point"
    );
}

#[test]
fn a_forecast_that_ends_early_says_how_far_short() {
    let mut h = FakeHost::uniform_w();
    // two steps three hours apart: the forecast ends about 3 h into an 11 h run
    let times = vec![T0 - 3_600_000, T0 + 3 * 3_600_000];
    h.fields[0].meta.valid_times_ms = times.clone();
    h.sets[0].1.valid_times_ms = times;
    let s = run(&h, &uniform_w_spec("")).unwrap();
    assert_eq!(s.status, "forecast-ended", "{}", s.message);
    assert!(s.message.contains("nm short"), "{}", s.message);
}

#[test]
fn charts_that_stop_answering_mid_run_give_no_route_and_say_why() {
    let mut h = FakeHost::uniform_w();
    h.busy_after_depth = true;
    let s = run(&h, &uniform_w_spec("")).unwrap();
    assert_eq!(s.status, "charts-failed");
    assert!(
        s.route.is_empty(),
        "a route that was not checked is not shown"
    );
    assert!(s.arrival_ms.is_none());
    assert!(
        s.message.contains("busy") && s.message.contains("No route"),
        "{}",
        s.message
    );
    // it waited once, not once per call: the engine makes many calls
    assert!(
        h.elapsed_s.get() < 700.0,
        "{} s of waiting for a 300 s limit",
        h.elapsed_s.get()
    );
    // it waited, saying so, before it gave up
    assert!(
        h.texts()
            .iter()
            .filter(|t| *t == "Checking charts…")
            .count()
            > 2
    );
}
