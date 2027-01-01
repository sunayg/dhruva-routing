// SPDX-License-Identifier: GPL-3.0-or-later
//! "No way" is said soon.

mod common;

use common::charts::{Box4, Channel, TestCharts, ll};
use common::go::{go, sound};
use common::sky::T0;
use common::tide::{Tide, tidal_boat};
use isochrone::geo::{gc_destination, gc_distance_nm};
use isochrone::position::DataMask;
use isochrone::result::{Finish, Outcome, RoutePoint};
use isochrone::run::Request;

fn narrows(width_nm: f64) -> TestCharts {
    let mut c = TestCharts::open();
    c.channel = Some(Channel {
        area: Box4(14.9, 65.0, 15.1, 65.03),
        line: vec![ll(15.0, 64.99), ll(15.0, 65.04)],
        width_nm,
    });
    c
}

fn run(charts: &TestCharts, from_deg: f64) -> Outcome {
    let mut cfg = tidal_boat();
    cfg.hazard.min_depth_m = 10.0;
    let req = Request::new(ll(15.0, 65.04), ll(15.0, 64.99), T0, cfg);
    go(&req, &Tide::still(from_deg, 12.0), charts).0
}

/// The route as one number: places to about 0.1 m, and times in ms.
fn print_of(out: &Outcome) -> u64 {
    let places = out.route.iter().flat_map(|p| {
        let deg = |d: f64| (d * 1e6).round() as i64;
        [deg(p.at.lat_deg), deg(p.at.lon_deg), p.time_ms]
    });
    places.fold(0xcbf2_9ce4_8422_2325, |h, v| {
        (h ^ v as u64).wrapping_mul(0x0100_0000_01b3)
    })
}

/// Asking many legs in one call saves calls and changes no route: the
/// first number is that of the route found by asking one leg at a time. (The
/// second was 76 min later while a refused leg shut the channel itself.)
#[test]
fn a_channel_too_narrow_to_beat_up() {
    for (width_nm, route, calls) in [
        (0.4, 0xddf1402b96989aa, 40),
        (0.15, 0x7fd68531fad06f82, 260),
    ] {
        let charts = narrows(width_nm);
        let out = run(&charts, 270.0);
        assert_eq!(out.finish, Finish::Reached, "{width_nm} nm");
        println!(
            "beat {width_nm}: {} calls, {} s, route {:#x}",
            charts.calls(),
            (out.route.last().unwrap().time_ms - T0) / 1000,
            print_of(&out)
        );
        assert_eq!(print_of(&out), route, "{width_nm} nm");
        assert!(charts.calls() <= calls, "{width_nm} nm: {}", charts.calls());
    }
}

/// A closed basin is answered in few calls: the app answers 100 a second.
#[test]
fn a_basin_with_no_mouth() {
    let mut c = TestCharts::open();
    let b = |s, w, n, e| Box4(s, w, n, e);
    c.walls = vec![
        b(14.99, 65.03, 14.9905, 65.05),
        b(15.0095, 65.03, 15.01, 65.05),
        b(14.99, 65.03, 15.01, 65.0303),
        b(14.99, 65.0497, 15.01, 65.05),
    ];
    let out = run(&c, 270.0);
    assert_ne!(out.finish, Finish::Reached);
    println!("basin: {} calls", c.calls());
    assert!(c.calls() < 650, "{}", c.calls());
}

