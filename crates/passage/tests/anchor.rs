// SPDX-License-Identifier: GPL-3.0-or-later
//! Waiting at anchor, on made-up banks.

mod common;

use common::charts::{Box4, TestCharts, ll, near_nm};
use common::go::{go, hours};
use common::sky::{Ctl, HOUR_MS, T0};
use common::tide::{Tide, tidal_boat};
use isochrone::geo::LatLon;
use isochrone::hazards::{CheckOptions, Hazards, MaskRequest, Segment, SegmentCheck, SegmentClass};
use isochrone::mask::Mask;
use isochrone::motion::{Limits, Motion};
use isochrone::result::{Finish, Outcome, RoutePoint};
use isochrone::run::Request;
use isochrone::weather::{Coverage, Waves, Weather};
use passage::{BlockCache, Chart, KeptBlocks, Proved, Unproved, Wait, prove_with, route_limited};

const SAFE_M: f64 = 3.0;
const DEEPEST_M: f64 = 15.0;

/// Everywhere within 40 nm of the middle of the way is `depth_m` deep.
fn bank(depth_m: f64) -> TestCharts {
    let mut c = TestCharts::open();
    c.banks.push((ll(15.0, 65.3), 40.0, depth_m));
    c
}

/// They leave three hours after the tide turned fair.
const LEAVE: i64 = T0 + 3 * HOUR_MS;

/// A light wind from ahead, and 3 kn of tide that turns every 6.2 hours:
/// when foul it carries the boat back.
fn foul_tide() -> Tide {
    Tide {
        current_kn: 3.0,
        ..Tide::still(90.0, 4.0)
    }
}

/// 23 nm east.
fn trip(anchor: bool) -> Request {
    let mut cfg = tidal_boat();
    cfg.hazard.min_depth_m = SAFE_M;
    cfg.anchor_deepest_m = anchor.then_some(DEEPEST_M);
    Request::new(ll(15.0, 65.0), ll(15.0, 65.4), LEAVE, cfg)
}

/// Where and from when to when it lies at anchor.
fn waits(out: &Outcome) -> Vec<(LatLon, i64, i64)> {
    out.route
        .windows(2)
        .filter(|w| w[1].anchored)
        .map(|w| (w[1].at, w[0].time_ms, w[1].time_ms))
        .collect()
}

/// Every wait keeps both chart rules, by the exact check.
fn anchorages_hold(charts: &TestCharts, out: &Outcome) {
    let ask = |at, min_depth_m, clearance_m| {
        let o = CheckOptions {
            min_depth_m,
            clearance_m,
        };
        charts.check_segments(&[Segment { from: at, to: at }], &o)[0].class
    };
    for (at, from, to) in waits(out) {
        assert_eq!(ask(at, SAFE_M, 5.0 * DEEPEST_M), SegmentClass::Clear);
        assert_eq!(ask(at, DEEPEST_M, 0.0), SegmentClass::Shallow);
        assert!(to - from >= HOUR_MS / 2, "{} min", (to - from) / 60_000);
    }
}

#[test]
fn waits_out_a_foul_tide() {
    let (charts, sky) = (bank(8.0), foul_tide());
    let (off, _, _) = go(&trip(false), &sky, &charts);
    let (on, tally, s) = go(&trip(true), &sky, &charts);
    println!(
        "{:.2} h without, {:.2} h with, {:?}, {s:.1} s {tally:?}",
        hours(&off, LEAVE),
        hours(&on, LEAVE),
        waits(&on),
    );
    assert_eq!(on.finish, Finish::Reached);
    assert!(waits(&off).is_empty());
    assert!(hours(&on, LEAVE) < hours(&off, LEAVE) - 1.0);
    assert!(!waits(&on).is_empty());
    assert_eq!(tally.anchored_runs, 1);
    anchorages_hold(&charts, &on);
}

#[test]
fn reaches_what_the_tide_makes_impossible() {
    let charts = bank(8.0);
    // without a wait it takes longer than the forecast lasts
    let sky = Tide {
        hours: 15.0,
        ..foul_tide()
    };
    let (off, _, _) = go(&trip(false), &sky, &charts);
    let (on, tally, s) = go(&trip(true), &sky, &charts);
    println!(
        "{:?} without, {:?} with, {s:.1} s {tally:?}",
        off.finish, on.finish
    );
    assert!(off.arrival_ms.is_none());
    assert_eq!(on.finish, Finish::Reached);
    assert!(!waits(&on).is_empty());
    anchorages_hold(&charts, &on);
}

