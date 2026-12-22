// SPDX-License-Identifier: GPL-3.0-or-later
//
// Run-time work near a coast (docs/perf-notes.md): the finer fan of
// headings is used only within a few steps' sailing of a hazard, not
// within two longest steps' sailing. The route must be as good, and still
// checked leg by leg.

use isochrone::config::{BoatModel, Config, Step};
use isochrone::fake_hazards::FakeHazards;
use isochrone::geo::LatLon;
use isochrone::result::{Finish, NoControl, Outcome, Warning};
use isochrone::run::{FINE_REACH_STEPS, Request, route};
use isochrone::weather::GridWeather;
use isochrone::wgrid::{Grid, Quantity};
use polar::{Boat, Polar};
use std::path::PathBuf;

const T0: i64 = 1_798_761_600_000;
const HOUR_MS: i64 = 3_600_000;

fn ll(lat_deg: f64, lon_deg: f64) -> LatLon {
    LatLon { lat_deg, lon_deg }
}

/// 14 kn from the west-south-west, veering a little with place and time.
fn wind() -> GridWeather {
    let (bbox, res, hours) = ([49.0f64, -7.0, 51.5, -4.0], 0.1f64, 20usize);
    let cols = ((bbox[3] - bbox[1]) / res).round() as u32 + 1;
    let rows = ((bbox[2] - bbox[0]) / res).round() as u32 + 1;
    let mut values = Vec::new();
    for k in 0..=hours {
        for c in 0..2 {
            for r in 0..rows {
                for q in 0..cols {
                    let la = bbox[0] + f64::from(r) * res;
                    let lo = bbox[1] + f64::from(q) * res;
                    let from = (250.0 + 0.3 * lo + 0.5 * la + 1.5 * k as f64 / 6.0).to_radians();
                    let ms = 14.0 * 0.514444;
                    let (u, v) = (-ms * from.sin(), -ms * from.cos());
                    values.push([u, v][c] as f32);
                }
            }
        }
    }
    let times = (0..=hours as i64).map(|k| T0 + k * HOUR_MS).collect();
    GridWeather::new(Grid::new(Quantity::Wind, bbox, cols, rows, times, values).unwrap()).unwrap()
}

fn rect(lat0: f64, lon0: f64, lat1: f64, lon1: f64) -> String {
    format!("[[{lon0},{lat0}],[{lon1},{lat0}],[{lon1},{lat1}],[{lon0},{lat1}],[{lon0},{lat0}]]")
}

/// An island, a headland and a shoal across a 16 nm passage.
fn hazards() -> FakeHazards {
    let poly = |props: &str, ring: String| {
        format!(
            r#"{{"type":"Feature","properties":{props},"geometry":{{"type":"Polygon","coordinates":[{ring}]}}}}"#
        )
    };
    let feats = [
        poly(r#"{"kind":"land"}"#, rect(50.10, -5.12, 50.14, -5.02)),
        poly(r#"{"kind":"land"}"#, rect(50.22, -5.45, 50.27, -5.12)),
        poly(r#"{"kind":"land"}"#, rect(49.80, -4.60, 51.00, -4.30)),
        poly(
            r#"{"kind":"depth","drval1_m":3.0}"#,
            rect(50.02, -5.30, 50.07, -5.18),
        ),
        poly(r#"{"kind":"coverage"}"#, rect(49.0, -7.0, 51.5, -4.0)),
    ];
    FakeHazards::from_geojson(&format!(
        r#"{{"type":"FeatureCollection","features":[{}]}}"#,
        feats.join(",")
    ))
    .unwrap()
}

fn run(near_steps: f64) -> Outcome {
    run_with(near_steps, f64::INFINITY)
}

fn run_with(near_steps: f64, floor_isochrones: f64) -> Outcome {
    let name = "cruiser-35ft.pol";
    let bytes = std::fs::read(
        PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("../../testdata/polars")
            .join(name),
    )
    .unwrap();
    let boat = BoatModel::Sail(Boat {
        polars: vec![Polar::open_bytes(name, &bytes).unwrap()],
    });
    let mut cfg = Config::new_route_defaults(boat);
    cfg.hazard.clearance_m = 185.2;
    cfg.step = Step::FollowWater {
        min_s: 300.0,
        max_s: 3.0 * 3600.0,
    };
    let mut req = Request::new(ll(49.97, -5.20), ll(50.32, -5.22), T0, cfg);
    req.fine_reach_steps = near_steps;
    req.step_floor_isochrones = floor_isochrones;
    route(&req, &wind(), &hazards(), &mut NoControl).expect("a run")
}

#[test]
fn the_fan_near_a_coast_is_finer_only_a_few_steps_out_and_the_route_is_as_good() {
    let wide = run(f64::INFINITY);
    let near = run(FINE_REACH_STEPS);
    assert!(matches!(wide.finish, Finish::Reached), "{:?}", wide.finish);
    assert!(matches!(near.finish, Finish::Reached), "{:?}", near.finish);
    // clearly less work
    assert!(
        near.work.candidates * 4 < wide.work.candidates * 3,
        "{} candidates against {}",
        near.work.candidates,
        wide.work.candidates
    );
    // an arrival within 1% of the slow version's
    let (a, b) = (
        (near.arrival_ms.unwrap() - T0) as f64,
        (wide.arrival_ms.unwrap() - T0) as f64,
    );
    assert!(a <= b * 1.01, "arrival {a} ms against {b} ms");
    // every leg of the route was checked, and none hits anything
    for out in [&near, &wide] {
        let rc = out.route_check.as_ref().expect("a route check");
        assert!(rc.complete && rc.first_failure.is_none(), "{rc:?}");
        assert_eq!(rc.legs as usize, out.route.len() - 1);
    }
}

#[test]
fn a_longer_shortest_step_for_a_passage_that_would_make_too_many_isochrones() {
    // the 21 nm run takes about 4 h: with 30 isochrones allowed, steps of
    // under 8 min are not
    let slow = run_with(FINE_REACH_STEPS, f64::INFINITY);
    let fast = run_with(FINE_REACH_STEPS, 30.0);
    assert!(
        !slow
            .warnings
            .iter()
            .any(|w| matches!(w, Warning::ShortestStepRaised { .. }))
    );
    let used = fast.warnings.iter().find_map(|w| match w {
        Warning::ShortestStepRaised { set_s, used_s } => Some((*set_s, *used_s)),
        _ => None,
    });
    let (set_s, used_s) = used.expect("the floor was raised");
    assert_eq!(set_s, 300.0);
    assert!(used_s > 300.0 && used_s <= 3.0 * 3600.0, "{used_s}");
    assert!(matches!(fast.finish, Finish::Reached), "{:?}", fast.finish);
    assert!(
        fast.work.isochrones * 3 < slow.work.isochrones * 2,
        "{} isochrones against {}",
        fast.work.isochrones,
        slow.work.isochrones
    );
    assert!(fast.work.candidates * 2 < slow.work.candidates);
    let (a, b) = (
        (fast.arrival_ms.unwrap() - T0) as f64,
        (slow.arrival_ms.unwrap() - T0) as f64,
    );
    assert!(a <= b * 1.01, "arrival {a} ms against {b} ms");
    let rc = fast.route_check.as_ref().expect("a route check");
    assert!(rc.complete && rc.first_failure.is_none(), "{rc:?}");
    assert_eq!(rc.legs as usize, fast.route.len() - 1);
}
