// SPDX-License-Identifier: GPL-3.0-or-later
//! Nothing but a proved route gets out.

mod common;

use common::charts::{Answer, Box4, TestCharts, ll};
use common::sky::{Ctl, HOUR_MS, Sky, T0, boat};
use isochrone::geo::{LatLon, gc_destination, gc_distance_nm};
use isochrone::hazards::{
    Cell, CheckOptions, Hazards, MaskRequest, Segment, SegmentCheck, SegmentClass,
};
use isochrone::mask::Mask;
use isochrone::motion::{Limits, Motion};
use isochrone::result::{Error, Finish, Outcome, Warning};
use isochrone::run::Request;
use passage::{
    BlockCache, Chart, Hint, HintGrid, KeptBlocks, Land, Res, Tally, Unproved, prove, route,
    route_counted,
};

// open sea, far from all land
const A: LatLon = LatLon {
    lat_deg: 15.0,
    lon_deg: 65.0,
};
const B: LatLon = LatLon {
    lat_deg: 15.0,
    lon_deg: 65.75,
};

fn request(a: LatLon, b: LatLon) -> Request {
    Request::new(a, b, T0, boat())
}

/// Wind on the beam of the usual trip.
fn reach() -> Sky {
    Sky::steady(0.0, 14.0)
}

fn go(a: LatLon, b: LatLon, charts: &dyn Hazards) -> (Outcome, Tally) {
    let kept = BlockCache::new();
    let under = KeptBlocks {
        inner: charts,
        kept: &kept,
    };
    let (out, tally) = route_counted(&request(a, b), &reach(), &under, &kept, &mut Ctl::default());
    (out.expect("an outcome"), tally)
}

fn path(out: &Outcome) -> Vec<LatLon> {
    out.route.iter().map(|p| p.at).collect()
}

fn reached_clear(out: &Outcome, b: LatLon, charts: &TestCharts) {
    assert_eq!(out.finish, Finish::Reached);
    assert_eq!(out.route.last().map(|p| p.at), Some(b));
    assert_eq!(charts.touches(&path(out)), None);
    let check = out.route_check.as_ref().expect("checked");
    assert!(check.complete && check.first_failure.is_none());
}

/// The very legs of the route are among those the charts were asked about.
fn asked_about(out: &Outcome, charts: &TestCharts) {
    let legs: Vec<Segment> = path(out)
        .windows(2)
        .map(|w| Segment {
            from: w[0],
            to: w[1],
        })
        .collect();
    assert!(charts.checks.borrow().contains(&legs));
}

#[test]
fn legs_are_an_hour_at_most_and_the_shown_ones_are_checked() {
    let charts = TestCharts::open();
    let (out, _) = go(A, B, &charts);
    reached_clear(&out, B, &charts);
    asked_about(&out, &charts);
    assert!(out.route.len() > 6);
    for w in out.route.windows(2) {
        let took = w[1].time_ms - w[0].time_ms;
        assert!(took > 0 && took <= HOUR_MS, "{took}");
        assert!(w[0].leg.is_some());
    }
    assert_eq!(out.arrival_ms, out.route.last().map(|p| p.time_ms));
}

#[test]
fn a_line_through_a_rock_is_not_proved() {
    let mut charts = TestCharts::open();
    charts.rocks.push((ll(15.0, 65.4), 0.2));
    let cfg = boat();
    let sky = reach();
    let motion = Motion::new(&cfg, &sky, Limits::Walls);
    let mut chart = Chart::new(
        &charts,
        CheckOptions {
            min_depth_m: 2.0,
            clearance_m: 50.0,
        },
        false,
    );
    match prove(&[A, B], T0, &motion, &mut chart) {
        Err(Unproved::Chart { class, at, .. }) => {
            assert_eq!(class, SegmentClass::Land);
            assert!(gc_distance_nm(at, ll(15.0, 65.4)) < 0.3);
        }
        other => panic!("{other:?}"),
    }
    // and dead upwind is not sailable
    let north = ll(15.5, 65.0);
    assert!(matches!(
        prove(&[A, north], T0, &motion, &mut chart),
        Err(Unproved::NotSailable { .. })
    ));
}

/// The masks call everything open; only the exact check knows better.
struct Lying<'a>(&'a TestCharts);

impl Hazards for Lying<'_> {
    fn check_segments(&self, s: &[Segment], o: &CheckOptions) -> Vec<SegmentCheck> {
        self.0.check_segments(s, o)
    }
    fn mask(&self, q: &MaskRequest) -> Option<Mask> {
        let columns = ((q.east_deg - q.west_deg) / q.cell_deg).round() as u32;
        let rows = ((q.north_deg - q.south_deg) / q.cell_deg).round() as u32;
        let mut m = Mask::new(q.south_deg, q.west_deg, q.cell_deg, columns, rows).ok()?;
        for r in 0..rows {
            for c in 0..columns {
                m.set(c, r, Cell::Open);
            }
        }
        Some(m)
    }
}