/// No wait, and the very route there is without the setting.
fn no_wait(charts: &TestCharts, sky: &dyn Weather) {
    let (off, _, _) = go(&trip(false), sky, charts);
    assert_eq!(off.finish, Finish::Reached);
    let (on, tally, s) = go(&trip(true), sky, charts);
    println!("{s:.1} s {tally:?}");
    assert_eq!(tally.anchored_runs, 1);
    assert_eq!(waits(&on), []);
    assert_eq!(on.route, off.route);
}

#[test]
fn no_wait_where_it_is_too_deep() {
    no_wait(&bank(20.0), &foul_tide());
}

#[test]
fn no_wait_on_unknown_depth() {
    let mut charts = bank(8.0);
    charts.uncharted.push(Box4(14.0, 64.0, 16.0, 67.0));
    no_wait(&charts, &foul_tide());
}

/// Charts whose mask sees no rock where the exact check finds one in the
/// swing.
struct Unseen(TestCharts);

impl Hazards for Unseen {
    fn check_segments(&self, segments: &[Segment], o: &CheckOptions) -> Vec<SegmentCheck> {
        let mut out = self.0.check_segments(segments, o);
        for (s, c) in segments.iter().zip(&mut out) {
            if s.from == s.to && o.clearance_m >= 5.0 * DEEPEST_M {
                c.class = SegmentClass::Land;
                c.first_failure = Some(s.from);
            }
        }
        out
    }
    fn mask(&self, q: &MaskRequest) -> Option<Mask> {
        self.0.mask(q)
    }
}

#[test]
fn no_wait_with_a_rock_in_the_swing() {
    let (charts, sky) = (Unseen(bank(8.0)), foul_tide());
    let run = |anchor| {
        let kept = BlockCache::new();
        let under = KeptBlocks {
            inner: &charts,
            kept: &kept,
        };
        let req = trip(anchor);
        route_limited(&req, &sky, &under, &kept, false, &mut Ctl::default())
            .expect("an outcome")
            .0
    };
    let (off, on) = (run(false), run(true));
    assert_eq!(off.finish, Finish::Reached);
    assert_eq!(waits(&on), []);
    assert_eq!(on.route, off.route);
}

#[test]
fn the_anchorage_is_checked_to_the_swing() {
    let mut charts = bank(8.0);
    let at = ll(15.0009, 65.3005);
    let check = |charts: &TestCharts| {
        let o = CheckOptions {
            min_depth_m: SAFE_M,
            clearance_m: 0.0,
        };
        let mut chart = Chart::new(charts, o, false);
        (
            chart.may_anchor(at, DEEPEST_M),
            chart.anchorage(at, DEEPEST_M).expect("answered"),
        )
    };
    assert_eq!(check(&charts), (true, true));
    // 66 m north, in the next cell
    charts.rocks.push((ll(15.0015, 65.3005), 0.001));
    assert_eq!(check(&charts), (true, false));
    // a wreck in deep water is shallow enough at its very place only
    let mut wreck = TestCharts::open();
    wreck.banks.push((at, 0.01, 8.0));
    assert_eq!(check(&wreck), (true, false));
}

/// Two legs north with a wait between, `for_ms` after the boat gets there.
fn proved(charts: &TestCharts, sky: &dyn Weather, for_ms: i64) -> Result<Proved, Unproved> {
    let mut cfg = trip(true).config;
    let way = [ll(15.0, 65.0), ll(15.05, 65.0), ll(15.1, 65.0)];
    cfg.set_route(way[0], way[2]);
    cfg.max_true_wind_kn = 20.0;
    let motion = Motion::new(&cfg, sky, Limits::Walls);
    let options = CheckOptions {
        min_depth_m: SAFE_M,
        clearance_m: 0.0,
    };
    let mut chart = Chart::new(charts, options, false);
    let prove = |waits: &[Wait], chart: &mut Chart| {
        prove_with(&way, waits, Some(DEEPEST_M), LEAVE, &motion, chart)
    };
    let there = prove(&[], &mut chart)?.legs()[0].sailed.arrival_ms;
    let wait = Wait {
        point: 1,
        leave_ms: there + for_ms,
    };
    prove(&[wait], &mut chart)
}

