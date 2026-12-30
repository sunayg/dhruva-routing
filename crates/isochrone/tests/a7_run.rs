// SPDX-License-Identifier: GPL-3.0-or-later
//
// Task A7 tests: a whole run (the classic `RouteMap`), checked against
// answers worked out by hand. The comparison with the classic C++ runner is
// in `a7_golden.rs`.

use isochrone::config::{BoatModel, Config, Integrator};
use isochrone::geo::{LatLon, gc_destination, gc_inverse};
use isochrone::hazards::{CheckOptions, Hazards, NoHazards, Segment, SegmentCheck, SegmentClass};
use isochrone::result::{
    BlockReason, Control, Error, Finish, NoControl, Outcome, Progress, Warning,
};
use isochrone::run::{Request, route};
use isochrone::weather::GridWeather;
use isochrone::wgrid::{Grid, Quantity};
use polar::{Boat, Polar};
use std::cell::{Cell, RefCell};
use std::path::PathBuf;
use std::rc::Rc;

const T0: i64 = 1_798_761_600_000; // 2027-01-01T00:00:00Z
const HOUR_MS: i64 = 3_600_000;

fn ll(lat_deg: f64, lon_deg: f64) -> LatLon {
    LatLon { lat_deg, lon_deg }
}

fn testdata() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../testdata")
}

fn flat_boat() -> BoatModel {
    let name = "flat-6kn.pol";
    let bytes = std::fs::read(testdata().join("polars").join(name)).expect("polar file");
    BoatModel::Sail(Boat {
        polars: vec![Polar::open_bytes(name, &bytes).expect("polar")],
    })
}

/// The same wind everywhere: `speed_ms` from `from_deg`, over a box round
/// 50°N 5°W, one step every hour for `hours + 1` steps.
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

fn config(start: LatLon, end: LatLon) -> Config {
    let mut cfg = Config::new(flat_boat());
    cfg.set_route(start, end);
    cfg
}

fn request(start: LatLon, end: LatLon, cfg: Config) -> Request {
    Request::new(start, end, T0, cfg)
}

fn hours(ms: i64) -> f64 {
    ms as f64 / HOUR_MS as f64
}

/// Records what the run tells it, and stops it when asked.
#[derive(Default)]
struct Recorder {
    progress: Vec<Progress>,
    cancel_after_progress: Option<usize>,
    cancel_calls: u64,
}

impl Control for Recorder {
    fn cancelled(&mut self) -> bool {
        self.cancel_calls += 1;
        self.cancel_after_progress
            .is_some_and(|n| self.progress.len() >= n)
    }
    fn progress(&mut self, p: &Progress) {
        self.progress.push(*p);
    }
}

fn run_ok(req: &Request, w: &GridWeather) -> Outcome {
    route(req, w, &NoHazards, &mut NoControl).expect("a run")
}

#[test]
fn uniform_wind_flat_polar_is_great_circle_within_0_1_percent() {
    // Wind from the east, 60 nm due north along a meridian: a heading of
    // exactly 0° is in the fan (90° off the wind), so the great circle is
    // sailed leg by leg and the time is the distance over the speed.
    let start = ll(50.0, -5.0);
    let end = gc_destination(start, 0.0, 60.0);
    let w = uniform_wind(6.0, 90.0, 40);
    let out = run_ok(&request(start, end, config(start, end)), &w);
    assert_eq!(out.finish, Finish::Reached);
    let dist_nm = gc_inverse(start, end).1;
    let expect_h = dist_nm / 6.0;
    let got_h = hours(out.arrival_ms.expect("arrival") - T0);
    assert!(
        (got_h - expect_h).abs() / expect_h < 0.001,
        "arrival {got_h} h, great circle {expect_h} h"
    );
    // the route is the meridian, from the start to the end
    let first = out.route.first().expect("route");
    let last = out.route.last().expect("route");
    assert_eq!(first.time_ms, T0);
    assert!(
        (last.at.lat_deg - end.lat_deg).abs() < 1e-9
            && (last.at.lon_deg - end.lon_deg).abs() < 1e-9
    );
    assert_eq!(Some(last.time_ms), out.arrival_ms);
    for p in &out.route {
        assert!(
            (p.at.lon_deg + 5.0).abs() < 1e-6,
            "off the meridian: {:?}",
            p.at
        );
    }
}

#[test]
fn dead_upwind_45_deg_polar_is_sqrt2_longer() {
    // Wind from the north, end due north; the boat cannot point inside 45°
    // (the fan starts at 45°), so it tacks ±45° and sails √2 as far.
    let start = ll(50.0, -5.0);
    let end = gc_destination(start, 0.0, 60.0);
    let w = uniform_wind(6.0, 0.0, 60);
    let mut cfg = config(start, end);
    cfg.from_deg = 45.0;
    cfg.by_deg = 15.0; // 45, 60 ... both tacks: ±45° is in the fan
    cfg.max_diverted_course_deg = 180.0;
    let out = run_ok(&request(start, end, cfg), &w);
    assert_eq!(out.finish, Finish::Reached);
    let straight_h = gc_inverse(start, end).1 / 6.0;
    let got_h = hours(out.arrival_ms.expect("arrival") - T0);
    let ratio = got_h / straight_h;
    assert!(
        (ratio - core::f64::consts::SQRT_2).abs() < 0.02 * core::f64::consts::SQRT_2,
        "ratio {ratio}"
    );
}