#[test]
fn nothing_unproved_gets_out() {
    for radius in [0.05, 0.3, 2.0] {
        let mut charts = TestCharts::open();
        charts.rocks.push((ll(15.0, 65.4), radius));
        let (out, tally) = go(A, B, &Lying(&charts));
        assert!(tally.chart_failures > 0, "{tally:?}");
        if out.finish == Finish::Reached {
            reached_clear(&out, B, &charts);
        } else {
            assert!(out.route.is_empty() && out.arrival_ms.is_none());
        }
        // a small one is gone round
        assert!(radius > 0.1 || out.finish == Finish::Reached, "{tally:?}");
    }
}

#[test]
fn rock_far_from_land_is_found_by_the_proof() {
    let mut charts = TestCharts::open();
    charts.rocks.push((ll(15.0, 65.4), 0.2));
    let (out, tally) = go(A, B, &charts);
    assert!(tally.chart_failures > 0, "{tally:?}");
    reached_clear(&out, B, &charts);
}

/// A rock that no mask shows until the charts have once been asked to check.
struct Changing<'a> {
    before: &'a TestCharts,
    after: &'a TestCharts,
}

impl Hazards for Changing<'_> {
    fn check_segments(&self, s: &[Segment], o: &CheckOptions) -> Vec<SegmentCheck> {
        self.after.check_segments(s, o)
    }
    fn mask(&self, q: &MaskRequest) -> Option<Mask> {
        if self.after.checks.borrow().is_empty() {
            self.before.mask(q)
        } else {
            self.after.mask(q)
        }
    }
}

#[test]
fn charts_change_halfway() {
    let before = TestCharts::open();
    let mut after = TestCharts::open();
    after.rocks.push((ll(15.0, 65.4), 0.3));
    let (out, tally) = go(
        A,
        B,
        &Changing {
            before: &before,
            after: &after,
        },
    );
    assert!(tally.chart_failures > 0, "{tally:?}");
    reached_clear(&out, B, &after);
}

#[test]
fn charts_never_answer_or_answer_short() {
    let near_land = (ll(19.0, 72.2), ll(18.6, 72.4));
    for answer in [Answer::Never, Answer::Short] {
        for (a, b) in [(A, B), near_land] {
            let charts = TestCharts::open();
            charts.answer.set(answer);
            let (out, _) = go(a, b, &charts);
            assert_ne!(out.finish, Finish::Reached);
            assert!(out.route.is_empty() && out.arrival_ms.is_none());
            assert!(
                out.warnings
                    .contains(&Warning::HazardAnswerWrongLength { step: 0 }),
                "{:?}",
                out.warnings
            );
        }
    }
}

#[test]
fn closed_strait_goes_round() {
    // a wall the land map knows nothing of
    let mut charts = TestCharts::open();
    charts.walls.push(Box4(14.6, 65.35, 15.4, 65.4));
    let (out, tally) = go(A, B, &charts);
    println!(
        "{tally:?} {} masks {}",
        charts.calls(),
        charts.checks.borrow().len()
    );
    reached_clear(&out, B, &charts);
    assert!(out.route.iter().any(|p| (p.at.lat_deg - 15.0).abs() > 0.4));
    assert!(tally.sketches >= 1, "{tally:?}");
}

#[test]
fn harbour_the_hint_calls_land() {
    // 4 nm and more from any water on the map
    let deep = |p: LatLon| {
        [
            (0.0, 0.0),
            (0.07, 0.0),
            (-0.07, 0.0),
            (0.0, 0.07),
            (0.0, -0.07),
        ]
        .iter()
        .all(|&(y, x)| {
            let row = ((p.lat_deg + y + 90.0) * 50.0).floor() as u32;
            let col = ((p.lon_deg + x + 180.0) * 50.0).floor() as u32;
            Land::world().is_land(Res::Fine, row, col)
        })
    };
    let a = (0..100)
        .map(|k| ll(19.2, 72.8 + 0.01 * f64::from(k)))
        .find(|&p| deep(p))
        .expect("inland");
    let b = ll(19.2, 72.2);
    let grid = HintGrid::over(a, b, 1.0);
    assert_eq!(grid.hint(grid.cell(a).expect("on the grid")), Hint::Land);
    // the charts know it for water
    let charts = TestCharts::open();
    for (from, to) in [(a, b), (b, a)] {
        let kept = BlockCache::new();
        let under = KeptBlocks {
            inner: &charts,
            kept: &kept,
        };
        // wind on the beam of an east-west trip
        let (out, _) = route_counted(
            &request(from, to),
            &reach(),
            &under,
            &kept,
            &mut Ctl::default(),
        );
        reached_clear(&out.expect("an outcome"), to, &charts);
    }
}

