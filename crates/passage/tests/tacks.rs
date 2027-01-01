// SPDX-License-Identifier: GPL-3.0-or-later
//! Tacks and gybes: drawn, sailable and checked.

mod common;

use common::charts::{Box4, Channel, TestCharts, ll, near_nm};
use common::sail::sail;
use common::sky::{Ctl, Sky, T0, boat};
use isochrone::geo::LatLon;
use isochrone::hazards::CheckOptions;
use isochrone::motion::{Helm, Limits, Motion};
use isochrone::result::Finish;
use isochrone::run::Request;
use isochrone::weather::{Coverage, Waves, Weather};
use passage::{BlockCache, Chart, KeptBlocks, Mended, mend, prove, route_counted, tack};

const NONE: Helm = Helm {
    twa_deg: None,
    polar: None,
};
const A: LatLon = LatLon {
    lat_deg: 15.0,
    lon_deg: 65.0,
};
// 11.6 nm east of A
const B: LatLon = LatLon {
    lat_deg: 15.0,
    lon_deg: 65.2,
};

fn chart(c: &TestCharts) -> Chart<'_> {
    let options = CheckOptions {
        min_depth_m: 2.0,
        clearance_m: 50.0,
    };
    let mut chart = Chart::new(c, options, false);
    chart.ends(A, B);
    chart
}

/// Mend the straight line, and hold the result to all the rules.
fn mended(charts: &TestCharts, sky: &dyn Weather, a: LatLon, b: LatLon) -> (Vec<LatLon>, u32) {
    let cfg = boat();
    let motion = Motion::new(&cfg, sky, Limits::Walls);
    let mut chart = chart(charts);
    let Mended::Route(route) = mend(&[a, b], T0, &motion, &mut chart).unwrap() else {
        panic!("shut")
    };
    let (_, turns) = sail(&motion, &route).expect("every leg");
    let proved = prove(&route, T0, &motion, &mut chart).expect("proved");
    assert_eq!(charts.touches(proved.points()), None);
    assert_eq!((route[0], *route.last().unwrap()), (a, b));
    println!(
        "{} boards, {turns} turns, {:.2} h, {} mask and {} exact calls",
        route.len() - 1,
        (proved.arrival_ms() - T0) as f64 / 3.6e6,
        charts.masks.borrow().len(),
        charts.checks.borrow().len() - 1,
    );
    (route, turns)
}

fn none(charts: &TestCharts) {
    let cfg = boat();
    let sky = Sky::steady(90.0, 15.0);
    let motion = Motion::new(&cfg, &sky, Limits::Walls);
    let mut chart = chart(charts);
    assert!(tack(A, B, T0, NONE, &motion, &mut chart).unwrap().is_none());
    assert!(matches!(
        mend(&[A, B], T0, &motion, &mut chart).unwrap(),
        Mended::Shut { .. }
    ));
}

#[test]
fn line_across_land_gives_none() {
    let mut charts = TestCharts::open();
    charts.walls.push(Box4(13.0, 65.09, 17.0, 65.11));
    none(&charts);
}

fn channel(a: LatLon, b: LatLon, width_nm: f64) -> Channel {
    Channel {
        area: Box4(
            a.lat_deg - 1.0,
            a.lon_deg - 0.1,
            a.lat_deg + 1.0,
            b.lon_deg + 0.1,
        ),
        line: vec![
            ll(a.lat_deg, a.lon_deg - 0.2),
            ll(b.lat_deg, b.lon_deg + 0.2),
        ],
        width_nm,
    }
}

#[test]
fn channel_too_narrow_gives_none() {
    let mut charts = TestCharts::open();
    charts.channel = Some(channel(A, B, 0.08));
    none(&charts);
}

#[test]
fn steady_beat_up_a_channel() {
    let b = ll(15.0, 65.43);
    let mut charts = TestCharts::open();
    charts.channel = Some(channel(A, b, 3.2));
    for k in 1..8 {
        let north = if k % 2 == 0 { 0.012 } else { -0.01 };
        charts
            .shoals
            .push((ll(15.0 + north, 65.0 + 0.054 * f64::from(k)), 0.25));
    }
    let (_, turns) = mended(&charts, &Sky::steady(90.0, 15.0), A, b);
    assert!((1..=30).contains(&turns), "{turns}");
}

#[test]
fn dead_downwind_gybes() {
    let charts = TestCharts::open();
    let (route, turns) = mended(&charts, &Sky::steady(270.0, 15.0), A, B);
    assert!(route.len() > 2 && (1..=7).contains(&turns), "{turns}");
}