#[test]
fn forecast_end_stops_and_says_short_by() {
    // 60 nm is 10 h; the forecast has 4 h.
    let start = ll(50.0, -5.0);
    let end = gc_destination(start, 0.0, 60.0);
    let w = uniform_wind(6.0, 90.0, 4);
    let out = run_ok(&request(start, end, config(start, end)), &w);
    let Finish::ForecastEnded { short_by_nm, at_ms } = out.finish else {
        panic!("finish {:?}", out.finish);
    };
    let last_forecast = T0 + 4 * HOUR_MS;
    assert!(at_ms > last_forecast, "at {at_ms}");
    assert!(out.arrival_ms.is_none());
    // short by the distance from the nearest point of the last front
    let last = out.isochrones.last().expect("isochrones");
    assert_eq!(last.time_ms, at_ms);
    let nearest = last
        .rings
        .iter()
        .flat_map(|r| r.points.iter())
        .map(|&p| gc_inverse(p, end).1)
        .fold(f64::INFINITY, f64::min);
    assert!(
        (short_by_nm - nearest).abs() < 1e-9,
        "{short_by_nm} vs {nearest}"
    );
    assert!(short_by_nm > 0.0 && short_by_nm < 60.0);
    // the partial route runs from the start to that nearest point
    assert_eq!(out.route.first().expect("route").time_ms, T0);
    let end_of_route = out.route.last().expect("route");
    assert!((gc_inverse(end_of_route.at, end).1 - nearest).abs() < 1e-9);
    assert_eq!(end_of_route.time_ms, at_ms);
}

#[test]
fn blocked_reports_reasons() {
    // Wind of 11.7 kn against a limit of 5 kn: nothing can move.
    let start = ll(50.0, -5.0);
    let end = gc_destination(start, 0.0, 60.0);
    let w = uniform_wind(6.0, 90.0, 40);
    let mut cfg = config(start, end);
    cfg.max_true_wind_kn = 5.0;
    let out = run_ok(&request(start, end, cfg), &w);
    let Finish::Blocked { step, reasons, .. } = out.finish else {
        panic!("finish {:?}", out.finish);
    };
    assert_eq!(step, 1);
    assert_eq!(reasons.max_true_wind, 1);
    assert_eq!(reasons.total(), 1);
    assert_eq!(out.counts.max_true_wind, 1);
    assert_eq!(out.isochrones.len(), 1);
    assert!(out.arrival_ms.is_none());
}

struct StopAfterCalls {
    calls: u64,
    stop_at: u64,
}

impl Control for StopAfterCalls {
    fn cancelled(&mut self) -> bool {
        self.calls += 1;
        self.calls >= self.stop_at
    }
    fn progress(&mut self, _p: &Progress) {}
}

#[test]
fn cancel_inside_a_step_returns_partial_isochrones() {
    // a wide fan: one step is thousands of headings, and the run asks
    // whether to stop in the middle of it, and before each merge
    let start = ll(50.0, -5.0);
    let end = gc_destination(start, 0.0, 120.0);
    let w = uniform_wind(6.0, 90.0, 60);
    let mut cfg = config(start, end);
    cfg.by_deg = 3.0;
    for stop_at in [20u64, 200] {
        let mut ctl = StopAfterCalls { calls: 0, stop_at };
        let r = route(&request(start, end, cfg.clone()), &w, &NoHazards, &mut ctl);
        let Err(Error::Cancelled(partial)) = r else {
            panic!("expected Cancelled at call {stop_at}");
        };
        assert!(!partial.isochrones.is_empty());
        assert!(partial.work.candidates > 0);
        assert_eq!(partial.work.isochrones as usize, partial.isochrones.len());
    }
}

#[test]
fn cancel_returns_partial_isochrones() {
    let start = ll(50.0, -5.0);
    let end = gc_destination(start, 0.0, 60.0);
    let w = uniform_wind(6.0, 90.0, 40);
    // a narrow fan: a step tries under 2,000 headings, so it reports once
    let mut cfg = config(start, end);
    cfg.by_deg = 30.0;
    let mut ctl = Recorder {
        cancel_after_progress: Some(3),
        ..Default::default()
    };
    let r = route(&request(start, end, cfg), &w, &NoHazards, &mut ctl);
    let Err(Error::Cancelled(partial)) = r else {
        panic!("expected Cancelled, got {r:?}");
    };
    assert_eq!(partial.isochrones.len(), 3);
    assert_eq!(partial.isochrones[0].time_ms, T0);
    assert!(
        partial.isochrones[2]
            .rings
            .iter()
            .all(|r| r.points.len() >= 3)
    );
}

