// SPDX-License-Identifier: GPL-3.0-or-later
//! Lines of equal time, progress, cancel and memory.

mod common;

use common::charts::{Box4, TestCharts, ll, near_nm};
use common::sky::{HOUR_MS, Sky, T0, boat};
use isochrone::geo::{LatLon, gc_destination, gc_distance_nm};
use isochrone::hazards::{CheckOptions, Hazards, MaskRequest, Segment, SegmentCheck};
use isochrone::mask::Mask;
use isochrone::result::{Control, Error, Isochrone, Outcome, Progress};
use isochrone::run::Request;
use passage::{Arrivals, fronts, route};
use std::cell::Cell;
use std::rc::Rc;

/// A [`Control`] that keeps all it is told.
#[derive(Default)]
struct Log {
    lines: Vec<Isochrone>,
    ways: Vec<Vec<LatLon>>,
    said: Vec<Progress>,
    /// Points taken when last asked whether to stop.
    asked_at: u64,
    /// Say stop once this is set.
    stop: Rc<Cell<bool>>,
    stop_at_points: Option<u64>,
    after_stop: u32,
}

impl Control for Log {
    fn cancelled(&mut self) -> bool {
        if self.stop.get() {
            self.after_stop += 1;
        }
        self.stop.get()
    }
    fn progress(&mut self, p: &Progress) {
        self.said.push(*p);
        self.asked_at = p.candidates;
        if self.stop_at_points.is_some_and(|n| p.candidates >= n) {
            self.stop.set(true);
        }
    }
    fn isochrone(&mut self, iso: &Isochrone) {
        self.lines.push(iso.clone());
    }
    fn best_so_far(&mut self, track: &[LatLon]) {
        self.ways.push(track.to_vec());
    }
}

fn run(
    a: LatLon,
    b: LatLon,
    charts: &dyn Hazards,
    sky: &Sky,
    log: &mut Log,
) -> Result<Outcome, Error> {
    let req = Request::new(a, b, T0, boat());
    route(&req, sky, charts, log)
}

fn open_trip(log: &mut Log) -> (LatLon, Outcome) {
    let a = ll(15.0, 63.0);
    let b = gc_destination(a, 70.0, 200.0);
    let out = run(a, b, &TestCharts::open(), &Sky::steady(340.0, 14.0), log).expect("a run");
    (a, out)
}

/// A line out of the ring that walks it there and back.
fn there(points: &[LatLon]) -> &[LatLon] {
    &points[..points.len().div_ceil(2)]
}

fn cross(a: (LatLon, LatLon), b: (LatLon, LatLon)) -> bool {
    let side = |p: LatLon, q: LatLon, r: LatLon| {
        (q.lon_deg - p.lon_deg) * (r.lat_deg - p.lat_deg)
            - (q.lat_deg - p.lat_deg) * (r.lon_deg - p.lon_deg)
    };
    side(a.0, a.1, b.0) * side(a.0, a.1, b.1) < 0.0
        && side(b.0, b.1, a.0) * side(b.0, b.1, a.1) < 0.0
}

#[test]
fn lines_are_in_order_and_do_not_cross() {
    let mut log = Log::default();
    let (_, out) = open_trip(&mut log);
    assert!((12..=40).contains(&log.lines.len()), "{}", log.lines.len());
    assert_eq!(out.isochrones, log.lines);
    for w in log.lines.windows(2) {
        assert!(w[0].time_ms < w[1].time_ms);
    }
    let mut legs = Vec::new();
    for (i, iso) in log.lines.iter().enumerate() {
        assert_eq!(iso.time_ms % HOUR_MS, 0, "whole hours");
        assert!(iso.time_ms > T0 && !iso.rings.is_empty());
        // 13 of these, each ring closed again, are within what the plugin keeps
        let points: usize = iso.rings.iter().map(|r| r.points.len() + 1).sum();
        assert!(points <= 450, "{points}");
        for ring in &iso.rings {
            assert!((3..=199).contains(&ring.points.len()) && !ring.inverted);
            assert_eq!(ring.points.len(), ring.nodes.len());
            assert_eq!(ring.points.first(), ring.points.last(), "closed");
            legs.extend(there(&ring.points).windows(2).map(|s| (i, (s[0], s[1]))));
        }
    }
    for (k, (i, a)) in legs.iter().enumerate() {
        for (j, b) in &legs[k + 1..] {
            assert!(i == j || !cross(*a, *b), "lines {i} and {j} cross at {a:?}");
        }
    }
    let way = log.ways.last().expect("a way so far");
    assert!(way.len() >= 2);
}