#[test]
fn the_proof_holds_a_wait_to_the_rules() {
    let (shallow, sky) = (bank(8.0), Tide::still(90.0, 10.0));
    let lies = proved(&shallow, &sky, HOUR_MS).expect("a wait");
    assert_eq!(lies.waits().len(), 1);
    assert_eq!(lies.legs()[1].depart_ms, lies.waits()[0].leave_ms);
    assert_eq!(
        lies.waits()[0].leave_ms - lies.legs()[0].sailed.arrival_ms,
        HOUR_MS
    );
    // under half an hour is no wait
    let goes = proved(&shallow, &sky, 29 * 60_000).expect("no wait");
    assert!(goes.waits().is_empty());
    assert_eq!(goes.legs()[1].depart_ms, goes.legs()[0].sailed.arrival_ms);
    let refused = |r: Result<Proved, Unproved>| matches!(r, Err(Unproved::NoAnchor { .. }));
    // too deep
    assert!(refused(proved(&bank(20.0), &sky, HOUR_MS)));
    // a gale in the middle of it, though not at its ends
    let gale = Gale {
        under: Tide::still(90.0, 10.0),
        area: Box4(14.0, 64.0, 16.0, 67.0),
        from_h: 5,
        to_h: 6,
    };
    assert!(refused(proved(&shallow, &gale, 5 * HOUR_MS)));
    // the forecast ends in it
    let short = Tide {
        hours: 7.0,
        ..Tide::still(90.0, 10.0)
    };
    assert!(refused(proved(&shallow, &short, 6 * HOUR_MS)));
}

/// [`foul_tide`] with a gale in a box from `from_h` to `to_h`.
struct Gale {
    under: Tide,
    area: Box4,
    from_h: i64,
    to_h: i64,
}

impl Gale {
    fn holds(&self, at: LatLon) -> bool {
        let Box4(south, west, north, east) = self.area;
        (south..=north).contains(&at.lat_deg) && (west..=east).contains(&at.lon_deg)
    }
}

impl Weather for Gale {
    fn wind(&self, at: LatLon, t_ms: i64) -> Option<(f64, f64)> {
        let (u, v) = self.under.wind(at, t_ms)?;
        let when = T0 + self.from_h * HOUR_MS..=T0 + self.to_h * HOUR_MS;
        let by = if self.holds(at) && when.contains(&t_ms) {
            8.0
        } else {
            1.0
        };
        Some((u * by, v * by))
    }
    fn current(&self, at: LatLon, t_ms: i64) -> Option<(f64, f64)> {
        self.under.current(at, t_ms)
    }
    fn waves(&self, at: LatLon, t_ms: i64) -> Option<Waves> {
        self.under.waves(at, t_ms)
    }
    fn covers(&self, t_ms: i64, c: bool) -> Coverage {
        self.under.covers(t_ms, c)
    }
}

#[test]
fn no_wait_in_a_gale() {
    let charts = bank(8.0);
    // where and when the boat would else lie
    let sky = Gale {
        under: foul_tide(),
        area: Box4(14.5, 65.25, 15.5, 65.36),
        from_h: 8,
        to_h: 9,
    };
    let mut req = trip(true);
    req.config.max_true_wind_kn = 20.0;
    let (out, tally, s) = go(&req, &sky, &charts);
    println!("{:?} {:?} {s:.1} s {tally:?}", out.finish, waits(&out));
    assert_eq!(out.finish, Finish::Reached);
    assert!(!waits(&out).is_empty());
    for (at, from, to) in waits(&out) {
        let calm = to < T0 + 8 * HOUR_MS || from > T0 + 9 * HOUR_MS;
        assert!(calm || !sky.holds(at), "{at:?}");
    }
    anchorages_hold(&charts, &out);
}

#[test]
fn good_wind_is_the_same_route() {
    let charts = bank(8.0);
    let sky = Tide::still(0.0, 14.0);
    let (off, _, _) = go(&trip(false), &sky, &charts);
    let (on, tally, _) = go(&trip(true), &sky, &charts);
    assert_eq!(on.route, off.route);
    assert_eq!(on.arrival_ms, off.arrival_ms);
    assert_eq!(tally.anchored_runs, 0);
}

#[test]
fn the_forecast_ends_in_a_wait() {
    let charts = bank(8.0);
    // the tide stays foul past its end
    let sky = Tide {
        hours: 9.0,
        ..foul_tide()
    };
    let (out, tally, s) = go(&trip(true), &sky, &charts);
    println!("{:?} {:?} {s:.1} s {tally:?}", out.finish, waits(&out));
    assert!(matches!(out.finish, Finish::ForecastEnded { .. }));
    assert_eq!(out.arrival_ms, None);
    let end = T0 + 9 * HOUR_MS;
    assert!(out.route.iter().all(|p| p.time_ms <= end));
    assert_eq!(tally.anchored_runs, 1);
    anchorages_hold(&charts, &out);
}

/// Too much wind at these longitudes, right across.
const GALES: [(f64, f64); 2] = [(64.9, 65.02), (65.33, 65.37)];

struct Gales(Tide);