#[test]
fn budget_stops_with_too_big_not_panic() {
    let start = ll(50.0, -5.0);
    let end = gc_destination(start, 0.0, 120.0);
    let w = uniform_wind(6.0, 90.0, 60);
    // far too small for even the first fan
    let mut req = request(start, end, config(start, end));
    req.budget_bytes = 10_000;
    let Err(Error::TooBig {
        step,
        needed_bytes,
        limit_bytes,
        ..
    }) = route(&req, &w, &NoHazards, &mut NoControl)
    else {
        panic!("expected TooBig");
    };
    assert_eq!(limit_bytes, 8_000);
    assert!(needed_bytes > limit_bytes);
    assert!(step >= 1);
    // big enough for the first steps, then it grows past the limit
    let mut req = request(start, end, config(start, end));
    req.budget_bytes = 400_000;
    let r = route(&req, &w, &NoHazards, &mut NoControl);
    let Err(Error::TooBig {
        step, limit_bytes, ..
    }) = r
    else {
        panic!("expected TooBig, got {:?}", r.map(|o| o.finish));
    };
    assert_eq!(limit_bytes, 320_000);
    assert!(step > 1, "stopped at once");
    // a budget of nothing is an error too, not a panic
    let mut req = request(start, end, config(start, end));
    req.budget_bytes = 0;
    assert!(matches!(
        route(&req, &w, &NoHazards, &mut NoControl),
        Err(Error::TooBig { .. })
    ));
}

#[test]
fn progress_called_every_step_and_within_2000_candidates() {
    // A long run with a wide fan, so one step tries many thousands of
    // headings.
    let start = ll(50.0, -5.0);
    let end = gc_destination(start, 0.0, 150.0);
    let w = uniform_wind(6.0, 90.0, 80);
    let mut cfg = config(start, end);
    cfg.by_deg = 3.0;
    let mut ctl = Recorder::default();
    let out = route(&request(start, end, cfg), &w, &NoHazards, &mut ctl).expect("a run");
    let n = out.isochrones.len();
    assert!(n > 20, "only {n} isochrones");
    // at least one report for each isochrone made, and in the long steps
    // many more
    assert!(ctl.progress.len() > n, "{} reports", ctl.progress.len());
    for s in 1..n as u32 {
        assert!(
            ctl.progress.iter().any(|p| p.step == s),
            "no report for step {s}"
        );
    }
    // never more than 2,000 headings between two reports
    let mut last = 0u64;
    for p in &ctl.progress {
        assert!(p.candidates >= last);
        assert!(
            p.candidates - last <= 2000,
            "{} headings",
            p.candidates - last
        );
        last = p.candidates;
    }
    assert_eq!(last, out.work.candidates);
    // and it asked whether to stop at least as often
    assert!(ctl.cancel_calls >= ctl.progress.len() as u64);
}

#[test]
fn work_counts_are_deterministic() {
    let start = ll(50.0, -5.0);
    let end = gc_destination(start, 45.0, 90.0);
    let w = uniform_wind(7.0, 300.0, 40);
    let mut cfg = config(start, end);
    cfg.integrator = Integrator::RungeKutta;
    let req = request(start, end, cfg);
    let a = run_ok(&req, &w);
    let b = run_ok(&req, &w);
    assert_eq!(a.work, b.work);
    assert!(a.work.candidates > 0 && a.work.points_merged > 0);
    assert_eq!(a.work.isochrones as usize, a.isochrones.len());
    assert_eq!(a, b);
}

// ----------------------------------------------------------- hazards ----

/// A rectangle of land. A segment hits it if any of 400 points along it is
/// inside.
struct Wall {
    south: f64,
    north: f64,
    west: f64,
    east: f64,
    class: SegmentClass,
}

impl Wall {
    fn inside(&self, p: LatLon) -> bool {
        p.lat_deg >= self.south
            && p.lat_deg <= self.north
            && p.lon_deg >= self.west
            && p.lon_deg <= self.east
    }
    fn hit(&self, s: &Segment) -> Option<LatLon> {
        (0..=400).map(|i| i as f64 / 400.0).find_map(|f| {
            let p = ll(
                s.from.lat_deg + f * (s.to.lat_deg - s.from.lat_deg),
                s.from.lon_deg + f * (s.to.lon_deg - s.from.lon_deg),
            );
            self.inside(p).then_some(p)
        })
    }
}

impl Hazards for Wall {
    fn check_segments(&self, segments: &[Segment], _o: &CheckOptions) -> Vec<SegmentCheck> {
        segments
            .iter()
            .map(|s| match self.hit(s) {
                Some(p) => SegmentCheck {
                    class: self.class,
                    first_failure: Some(p),
                },
                None => SegmentCheck::CLEAR,
            })
            .collect()
    }
}

fn wall_across() -> Wall {
    Wall {
        south: 50.45,
        north: 50.55,
        west: -5.4,
        east: -4.6,
        class: SegmentClass::Land,
    }
}