#[test]
fn no_line_along_the_strip_edge() {
    // times growing eastward, known only in a box: every line runs north and
    // south, and none along an edge of the box
    let mut arrivals = Arrivals::new(ll(10.0, 60.0), T0, 1.0);
    for r in 0..=120 {
        for c in 0..=240 {
            let (y, x) = (f64::from(r) * 0.5, f64::from(c) * 0.5);
            let at = ll(10.0 + y / 60.0, 60.0 + x / 60.0 / 10f64.to_radians().cos());
            arrivals.note(at, T0 + (x / 10.0 * HOUR_MS as f64) as i64);
        }
    }
    let lines = fronts(&arrivals, 3600);
    assert!((10..=12).contains(&lines.len()), "{}", lines.len());
    for iso in &lines {
        assert_eq!(iso.rings.len(), 1);
        let points = there(&iso.rings[0].points);
        let east = points.iter().map(|p| p.lon_deg);
        let (w, e) = east.fold((180.0, -180.0), |(l, h): (f64, f64), v| {
            (l.min(v), h.max(v))
        });
        assert!(
            (e - w) * 60.0 < 2.0,
            "not north and south: {}",
            (e - w) * 60.0
        );
    }
}

#[test]
fn a_line_across_180_is_split() {
    let mut arrivals = Arrivals::new(ll(0.0, 179.9), T0, 1.0);
    for r in -20..=20 {
        for c in -20..=20 {
            let (y, x) = (f64::from(r), f64::from(c));
            let lon = (179.9 + x / 60.0 + 180.0f64).rem_euclid(360.0) - 180.0;
            arrivals.note(
                ll(y / 60.0, lon),
                T0 + (x.hypot(y) / 10.0 * HOUR_MS as f64) as i64,
            );
        }
    }
    let lines = fronts(&arrivals, 3600);
    assert!(!lines.is_empty());
    for ring in lines.iter().flat_map(|i| &i.rings) {
        for w in ring.points.windows(2) {
            assert!(w[0].lon_deg.abs() <= 180.0);
            assert!((w[0].lon_deg - w[1].lon_deg).abs() < 180.0, "{w:?}");
        }
    }
}

#[test]
fn open_water_line_is_an_arc() {
    // a steady wind across a short trip: on the first hours' lines, points
    // near the course are as far from the start as the boat sails in that time
    let mut log = Log::default();
    let a = ll(15.0, 63.0);
    let b = gc_destination(a, 90.0, 120.0);
    let out = run(a, b, &TestCharts::open(), &Sky::steady(0.0, 14.0), &mut log).expect("a run");
    let hours = (out.arrival_ms.expect("reached") - T0) as f64 / HOUR_MS as f64;
    let kn = 120.0 / hours;
    let mut seen = 0;
    for iso in log.lines.iter().take(log.lines.len() * 3 / 4).skip(3) {
        let h = (iso.time_ms - T0) as f64 / HOUR_MS as f64;
        for p in iso.rings.iter().flat_map(|r| there(&r.points)) {
            // within 10 degrees of the course
            if ((p.lat_deg - a.lat_deg) / (p.lon_deg - a.lon_deg)).abs() < 0.17 {
                let d = gc_distance_nm(a, *p);
                assert!((d / (kn * h) - 1.0).abs() < 0.05, "{h} h: {d} nm, {kn} kn");
                seen += 1;
            }
        }
    }
    assert!(seen > 10, "{seen}");
}

fn walls() -> TestCharts {
    // two walls across the way, each closing water the land map thinks open
    let mut charts = TestCharts::open();
    charts.walls.push(Box4(14.0, 63.6, 15.6, 63.62));
    charts.walls.push(Box4(14.4, 64.4, 16.4, 64.42));
    charts
}