#[test]
fn boards_end_at_the_chart() {
    let mut charts = TestCharts::open();
    // water only from 0.6 nm south of the line to 0.9 nm north of it
    charts.walls.push(Box4(15.015, 64.5, 15.5, 65.7));
    charts.walls.push(Box4(14.5, 64.5, 14.99, 65.7));
    let (route, _) = mended(&charts, &Sky::steady(90.0, 15.0), A, B);
    let near = |edge: f64| {
        route
            .iter()
            .any(|p| near_nm(*p, ll(edge, p.lon_deg)) < 0.12)
    };
    assert!(near(15.015) && near(14.99), "{route:?}");
}

/// Wind from the east that backs 35 degrees after half an hour.
struct Shift;

impl Weather for Shift {
    fn wind(&self, _: LatLon, t_ms: i64) -> Option<(f64, f64)> {
        let from: f64 = if t_ms - T0 < 1_800_000 { 90.0 } else { 55.0 };
        let ms = 15.0 * 1.852 / 3.6;
        Some((-ms * from.to_radians().sin(), -ms * from.to_radians().cos()))
    }
    fn current(&self, _: LatLon, _: i64) -> Option<(f64, f64)> {
        None
    }
    fn waves(&self, _: LatLon, _: i64) -> Option<Waves> {
        None
    }
    fn covers(&self, _: i64, _: bool) -> Coverage {
        Coverage::Covered
    }
}

#[test]
fn wind_turns_on_a_board() {
    mended(&TestCharts::open(), &Shift, A, B);
}

fn legs_all_sail(sky: &Sky, a: LatLon, b: LatLon, charts: &TestCharts) {
    let kept = BlockCache::new();
    let under = KeptBlocks {
        inner: charts,
        kept: &kept,
    };
    let req = Request::new(a, b, T0, boat());
    let (out, tally) = route_counted(&req, sky, &under, &kept, &mut Ctl::default());
    let out = out.expect("an outcome");
    println!(
        "{tally:?} {} mask and {} exact calls",
        charts.masks.borrow().len(),
        charts.checks.borrow().len()
    );
    assert_eq!(out.finish, Finish::Reached);
    let path: Vec<LatLon> = out.route.iter().map(|p| p.at).collect();
    let cfg = boat();
    let motion = Motion::new(&cfg, sky, Limits::Walls);
    assert!(sail(&motion, &path).is_ok());
    assert_eq!(charts.touches(&path), None);
}

#[test]
fn hormuz_wind_has_no_unsailable_slice() {
    let mut charts = TestCharts::open();
    charts.coast = true;
    let sky = Sky {
        from_deg: 300.0,
        kn: 15.0,
        swing_deg: 25.0,
        hours: 2000.0,
    };
    legs_all_sail(&sky, ll(25.9, 57.0), ll(26.4, 55.9), &charts);
}

#[test]
fn motor_goes_straight_in_light_wind_and_tacks_in_a_good_one() {
    let mut cfg = boat();
    cfg.use_motor = true;
    cfg.motor_speed_kn = 6.0;
    cfg.motor_speed_threshold_kn = 4.0;
    let charts = TestCharts::open();
    let mut chart = chart(&charts);
    let good = Sky::steady(90.0, 15.0);
    let motion = Motion::new(&cfg, &good, Limits::Walls);
    let Mended::Route(route) = mend(&[A, B], T0, &motion, &mut chart).unwrap() else {
        panic!("shut")
    };
    assert!(route.len() > 2);
    let light = Sky::steady(90.0, 3.0);
    let motion = Motion::new(&cfg, &light, Limits::Walls);
    let Mended::Route(route) = mend(&[A, B], T0, &motion, &mut chart).unwrap() else {
        panic!("shut")
    };
    assert_eq!(route, [A, B]);
}

/// Wind on the beam, with narrow strips of a gale across the way: narrower
/// than a step of the search, which looks at three places of each.
struct Bands;

impl Weather for Bands {
    fn wind(&self, at: LatLon, _: i64) -> Option<(f64, f64)> {
        let gale = (at.lon_deg * 60.0 - 2.0).rem_euclid(5.0) < 0.15;
        let ms = if gale { 45.0 } else { 14.0 } * 1.852 / 3.6;
        Some((0.0, -ms))
    }
    fn current(&self, _: LatLon, _: i64) -> Option<(f64, f64)> {
        None
    }
    fn waves(&self, _: LatLon, _: i64) -> Option<Waves> {
        None
    }
    fn covers(&self, _: i64, _: bool) -> Coverage {
        Coverage::Covered
    }
}

