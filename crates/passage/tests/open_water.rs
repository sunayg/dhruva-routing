// SPDX-License-Identifier: GPL-3.0-or-later
//! The search on open water, with made-up weather.

use isochrone::config::{BoatModel, Config};
use isochrone::end_line::End;
use isochrone::geo::{LatLon, gc_destination, gc_distance_nm};
use isochrone::motion::{Helm, LegEnd, Limits, Motion};
use isochrone::weather::{Coverage, Waves, Weather};
use passage::{Found, HintClear, HintGrid, Judge, Steps, Stop, Track, Verdict, Watch, search};
use polar::{Boat, Polar};
use std::time::Instant;

const T0: i64 = 1_798_761_600_000;
const HOUR_MS: i64 = 3_600_000;
const NO_HELM: Helm = Helm {
    twa_deg: None,
    polar: None,
};

fn ll(lat_deg: f64, lon_deg: f64) -> LatLon {
    LatLon { lat_deg, lon_deg }
}

/// Wind (from, knots) by place and hours after [`T0`], for `hours` hours.
struct Sky {
    wind: fn(LatLon, f64) -> (f64, f64),
    hours: f64,
}

impl Sky {
    fn new(wind: fn(LatLon, f64) -> (f64, f64)) -> Sky {
        Sky {
            wind,
            hours: 2000.0,
        }
    }
    fn h(&self, t_ms: i64) -> f64 {
        (t_ms - T0) as f64 / HOUR_MS as f64
    }
}

impl Weather for Sky {
    fn wind(&self, at: LatLon, t_ms: i64) -> Option<(f64, f64)> {
        let h = self.h(t_ms);
        (h <= self.hours).then(|| {
            let (from, kn) = (self.wind)(at, h);
            let ms = kn * 1.852 / 3.6;
            (-ms * from.to_radians().sin(), -ms * from.to_radians().cos())
        })
    }
    fn current(&self, _: LatLon, _: i64) -> Option<(f64, f64)> {
        None
    }
    fn waves(&self, _: LatLon, _: i64) -> Option<Waves> {
        None
    }
    fn covers(&self, t_ms: i64, _: bool) -> Coverage {
        if self.h(t_ms) <= self.hours {
            Coverage::Covered
        } else {
            Coverage::After
        }
    }
}

fn boat() -> Config {
    let bytes = include_bytes!("../../../testdata/polars/cruiser-35ft.pol");
    Config::new_route_defaults(BoatModel::Sail(Boat {
        polars: vec![Polar::open_bytes("cruiser-35ft.pol", bytes).expect("polar")],
    }))
}

struct Yes;
impl Judge for Yes {
    fn maybe(&mut self, _: LatLon, _: LatLon) -> bool {
        true
    }
    fn sure(&mut self, _: LatLon, _: LatLon) -> Verdict {
        Verdict::Open
    }
}

/// Shuts, only when sure, every leg over the parallel `lat` west of `gap`.
struct Wall {
    lat: f64,
    gap: f64,
}
impl Wall {
    fn crossed(&self, a: LatLon, b: LatLon) -> bool {
        if (a.lat_deg - self.lat) * (b.lat_deg - self.lat) > 0.0 {
            return false;
        }
        let f = (self.lat - a.lat_deg) / (b.lat_deg - a.lat_deg + 1e-12);
        a.lon_deg + f * (b.lon_deg - a.lon_deg) < self.gap
    }
}
impl Judge for Wall {
    fn maybe(&mut self, _: LatLon, _: LatLon) -> bool {
        true
    }
    fn sure(&mut self, a: LatLon, b: LatLon) -> Verdict {
        if self.crossed(a, b) {
            Verdict::Shut { at: b, land: true }
        } else {
            Verdict::Open
        }
    }
}

#[derive(Default)]
struct Count {
    taken: u64,
    stop_at: Option<u64>,
    limit: Option<u64>,
    peak: u64,
}
impl Watch for Count {
    fn taken(&mut self, _: LatLon, _: i64, _: f64) -> bool {
        self.taken += 1;
        self.stop_at.is_some_and(|n| self.taken >= n)
    }
    fn bytes(&mut self, held: u64) -> Option<u64> {
        if let Some(limit) = self.limit
            && held > limit
        {
            return Some(limit);
        }
        self.peak = self.peak.max(held);
        None
    }
}

fn grid(start: LatLon, end: LatLon) -> HintGrid {
    // the trips here are far from any coast
    let mut hint = HintGrid::over(start, end, 1.0);
    hint.measure(start, end);
    hint
}