#[test]
fn progress_never_goes_back() {
    let mut log = Log::default();
    let a = ll(15.0, 63.0);
    let b = ll(15.0, 65.0);
    let charts = walls();
    let kept = passage::BlockCache::new();
    let under = passage::KeptBlocks {
        inner: &charts,
        kept: &kept,
    };
    let req = Request::new(a, b, T0, boat());
    let (out, tally) =
        passage::route_counted(&req, &Sky::steady(340.0, 14.0), &under, &kept, &mut log);
    assert!(out.expect("a run").arrival_ms.is_some());
    assert!(tally.sketches >= 2, "{tally:?}");
    assert!(log.said.len() > 3);
    for w in log.said.windows(2) {
        assert!(
            w[1].fraction >= w[0].fraction,
            "{} {}",
            w[0].fraction,
            w[1].fraction
        );
        assert!(w[1].nm_to_go <= w[0].nm_to_go);
    }
    assert_eq!(log.said.last().map(|p| p.fraction), Some(1.0));
    for w in log.lines.windows(2) {
        assert!(w[0].time_ms < w[1].time_ms);
    }
}

#[test]
fn cancel_is_quick() {
    let (a, b) = (ll(15.0, 63.0), ll(15.0, 65.0));
    let sky = Sky::steady(90.0, 14.0);
    let mut log = Log {
        stop_at_points: Some(1),
        ..Log::default()
    };
    let out = run(a, b, &walls(), &sky, &mut log);
    let Err(Error::Cancelled(partial)) = out else {
        panic!("{out:?}");
    };
    assert!(partial.work.candidates < log.asked_at + 4096);

    // stopped from inside a chart call: no more of them are made
    struct Stops<'a>(&'a TestCharts, Rc<Cell<bool>>);
    impl Hazards for Stops<'_> {
        fn active(&self) -> bool {
            true
        }
        fn check_segments(&self, s: &[Segment], o: &CheckOptions) -> Vec<SegmentCheck> {
            self.0.check_segments(s, o)
        }
        fn mask(&self, r: &MaskRequest) -> Option<Mask> {
            if self.0.calls() == 3 {
                self.1.set(true);
            }
            self.0.mask(r)
        }
    }
    let charts = walls();
    let mut log = Log::default();
    let stops = Stops(&charts, log.stop.clone());
    let out = run(a, b, &stops, &sky, &mut log);
    assert!(matches!(out, Err(Error::Cancelled(_))), "{out:?}");
    assert_eq!(charts.calls(), 4);
}

#[test]
fn too_big_is_said() {
    let (a, b) = (ll(15.0, 63.0), ll(15.0, 66.0));
    let mut req = Request::new(a, b, T0, boat());
    // room for the grid over the trip, not for the search
    req.budget_bytes = 1 << 20;
    let mut log = Log::default();
    let out = route(
        &req,
        &Sky::steady(90.0, 14.0),
        &TestCharts::open(),
        &mut log,
    );
    let Err(Error::TooBig {
        needed_bytes,
        limit_bytes,
        ..
    }) = out
    else {
        panic!("{out:?}");
    };
    assert!(needed_bytes > limit_bytes && limit_bytes <= req.budget_bytes);
}

#[test]
fn lines_do_not_cross_the_land() {
    let mut log = Log::default();
    let mut charts = TestCharts::open();
    charts.coast = true;
    let (a, b) = (ll(13.0, 74.0), ll(13.0, 80.6));
    let _ = run(a, b, &charts, &Sky::steady(270.0, 14.0), &mut log).expect("a run");
    assert!(!log.lines.is_empty());
    let land = passage::Land::world();
    let on_land = |p: LatLon| {
        let row = ((p.lat_deg + 90.0) * 10.0).floor() as u32;
        let col = ((p.lon_deg + 180.0) * 10.0).floor() as u32;
        land.is_land(passage::Res::Coarse, row, col)
    };
    let points: Vec<LatLon> = log
        .lines
        .iter()
        .flat_map(|i| &i.rings)
        .flat_map(|r| there(&r.points).to_vec())
        .collect();
    // far inland: nothing
    let inland = points
        .iter()
        .filter(|&&p| {
            on_land(p)
                && (0..8).all(|k| {
                    let q = gc_destination(p, 45.0 * f64::from(k), 12.0);
                    on_land(q) && near_nm(p, q) > 0.0
                })
        })
        .count();
    assert_eq!(inland, 0);
}
