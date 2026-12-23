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

/// Wind from the west, 4 m/s rising by 0.2 m/s each hour.
fn ramp_wind(hours: usize) -> GridWeather {
    let (cols, rows) = (41u32, 41u32);
    let steps = hours + 1;
    let mut values = Vec::new();
    for h in 0..steps {
        let u = (4.0 + 0.2 * h as f64) as f32;
        values.extend(std::iter::repeat_n(u, (cols * rows) as usize));
        values.extend(std::iter::repeat_n(0.0f32, (cols * rows) as usize));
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

/// Hazards that let a leg from the start go only inside a narrow sector,
/// and everything else go: the start has one or two children.
struct StartSector {
    start: LatLon,
    from_deg: f64,
    to_deg: f64,
}

impl isochrone::hazards::Hazards for StartSector {
    fn check_segments(
        &self,
        segments: &[isochrone::hazards::Segment],
        _o: &isochrone::hazards::CheckOptions,
    ) -> Vec<isochrone::hazards::SegmentCheck> {
        use isochrone::hazards::{SegmentCheck, SegmentClass};
        segments
            .iter()
            .map(|s| {
                let from_start = gc_inverse(s.from, self.start).1 < 0.01;
                let b = gc_inverse(s.from, s.to).0;
                if from_start && !(self.from_deg..=self.to_deg).contains(&b) {
                    SegmentCheck {
                        class: SegmentClass::Land,
                        first_failure: Some(s.from),
                    }
                } else {
                    SegmentCheck::CLEAR
                }
            })
            .collect()
    }
}

#[test]
fn a_kept_start_times_every_route_point_by_its_own_isochrone() {
    for (lo, hi) in [(44.0, 47.0), (44.9, 45.1), (40.0, 60.0)] {
        kept_start_case(lo, hi);
    }
}

fn kept_start_case(lo: f64, hi: f64) {
    // Only 1-2 headings leave the start (kept with `keep_start_with_any_child`).
    // Every route point must be timed by the isochrone it was made in, and
    // the weather of each leg must be that of its own start time.
    let start = ll(50.0, -5.0);
    let end = gc_destination(start, 45.0, 40.0);
    let mut cfg = Config::new(boat("flat-6kn.pol"));
    cfg.keep_start_with_any_child = true;
    cfg.set_route(start, end);
    let w = ramp_wind(40);
    let hz = StartSector {
        start,
        from_deg: lo,
        to_deg: hi,
    };
    let mut req = Request::new(start, end, T0, cfg);
    req.config.hazard.min_depth_m = 0.0;
    let out = route(&req, &w, &hz, &mut NoControl).expect("a run");
    assert_eq!(out.finish, Finish::Reached, "{:?}", out.finish);
    assert!(out.route.len() > 3);
    for (j, p) in out.route.iter().enumerate() {
        if j + 1 == out.route.len() {
            assert_eq!(Some(p.time_ms), out.arrival_ms);
            continue;
        }
        assert_eq!(p.depth as usize, j, "route point {j} has depth {}", p.depth);
        // the weather of the leg is the weather of its isochrone's time
        let want_kn = (4.0 + 0.2 * hours(out.isochrones[j].time_ms - T0)) * 1.943_844;
        let got_kn = p.leg.as_ref().expect("a leg").tws_kn;
        assert!(
            (got_kn - want_kn).abs() < 0.05,
            "leg {j}: wind {got_kn} kn, at its isochrone's time {want_kn} kn"
        );
        assert_eq!(
            p.time_ms,
            out.isochrones[j].time_ms,
            "route point {j} (depth {}) is timed {} h, its isochrone {} h",
            p.depth,
            hours(p.time_ms - T0),
            hours(out.isochrones[j].time_ms - T0)
        );
    }
}

/// Hazards that refuse every leg not from the start that ends short of a
/// latitude: only the headings that reach it survive, so a point has very
/// few children, and those that cross the line are among them.
struct OnlyReaching {
    start: LatLon,
    lat_deg: f64,
    zone_deg: f64,
}

fn heading(deg: f64) -> f64 {
    ((deg + 180.0).rem_euclid(360.0)) - 180.0
}

impl isochrone::hazards::Hazards for OnlyReaching {
    fn check_segments(
        &self,
        segments: &[isochrone::hazards::Segment],
        _o: &isochrone::hazards::CheckOptions,
    ) -> Vec<isochrone::hazards::SegmentCheck> {
        use isochrone::hazards::{SegmentCheck, SegmentClass};
        segments
            .iter()
            .map(|s| {
                let from_start = gc_inverse(s.from, self.start).1 < 0.01;
                if !from_start
                    && s.from.lat_deg > self.lat_deg - self.zone_deg
                    && !(-3.0..=3.0).contains(&heading(gc_inverse(s.from, s.to).0))
                {
                    SegmentCheck {
                        class: SegmentClass::Land,
                        first_failure: Some(s.from),
                    }
                } else {
                    SegmentCheck::CLEAR
                }
            })
            .collect()
    }
}

#[test]
fn a_crossing_is_not_lost_when_its_point_has_fewer_than_three_children() {
    let start = ll(50.0, -5.0);
    let line_lat = 51.0;
    const ZONE: f64 = 0.03;
    let mut cfg = Config::new(boat("flat-6kn.pol"));
    cfg.set_route(start, ll(line_lat, -5.0));
    let w = uniform_wind(6.0, 270.0, 40);
    let end = End::Line {
        a: ll(line_lat, -5.5),
        b: ll(line_lat, -4.5),
        forward_deg: 0.0,
    };
    let hz = OnlyReaching {
        start,
        lat_deg: line_lat,
        zone_deg: ZONE,
    };
    let mut req = Request::new(start, ll(line_lat, -5.0), T0, cfg).with_end(end);
    req.config.hazard.min_depth_m = 0.0;
    let out = route(&req, &w, &hz, &mut NoControl).expect("a run");
    assert_eq!(out.finish, Finish::Reached, "{:?}", out.finish);
    assert!(out.counts.fewer_than_three > 0, "the case is not made");
    let t = hours(out.arrival_ms.expect("arrival") - T0);
    // 60 nm at 6 kn
    assert!(t < 10.2, "arrived after {t} h");
    assert!(off_line_nm(out.route.last().unwrap().at, line_lat) < 0.01);
}