#[test]
fn a_shut_stretch_starts_a_new_round() {
    let b = ll(15.0, 68.4);
    let charts = TestCharts::open();
    let kept = BlockCache::new();
    let under = KeptBlocks {
        inner: &charts,
        kept: &kept,
    };
    let mut cfg = boat();
    cfg.max_true_wind_kn = 30.0;
    let req = Request::new(A, b, T0, cfg.clone());
    let (out, tally) = route_counted(&req, &Bands, &under, &kept, &mut Ctl::default());
    let out = out.expect("an outcome");
    println!("{tally:?} {:?}", out.finish);
    assert!(tally.unheld > 0 && tally.fine > 1, "{tally:?}");
    if out.finish == Finish::Reached {
        let path: Vec<LatLon> = out.route.iter().map(|p| p.at).collect();
        assert!(sail(&Motion::new(&cfg, &Bands, Limits::Walls), &path).is_ok());
    } else {
        assert!(out.route.is_empty());
    }
}

/// [`Bands`], with a forecast of two hours.
struct ShortBands;

impl Weather for ShortBands {
    fn wind(&self, at: LatLon, t_ms: i64) -> Option<(f64, f64)> {
        Bands.wind(at, t_ms)
    }
    fn current(&self, _: LatLon, _: i64) -> Option<(f64, f64)> {
        None
    }
    fn waves(&self, _: LatLon, _: i64) -> Option<Waves> {
        None
    }
    fn covers(&self, t_ms: i64, _: bool) -> Coverage {
        if t_ms <= T0 + 7_200_000 {
            Coverage::Covered
        } else {
            Coverage::After
        }
    }
}

/// A gale on the way is a gale, however soon the forecast ends after it.
#[test]
fn a_limit_near_the_forecasts_end_is_not_its_end() {
    let b = ll(15.0, 68.4);
    let charts = TestCharts::open();
    let mut chart = chart(&charts);
    let mut cfg = boat();
    cfg.max_true_wind_kn = 30.0;
    let motion = Motion::new(&cfg, &ShortBands, Limits::Walls);
    let mended = mend(&[A, b], T0, &motion, &mut chart).unwrap();
    assert!(matches!(mended, Mended::Shut { .. }), "{mended:?}");
    // with no limit in the way the forecast's end is what stops it
    cfg.max_true_wind_kn = 60.0;
    let motion = Motion::new(&cfg, &ShortBands, Limits::Walls);
    let mended = mend(&[A, b], T0, &motion, &mut chart).unwrap();
    assert!(matches!(mended, Mended::Cut(_)), "{mended:?}");
}

/// A whole trip straight into or away from the wind: how many of its points
/// are tacks or gybes, each leg proved again.
fn turns(wind_from_deg: f64, tack_s: f64, gybe_s: f64) -> usize {
    let mut cfg = boat();
    cfg.tacking_time_s = tack_s;
    cfg.jibing_time_s = gybe_s;
    let sky = Sky::steady(wind_from_deg, 15.0);
    let charts = TestCharts::open();
    let kept = BlockCache::new();
    let under = KeptBlocks {
        inner: &charts,
        kept: &kept,
    };
    let req = Request::new(A, B, T0, cfg.clone());
    let (out, _) = route_counted(&req, &sky, &under, &kept, &mut Ctl::default());
    let out = out.expect("an outcome");
    assert!(matches!(out.finish, Finish::Reached));
    let motion = Motion::new(&cfg, &sky, Limits::Walls);
    let points: Vec<LatLon> = out.route.iter().map(|p| p.at).collect();
    sail(&motion, &points).expect("every leg");
    out.route.iter().filter(|p| p.tacked || p.jibed).count()
}

#[test]
fn a_slow_tack_means_fewer_tacks() {
    // B is due east of A: a dead beat
    let (quick, slow) = (turns(90.0, 60.0, 60.0), turns(90.0, 600.0, 60.0));
    assert!(slow >= 1 && slow < quick, "{slow} against {quick}");
    assert_eq!(turns(90.0, 60.0, 600.0), quick);
}

#[test]
fn a_slow_gybe_means_fewer_gybes() {
    // a dead run
    let (quick, slow) = (turns(270.0, 60.0, 60.0), turns(270.0, 60.0, 600.0));
    assert!(slow >= 1 && slow < quick, "{slow} against {quick}");
    assert_eq!(turns(270.0, 600.0, 60.0), quick);
}