#[test]
fn a_hazard_that_blocks_the_direct_line_routes_round_it() {
    let start = ll(50.0, -5.0);
    let end = gc_destination(start, 0.0, 60.0);
    let w = uniform_wind(6.0, 90.0, 60);
    let mut cfg = config(start, end);
    cfg.max_diverted_course_deg = 180.0;
    cfg.by_deg = 10.0;
    let req = request(start, end, cfg);
    let free = run_ok(&req, &w);
    let wall = wall_across();
    let out = route(&req, &w, &wall, &mut NoControl).expect("a run");
    assert_eq!(out.finish, Finish::Reached);
    assert!(out.counts.land > 0, "nothing was refused for land");
    assert!(out.arrival_ms > free.arrival_ms, "no detour");
    for pair in out.route.windows(2) {
        let seg = Segment {
            from: pair[0].at,
            to: pair[1].at,
        };
        assert!(wall.hit(&seg).is_none(), "a leg crosses the wall: {seg:?}");
    }
    // the same run with no wall has no land refusals
    assert_eq!(free.counts.land, 0);
}

#[test]
fn unknown_depth_is_kept_and_listed_or_refused_by_setting() {
    let start = ll(50.0, -5.0);
    let end = gc_destination(start, 0.0, 60.0);
    let w = uniform_wind(6.0, 90.0, 60);
    let mut cfg = config(start, end);
    cfg.max_diverted_course_deg = 180.0;
    cfg.by_deg = 10.0;
    let unknown = Wall {
        class: SegmentClass::Unknown,
        ..wall_across()
    };
    // kept: the straight route is as quick as with no hazard, and says so
    let kept = route(
        &request(start, end, cfg.clone()),
        &w,
        &unknown,
        &mut NoControl,
    )
    .expect("run");
    let free = run_ok(&request(start, end, cfg.clone()), &w);
    assert_eq!(kept.arrival_ms, free.arrival_ms);
    let legs = kept.route.iter().filter(|p| p.depth_unchecked).count() as u32;
    assert!(legs > 0);
    assert!(kept.warnings.contains(&Warning::DepthNotChecked { legs }));
    // refused by the setting: goes round, like land
    cfg.hazard.avoid_unknown = true;
    let avoided = route(&request(start, end, cfg), &w, &unknown, &mut NoControl).expect("run");
    assert!(avoided.arrival_ms > free.arrival_ms);
    assert!(avoided.counts.unknown_depth > 0);
    assert!(avoided.route.iter().all(|p| !p.depth_unchecked));
}

/// Answers with too few results: the engine must not read the missing ones
/// as clear.
struct ShortAnswer;
impl Hazards for ShortAnswer {
    fn check_segments(&self, _s: &[Segment], _o: &CheckOptions) -> Vec<SegmentCheck> {
        Vec::new()
    }
}

#[test]
fn a_short_hazard_answer_rejects_the_segments_it_left_out() {
    let start = ll(50.0, -5.0);
    let end = gc_destination(start, 0.0, 60.0);
    let w = uniform_wind(6.0, 90.0, 60);
    let out = route(
        &request(start, end, config(start, end)),
        &w,
        &ShortAnswer,
        &mut NoControl,
    )
    .expect("a run");
    assert!(matches!(out.finish, Finish::Blocked { step: 1, .. }));
    assert!(
        out.warnings
            .iter()
            .any(|w| matches!(w, Warning::HazardAnswerWrongLength { .. }))
    );
}

// ------------------------------------------------- review fixes (A7) ----

/// A current that is the same everywhere, for `hours + 1` steps.
fn uniform_current(u_ms: f32, v_ms: f32, hours: usize) -> Grid {
    let (cols, rows) = (41u32, 41u32);
    let steps = hours + 1;
    let mut values = Vec::new();
    for _ in 0..steps {
        values.extend(std::iter::repeat_n(u_ms, (cols * rows) as usize));
        values.extend(std::iter::repeat_n(v_ms, (cols * rows) as usize));
    }
    let times = (0..steps as i64).map(|h| T0 + h * HOUR_MS).collect();
    Grid::new(
        Quantity::Current,
        [47.0, -9.0, 53.0, 0.0],
        cols,
        rows,
        times,
        values,
    )
    .expect("grid")
}

#[test]
fn too_big_keeps_the_partial_isochrones() {
    let start = ll(50.0, -5.0);
    let end = gc_destination(start, 0.0, 120.0);
    let w = uniform_wind(6.0, 90.0, 60);
    let mut req = request(start, end, config(start, end));
    req.budget_bytes = 400_000;
    let r = route(&req, &w, &NoHazards, &mut NoControl);
    let Err(Error::TooBig { step, partial, .. }) = r else {
        panic!("expected TooBig, got {:?}", r.map(|o| o.finish));
    };
    assert!(step > 1);
    assert!(
        partial.isochrones.len() >= step as usize,
        "{}",
        partial.isochrones.len()
    );
    assert_eq!(partial.isochrones[0].time_ms, T0);
    assert_eq!(partial.work.isochrones as usize, partial.isochrones.len());
    assert!(partial.work.candidates > 0);
    // even a first fan that does not fit leaves the start behind
    req.budget_bytes = 10_000;
    let Err(Error::TooBig { partial, .. }) = route(&req, &w, &NoHazards, &mut NoControl) else {
        panic!("expected TooBig");
    };
    assert!(partial.isochrones.len() <= 1);
}