fn run_with(
    cfg: &Config,
    sky: &Sky,
    hint: &HintGrid,
    (start, end): (LatLon, LatLon),
    steps: &Steps,
    judge: &mut dyn Judge,
    watch: &mut Count,
) -> Found {
    let motion = Motion::new(cfg, sky, Limits::Walls);
    search(
        &motion,
        hint,
        &End::Point(end),
        start,
        T0,
        NO_HELM,
        steps,
        true,
        judge,
        watch,
    )
}

fn run(sky: &Sky, start: LatLon, end: LatLon) -> (Found, Count) {
    let hint = grid(start, end);
    let steps = Steps::fine(gc_distance_nm(start, end), 0.0);
    let mut watch = Count::default();
    let found = run_with(
        &boat(),
        sky,
        &hint,
        (start, end),
        &steps,
        &mut Yes,
        &mut watch,
    );
    (found, watch)
}

fn track(found: Found) -> Track {
    match found {
        Found::Track(t) => t,
        other => panic!("no track: {other:?}"),
    }
}

fn hours(t: &Track) -> f64 {
    (t.arrival_ms - t.depart_ms) as f64 / HOUR_MS as f64
}

/// Sail the track again, leg by leg: (arrival hours, turns).
fn resail(cfg: &Config, sky: &Sky, t: &Track) -> (f64, u32) {
    let motion = Motion::new(cfg, sky, Limits::Walls);
    let (mut now, mut helm, mut turns) = (t.depart_ms, NO_HELM, 0);
    for leg in t.points.windows(2) {
        match motion.leg(leg[0], leg[1], now, 300.0, helm) {
            LegEnd::Done(s) => {
                now = s.arrival_ms;
                helm = s.end;
                turns += s.turns;
            }
            other => panic!("leg {leg:?} at {now}: {other:?}"),
        }
    }
    ((now - t.depart_ms) as f64 / HOUR_MS as f64, turns)
}

const A: LatLon = LatLon {
    lat_deg: 14.0,
    lon_deg: 66.0,
};

#[test]
fn reaching_is_a_straight_line() {
    let sky = Sky::new(|_, _| (0.0, 15.0));
    let end = gc_destination(A, 90.0, 60.0);
    let t = track(run(&sky, A, end).0);
    let motion = boat();
    let m = Motion::new(&motion, &sky, Limits::Walls);
    let sea = m.look(A, T0).expect("sea");
    let speed = m.hold(&sea, 90.0, NO_HELM).expect("made").sog_kn;
    let best = 60.0 / speed;
    assert!(hours(&t) <= best * 1.005, "{} h, best {best}", hours(&t));
    assert_eq!(*t.points.first().expect("start"), A);
    assert_eq!(*t.points.last().expect("end"), end);
}

#[test]
fn beat_has_few_tacks() {
    let sky = Sky::new(|_, _| (0.0, 15.0));
    let end = gc_destination(A, 0.0, 25.0);
    let cfg = boat();
    let t = track(run(&sky, A, end).0);
    let motion = Motion::new(&cfg, &sky, Limits::Walls);
    let sea = motion.look(A, T0).expect("sea");
    let made = motion.best_vmg(&sea, 0.0, true).expect("vmg");
    let vmg = made.sog_kn * made.cog_deg.to_radians().cos();
    let (h, turns) = resail(&cfg, &sky, &t);
    let bound = 25.0 / vmg + f64::from(turns) / 60.0;
    println!("beat: {turns} turns, {h:.4} h, bound {bound:.4} h");
    assert!(turns <= 24, "{turns} turns");
    assert!(h <= bound * 1.03, "{h} h over {bound}");
    assert!((h - hours(&t)).abs() < 0.02 * h, "{h} vs {}", hours(&t));
}

#[test]
fn goes_round_a_closed_cell_wall() {
    let sky = Sky::new(|_, _| (270.0, 15.0));
    let end = gc_destination(A, 0.0, 60.0);
    let mut hint = HintGrid::over(A, end, 1.0);
    // a wall across the way, open east of 66.4 E
    let wall = 14.5;
    let mut lon = 62.0;
    while lon < 66.4 {
        if let Some(c) = hint.cell(ll(wall, lon)) {
            hint.close(c);
        }
        lon += 0.01;
    }
    hint.measure(A, end);
    let steps = Steps::sketch(60.0, hint.cell_nm(), 0.0);
    let mut judge = HintClear {
        hint: &hint,
        start: A,
        end,
    };
    let mut watch = Count::default();
    let t = track(run_with(
        &boat(),
        &sky,
        &hint,
        (A, end),
        &steps,
        &mut judge,
        &mut watch,
    ));
    for leg in t.points.windows(2) {
        assert!(judge.maybe(leg[0], leg[1]), "{leg:?}");
    }
    assert!(t.points.iter().any(|p| p.lon_deg > 66.38), "{:?}", t.points);
}