/// With the distance off kept on both sides, a bent channel leaves 40 to
/// 70 m: less than the cells of the harbour steps. There is a way, by sail
/// too, before the wind and against it.
#[test]
fn a_bent_channel_narrower_than_the_harbour_steps() {
    const OFF_M: f64 = 185.2;
    let bends = [
        ll(15.0, 65.0),
        ll(15.018, 65.0007),
        ll(15.024, 64.9982),
        ll(15.0257, 65.0011),
        ll(15.0295, 65.0058),
    ];
    // (the last two leave no room for boards a boat can sail)
    for (room_nm, wind_from_deg, by_motor) in [
        (0.04, 225.0, false),
        (0.04, 50.0, true),
        (0.02, 225.0, true),
    ] {
        let mut charts = TestCharts::open();
        charts.channel = Some(Channel {
            area: Box4(15.011, 64.9, 15.07, 65.1),
            line: bends.to_vec(),
            width_nm: 2.0 * OFF_M / 1852.0 + room_nm,
        });
        let mut cfg = tidal_boat();
        cfg.hazard.min_depth_m = 10.0;
        cfg.hazard.clearance_m = OFF_M;
        let mut req = Request::new(bends[0], bends[4], T0, cfg);
        let sky = Tide::still(wind_from_deg, 12.0);
        let (out, tally, s) = go(&req, &sky, &charts);
        println!(
            "{room_nm} nm: {s:.1} s, {} calls, {tally:?}",
            charts.calls()
        );
        let needed = |p: &RoutePoint| DataMask(p.data_mask).contains(DataMask::MOTOR_NEEDED);
        assert_eq!(out.route.iter().any(needed), by_motor);
        req.config.motor_past_range = by_motor;
        sound(&req, &sky, &charts, &out);
        assert!(charts.calls() < 750, "{}", charts.calls());
    }
}

/// Two rocks leave 8 m once the distance off is kept, on a course 170
/// degrees off the wind: past the downwind limit, and no room to gybe. The
/// boat motors there, and nowhere else.
#[test]
fn a_gap_past_the_downwind_limit_is_motored() {
    const OFF_M: f64 = 185.2;
    let bends = [
        ll(50.3054, -30.1750),
        ll(50.3236, -30.1739),
        ll(50.3295, -30.1777),
        ll(50.3312, -30.1732),
        ll(50.3350, -30.1660),
    ];
    let mut charts = TestCharts::open();
    charts.channel = Some(Channel {
        area: Box4(50.317, -30.25, 50.37, -30.10),
        line: bends.to_vec(),
        width_nm: 0.2 + 400.0 / 1852.0,
    });
    let gap = gc_destination(bends[2], 59.0, 0.17);
    // (a row of them: a boat cannot cross the gap at a slant)
    for along_nm in [-0.06, -0.03, 0.0, 0.03, 0.06] {
        let at = gc_destination(gap, 59.0, along_nm);
        for side_deg in [149.0, -31.0] {
            let off_nm = 0.03 + (OFF_M + 4.0) / 1852.0;
            let rock = gc_destination(at, side_deg, off_nm);
            charts.rocks.push((rock, 0.03));
        }
    }
    let mut cfg = tidal_boat();
    cfg.hazard.min_depth_m = 10.0;
    cfg.hazard.clearance_m = OFF_M;
    let mut req = Request::new(bends[0], bends[4], T0, cfg);
    let sky = Tide::still(225.0, 12.0);
    let (out, tally, s) = go(&req, &sky, &charts);
    println!("gap: {s:.1} s, {} calls, {tally:?}", charts.calls());
    req.config.motor_past_range = true;
    sound(&req, &sky, &charts, &out);
    assert!(charts.calls() < 500, "{}", charts.calls());
    // and the route says where: at the gap, and not much more
    let needed = |p: &RoutePoint| DataMask(p.data_mask).contains(DataMask::MOTOR_NEEDED);
    let legs = || out.route.windows(2).filter(|w| needed(&w[1]));
    let motored_nm: f64 = legs().map(|w| gc_distance_nm(w[0].at, w[1].at)).sum();
    println!("motored {motored_nm:.3} nm of {} legs", out.route.len() - 1);
    assert!(motored_nm > 0.01 && motored_nm < 0.5, "{motored_nm} nm");
    assert!(legs().any(|w| gc_distance_nm(w[0].at, gap) < 0.3));
}