impl Weather for Gales {
    fn wind(&self, at: LatLon, t_ms: i64) -> Option<(f64, f64)> {
        let (u, v) = self.0.wind(at, t_ms)?;
        let inside = |&(w, e): &(f64, f64)| (w..=e).contains(&at.lon_deg);
        let by = if GALES.iter().any(inside) { 6.0 } else { 1.0 };
        Some((u * by, v * by))
    }
    fn current(&self, at: LatLon, t_ms: i64) -> Option<(f64, f64)> {
        self.0.current(at, t_ms)
    }
    fn waves(&self, at: LatLon, t_ms: i64) -> Option<Waves> {
        self.0.waves(at, t_ms)
    }
    fn covers(&self, t_ms: i64, c: bool) -> Coverage {
        self.0.covers(t_ms, c)
    }
}

/// The pairs of a wait, and legs numbered by route points after it.
#[test]
fn points_and_legs_match_after_a_wait() {
    let charts = bank(8.0);
    // a gale at the start, so that only a way over the limits is looked
    // for, and another right across it near the end
    let sky = Gales(foul_tide());
    let mut req = trip(true);
    req.config.max_true_wind_kn = 20.0;
    let kept = BlockCache::new();
    let under = KeptBlocks {
        inner: &charts,
        kept: &kept,
    };
    let (out, limited) =
        route_limited(&req, &sky, &under, &kept, true, &mut Ctl::default()).expect("an outcome");
    assert_eq!(out.finish, Finish::Reached);
    assert!(!waits(&out).is_empty());
    anchorages_hold(&charts, &out);
    let pair = |a: &RoutePoint, b: &RoutePoint| {
        assert_eq!(a.at, b.at);
        assert!(a.leg.is_none() && b.leg.is_some() && b.time_ms > a.time_ms);
    };
    for (i, w) in out.route.windows(2).enumerate() {
        assert_eq!(w[1].depth as usize, i + 1);
        if w[1].anchored {
            pair(&w[0], &w[1]);
        } else {
            let leg = w[0].leg.expect("a leg");
            let took = (w[1].time_ms - w[0].time_ms) as f64 / 1000.0;
            assert_eq!(leg.dt_s, took);
            assert!(near_nm(w[0].at, w[1].at) > 0.0);
        }
    }
    let legs = out.route_check.as_ref().expect("checked").legs;
    assert_eq!(legs as usize, out.route.len() - 1);
    let over = limited.over.expect("over the limit");
    for (i, w) in out.route.windows(2).enumerate() {
        let listed = over.legs.contains(&(i as u32));
        let (from, to) = (w[0].at.lon_deg, w[1].at.lon_deg);
        let within = |&(w, e): &(f64, f64)| from > w + 0.001 && from < e - 0.001;
        let clear = |&(w, e): &(f64, f64)| from.max(to) < w - 0.01 || from.min(to) > e + 0.01;
        // a leg from within a gale is listed, and one clear of both is not
        if w[0].leg.is_some() && GALES.iter().any(within) {
            assert!(listed, "leg {i}");
        }
        if w[0].leg.is_none() || GALES.iter().all(clear) {
            assert!(!listed, "leg {i}");
        }
    }
    // and one of them comes after the wait
    let first = out.route.iter().position(|p| p.anchored).expect("a wait");
    assert!(over.legs.iter().any(|&i| i as usize >= first));
}

/// A good wind, and a gale right across that never ends.
struct Wall;

impl Weather for Wall {
    fn wind(&self, at: LatLon, t_ms: i64) -> Option<(f64, f64)> {
        let u = if at.lon_deg > 65.5 { -25.0 } else { -7.0 };
        (self.covers(t_ms, false) == Coverage::Covered).then_some((u, 0.0))
    }
    fn current(&self, _: LatLon, _: i64) -> Option<(f64, f64)> {
        None
    }
    fn waves(&self, _: LatLon, _: i64) -> Option<Waves> {
        None
    }
    fn covers(&self, t_ms: i64, _: bool) -> Coverage {
        if t_ms <= T0 + 15 * HOUR_MS {
            Coverage::Covered
        } else {
            Coverage::After
        }
    }
}

/// The sketch may wait anywhere, so each one costs far more than without.
#[test]
fn a_way_that_no_wait_opens_is_soon_given_up() {
    let run = |anchor| {
        let mut req = trip(anchor);
        req.end = isochrone::run::End::Point(ll(15.0, 65.8));
        req.config.max_true_wind_kn = 30.0;
        let (out, tally, s) = go(&req, &Wall, &bank(8.0));
        println!("{s:.1} s {tally:?}");
        assert_ne!(out.finish, Finish::Reached);
        (tally.sketches, out.work.candidates)
    };
    let (without, with) = (run(false), run(true));
    assert!(with.0 <= without.0 + 2, "{without:?}, then {with:?}");
    assert!(
        with.1 <= (3 * without.1).max(without.1 + 100_000),
        "{without:?}, then {with:?}"
    );
}