#[test]
fn a_shut_arrival_does_not_block_a_slower_one() {
    let sky = Sky::new(|_, _| (270.0, 15.0));
    let end = gc_destination(A, 0.0, 30.0);
    let mut wall = Wall {
        lat: 14.25,
        gap: 66.15,
    };
    let hint = grid(A, end);
    let steps = Steps::fine(30.0, 0.0);
    let mut watch = Count::default();
    let t = track(run_with(
        &boat(),
        &sky,
        &hint,
        (A, end),
        &steps,
        &mut wall,
        &mut watch,
    ));
    for leg in t.points.windows(2) {
        assert!(!wall.crossed(leg[0], leg[1]), "{leg:?}");
    }
    assert!(hours(&t) < 9.0, "{}", hours(&t));
}

#[test]
fn meets_the_wind_shift() {
    // light air on the straight way, a fresh wind a little to the south
    let sky = Sky::new(|p, _| {
        if p.lat_deg > 13.9 {
            (0.0, 4.0)
        } else {
            (0.0, 18.0)
        }
    });
    let end = gc_destination(A, 90.0, 80.0);
    let cfg = boat();
    let t = track(run(&sky, A, end).0);
    assert!(
        t.points.iter().any(|p| p.lat_deg < 13.9),
        "stayed north: {:?}",
        t.points
    );
    let direct = Track {
        points: vec![A, end],
        ..t.clone()
    };
    assert!(hours(&t) < 0.8 * resail(&cfg, &sky, &direct).0);
}

#[test]
fn across_180() {
    let sky = Sky::new(|_, _| (0.0, 15.0));
    let (start, end) = (ll(-17.8, 177.4), ll(-13.8, -171.8));
    let hint = grid(start, end);
    let steps = Steps::sketch(gc_distance_nm(start, end), hint.cell_nm(), 0.0);
    let mut judge = HintClear {
        hint: &hint,
        start,
        end,
    };
    let mut watch = Count::default();
    let t = track(run_with(
        &boat(),
        &sky,
        &hint,
        (start, end),
        &steps,
        &mut judge,
        &mut watch,
    ));
    let sailed: f64 = t
        .points
        .windows(2)
        .map(|w| gc_distance_nm(w[0], w[1]))
        .sum();
    assert!(sailed < 900.0, "{sailed}");
    for p in &t.points {
        assert!((-180.0..=180.0).contains(&p.lon_deg), "{p:?}");
    }
}

#[test]
fn a_line_is_a_goal_only_crossed_the_right_way() {
    let sky = Sky::new(|_, _| (0.0, 15.0));
    let end = gc_destination(A, 90.0, 20.0);
    let hint = grid(A, end);
    let steps = Steps::fine(20.0, 0.0);
    let cfg = boat();
    let motion = Motion::new(&cfg, &sky, Limits::Walls);
    let go = |forward_deg| {
        let goal = End::Line {
            a: ll(end.lat_deg - 0.05, end.lon_deg),
            b: ll(end.lat_deg + 0.05, end.lon_deg),
            forward_deg,
        };
        let mut watch = Count::default();
        track(search(
            &motion, &hint, &goal, A, T0, NO_HELM, &steps, true, &mut Yes, &mut watch,
        ))
    };
    let east = go(90.0);
    let last = *east.points.last().expect("end");
    assert!((last.lon_deg - end.lon_deg).abs() < 1e-4, "{last:?}");
    assert!((last.lat_deg - end.lat_deg).abs() <= 0.0501);
    // the other way: round the end of the line and back through it
    let west = go(270.0);
    assert!(hours(&west) > hours(&east));
    let before = west.points[west.points.len() - 2];
    assert!(before.lon_deg > end.lon_deg, "{before:?}");
}

#[test]
fn same_place_is_reached_at_once() {
    let sky = Sky::new(|_, _| (0.0, 15.0));
    let (found, watch) = run(&sky, A, A);
    let t = track(found);
    assert_eq!((t.arrival_ms, t.cost_s), (T0, 0.0));
    assert_eq!(t.points, [A, A]);
    assert!(watch.taken <= 1);
}

