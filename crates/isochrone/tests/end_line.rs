// SPDX-License-Identifier: GPL-3.0-or-later
//
// End lines (design §8.5): a run to a line is done when a leg of the front
// crosses it the right way; the arrival is the earliest crossing.

use isochrone::config::{BoatModel, Config};
use isochrone::geo::{LatLon, gc_destination, gc_inverse};
use isochrone::hazards::NoHazards;
use isochrone::result::{Finish, NoControl, Outcome, Warning};
use isochrone::run::{End, Request, route};
use isochrone::weather::GridWeather;
use isochrone::wgrid::{Grid, Quantity};
use polar::{Boat, Polar};
use std::path::PathBuf;

const T0: i64 = 1_798_761_600_000;
const HOUR_MS: i64 = 3_600_000;

fn ll(lat_deg: f64, lon_deg: f64) -> LatLon {
    LatLon { lat_deg, lon_deg }
}

fn boat(name: &str) -> BoatModel {
    let path = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../testdata/polars")
        .join(name);
    let bytes = std::fs::read(path).expect("polar file");
    BoatModel::Sail(Boat {
        polars: vec![Polar::open_bytes(name, &bytes).expect("polar")],
    })
}

fn uniform_wind(speed_ms: f64, from_deg: f64, hours: usize) -> GridWeather {
    let (cols, rows) = (41u32, 41u32);
    let a = from_deg.to_radians();
    let (u, v) = (-speed_ms * a.sin(), -speed_ms * a.cos());
    let steps = hours + 1;
    let mut values = Vec::new();
    for _ in 0..steps {
        values.extend(std::iter::repeat_n(u as f32, (cols * rows) as usize));
        values.extend(std::iter::repeat_n(v as f32, (cols * rows) as usize));
    }
    let times = (0..steps as i64).map(|h| T0 + h * HOUR_MS).collect();
    let grid = Grid::new(
        Quantity::Wind,
        [47.0, -9.0, 53.0, 0.0],
        cols,
        rows,
        times,
        values,
    )
    .expect("grid");
    GridWeather::new(grid).expect("weather")
}

fn run(req: &Request, w: &GridWeather) -> Outcome {
    route(req, w, &NoHazards, &mut NoControl).expect("a run")
}

fn hours(ms: i64) -> f64 {
    ms as f64 / HOUR_MS as f64
}

/// Nm from a place to the east-west line at `lat_deg` (flat).
fn off_line_nm(p: LatLon, lat_deg: f64) -> f64 {
    (p.lat_deg - lat_deg).abs() * 60.0
}

#[test]
fn end_line_reached_at_first_right_way_crossing() {
    // Wind from the west, a line 60 nm due north, crossed northwards. The
    // classic cannot solve the last leg to a point for this wind (it falls
    // back to the end of the step, `ArrivalEstimated`); a line is crossed
    // by a leg of the front, in time along the leg.
    let start = ll(50.0, -5.0);
    let north = gc_destination(start, 0.0, 60.0);
    let mut cfg = Config::new(boat("flat-6kn.pol"));
    cfg.set_route(start, north);
    let w = uniform_wind(6.0, 270.0, 40);
    let end = End::Line {
        a: ll(north.lat_deg, -5.5),
        b: ll(north.lat_deg, -4.5),
        forward_deg: 0.0,
    };
    let out = run(&Request::new(start, north, T0, cfg).with_end(end), &w);
    assert_eq!(out.finish, Finish::Reached);
    assert!(
        !out.warnings.contains(&Warning::ArrivalEstimated),
        "{:?}",
        out.warnings
    );
    let got_h = hours(out.arrival_ms.expect("arrival") - T0);
    let expect_h = gc_inverse(start, north).1 / 6.0;
    assert!(
        (got_h - expect_h).abs() / expect_h < 0.01,
        "arrival {got_h} h, expected about {expect_h} h"
    );
    // the route ends on the line, at the arrival
    let last = out.route.last().expect("route");
    assert!(off_line_nm(last.at, north.lat_deg) < 0.01, "{:?}", last.at);
    assert_eq!(Some(last.time_ms), out.arrival_ms);
    // and no other point of it is on or past the line
    for p in &out.route[..out.route.len() - 1] {
        assert!(p.at.lat_deg < north.lat_deg - 1e-6, "{:?}", p.at);
    }
}

#[test]
fn wrong_way_crossing_is_not_arrival() {
    // The same line, to be crossed southwards, from the south: the legs
    // that reach it from the south go the wrong way.
    let start = ll(50.0, -5.0);
    let north = gc_destination(start, 0.0, 60.0);
    let mut cfg = Config::new(boat("flat-6kn.pol"));
    cfg.set_route(start, north);
    let w = uniform_wind(6.0, 90.0, 16);
    let line = |forward_deg| End::Line {
        a: ll(north.lat_deg, -5.5),
        b: ll(north.lat_deg, -4.5),
        forward_deg,
    };
    let right = run(
        &Request::new(start, north, T0, cfg.clone()).with_end(line(0.0)),
        &w,
    );
    assert_eq!(right.finish, Finish::Reached);
    // stopped at the isochrone where the right-way run arrives, the
    // wrong-way run has only legs that go through the line northwards: it
    // has not arrived
    let n = right.work.isochrones;
    let mut req = Request::new(start, north, T0, cfg).with_end(line(180.0));
    req.max_steps = n;
    let capped = run(&req, &w);
    assert_eq!(
        capped.finish,
        Finish::StepLimit { max_steps: n },
        "arrived the wrong way: {:?}",
        capped.arrival_ms.map(|t| hours(t - T0))
    );
    assert_eq!(capped.arrival_ms, None);
    // given more steps, the only way in is past the line and back: later
    req.max_steps = 1000;
    let later = run(&req, &w);
    assert!(
        later
            .arrival_ms
            .is_none_or(|t| t > right.arrival_ms.unwrap()),
        "arrived before the right way"
    );
    if later.arrival_ms.is_some() {
        let went_past = later
            .route
            .iter()
            .any(|p| p.at.lat_deg > north.lat_deg + 1e-5);
        assert!(went_past, "the route never crossed the line northwards");
    }
}

