// SPDX-License-Identifier: GPL-3.0-or-later
//! Strong tide.

mod common;

use common::charts::{Box4, TestCharts, ll};
use common::go::{go, hours, sound};
use common::sky::{Ctl, HOUR_MS, T0};
use common::tide::{Tide, tidal_boat};
use isochrone::motion::{Helm, LegEnd, Limits, Motion};
use isochrone::result::Finish;
use isochrone::run::{Request, route};

/// 3 nm of water between two capes, 16 nm long.
fn strait() -> TestCharts {
    let mut c = TestCharts::open();
    c.walls.push(Box4(13.5, 65.35, 14.975, 65.65));
    c.walls.push(Box4(15.025, 65.35, 16.5, 65.65));
    c
}

/// 4 kn through the strait, 1 kn outside.
fn stream() -> Tide {
    Tide {
        current_kn: 4.0,
        race: Some((Box4(14.9, 65.3, 15.1, 65.7), 1.0)),
        ..Tide::still(190.0, 12.0)
    }
}

#[test]
fn waits_for_the_tide_by_going_slower_round() {
    let (charts, sky) = (strait(), stream());
    let mut worst: f64 = 0.0;
    for leave in [0.0, 3.1, 6.2, 9.3] {
        let t = T0 + (leave * HOUR_MS as f64) as i64;
        let req = Request::new(ll(15.0, 65.0), ll(15.0, 66.0), t, tidal_boat());
        let started = std::time::Instant::now();
        let classic = route(&req, &sky, &charts, &mut Ctl::default()).expect("classic");
        let classic_s = started.elapsed().as_secs_f64();
        assert_eq!(classic.finish, Finish::Reached);
        let (out, tally, s) = go(&req, &sky, &charts);
        sound(&req, &sky, &charts, &out);
        let (was, is) = (hours(&classic, t), hours(&out, t));
        let motion = Motion::new(&req.config, &sky, Limits::Walls);
        let sailed = |path: &[isochrone::geo::LatLon]| {
            let (mut at_ms, mut helm) = (
                t,
                Helm {
                    twa_deg: None,
                    polar: None,
                },
            );
            for w in path.windows(2) {
                match motion.leg(w[0], w[1], at_ms, 300.0, helm) {
                    LegEnd::Done(s) => (at_ms, helm) = (s.arrival_ms, s.end),
                    _ => return f64::NAN,
                }
            }
            (at_ms - t) as f64 / HOUR_MS as f64
        };
        let theirs: Vec<_> = classic.route.iter().map(|p| p.at).collect();
        // The classic reads the tide once a step, and so may claim a time its
        // own route does not make: sail that route as ours are sailed.
        let really = sailed(&theirs);
        let beat = if really.is_finite() {
            really.max(was)
        } else {
            was
        };
        println!(
            "leave {leave:3.1}: classic claims {was:.3} h, sailed {really:.3} h ({classic_s:.1} s) new {is:.3} h ({:+.2} %), {} points, {} MiB, {s:.1} s {tally:?}",
            (is / was - 1.0) * 100.0,
            out.work.candidates,
            out.work.peak_bytes >> 20,
        );
        worst = worst.max(is / beat);
    }
    assert!(worst <= 1.01, "{worst}");
}

#[test]
fn every_tide_leg_can_be_sailed() {
    let charts = strait();
    // dead ahead and dead astern, with the stream across
    for from in [90.0, 270.0] {
        let sky = Tide {
            current_kn: 3.0,
            set_deg: 20.0,
            ..Tide::still(from, 14.0)
        };
        let req = Request::new(ll(15.0, 65.2), ll(15.0, 65.8), T0, tidal_boat());
        let (out, tally, s) = go(&req, &sky, &charts);
        println!("{from}: {:.2} h {s:.1} s {tally:?}", hours(&out, T0));
        sound(&req, &sky, &charts, &out);
    }
}

#[test]
fn tide_stays_in_budget() {
    let mut charts = TestCharts::open();
    charts.coast = true;
    // 150 nm down a coast, five days of forecast
    let sky = Tide {
        current_kn: 2.0,
        set_deg: 160.0,
        swing_deg: 30.0,
        hours: 120.0,
        ..Tide::still(160.0, 13.0)
    };
    let mut req = Request::new(ll(18.8, 72.4), ll(16.4, 72.9), T0, tidal_boat());
    req.budget_bytes = 160 << 20;
    let (out, tally, s) = go(&req, &sky, &charts);
    println!(
        "{:.2} h, {} points, {} MiB, {s:.1} s {tally:?}",
        hours(&out, T0),
        out.work.candidates,
        out.work.peak_bytes >> 20,
    );
    sound(&req, &sky, &charts, &out);
    assert!(out.work.peak_bytes < 128 << 20);
}

/// A budget too small for the fine steps: coarser ones, not "too big".
#[test]
fn a_search_over_its_points_goes_coarser() {
    let mut charts = TestCharts::open();
    charts.coast = true;
    let sky = Tide {
        current_kn: 2.0,
        set_deg: 160.0,
        swing_deg: 30.0,
        hours: 120.0,
        ..Tide::still(160.0, 13.0)
    };
    let mut req = Request::new(ll(18.8, 72.4), ll(16.4, 72.9), T0, tidal_boat());
    // room for some 24,000 points at a time; the fine steps want 80,000
    req.budget_bytes = 16 << 20;
    let (out, tally, s) = go(&req, &sky, &charts);
    println!(
        "{:.2} h, {} points, {} MiB, {s:.1} s {tally:?}",
        hours(&out, T0),
        out.work.candidates,
        out.work.peak_bytes >> 20,
    );
    sound(&req, &sky, &charts, &out);
    assert!(hours(&out, T0) < 1.03 * 27.35);
}