#[test]
fn five_metres_apart() {
    // across the wind, and dead into it
    let sky = Sky::new(|_, _| (0.0, 15.0));
    for bearing in [90.0, 0.0] {
        let end = gc_destination(A, bearing, 5.0 / 1852.0);
        let t = track(run(&sky, A, end).0);
        assert!(hours(&t) < 0.1, "{t:?}");
        assert_eq!(*t.points.last().expect("end"), end);
    }
}

/// A search that cannot end well, as the first sketch of a trip would be.
/// `most`: the most points it may take to see that there is no way (a count,
/// not a time: a busy computer must not fail it).
fn gives_up(sky: &Sky, most: u64) -> (f64, Vec<u32>, bool) {
    let end = gc_destination(A, 90.0, 60.0);
    let hint = grid(A, end);
    let steps = Steps::sketch(60.0, hint.cell_nm(), 0.0);
    let mut watch = Count::default();
    let found = run_with(&boat(), sky, &hint, (A, end), &steps, &mut Yes, &mut watch);
    println!("gave up after {} points", watch.taken);
    assert!(watch.taken <= most, "{} points", watch.taken);
    match found {
        Found::None {
            nearest_nm,
            reached,
            forecast_ended,
            ..
        } => (nearest_nm, reached, forecast_ended),
        other => panic!("{other:?}"),
    }
}

#[test]
fn flat_calm_gives_up() {
    let (_, reached, forecast_ended) = gives_up(&Sky::new(|_, _| (0.0, 0.0)), 10);
    assert!(reached.len() <= 1 && !forecast_ended);
}

#[test]
fn wind_dies_halfway_gives_up() {
    let sky = Sky::new(|p, _| (0.0, if p.lon_deg > 66.5 { 0.0 } else { 15.0 }));
    let (nearest_nm, reached, forecast_ended) = gives_up(&sky, 60_000);
    assert!((20.0..40.0).contains(&nearest_nm), "{nearest_nm}");
    assert!(reached.len() > 100 && !forecast_ended);
}

#[test]
fn forecast_too_short_says_so() {
    let sky = Sky {
        wind: |_, _| (0.0, 15.0),
        hours: 3.0,
    };
    let (nearest_nm, reached, forecast_ended) = gives_up(&sky, 2_500);
    assert!(forecast_ended && !reached.is_empty());
    assert!((20.0..60.0).contains(&nearest_nm), "{nearest_nm}");
}

#[test]
fn stops_when_told() {
    let sky = Sky::new(|_, _| (0.0, 15.0));
    let end = gc_destination(A, 0.0, 25.0);
    let hint = grid(A, end);
    let mut watch = Count {
        stop_at: Some(500),
        ..Count::default()
    };
    let found = run_with(
        &boat(),
        &sky,
        &hint,
        (A, end),
        &Steps::fine(25.0, 0.0),
        &mut Yes,
        &mut watch,
    );
    assert_eq!(found, Found::Stopped(Stop::Cancelled));
    assert_eq!(watch.taken, 500);
}

#[test]
fn same_track_twice() {
    let sky = Sky::new(|p, h| (20.0 * (p.lon_deg - 66.0) + 2.0 * h, 12.0));
    let end = gc_destination(A, 20.0, 40.0);
    assert_eq!(run(&sky, A, end).0, run(&sky, A, end).0);
}

#[test]
fn held_bytes_never_pass_the_budget() {
    let sky = Sky::new(|_, _| (0.0, 15.0));
    let end = gc_destination(A, 0.0, 25.0);
    let hint = grid(A, end);
    let limit = 200_000;
    let mut watch = Count {
        limit: Some(limit),
        ..Count::default()
    };
    let found = run_with(
        &boat(),
        &sky,
        &hint,
        (A, end),
        &Steps::fine(25.0, 0.0),
        &mut Yes,
        &mut watch,
    );
    match found {
        Found::Stopped(Stop::TooBig {
            needed_bytes,
            limit_bytes,
        }) => assert!(needed_bytes > limit && limit_bytes == limit),
        other => panic!("{other:?}"),
    }
    assert!(watch.peak <= limit && watch.peak > limit / 4);
}