#[test]
fn a_step_limit_is_its_own_finish() {
    let start = ll(50.0, -5.0);
    let end = gc_destination(start, 0.0, 60.0);
    let w = uniform_wind(6.0, 90.0, 60);
    let mut req = request(start, end, config(start, end));
    req.max_steps = 3;
    let out = run_ok(&req, &w);
    assert_eq!(out.finish, Finish::StepLimit { max_steps: 3 });
    assert_eq!(out.isochrones.len(), 3);
    assert!(out.arrival_ms.is_none());
    assert!(out.route.len() >= 2, "a route to the nearest point");
    assert!(
        out.warnings.is_empty(),
        "the finish says it, not a warning: {:?}",
        out.warnings
    );
}

#[test]
fn a_departure_before_the_forecast_is_blocked_not_forecast_ended() {
    let start = ll(50.0, -5.0);
    let end = gc_destination(start, 0.0, 60.0);
    let w = uniform_wind(6.0, 90.0, 60);
    let mut req = request(start, end, config(start, end));
    req.departure_ms = T0 - 2 * HOUR_MS;
    let out = run_ok(&req, &w);
    let Finish::Blocked { step, reason, .. } = out.finish else {
        panic!("finish {:?}", out.finish);
    };
    assert_eq!(reason, BlockReason::DepartureBeforeForecast);
    assert_eq!(step, 1);
    assert_eq!(out.isochrones.len(), 1);
    assert!(out.arrival_ms.is_none());
    // after the forecast is still "ended"
    req.departure_ms = T0 + 100 * HOUR_MS;
    let out = run_ok(&req, &w);
    assert!(
        matches!(out.finish, Finish::ForecastEnded { .. }),
        "{:?}",
        out.finish
    );
}

#[test]
fn a_current_forecast_that_ends_early_stops_a_run_that_uses_currents() {
    // 60 nm is 10 h: the wind has 40 h, the current 3 h
    let start = ll(50.0, -5.0);
    let end = gc_destination(start, 0.0, 60.0);
    let w = uniform_wind(6.0, 90.0, 40)
        .with_current(uniform_current(0.0, 0.0, 3))
        .expect("current");
    let mut cfg = config(start, end);
    cfg.currents = true;
    let out = run_ok(&request(start, end, cfg.clone()), &w);
    let Finish::ForecastEnded { at_ms, .. } = out.finish else {
        panic!("finish {:?}", out.finish);
    };
    assert!(
        at_ms > T0 + 3 * HOUR_MS && at_ms < T0 + 6 * HOUR_MS,
        "{at_ms}"
    );
    // with the current switched off the grid is not asked
    cfg.currents = false;
    let out = run_ok(&request(start, end, cfg), &w);
    assert_eq!(out.finish, Finish::Reached);
}

/// Answers `extra` results more (or fewer, when negative) than it is asked
/// about, all clear.
struct WrongLength {
    extra: isize,
}
impl Hazards for WrongLength {
    fn check_segments(&self, segments: &[Segment], _o: &CheckOptions) -> Vec<SegmentCheck> {
        let n = (segments.len() as isize + self.extra).max(0) as usize;
        vec![SegmentCheck::CLEAR; n]
    }
}

#[test]
fn a_hazard_answer_of_the_wrong_length_is_refused_as_a_whole() {
    let start = ll(50.0, -5.0);
    let end = gc_destination(start, 0.0, 60.0);
    let w = uniform_wind(6.0, 90.0, 60);
    for extra in [1isize, -1] {
        let out = route(
            &request(start, end, config(start, end)),
            &w,
            &WrongLength { extra },
            &mut NoControl,
        )
        .expect("a run");
        assert!(
            matches!(out.finish, Finish::Blocked { step: 1, .. }),
            "extra {extra}: {:?}",
            out.finish
        );
        assert!(
            out.counts.hazard_no_answer >= 3,
            "extra {extra}: {:?}",
            out.counts
        );
        assert_eq!(out.counts.land, 0);
        assert!(
            out.warnings
                .contains(&Warning::HazardAnswerWrongLength { step: 1 })
        );
    }
}

/// What the run told the control, and what the hazards were asked.
#[derive(Default)]
struct Phase {
    /// Sizes of the batches that held a leg ending at the end point: only
    /// the search for the last leg asks for those.
    end_batches: RefCell<Vec<usize>>,
    reports: Cell<usize>,
}
struct PhaseControl {
    phase: Rc<Phase>,
    cancel_after_reports: Option<usize>,
}
impl Control for PhaseControl {
    fn cancelled(&mut self) -> bool {
        self.cancel_after_reports
            .is_some_and(|n| self.phase.reports.get() >= n)
    }
    fn progress(&mut self, _p: &Progress) {
        self.phase.reports.set(self.phase.reports.get() + 1);
    }
}
struct PhaseHazards {
    phase: Rc<Phase>,
    end: LatLon,
}
impl Hazards for PhaseHazards {
    fn check_segments(&self, segments: &[Segment], _o: &CheckOptions) -> Vec<SegmentCheck> {
        if segments.iter().any(|s| s.to == self.end) {
            self.phase.end_batches.borrow_mut().push(segments.len());
        }
        vec![SegmentCheck::CLEAR; segments.len()]
    }
}