#[test]
fn line_arrival_earlier_than_point_arrival_when_best_crossing_is_off_centre() {
    // A cruiser, wind from the south-south-east: the quickest way to a long
    // line 60 nm north crosses it to the east of the middle, and a run to
    // the middle (the point) is later.
    let start = ll(50.0, -5.0);
    let mid = gc_destination(start, 0.0, 60.0);
    let mut cfg = Config::new_route_defaults(boat("cruiser-35ft.pol"));
    cfg.set_route(start, mid);
    let w = uniform_wind(7.2, 150.0, 40);
    let point = run(&Request::new(start, mid, T0, cfg.clone()), &w);
    let line = run(
        &Request::new(start, mid, T0, cfg).with_end(End::Line {
            a: ll(mid.lat_deg, -7.0),
            b: ll(mid.lat_deg, -3.0),
            forward_deg: 0.0,
        }),
        &w,
    );
    assert_eq!(point.finish, Finish::Reached);
    assert_eq!(line.finish, Finish::Reached);
    let (tp, tl) = (point.arrival_ms.unwrap(), line.arrival_ms.unwrap());
    assert!(
        tl < tp - (tp - T0) / 100,
        "line {:.3} h, point {:.3} h",
        hours(tl - T0),
        hours(tp - T0)
    );
    let last = line.route.last().unwrap();
    assert!(last.at.lon_deg > -4.95, "ends at {:?}", last.at);
    assert!(off_line_nm(last.at, mid.lat_deg) < 0.01);
}

#[test]
fn exact_arrival_solves_to_the_line_along_the_leg() {
    // Dhruva's defaults (exact arrival): the last leg is solved to the
    // crossing, so the arrival is the straight sail to the line.
    let start = ll(50.0, -5.0);
    let north = gc_destination(start, 0.0, 60.0);
    let cfg = Config::new_route_defaults(boat("flat-6kn.pol"));
    let w = uniform_wind(6.0, 270.0, 40);
    let end = End::Line {
        a: ll(north.lat_deg, -5.5),
        b: ll(north.lat_deg, -4.5),
        forward_deg: 0.0,
    };
    let out = run(&Request::new(start, north, T0, cfg).with_end(end), &w);
    assert_eq!(out.finish, Finish::Reached);
    let got_h = hours(out.arrival_ms.expect("arrival") - T0);
    let expect_h = gc_inverse(start, north).1 / 6.0;
    assert!(
        (got_h - expect_h).abs() / expect_h < 0.002,
        "arrival {got_h} h, expected {expect_h} h"
    );
    assert!(off_line_nm(out.route.last().unwrap().at, north.lat_deg) < 0.01);
}

#[test]
fn a_line_not_reached_says_how_far_it_is() {
    // The forecast ends after 5 h: the run is 30 nm short of the line, and
    // the route is to the point of the front nearest to it.
    let start = ll(50.0, -5.0);
    let north = gc_destination(start, 0.0, 60.0);
    let mut cfg = Config::new(boat("flat-6kn.pol"));
    cfg.set_route(start, north);
    let w = uniform_wind(6.0, 90.0, 5);
    let end = End::Line {
        a: ll(north.lat_deg, -5.5),
        b: ll(north.lat_deg, -4.5),
        forward_deg: 0.0,
    };
    let out = run(&Request::new(start, north, T0, cfg).with_end(end), &w);
    let Finish::ForecastEnded { short_by_nm, .. } = out.finish else {
        panic!("{:?}", out.finish);
    };
    assert!((short_by_nm - 30.0).abs() < 2.0, "{short_by_nm}");
    assert_eq!(out.arrival_ms, None);
    let last = out.route.last().unwrap();
    assert!(
        off_line_nm(last.at, north.lat_deg) < 32.0 && off_line_nm(last.at, north.lat_deg) > 28.0
    );
}

#[test]
fn a_line_with_no_length_is_refused() {
    let start = ll(50.0, -5.0);
    let mut cfg = Config::new(boat("flat-6kn.pol"));
    cfg.set_route(start, ll(51.0, -5.0));
    let w = uniform_wind(6.0, 90.0, 5);
    let p = ll(51.0, -5.0);
    let end = End::Line {
        a: p,
        b: p,
        forward_deg: 0.0,
    };
    let r = route(
        &Request::new(start, p, T0, cfg).with_end(end),
        &w,
        &NoHazards,
        &mut NoControl,
    );
    assert!(matches!(r, Err(isochrone::result::Error::Unsupported(_))));
}