#[test]
fn strange_numbers_do_not_panic() {
    let sky = Sky::new(|_, _| (f64::NAN, f64::NAN));
    let end = gc_destination(A, 90.0, 10.0);
    assert!(matches!(run(&sky, A, end).0, Found::None { .. }));
    let sky = Sky::new(|_, _| (0.0, 15.0));
    let hint = grid(A, end);
    let bad = Steps {
        longest_nm: f64::NAN,
        shortest_nm: -1.0,
        near_land_nm: f64::INFINITY,
        heading_step_deg: 0.0,
        current_kn: 2.0,
        look_nm: 10.0,
        harbour_nm: f64::NAN,
        tight_nm: f64::NAN,
        through: false,
        exact: true,
        anchor_deepest_m: Some(f64::NAN),
        before_s: f64::NAN,
    };
    let mut watch = Count {
        stop_at: Some(2000),
        ..Count::default()
    };
    run_with(&boat(), &sky, &hint, (A, end), &bad, &mut Yes, &mut watch);
    let nan = ll(f64::NAN, f64::INFINITY);
    assert!(matches!(run(&sky, nan, end).0, Found::None { .. }));
    assert!(matches!(run(&sky, A, nan).0, Found::None { .. }));
}

#[test]
#[ignore = "timing"]
fn times_over_mumbai_to_chennai_distance() {
    // open water, 1500 nm in 15 kn from the north
    let sky = Sky::new(|_, _| (0.0, 15.0));
    let trips = [
        ("reach", ll(5.0, 60.0), 90.0),
        ("beat", ll(0.0, 62.0), 0.0),
        ("run", ll(-5.0, 75.0), 180.0),
    ];
    for (name, start, bearing) in trips {
        let end = gc_destination(start, bearing, 1500.0);
        let hint = grid(start, end);
        let d = gc_distance_nm(start, end);
        for (kind, steps) in [
            ("sketch", Steps::sketch(d, hint.cell_nm(), 0.0)),
            ("fine", Steps::fine(d, 0.0)),
        ] {
            let mut judge = HintClear {
                hint: &hint,
                start,
                end,
            };
            let mut watch = Count::default();
            let began = Instant::now();
            let found = run_with(
                &boat(),
                &sky,
                &hint,
                (start, end),
                &steps,
                &mut judge,
                &mut watch,
            );
            let took = began.elapsed().as_secs_f64();
            let what = match &found {
                Found::Track(t) => format!("{:.1} h, {} points", hours(t), t.points.len()),
                other => format!("{other:.60?}"),
            };
            println!(
                "{name} {kind}: {took:.2} s, {} taken, {:.1} MiB, {what}",
                watch.taken,
                watch.peak as f64 / 1048576.0
            );
        }
    }
}

/// Remembers every leg it said was open.
#[derive(Default)]
struct Noted(Vec<(LatLon, LatLon)>);
impl Judge for Noted {
    fn maybe(&mut self, _: LatLon, _: LatLon) -> bool {
        true
    }
    fn sure(&mut self, a: LatLon, b: LatLon) -> Verdict {
        self.0.push((a, b));
        Verdict::Open
    }
}

#[test]
fn every_leg_handed_back_was_judged_as_it_is() {
    let sky = Sky::new(|_, _| (0.0, 15.0));
    // ends that are not round numbers
    let start = ll(14.000_000_3, 66.000_000_7);
    let end = ll(14.100_000_9, 66.300_000_1);
    let hint = grid(start, end);
    let mut judge = Noted::default();
    let mut watch = Count::default();
    let steps = Steps::fine(gc_distance_nm(start, end), 0.0);
    let t = track(run_with(
        &boat(),
        &sky,
        &hint,
        (start, end),
        &steps,
        &mut judge,
        &mut watch,
    ));
    for leg in t.points.windows(2) {
        assert!(judge.0.contains(&(leg[0], leg[1])), "{leg:?}");
    }
}

#[test]
fn over_the_limit_is_a_wall_or_a_cost() {
    let sky = Sky::new(|_, _| (0.0, 25.0));
    let end = gc_destination(A, 90.0, 30.0);
    let hint = grid(A, end);
    let mut cfg = boat();
    cfg.max_true_wind_kn = 20.0;
    let steps = Steps::fine(30.0, 0.0);
    let go = |limits| {
        let motion = Motion::new(&cfg, &sky, limits);
        let mut watch = Count::default();
        search(
            &motion,
            &hint,
            &End::Point(end),
            A,
            T0,
            NO_HELM,
            &steps,
            true,
            &mut Yes,
            &mut watch,
        )
    };
    assert!(matches!(go(Limits::Walls), Found::None { .. }));
    let t = track(go(Limits::Counted));
    let ratio = t.cost_s / (hours(&t) * 3600.0);
    assert!((ratio - 6.0).abs() < 0.1, "{ratio}");
}