#[test]
fn same_place_and_across_180() {
    let charts = TestCharts::open();
    let (out, _) = go(A, A, &charts);
    assert_eq!(out.finish, Finish::Reached);
    assert_eq!(out.arrival_ms, Some(T0));
    let (a, b) = (ll(-15.0, 179.7), ll(-15.0, -179.7));
    let (out, _) = go(a, b, &charts);
    reached_clear(&out, b, &charts);
    assert!(out.route.iter().all(|p| p.at.lon_deg.abs() <= 180.0));
    assert!(out.route.iter().all(|p| p.at.lon_deg.abs() > 179.0));
}

#[test]
fn no_wind_short_forecast_cancel_and_memory() {
    let charts = TestCharts::open();
    let calm = route(
        &request(A, B),
        &Sky::steady(0.0, 0.0),
        &charts,
        &mut Ctl::default(),
    )
    .expect("an outcome");
    assert!(matches!(calm.finish, Finish::Blocked { .. }) && calm.route.is_empty());

    let short = Sky {
        hours: 2.0,
        ..reach()
    };
    let out = route(&request(A, B), &short, &charts, &mut Ctl::default()).expect("an outcome");
    let Finish::ForecastEnded { short_by_nm, at_ms } = out.finish else {
        panic!("{:?}", out.finish)
    };
    assert!(!out.route.is_empty() && short_by_nm > 10.0);
    assert!(at_ms > T0 && at_ms <= T0 + 3 * HOUR_MS);

    let mut stop = Ctl {
        stop_after: Some(1),
        ..Ctl::default()
    };
    assert!(matches!(
        route(&request(A, B), &reach(), &charts, &mut stop),
        Err(Error::Cancelled(_))
    ));

    let mut small = request(A, B);
    small.budget_bytes = 100_000;
    assert!(matches!(
        route(&small, &reach(), &charts, &mut Ctl::default()),
        Err(Error::TooBig { .. })
    ));
}

#[test]
fn blocks_are_shared_and_the_same_again() {
    let mut charts = TestCharts::open();
    charts.coast = true;
    let (a, b) = (ll(19.0, 72.6), ll(18.5, 72.6));
    let kept = BlockCache::new();
    let under = KeptBlocks {
        inner: &charts,
        kept: &kept,
    };
    let sky = Sky::steady(270.0, 12.0);
    let once = || {
        let (out, _) = route_counted(&request(a, b), &sky, &under, &kept, &mut Ctl::default());
        out.expect("an outcome")
    };
    let first = once();
    let masks = charts.masks.borrow().len();
    let second = once();
    assert_eq!(charts.masks.borrow().len(), masks);
    assert_eq!(first.route, second.route);
    reached_clear(&first, b, &charts);
}

#[test]
fn two_rocks_far_at_sea_need_one_extra_round() {
    let mut charts = TestCharts::open();
    charts.rocks.push((ll(15.0, 65.2), 0.2));
    charts.rocks.push((ll(15.0, 65.55), 0.2));
    let (out, tally) = go(A, B, &charts);
    println!("{tally:?}");
    reached_clear(&out, B, &charts);
    assert_eq!((tally.chart_failures, tally.fine), (1, 2), "{tally:?}");
}

/// A way dead downwind in small zigzags is no way round the downwind limit.
#[test]
fn turns_closer_together_than_a_boat_can_make_them_are_not_proved() {
    let charts = TestCharts::open();
    let cfg = boat();
    let sky = Sky::steady(270.0, 14.0);
    let motion = Motion::new(&cfg, &sky, Limits::Walls);
    let free = CheckOptions {
        min_depth_m: 0.0,
        clearance_m: 0.0,
    };
    let zigzag = |boards: &[f64]| {
        let mut points = vec![A];
        for (i, &nm) in boards.iter().enumerate() {
            let course = if i % 2 == 0 { 65.0 } else { 115.0 };
            points.push(gc_destination(points[i], course, nm));
        }
        let mut chart = Chart::new(&charts, free, false);
        prove(&points, T0, &motion, &mut chart)
    };
    assert!(zigzag(&[0.3, 0.3, 0.3, 0.3]).is_ok());
    // one alone is left here and there, and costs no one the route
    assert!(zigzag(&[0.3, 0.3, 0.02, 0.3]).is_ok());
    // 35 m and 13 m, as once came out of a harbour
    let harbour = [0.3, 0.019, 0.007, 0.019];
    let odd = [0.3, 0.02, 0.3, 0.02, 0.3];
    for short in [&harbour[..], &odd[..]] {
        let proved = zigzag(short);
        assert!(
            matches!(proved, Err(Unproved::NotSailable { .. })),
            "{proved:?}"
        );
    }
}