fn last_leg_scenario() -> (LatLon, LatLon, GridWeather, Config) {
    let start = ll(50.0, -5.0);
    let end = gc_destination(start, 0.0, 60.0);
    let w = uniform_wind(6.0, 90.0, 60);
    let cfg = config(start, end);
    (start, end, w, cfg)
}

#[test]
fn the_last_leg_asks_the_hazards_in_one_batch() {
    let (start, end, w, cfg) = last_leg_scenario();
    let req = request(start, end, cfg);
    let phase = Rc::new(Phase::default());
    let mut ctl = PhaseControl {
        phase: phase.clone(),
        cancel_after_reports: None,
    };
    let hz = PhaseHazards {
        phase: phase.clone(),
        end,
    };
    let out = route(&req, &w, &hz, &mut ctl).expect("a run");
    assert_eq!(out.finish, Finish::Reached);
    // the search for the last leg asks once, in one batch (the final check
    // of the route, added in A9, ends at the snapped end point, so it is not
    // counted here)
    let batches = phase.end_batches.borrow();
    assert_eq!(batches.len(), 1, "one call for the last leg: {batches:?}");
    assert!(batches[0] > 1, "{batches:?}");
}

#[test]
fn the_search_for_the_last_leg_can_be_cancelled() {
    let (start, end, w, cfg) = last_leg_scenario();
    let req = request(start, end, cfg);
    // count the reports of a whole run
    let phase = Rc::new(Phase::default());
    let mut ctl = PhaseControl {
        phase: phase.clone(),
        cancel_after_reports: None,
    };
    let full = route(&req, &w, &NoHazards, &mut ctl).expect("a run");
    let reports = phase.reports.get();
    // stop right after the last report: only the last leg is left to do
    let phase = Rc::new(Phase::default());
    let mut ctl = PhaseControl {
        phase,
        cancel_after_reports: Some(reports),
    };
    let r = route(&req, &w, &NoHazards, &mut ctl);
    let Err(Error::Cancelled(partial)) = r else {
        panic!("expected Cancelled, got {:?}", r.map(|o| o.finish));
    };
    assert_eq!(partial.isochrones.len(), full.isochrones.len());
}

#[test]
fn land_is_counted_per_heading_and_the_dropped_point_once() {
    // The classic has no count of its own for land: a refused heading is
    // skipped, and a point left with fewer than three children gets
    // `PROPAGATION_ANGLE_ERROR`. So: `land` per heading, and
    // `fewer_than_three` once per point.
    let start = ll(50.0, -5.0);
    let end = gc_destination(start, 0.0, 60.0);
    let w = uniform_wind(6.0, 90.0, 60);
    let everything = Wall {
        south: 40.0,
        north: 60.0,
        west: -20.0,
        east: 10.0,
        class: SegmentClass::Land,
    };
    let out = route(
        &request(start, end, config(start, end)),
        &w,
        &everything,
        &mut NoControl,
    )
    .expect("a run");
    let Finish::Blocked { reasons, .. } = out.finish else {
        panic!("finish {:?}", out.finish);
    };
    assert!(reasons.land >= 3);
    assert_eq!(reasons.fewer_than_three, 1);
    assert_eq!(
        reasons.total(),
        reasons.land + reasons.max_diverted_course + 1,
        "{reasons:?}"
    );
}

/// Wind from the west at 6 m/s (the classic cannot sail an end to the north).
#[test]
fn exact_arrival_reaches_an_end_the_classic_cannot_sail_to() {
    let start = ll(50.0, -5.0);
    let end = gc_destination(start, 0.0, 60.0);
    let w = uniform_wind(6.0, 270.0, 40);
    let dist_nm = gc_inverse(start, end).1;
    let expect_h = dist_nm / 6.0;
    // classic: the last leg cannot be solved, the arrival is a step end
    let classic = run_ok(&request(start, end, config(start, end)), &w);
    assert_eq!(classic.finish, Finish::Reached);
    assert!(classic.warnings.contains(&Warning::ArrivalEstimated));
    // exact: sailed leg by leg, no estimate
    let mut cfg = config(start, end);
    cfg.exact_arrival = true;
    let exact = run_ok(&request(start, end, cfg), &w);
    assert_eq!(exact.finish, Finish::Reached);
    assert!(
        !exact.warnings.contains(&Warning::ArrivalEstimated),
        "{:?}",
        exact.warnings
    );
    let got_h = hours(exact.arrival_ms.expect("arrival") - T0);
    assert!(
        (got_h - expect_h).abs() / expect_h < 0.001,
        "arrival {got_h} h, great circle {expect_h} h"
    );
    assert!(classic.arrival_ms > exact.arrival_ms);
    // the route ends at the end point
    let last = exact.route.last().expect("route");
    assert!((last.at.lat_deg - end.lat_deg).abs() < 1e-9);
    assert_eq!(last.time_ms, exact.arrival_ms.unwrap());
}

