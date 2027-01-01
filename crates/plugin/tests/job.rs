// SPDX-License-Identifier: GPL-3.0-or-later
//! B2: the Compute job, natively, against an in-memory host (fields, charts,
//! storage, progress). What it says, what it refuses, what it never does.

mod common;

use common::*;
use dhruva_plugin_testkit::ChartSet;
use dhruva_plugin_testkit::chart_query as kq;
use isochrone::geo::LatLon;
use isochrone::hazards::SegmentClass;
use isochrone::result::Warning;
use routing_plugin::job::{
    BUDGET_BYTES, BatchDone, Failure, Summary, describe_trip_warning, describe_warning,
    engine_budget_bytes, read_ahead_ms, run_batch, run_compute,
};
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
    run_compute(host, spec)
        .map(|d| d.summary)
        .map_err(|f| f.to_string())
}

const NO_ROUTE_TRY_AGAIN: &str = "Could not find a route. Try again.";

#[test]
fn the_stage_lines_come_first_then_time_and_distance() {
    let h = FakeHost::uniform_w();
    run(&h, &uniform_w_spec("")).unwrap();
    let t = h.texts();
    assert_eq!(t[0], "Loading weather…");
    assert_eq!(t[1], "Checking charts…");
    assert!(
        t[2].ends_with(" nm to go") && !t[2].contains("UTC"),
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
}

#[test]
fn no_wind_at_all_says_needs_wind_not_land() {
    let h = FakeHost::uniform_w();
    let spec = uniform_w_spec(r#","wind":{"hand":{"tws_kn":0.0,"from_deg":225.0}}"#);
    let s = run(&h, &spec).unwrap();
    assert_eq!(
        (s.status.as_str(), s.message.as_str()),
        ("needs-wind", "Needs wind")
    );
}

#[test]
fn a_run_shut_in_by_land_says_so() {
    let mut h = FakeHost::uniform_w();
    let mut walls = vec![common_cov()];
    for r in [
        rect(-5.05, 50.02, -4.95, 50.05),
        rect(-5.05, 49.95, -4.95, 49.98),
        rect(-4.98, 49.95, -4.95, 50.05),
        rect(-5.05, 49.95, -5.02, 50.05),
    ] {
        walls.push(
            json!({"type":"Feature","properties":{"kind":"land","chart":"enc"},
                          "geometry": r}),
        );
    }
    h.charts = Some(
        ChartSet::from_geojson(&json!({"type":"FeatureCollection","features":walls}).to_string())
            .unwrap(),
    );
    let s = run(&h, &uniform_w_spec("")).unwrap();
    assert_eq!(s.status, "blocked", "{}", s.message);
}

/// The chip of a job that ended shows what `run-job` returned (#216).
#[test]
fn the_job_answers_with_one_short_line_for_the_person() {
    let mut s = run(&FakeHost::uniform_w(), &uniform_w_spec("")).unwrap();
    let line = s.answer().unwrap();
    assert!(
        line.starts_with("Route found, ") && line.ends_with(" nm"),
        "{line}"
    );
    // No route to offer is the reason, in the caution colour (an error).
    for status in ["blocked", "charts-failed", "route-unsafe", "too-big"] {
        s.status = status.into();
        s.message = "No way through".into();
        assert_eq!(s.answer(), Err("No way through".to_string()), "{status}");
    }
    // The person's own cancel is not a failure.
    s.status = "cancelled".into();
    s.message = "Cancelled".into();
    s.route.clear();
    assert_eq!(s.answer(), Ok("Cancelled".to_string()));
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
    assert_eq!(e, "No wind forecast here: download or open one");
    assert_eq!(h.chart_calls.get(), 0);
}

#[test]
fn without_chart_query_the_run_does_not_start_and_says_why() {
    let mut h = FakeHost::uniform_w();
    h.charts = None;
    let e = run(&h, &uniform_w_spec("")).unwrap_err();
    assert!(e.contains("Charts unchecked"), "{e}");
}

#[test]
fn a_bad_request_is_a_sentence_not_a_panic() {
    let h = FakeHost::uniform_w();
    let e = run(&h, "{").unwrap_err();
    assert!(
        e.starts_with("Could not find a route. Try again. (Bad request: "),
        "{e}"
    );
    let f = run_compute(&h, "{").unwrap_err();
    assert_eq!(f.message, NO_ROUTE_TRY_AGAIN);
    assert!(f.detail.unwrap().starts_with("Bad request: "));
    let e = run(&h, &uniform_w_spec(r#","speed":3"#)).unwrap_err();
    assert!(e.contains("speed"), "{e}");
}

#[test]
fn an_unusable_forecast_is_said_plainly_and_keeps_why() {
    let mut h = FakeHost::uniform_w();
    for (_, set) in &mut h.sets {
        for g in &mut set.grids {
            g.values.clear();
        }
    }
    let f = run_compute(&h, &uniform_w_spec("")).unwrap_err();
    assert_eq!(f.message, NO_ROUTE_TRY_AGAIN);
    let reason = f.detail.unwrap();
    assert!(
        reason.starts_with("Forecast unusable: grid has 0 values, not "),
        "{reason}"
    );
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
        e.contains("cruiser-35ft.pol") && e.contains("unusable"),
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
    // with a mark still ahead it is short of the destination all the same
    let via = r#","via":[{"lat_deg":50.05,"lon_deg":-4.3}]"#;
    let by_mark = run(&h, &uniform_w_spec(via)).unwrap();
    assert_eq!(by_mark.status, "forecast-ended", "{}", by_mark.message);
    let (short, short_by_mark) = (s.short_nm.unwrap(), by_mark.short_nm.unwrap());
    assert!(
        (short_by_mark - short).abs() < 0.15 * short,
        "{short} {short_by_mark}"
    );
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
        s.message.contains("busy") && s.message.starts_with("Charts unchecked"),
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

// ------------------------------------------------------- review fixes

fn codes(s: &Summary) -> Vec<&str> {
    s.warnings.iter().map(|w| w.code.as_str()).collect()
}

#[test]
fn a_final_check_that_finds_land_gives_no_route_even_when_the_mask_lied() {
    // an islet right on the best route (which bends north of the direct
    // line): the mask says open, the chart says land
    let islet = json!({"type":"Feature","properties":{"kind":"land","chart":"enc"},
                       "geometry": rect(-4.8, 50.0, -4.5, 50.2)});
    let feats = vec![common_cov(), islet];
    let mut h = FakeHost::uniform_w();
    h.charts = Some(
        ChartSet::from_geojson(&json!({"type":"FeatureCollection","features":feats}).to_string())
            .unwrap(),
    );
    h.lying_mask = true;
    let s = run(&h, &uniform_w_spec("")).unwrap();
    // the search proves every leg on the charts: a way round it, or none
    if s.status == "reached" {
        for w in s.route.windows(2) {
            for k in 0..=200 {
                let part = f64::from(k) / 200.0;
                let lat = w[0].lat_deg + (w[1].lat_deg - w[0].lat_deg) * part;
                let lon = w[0].lon_deg + (w[1].lon_deg - w[0].lon_deg) * part;
                let inside = (50.0..50.2).contains(&lat) && (-4.8..-4.5).contains(&lon);
                assert!(!inside, "over the islet at {lat} {lon}");
            }
        }
        return;
    }
    assert!(
        matches!(s.status.as_str(), "blocked" | "no-way" | "route-unsafe"),
        "{}: {}",
        s.status,
        s.message
    );
    assert!(s.route.is_empty(), "a route through land is never offered");
    assert!(s.draft.points.is_empty() && s.arrival_ms.is_none());
    // a run that is not a result leaves the panel as it was
    assert!(!s.is_result() && !s.is_offered());
}

#[test]
fn the_summary_carries_the_engines_warnings_as_data() {
    // no charts at all: every leg is unknown depth and says so
    let h = FakeHost::uniform_w();
    let s = run(&h, &uniform_w_spec("")).unwrap();
    assert_eq!(s.status, "reached");
    let w = s
        .warnings
        .iter()
        .find(|w| w.code == "depth-not-checked")
        .unwrap_or_else(|| panic!("{:?}", s.warnings));
    assert!(w.text.starts_with("Depth unchecked on "), "{}", w.text);
    // it survives the JSON the last result is kept as
    let json = serde_json::to_string(&s).unwrap();
    assert!(json.contains("\"warnings\":[{"), "{json}");
}

#[test]
fn warnings_that_were_dropped_before_now_have_words() {
    let w = describe_warning(&Warning::WavesMissing);
    assert_eq!(w.code, "waves-missing");
    assert_eq!(w.text, "No wave data");
    let w = describe_warning(&Warning::ArrivalEstimated);
    assert_eq!(w.code, "arrival-estimated");
    assert!(w.text.contains("estimated"), "{}", w.text);
    let w = describe_warning(&Warning::HazardAnswerWrongLength { step: 7 });
    assert_eq!(w.code, "hazard-answer-wrong-length");
    assert!(w.text.contains("step 7"), "{}", w.text);
    let w = describe_warning(&Warning::RouteHitsHazard {
        leg: 3,
        class: SegmentClass::Shallow,
        at: LatLon {
            lat_deg: 50.5,
            lon_deg: -4.25,
        },
    });
    assert_eq!(w.code, "route-hits-hazard");
    assert_eq!(w.leg, Some(3));
    assert_eq!((w.lat_deg, w.lon_deg), (Some(50.5), Some(-4.25)));
    let w = describe_trip_warning(&trip::TripWarning::NoWaveForecast { leg: 1 });
    assert_eq!(w.code, "no-wave-forecast");
    assert!(w.text == "No wave data", "{}", w.text);
}

#[test]
fn a_leg_flagged_base_map_only_says_the_coast_is_from_the_world_map() {
    let mut h = FakeHost::uniform_w();
    h.base_map_only = true;
    let s = run(&h, &uniform_w_spec("")).unwrap();
    let w = s
        .warnings
        .iter()
        .find(|w| w.code == "base-map-only")
        .unwrap_or_else(|| panic!("{:?}", s.warnings));
    assert_eq!(w.text, "Rough coastline only. Keep well off.");
    // and not when the legs are charted
    let mut h = FakeHost::uniform_w();
    h.charts = Some(island_charts());
    let s = run(&h, &uniform_w_spec("")).unwrap();
    assert!(!codes(&s).contains(&"base-map-only"));
}

#[test]
fn a_cancel_on_a_later_leg_is_cancelled_with_no_route() {
    let h = FakeHost::uniform_w();
    h.cancel_at_fraction.set(Some(0.7));
    let via = r#","via":[{"lat_deg":49.995,"lon_deg":-4.2}]"#;
    let s = run(&h, &uniform_w_spec(via)).unwrap();
    assert_eq!(s.status, "cancelled", "{}", s.message);
    assert!(
        s.route.is_empty(),
        "the first leg is not a route: cancelled is no result"
    );
    assert!(s.arrival_ms.is_none());
    assert!(!s.is_result());
}

#[test]
fn a_departure_before_the_forecast_says_so_not_every_heading_blocked() {
    let h = FakeHost::uniform_w();
    let first = h.fields[0].meta.valid_times_ms[0];
    // none covers the leaving time: said before anything is run
    let e = run(&h, &spec_at(first - 5 * 3_600_000, "")).unwrap_err();
    assert_eq!(e, "No wind at that time");
    // a forecast the person picked says when it starts
    let picked = r#","wind":{"field":"w1"}"#;
    let s = run(&h, &spec_at(first - 5 * 3_600_000, picked)).unwrap();
    assert_eq!(s.status, "before-forecast", "{}", s.message);
    assert_eq!(s.message, "No wind at that time");
    assert!(!s.message.contains("every heading"), "{}", s.message);
    assert!(s.route.is_empty());
}

#[test]
fn the_weather_copy_is_counted_against_the_budget() {
    let mib = 1024 * 1024;
    assert_eq!(engine_budget_bytes(0), BUDGET_BYTES);
    assert_eq!(engine_budget_bytes(60 * mib), BUDGET_BYTES - 60 * mib);
    assert_eq!(engine_budget_bytes(BUDGET_BYTES + 1), 0);
}

#[test]
fn each_leg_of_a_trip_reads_the_wind_further_ahead() {
    let h = 3_600_000;
    assert_eq!(read_ahead_ms(0), 3000 * h);
    assert_eq!(read_ahead_ms(1), 3000 * h);
    assert_eq!(read_ahead_ms(3), 9000 * h);
    // never wraps round
    assert_eq!(read_ahead_ms(usize::MAX / 2), i64::MAX);
}

/// A forecast of the 40° × 70° box at 0.25° (281 × 161 points) with 241
/// hourly steps, for wind, current and waves: listed, never readable.
fn giant_forecast(h: &mut FakeHost) {
    use dhruva_plugin_sdk::dhruva::plugin::fields::{
        Bbox, FieldInfo, FieldLevel, FieldMeta, FieldQuantity,
    };
    let times: Vec<i64> = (0..241)
        .map(|i| T0 - 6 * 3_600_000 + i * 3_600_000)
        .collect();
    let mk = |id: &str, q: FieldQuantity, level: FieldLevel| FieldInfo {
        id: id.into(),
        publisher: "org.dhruva.weather".into(),
        meta: FieldMeta {
            dataset: "big".into(),
            quantity: q,
            level,
            part: 0,
            run_time_ms: T0,
            valid_times_ms: times.clone(),
            source: "Big model".into(),
        },
        shown: false,
        area: Bbox {
            south_deg: 10.0,
            west_deg: -50.0,
            north_deg: 50.0,
            east_deg: 20.0,
        },
        columns: 281,
        rows: 161,
    };
    h.fields.push(mk(
        "big-w",
        FieldQuantity::WindMps,
        FieldLevel::HeightM(10.0),
    ));
    h.fields
        .push(mk("big-c", FieldQuantity::CurrentMps, FieldLevel::Surface));
    h.fields
        .push(mk("big-h", FieldQuantity::WaveHeightM, FieldLevel::Surface));
    h.fields.push(mk(
        "big-d",
        FieldQuantity::WaveDirMeanFromDeg,
        FieldLevel::Surface,
    ));
}

#[test]
fn a_forecast_too_big_for_the_budget_is_too_big_before_anything_is_read() {
    let mut h = FakeHost::uniform_w();
    giant_forecast(&mut h);
    let spec = r#"{"start":{"lat_deg":30.0,"lon_deg":-30.0},
        "end":{"lat_deg":35.0,"lon_deg":-10.0},
        "departure_ms":1798761600000,"boat":{"file":"cruiser-35ft.pol"},
        "delta_time_s":3600,"currents":true,"waves":true}"#;
    let s = run(&h, spec).unwrap();
    assert_eq!(s.status, "too-big", "{}", s.message);
    assert_eq!(s.message, "Trip too long. Try a shorter one.");
    assert_eq!(s.wind.field_id, "big-w");
    assert!(s.route.is_empty());
    assert_eq!(h.reads.get(), 0, "not one grid was copied");
    assert_eq!(h.chart_calls.get(), 0);
}

#[test]
fn asking_for_currents_with_none_covering_the_departure_warns_no_currents() {
    let h = FakeHost::uniform_w();
    let s = run(&h, &uniform_w_spec(r#","currents":true"#)).unwrap();
    let w = s
        .warnings
        .iter()
        .find(|w| w.code == "no-currents")
        .unwrap_or_else(|| panic!("{:?}", s.warnings));
    assert_eq!(w.text, "No currents");
    // not asked for: no warning
    let s = run(&h, &uniform_w_spec("")).unwrap();
    assert!(codes(&s).iter().all(|c| *c != "no-currents"));
}

/// The currents run out on the way, the wind does not: the route still
/// arrives, and says from when on it has no currents.
#[test]
fn currents_that_end_first_do_not_end_the_route() {
    use dhruva_plugin_sdk::dhruva::plugin::fields::{FieldLevel, FieldQuantity};
    use isochrone::wgrid::{Grid, Quantity};
    const H: i64 = 3_600_000;
    let mut h = FakeHost::uniform_w();
    // half a knot to the east: u of the four corners, then v, each time
    let values = [[0.25f32; 4], [0.0; 4]].concat().repeat(3);
    let cur = Grid::new(
        Quantity::Current,
        [45.0, -10.0, 55.0, 0.0],
        2,
        2,
        vec![T0 - H, T0, T0 + 3 * H],
        values,
    )
    .unwrap();
    let (mut info, set) = wind_field("c1", &cur, T0 - 6 * H);
    info.meta.quantity = FieldQuantity::CurrentMps;
    info.meta.level = FieldLevel::Surface;
    h.fields.push(info);
    h.sets.push(("c1".into(), set));

    let plain = run(&h, &uniform_w_spec("")).unwrap();
    let s = run(&h, &uniform_w_spec(r#","currents":true"#)).unwrap();
    assert_eq!(s.status, "reached", "{}", s.message);
    assert!(s.arrival_ms > Some(T0 + 3 * H), "past the currents' end");
    assert!(
        s.arrival_ms < plain.arrival_ms,
        "they helped while they lasted"
    );
    let w = s.warnings.iter().find(|w| w.code == "currents-end");
    assert_eq!(
        w.and_then(|w| w.time_ms),
        Some(T0 + 3 * H),
        "{:?}",
        s.warnings
    );
    // not asked for, or long enough: nothing to say
    assert!(codes(&plain).iter().all(|c| *c != "currents-end"));
}

// ------------------------------------------------------------ B4: data for the panel

#[test]
fn route_points_carry_the_leg_weather_and_the_unchecked_flag() {
    let h = FakeHost::uniform_w();
    let s = run(&h, &uniform_w_spec("")).unwrap();
    assert_eq!(s.status, "reached");
    let first = &s.route[0];
    assert!(first.tws_kn.is_some_and(|w| w > 0.0), "{first:?}");
    assert!(first.twa_deg.is_some() && first.sog_kn.is_some());
    let last = s.route.last().unwrap();
    assert!(last.tws_kn.is_none(), "no leg leaves the last point");
    // no charts at all: the legs are unchecked, said once per point
    assert!(s.route.iter().skip(1).all(|p| p.depth_unchecked));
    // no duplicate point where the legs join
    let mut times: Vec<_> = s.route.iter().map(|p| p.time_ms).collect();
    let n = times.len();
    times.dedup();
    assert_eq!(times.len(), n);
}

#[test]
fn the_summary_has_the_figures_the_panel_shows() {
    let h = FakeHost::uniform_w();
    let s = run(&h, &uniform_w_spec("")).unwrap();
    assert_eq!(s.departure_ms, T0);
    assert!(
        s.distance_nm > 50.0 && s.distance_nm < 200.0,
        "{}",
        s.distance_nm
    );
    assert!(
        s.distance_nm >= s.total_nm * 0.99 && s.distance_nm < s.total_nm * 1.3,
        "{} {}",
        s.distance_nm,
        s.total_nm
    );
    assert!(s.message.starts_with("Route found, "), "{}", s.message);
}

#[test]
fn stops_and_via_marks_are_named_in_the_draft_with_their_stay() {
    let h = FakeHost::uniform_w();
    let spec = uniform_w_spec(
        r#","waypoints":[
        {"kind":"stop","at":{"lat_deg":50.0,"lon_deg":-4.4},"name":"Cowes","stay_h":12.0},
        {"kind":"via","at":{"lat_deg":50.0,"lon_deg":-3.9}}]"#,
    );
    let s = run(&h, &spec).unwrap();
    assert_eq!(s.status, "reached", "{}", s.message);
    let stop = s
        .draft
        .points
        .iter()
        .find(|p| p.kind == "stop")
        .unwrap_or_else(|| panic!("{:?}", s.draft));
    assert_eq!(stop.name.as_deref(), Some("Cowes"));
    assert_eq!(stop.stay_s, Some(12 * 3600));
    let via = s.draft.points.iter().find(|p| p.kind == "via").unwrap();
    assert_eq!(via.name.as_deref(), Some("Via 2"));
    assert_eq!(s.draft.points.first().unwrap().kind, "start");
    assert_eq!(s.draft.points.last().unwrap().kind, "end");
    assert!(
        s.draft
            .points
            .windows(2)
            .all(|w| w[0].time_ms <= w[1].time_ms)
    );
}

#[test]
fn a_leave_to_port_mark_gives_a_gate_the_layer_can_draw() {
    let h = FakeHost::uniform_w();
    let spec = uniform_w_spec(
        r#","waypoints":[
        {"kind":"round","at":{"lat_deg":50.02,"lon_deg":-4.2},"side":"port","clearance_nm":0.3}]"#,
    );
    let s = run(&h, &spec).unwrap();
    assert_eq!(s.status, "reached", "{}", s.message);
    assert_eq!(s.gates.len(), 1, "{:?}", s.gates);
}

#[test]
fn a_run_without_a_route_has_no_draft_and_no_gates() {
    let mut h = FakeHost::uniform_w();
    h.busy_after_depth = true;
    let s = run(&h, &uniform_w_spec("")).unwrap();
    assert_eq!(s.status, "charts-failed");
    assert!(s.draft.points.is_empty() && s.gates.is_empty());
}

#[test]
fn old_summaries_without_the_new_fields_still_read() {
    let h = FakeHost::uniform_w();
    let s = run(&h, &uniform_w_spec("")).unwrap();
    let mut v: serde_json::Value = serde_json::to_value(&s).unwrap();
    let o = v.as_object_mut().unwrap();
    for k in ["draft", "gates", "distance_nm", "total_nm", "departure_ms"] {
        o.remove(k);
    }
    for p in o["route"].as_array_mut().unwrap() {
        let p = p.as_object_mut().unwrap();
        for k in ["depth_unchecked", "tws_kn", "twd_deg", "twa_deg", "sog_kn"] {
            p.remove(k);
        }
    }
    let back: Summary = serde_json::from_value(v).unwrap();
    assert_eq!(back.route.len(), s.route.len());
}

#[test]
fn a_run_shows_its_search_also_when_cancelled() {
    let h = FakeHost::uniform_w();
    let s = run(&h, &uniform_w_spec("")).unwrap();
    let l = h.layers.borrow();
    assert!(!l.is_empty(), "the front was shown");
    assert!(l.iter().all(|x| x.1 > 0), "{l:?} {}", s.isochrones);
    // cancelled half way: the search was on the chart till then
    let h = FakeHost::uniform_w();
    h.cancel_at_fraction.set(Some(0.5));
    let s = run(&h, &uniform_w_spec("")).unwrap();
    assert_eq!(s.status, "cancelled");
    assert!(!h.layers.borrow().is_empty());
}

#[test]
fn the_request_settings_reach_the_engines_config() {
    use isochrone::config::BoatModel;
    use polar::Boat;
    use routing_plugin::job::{RunSpec, config_for};
    let spec: RunSpec = serde_json::from_str(&uniform_w_spec(
        r#","currents":true,"min_depth_m":3.5,"clearance_m":926.0,"avoid_unknown":true"#,
    ))
    .unwrap();
    let boat = || BoatModel::Sail(Boat { polars: vec![] });
    let c = config_for(&spec, boat());
    assert!(c.currents, "currents");
    assert_eq!(c.hazard.min_depth_m, 3.5, "min depth");
    assert_eq!(c.hazard.clearance_m, 926.0, "clearance");
    assert!(c.hazard.avoid_unknown, "avoid unknown");
    // nothing asked for: Dhruva's defaults
    let plain: RunSpec = serde_json::from_str(&uniform_w_spec("")).unwrap();
    let c = config_for(&plain, boat());
    assert!(!c.currents && !c.hazard.avoid_unknown);
    assert_eq!(c.hazard.min_depth_m, 0.0);
}

// ------------------------------------------------------- several in one job

fn batch(specs: &[String]) -> String {
    format!(r#"{{"runs":[{}]}}"#, specs.join(","))
}

fn hourly(n: i64) -> Vec<String> {
    (0..n).map(|i| spec_at(T0 + i * 3_600_000, "")).collect()
}

fn run_many(host: &FakeHost, spec: &str) -> (BatchDone, Vec<usize>) {
    let mut seen = Vec::new();
    let d = run_batch(host, spec, &mut |i, _| seen.push(i)).unwrap();
    (d, seen)
}

fn places(d: &BatchDone) -> Vec<usize> {
    d.done.iter().map(|(i, _)| *i).collect()
}

#[test]
fn one_run_is_the_same_as_before() {
    let one = run(&FakeHost::uniform_w(), &uniform_w_spec("")).unwrap();
    let h = FakeHost::uniform_w();
    let (d, seen) = run_many(&h, &batch(&hourly(1)));
    assert_eq!(seen, [0]);
    assert_eq!(d.done[0].1.summary, one);
    assert!(d.failed.is_empty() && !d.cancelled);
}

#[test]
fn four_runs_give_four_routes_in_order_and_progress_never_goes_back() {
    let h = FakeHost::uniform_w();
    let (d, seen) = run_many(&h, &batch(&hourly(4)));
    assert_eq!(seen, [0, 1, 2, 3]);
    assert_eq!(places(&d), [0, 1, 2, 3]);
    for (i, done) in &d.done {
        assert_eq!(done.summary.departure_ms, T0 + *i as i64 * 3_600_000);
    }
    let said = h.said.borrow();
    let at: Vec<f32> = said.iter().filter_map(|(f, _)| *f).collect();
    assert!(at.windows(2).all(|w| w[0] <= w[1]), "{at:?}");
    assert!(*at.last().unwrap() > 0.9);
    assert!(
        said.iter().any(|(_, t)| t == "Finding route 2 of 4"),
        "{said:?}"
    );
}

#[test]
fn cancel_in_the_third_keeps_two() {
    let h = FakeHost::uniform_w();
    h.cancel_at_fraction.set(Some(0.55));
    let (d, _) = run_many(&h, &batch(&hourly(4)));
    assert!(d.cancelled);
    assert_eq!(places(&d), [0, 1]);
}

#[test]
fn too_big_in_the_third_keeps_the_others() {
    let mut h = FakeHost::uniform_w();
    giant_forecast(&mut h);
    // the giant one is the newer: the small routes name theirs
    let mut specs: Vec<String> = (0..4)
        .map(|i| spec_at(T0 + i * 3_600_000, r#","wind":{"field":"w1"}"#))
        .collect();
    specs[2] = r#"{"start":{"lat_deg":30.0,"lon_deg":-30.0},
        "end":{"lat_deg":35.0,"lon_deg":-10.0},
        "departure_ms":1798761600000,"boat":{"file":"cruiser-35ft.pol"},
        "delta_time_s":3600,"currents":true,"waves":true}"#
        .to_string();
    let (d, _) = run_many(&h, &batch(&specs));
    assert_eq!(places(&d), [0, 1, 3]);
    assert_eq!(
        d.failed,
        [(
            2,
            Failure::from("Trip too long. Try a shorter one.".to_string())
        )]
    );
}

#[test]
fn no_runs_or_seven_are_refused() {
    let h = FakeHost::uniform_w();
    for n in [0, 7] {
        assert!(
            run_batch(&h, &batch(&hourly(n)), &mut |_, _| {}).is_err(),
            "{n}"
        );
    }
    assert_eq!(h.chart_calls.get(), 0);
}

#[test]
fn the_routes_of_a_comparison_do_not_ask_for_a_mask_block_twice() {
    let mut h = FakeHost::uniform_w();
    h.charts = Some(island_charts());
    let (d, _) = run_many(&h, &batch(&hourly(3)));
    assert_eq!(places(&d), [0, 1, 2]);
    let asked = h.mask_asked.borrow();
    let once: std::collections::HashSet<_> = asked.iter().collect();
    assert!(!asked.is_empty());
    assert_eq!(once.len(), asked.len());
}

/// A cancel at any moment, early, late or on a later leg, never gives a
/// route.
#[test]
fn a_cancel_at_any_chart_call_gives_no_route() {
    let via = r#","via":[{"lat_deg":50.2,"lon_deg":-4.3}]"#;
    let spec = uniform_w_spec(via);
    let mut quiet = FakeHost::uniform_w();
    quiet.charts = Some(island_charts());
    assert_eq!(run(&quiet, &spec).unwrap().status, "reached");
    for n in 1..=quiet.chart_calls.get() {
        let mut h = FakeHost::uniform_w();
        h.charts = Some(island_charts());
        h.cancel_after_calls.set(Some(n));
        let s = run(&h, &spec).unwrap();
        assert_eq!(s.status, "cancelled", "call {n}: {}", s.message);
        assert!(s.route.is_empty() && s.draft.points.is_empty(), "call {n}");
        assert!(!s.is_offered(), "call {n}");
    }
}

// ------------------------------------------------------- wind by hand, and none

/// 60 nm of open water, due east.
fn sixty_nm(boat: &str, wind: &str) -> String {
    format!(
        r#"{{"start":{{"lat_deg":50.0,"lon_deg":-5.0}},
            "end":{{"lat_deg":49.989615385,"lon_deg":-3.445548393}},
            "departure_ms":{T0},"delta_time_s":3600,"boat":{boat},"wind":{wind}}}"#
    )
}

const MOTOR: &str = r#"{"motor":{"cruise_kn":6.0}}"#;
const SAIL: &str = r#"{"file":"cruiser-35ft.pol"}"#;
const HAND: &str = r#"{"hand":{"tws_kn":15.0,"from_deg":225.0}}"#;

#[test]
fn a_motor_boat_goes_without_wind_at_its_speed() {
    let mut h = FakeHost::uniform_w();
    h.fields.clear();
    let s = run(&h, &sixty_nm(MOTOR, r#""none""#)).unwrap();
    assert_eq!(s.status, "reached", "{}", s.message);
    let hours = (s.arrival_ms.unwrap() - T0) as f64 / 3_600_000.0;
    assert!((hours - 10.0).abs() < 0.084, "{hours} h");
    assert!(!s.wind_looked_at);
    assert_eq!(h.reads.get(), 0);
}

#[test]
fn a_sailing_boat_without_wind_is_refused() {
    let h = FakeHost::uniform_w();
    let e = run(&h, &sixty_nm(SAIL, r#""none""#)).unwrap_err();
    assert_eq!(e, "Needs wind");
    assert_eq!(h.chart_calls.get(), 0);
}

#[test]
fn a_hand_wind_needs_no_forecast_and_never_ends() {
    let mut h = FakeHost::uniform_w();
    h.fields.clear();
    let s = run(&h, &sixty_nm(SAIL, HAND)).unwrap();
    assert_eq!(s.status, "reached", "{}", s.message);
    assert!(s.wind_looked_at);
    assert_eq!(s.wind.model, "Set by hand");
    // six days at half a knot: far past any forecast
    let slow = r#"{"motor":{"cruise_kn":0.41}}"#;
    let s = run(&h, &sixty_nm(slow, HAND).replace("3600,", "21600,")).unwrap();
    assert_eq!(s.status, "reached", "{}", s.message);
    assert!(s.arrival_ms.unwrap() - T0 > 6 * 24 * 3_600_000);
}

#[test]
fn bad_numbers_are_refused() {
    let h = FakeHost::uniform_w();
    for (boat, wind) in [
        (SAIL, r#"{"hand":{"tws_kn":-1.0,"from_deg":0.0}}"#),
        (SAIL, r#"{"hand":{"tws_kn":101.0,"from_deg":0.0}}"#),
        (SAIL, r#"{"hand":{"tws_kn":10.0,"from_deg":361.0}}"#),
        (r#"{"motor":{"cruise_kn":0.0}}"#, r#""none""#),
        (r#"{"motor":{"cruise_kn":1000.0}}"#, r#""none""#),
    ] {
        let e = run(&h, &sixty_nm(boat, wind)).unwrap_err();
        assert!(
            e.starts_with(NO_ROUTE_TRY_AGAIN) && e.contains("(Bad request: "),
            "{boat} {wind}: {e}"
        );
    }
    assert_eq!(h.chart_calls.get(), 0);
}

#[test]
fn a_typical_boat_sails_without_a_file() {
    let h = FakeHost::uniform_w();
    let spec = uniform_w_spec("");
    let mut v: serde_json::Value = serde_json::from_str(&spec).unwrap();
    v["boat"] = serde_json::json!({"typical": "sail-35"});
    let s = run(&h, &v.to_string()).unwrap();
    assert_eq!(s.status, "reached", "{}", s.message);
    v["boat"] = serde_json::json!({"typical": "sail-99"});
    assert_eq!(run(&h, &v.to_string()).unwrap_err(), "Pick your boat");
}

#[test]
fn land_found_by_the_second_look_is_no_route() {
    let h = FakeHost::uniform_w();
    run(&h, &uniform_w_spec("")).unwrap();
    // the last chart question of the same run
    let last = h.segment_calls.replace(0);
    h.land_on_call.set(Some(last));
    let s = run(&h, &uniform_w_spec("")).unwrap();
    assert_eq!(s.status, "route-unsafe", "{}", s.message);
    assert!(s.route.is_empty());
}

/// The plugin cannot know the person's zone, so words hold no time of day
/// (#219): the app shows the times it is sent.
#[test]
fn no_answer_or_note_holds_a_clock_time_or_utc() {
    let timeless = |t: &str| {
        let clock = t
            .as_bytes()
            .windows(5)
            .any(|w| w[2] == b':' && [w[0], w[1], w[3], w[4]].iter().all(u8::is_ascii_digit));
        assert!(!t.contains("UTC") && !clock, "{t}");
    };
    // one that arrives: how long and how far
    let spec = serde_json::from_str(&uniform_w_spec("")).unwrap();
    let arrives = run(&FakeHost::uniform_w(), &uniform_w_spec("")).unwrap();
    let draft = routing_plugin::drafts::route_draft(&arrives, &spec).unwrap();
    // the real trip time, to the nearest minute
    let min = (arrives.arrival_ms.unwrap() - T0 + 30_000) / 60_000;
    let long = routing_plugin::text::duration(min);
    assert_eq!(
        arrives.message,
        format!("Route found, {long}, {:.0} nm", arrives.distance_nm)
    );
    assert_eq!(
        draft.note,
        format!("{long} · {}", routing_plugin::text::way_line(&arrives.way))
    );
    // one the forecast cuts short, and one that leaves before it starts
    let mut h = FakeHost::uniform_w();
    let times = vec![T0 - 3_600_000, T0 + 3 * 3_600_000];
    h.fields[0].meta.valid_times_ms = times.clone();
    h.sets[0].1.valid_times_ms = times;
    let short = run(&h, &uniform_w_spec("")).unwrap();
    assert_eq!(short.status, "forecast-ended");
    let cut = routing_plugin::drafts::route_draft(&short, &spec).unwrap();
    let early = spec_at(T0 - 5 * 3_600_000, r#","wind":{"field":"w1"}"#);
    let early = run(&h, &early).unwrap();
    assert_eq!(early.status, "before-forecast");
    for s in [&arrives, &short, &early] {
        timeless(&s.message);
        s.warnings.iter().for_each(|w| timeless(&w.text));
        s.notes.iter().for_each(|n| timeless(n));
    }
    timeless(&draft.note);
    timeless(&cut.note);
    // the dark arrivals and departures, and legs past the forecast
    use routing_plugin::job::describe_trip_warning;
    use trip::TripWarning;
    for w in [
        TripWarning::NightArrival {
            name: "Cowes".into(),
            time_ms: T0,
        },
        TripWarning::NightDeparture {
            name: "Cowes".into(),
            time_ms: T0,
        },
        TripWarning::LegsPastForecast {
            first_leg: 1,
            last_leg: 2,
            forecast_ends_ms: T0,
        },
    ] {
        timeless(&describe_trip_warning(&w).text);
    }
}

/// A host whose charts are busy for a few calls, `k` of the way through the
/// calls the same job makes when they are not.
fn busy_part_way(spec: &str, k: f64) -> FakeHost {
    let quiet = FakeHost::uniform_w();
    run_batch(&quiet, spec, &mut |_, _| {}).unwrap();
    let at = (f64::from(quiet.chart_calls.get()) * k) as u32;
    let h = FakeHost::uniform_w();
    h.busy_on_calls.set((at, at + 3));
    let d = run_batch(&h, spec, &mut |_, _| {}).unwrap();
    assert!(d.failed.is_empty(), "{:?}", d.failed);
    assert!(h.elapsed_s.get() > 0.0, "it waited");
    h
}

/// Is one report said again and again, as while waiting?
fn repeats(said: &[(Option<f32>, String)]) -> bool {
    said.windows(3).any(|w| w[0] == w[1] && w[1] == w[2])
}

#[test]
fn busy_charts_in_the_middle_of_a_search_repeat_the_last_search_line() {
    let h = busy_part_way(&batch(&hourly(1)), 0.6);
    let said = h.said.borrow();
    let first = said
        .iter()
        .position(|(f, _)| f.is_some())
        .expect("a search line");
    assert!(
        said[first..].iter().all(|(_, t)| t != "Checking charts…"),
        "{said:?}"
    );
    assert!(said[first..].iter().all(|(f, _)| f.is_some()), "{said:?}");
    assert!(
        repeats(&said[first..]),
        "the row did not go quiet: {said:?}"
    );
}

#[test]
fn busy_charts_in_a_later_route_do_not_take_the_bar_back() {
    let h = busy_part_way(&batch(&hourly(2)), 0.8);
    let said = h.said.borrow();
    let at: Vec<f32> = said.iter().filter_map(|(f, _)| *f).collect();
    assert!(at.windows(2).all(|w| w[0] <= w[1]), "{at:?}");
    assert!(repeats(&said), "{said:?}");
}

#[test]
fn busy_charts_before_the_search_still_say_they_are_being_checked() {
    let h = FakeHost::uniform_w();
    h.busy_on_calls.set((1, 3));
    run_batch(&h, &batch(&hourly(1)), &mut |_, _| {}).unwrap();
    let t = h.texts();
    assert!(
        t.iter().take_while(|t| !t.ends_with("to go")).count() > 3,
        "{t:?}"
    );
    assert!(t[1..4].iter().all(|t| t == "Checking charts…"), "{t:?}");
}

/// The search must not get slower for being shown.
#[test]
fn showing_the_search_asks_the_charts_nothing_and_changes_no_number() {
    let host = |shown: bool| {
        let mut h = FakeHost::uniform_w();
        h.charts = Some(island_charts());
        h.shows_nothing = !shown;
        // each call takes a while, so that seconds go by
        h.call_s = 0.3;
        h
    };
    let (seen, blind) = (host(true), host(false));
    let a = run(&seen, &uniform_w_spec("")).unwrap();
    let b = run(&blind, &uniform_w_spec("")).unwrap();
    assert_eq!(a.status, "reached", "{}", a.message);
    assert_eq!(seen.chart_calls.get(), blind.chart_calls.get());
    assert_eq!(a.digest, b.digest);
    assert!(blind.layers.borrow().is_empty());
    let layers = seen.layers.borrow();
    assert!(layers.len() > 5, "{layers:?}");
    assert!(
        layers.windows(2).all(|w| w[1].0 - w[0].0 >= 1.0 - 1e-9),
        "at most once a second: {layers:?}"
    );
}

// ------------------------------------- a run's search lines end with it

/// The sizes of the isochrone layers sent, one `true` for lines and one
/// `false` for an empty one (which takes the layer off the chart).
fn lines_sent(h: &FakeHost) -> Vec<bool> {
    h.layers.borrow().iter().map(|l| l.1 > 0).collect()
}

/// Runs `n` routes. Returns for each run that ended the layers sent by
/// then, and its status.
fn sent_at_each_end(h: &FakeHost, n: i64) -> Vec<(Vec<bool>, String)> {
    let mut at_end = Vec::new();
    run_batch(h, &batch(&hourly(n)), &mut |_, done| {
        at_end.push((lines_sent(h), done.summary.status.clone()));
    })
    .unwrap();
    at_end
}

#[test]
fn a_found_routes_lines_go_before_the_next_run_draws_but_the_last_stay_for_the_redraw() {
    let h = FakeHost::uniform_w();
    let at_end = sent_at_each_end(&h, 2);
    let reached = "reached".to_string();
    assert_eq!(
        at_end,
        [
            (vec![true, false], reached.clone()),
            // the engine draws a layer at most once a second and takes one
            // off at once: the job's last picture takes their place
            (vec![true, false, true], reached),
        ]
    );
}

#[test]
fn a_failed_runs_lines_go_when_it_ends() {
    let quiet = FakeHost::uniform_w();
    run_batch(&quiet, &batch(&hourly(1)), &mut |_, _| {}).unwrap();
    // the charts stop answering part way through the first search, for good
    let h = FakeHost::uniform_w();
    h.busy_on_calls
        .set((quiet.chart_calls.get() * 6 / 10, u32::MAX));
    let at_end = sent_at_each_end(&h, 2);
    let (sent, status) = &at_end[0];
    assert_eq!(status, "charts-failed");
    // lines, however many times, then one empty layer
    let (last, drawn) = sent.split_last().unwrap();
    assert!(
        !last && !drawn.is_empty() && drawn.iter().all(|x| *x),
        "{sent:?}"
    );
    // the second never drew: nothing more to take off
    assert_eq!(&lines_sent(&h), sent);
}

#[test]
fn a_cancelled_runs_lines_go_when_it_ends() {
    let h = FakeHost::uniform_w();
    // half way through the first of two
    h.cancel_at_fraction.set(Some(0.25));
    let at_end = sent_at_each_end(&h, 2);
    assert_eq!(at_end, [(vec![true, false], "cancelled".to_string())]);
}

#[test]
fn the_last_runs_lines_are_left_for_the_end_of_the_job() {
    let h = FakeHost::uniform_w();
    h.cancel_at_fraction.set(Some(0.5));
    let at_end = sent_at_each_end(&h, 1);
    assert_eq!(at_end, [(vec![true], "cancelled".to_string())]);
}

#[test]
fn a_run_that_drew_nothing_takes_nothing_off() {
    let mut h = FakeHost::uniform_w();
    h.files.remove("cruiser-35ft.pol");
    run_batch(&h, &batch(&hourly(2)), &mut |_, _| {}).unwrap();
    assert!(h.layers.borrow().is_empty(), "{:?}", h.layers.borrow());
}

// ------------------------------------------------------- the lines kept

#[test]
fn each_route_of_a_job_comes_with_its_lines() {
    let h = FakeHost::uniform_w();
    let mut lines = Vec::new();
    let done = run_batch(&h, &batch(&hourly(2)), &mut |_, d| {
        lines.push(d.lines.clone())
    })
    .unwrap();
    assert_eq!(done.done.len(), 2);
    for l in lines {
        assert!(l.len() > 5 && l.len() <= 13, "{}", l.len());
    }
    // with nothing shown during the run too
    let mut h = FakeHost::uniform_w();
    h.shows_nothing = true;
    let d = run_compute(&h, &uniform_w_spec("")).unwrap();
    assert!(!d.lines.is_empty());
}