#[test]
fn route_defaults_have_the_exact_arrival_and_the_classic_does_not() {
    assert!(!Config::new(flat_boat()).exact_arrival);
    assert!(Config::new_route_defaults(flat_boat()).exact_arrival);
}

/// Answers every batch that holds a leg to the end point with nothing, and
/// every other batch with all clear.
struct NothingForTheLastLeg {
    end: LatLon,
}
impl Hazards for NothingForTheLastLeg {
    fn check_segments(&self, segments: &[Segment], _o: &CheckOptions) -> Vec<SegmentCheck> {
        if segments.iter().any(|s| s.to == self.end) {
            Vec::new()
        } else {
            vec![SegmentCheck::CLEAR; segments.len()]
        }
    }
}

#[test]
fn a_wrong_length_answer_for_the_last_leg_is_refused_and_the_arrival_is_an_estimate() {
    let (start, end, w, cfg) = last_leg_scenario();
    let req = request(start, end, cfg);
    let out = route(&req, &w, &NothingForTheLastLeg { end }, &mut NoControl).expect("a run");
    assert_eq!(out.finish, Finish::Reached);
    let last = out.isochrones.len() as u32 - 1;
    assert!(
        out.warnings
            .contains(&Warning::HazardAnswerWrongLength { step: last }),
        "{:?}",
        out.warnings
    );
    assert!(out.warnings.contains(&Warning::ArrivalEstimated));
    assert!(out.counts.hazard_no_answer >= 1, "{:?}", out.counts);
    // nothing sails to the end: the route stops at the nearest point
    assert_ne!(out.route.last().map(|p| p.at), Some(end));
}

/// Cancels at the first question after `after_reports` reports, if that
/// question is the `nth` since then.
struct StopAtNthAsk {
    after_reports: usize,
    nth: u32,
    reports: usize,
    asks: u32,
    last: Option<Progress>,
    /// The `candidates` of the report the stop followed.
    candidates_at_stop: u64,
}
impl Control for StopAtNthAsk {
    fn cancelled(&mut self) -> bool {
        if self.reports < self.after_reports {
            return false;
        }
        self.asks += 1;
        if self.asks == self.nth {
            self.candidates_at_stop = self.last.map_or(0, |p| p.candidates);
            return true;
        }
        false
    }
    fn progress(&mut self, p: &Progress) {
        self.reports += 1;
        self.last = Some(*p);
    }
}

#[test]
fn a_question_in_the_middle_of_a_step_stops_it_at_once() {
    // a wide fan: a step reports (and asks) every 2,000 headings. Stop at
    // the first ask right after a report: no heading is tried after it.
    let start = ll(50.0, -5.0);
    let end = gc_destination(start, 0.0, 150.0);
    let w = uniform_wind(6.0, 90.0, 80);
    let mut cfg = config(start, end);
    cfg.by_deg = 3.0;
    let mut mid = None;
    // find a report inside a step: a second report with the same step
    let mut seen = Recorder::default();
    let _ = route(&request(start, end, cfg.clone()), &w, &NoHazards, &mut seen);
    for (i, pair) in seen.progress.windows(2).enumerate() {
        if pair[0].step == pair[1].step {
            mid = Some(i + 1); // after this many reports the next ask follows a mid-step one
            break;
        }
    }
    let after_reports = mid.expect("a report inside a step");
    let mut ctl = StopAtNthAsk {
        after_reports,
        nth: 1,
        reports: 0,
        asks: 0,
        last: None,
        candidates_at_stop: 0,
    };
    let r = route(&request(start, end, cfg), &w, &NoHazards, &mut ctl);
    let Err(Error::Cancelled(partial)) = r else {
        panic!("expected Cancelled");
    };
    assert_eq!(
        partial.work.candidates, ctl.candidates_at_stop,
        "headings were tried after the stop"
    );
}

#[test]
fn the_merge_asks_whether_to_stop_before_each_attempt() {
    // a narrow fan: nothing is asked inside a step but the merge. After the
    // 4th report the first ask is the top of the next step and the second
    // is the merge's: stopping there leaves 4 isochrones, not 5.
    let start = ll(50.0, -5.0);
    let end = gc_destination(start, 0.0, 120.0);
    let w = uniform_wind(6.0, 90.0, 60);
    let mut cfg = config(start, end);
    cfg.by_deg = 30.0;
    let mut ctl = StopAtNthAsk {
        after_reports: 4,
        nth: 2,
        reports: 0,
        asks: 0,
        last: None,
        candidates_at_stop: 0,
    };
    let r = route(&request(start, end, cfg), &w, &NoHazards, &mut ctl);
    let Err(Error::Cancelled(partial)) = r else {
        panic!("expected Cancelled");
    };
    assert_eq!(partial.isochrones.len(), 4);
}

/// Counts the fronts the run shows the caller.
#[derive(Default)]
struct Fronts {
    times: Vec<i64>,
}

impl Control for Fronts {
    fn cancelled(&mut self) -> bool {
        false
    }
    fn progress(&mut self, _p: &Progress) {}
    fn isochrone(&mut self, iso: &isochrone::result::Isochrone) {
        self.times.push(iso.time_ms);
    }
}

#[test]
fn the_caller_is_shown_each_new_front_as_the_run_goes() {
    let start = ll(50.0, -5.0);
    let end = gc_destination(start, 0.0, 60.0);
    let w = uniform_wind(6.0, 90.0, 40);
    let mut fronts = Fronts::default();
    let out = route(
        &request(start, end, config(start, end)),
        &w,
        &NoHazards,
        &mut fronts,
    )
    .expect("a run");
    assert!(
        fronts.times.len() as u32 >= out.work.isochrones,
        "{} fronts for {} isochrones",
        fronts.times.len(),
        out.work.isochrones
    );
    let mut last = i64::MIN;
    for t in &fronts.times {
        assert!(*t >= last, "never goes back in time");
        last = *t;
    }
    // the default does nothing: the same run with NoControl is the same
    let same = run_ok(&request(start, end, config(start, end)), &w);
    assert_eq!(same.arrival_ms, out.arrival_ms);
}

/// Keeps each way shown, with the front it came after.
#[derive(Default)]
struct Tracks {
    front: Option<isochrone::result::Isochrone>,
    shows: usize,
    seen: Vec<(isochrone::result::Isochrone, Vec<LatLon>)>,
}

impl Control for Tracks {
    fn cancelled(&mut self) -> bool {
        false
    }
    fn progress(&mut self, _p: &Progress) {}
    fn isochrone(&mut self, iso: &isochrone::result::Isochrone) {
        self.front = Some(iso.clone());
        self.shows += 1;
    }
    fn best_so_far(&mut self, track: &[LatLon]) {
        let front = self.front.clone().expect("a front first");
        self.seen.push((front, track.to_vec()));
    }
}

#[test]
fn the_best_way_so_far_comes_once_a_front_and_ends_nearest_the_goal() {
    let start = ll(50.0, -5.0);
    let end = gc_destination(start, 0.0, 60.0);
    let w = uniform_wind(6.0, 90.0, 40);
    let mut cfg = config(start, end);
    cfg.by_deg = 3.0; // many headings: progress comes inside a step too
    let mut t = Tracks::default();
    let out = route(&request(start, end, cfg.clone()), &w, &NoHazards, &mut t).expect("a run");
    assert_eq!(out.finish, Finish::Reached);
    assert!(t.shows > out.isochrones.len(), "some front was shown again");
    assert_eq!(t.seen.len(), out.isochrones.len(), "one way a front");
    for (k, (front, track)) in t.seen.iter().enumerate() {
        assert_eq!(front.time_ms, out.isochrones[k].time_ms);
        assert_eq!(track.first(), Some(&start));
        assert!(track.len() <= k + 1, "front {k}: {} points", track.len());
        let last = *track.last().expect("a point");
        let points: Vec<LatLon> = front
            .rings
            .iter()
            .flat_map(|r| r.points.iter().copied())
            .collect();
        assert!(points.contains(&last), "front {k}");
        let nearest = points
            .iter()
            .map(|&p| gc_inverse(p, end).1)
            .fold(f64::INFINITY, f64::min);
        assert_eq!(gc_inverse(last, end).1, nearest, "front {k}");
    }
    // Reached, the route is found by another search than the last way, so
    // only this is sure here: with the wind abeam both run up the meridian.
    let way = &t.seen.last().expect("ways").1;
    for p in way.iter().chain(out.route.iter().map(|p| &p.at)) {
        assert!((p.lon_deg + 5.0).abs() < 1e-6, "off the meridian: {p:?}");
    }
    // the same run as one nobody watches
    let same = run_ok(&request(start, end, cfg), &w);
    assert_eq!(same, out);
}

#[test]
fn the_last_way_is_the_route_of_a_run_that_stops_short_of_a_line() {
    // for a line the run picks its end point by the same distance
    let start = ll(50.0, -5.0);
    let end = gc_destination(start, 0.0, 60.0);
    let w = uniform_wind(6.0, 90.0, 4);
    let line = isochrone::run::End::Line {
        a: gc_destination(end, 270.0, 5.0),
        b: gc_destination(end, 90.0, 5.0),
        forward_deg: 0.0,
    };
    let req = request(start, end, config(start, end)).with_end(line);
    let mut t = Tracks::default();
    let out = route(&req, &w, &NoHazards, &mut t).expect("a run");
    assert!(
        matches!(out.finish, Finish::ForecastEnded { .. }),
        "{:?}",
        out.finish
    );
    let way = &t.seen.last().expect("ways").1;
    let route_at: Vec<LatLon> = out.route.iter().map(|p| p.at).collect();
    assert_eq!(way, &route_at);
}
