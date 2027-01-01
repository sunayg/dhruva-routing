// SPDX-License-Identifier: GPL-3.0-or-later
//! Cutting corners: never later, and nothing less is checked.

mod common;

use common::charts::{Rng, TestCharts, ll};
use common::sail::sail;
use common::sky::{Sky, T0, boat};
use isochrone::geo::{LatLon, gc_destination};
use isochrone::hazards::CheckOptions;
use isochrone::motion::{Limits, Motion};
use passage::{Chart, straighten};

fn options() -> CheckOptions {
    CheckOptions {
        min_depth_m: 2.0,
        clearance_m: 50.0,
    }
}

#[test]
fn straighten_is_never_later() {
    let cfg = boat();
    let mut cut = 0;
    let mut done = 0;
    for seed in 1..=200 {
        let mut r = Rng(seed);
        let sky = Sky {
            from_deg: r.between(0.0, 360.0),
            kn: r.between(9.0, 20.0),
            swing_deg: 20.0,
            hours: 2000.0,
        };
        let motion = Motion::new(&cfg, &sky, Limits::Walls);
        let mut route = vec![ll(15.0, 65.0)];
        let toward = r.between(0.0, 360.0);
        for _ in 0..12 {
            let last = route[route.len() - 1];
            route.push(gc_destination(last, toward + r.between(-50.0, 50.0), 1.5));
        }
        // only routes the boat can sail
        let Ok((before, _)) = sail(&motion, &route) else {
            continue;
        };
        let charts = TestCharts::open();
        let mut chart = Chart::new(&charts, options(), false);
        let out = straighten(&route, T0, &motion, &mut chart).unwrap();
        let (after, _) = sail(&motion, &out).expect("every leg");
        assert!(after <= before, "seed {seed}");
        assert_eq!((out[0], out.last()), (route[0], route.last()));
        cut += route.len() - out.len().min(route.len());
        done += 1;
        if done == 20 {
            break;
        }
    }
    assert_eq!(done, 20);
    assert!(cut > 100, "{cut}");
}

#[test]
fn no_wobble_on_a_reach() {
    let cfg = boat();
    let sky = Sky::steady(0.0, 14.0);
    let motion = Motion::new(&cfg, &sky, Limits::Walls);
    // 100 nm east, a mile to one side and the other
    let route: Vec<LatLon> = (0..=100)
        .map(|k| {
            let off = if k % 2 == 1 { 1.0 / 60.0 } else { 0.0 };
            ll(15.0 + off, 65.0 + f64::from(k) / 58.0)
        })
        .collect();
    let charts = TestCharts::open();
    let mut chart = Chart::new(&charts, options(), false);
    let out = straighten(&route, T0, &motion, &mut chart).unwrap();
    println!(
        "{} points, {} masks",
        out.len(),
        charts.masks.borrow().len()
    );
    assert!(out.len() <= 4, "{out:?}");
}

#[test]
fn a_corner_round_a_rock_stays() {
    let cfg = boat();
    let sky = Sky::steady(0.0, 14.0);
    let motion = Motion::new(&cfg, &sky, Limits::Walls);
    let route = [ll(15.0, 65.0), ll(15.03, 65.1), ll(15.0, 65.2)];
    let mut charts = TestCharts::open();
    charts.rocks.push((ll(15.0, 65.1), 0.5));
    let mut chart = Chart::new(&charts, options(), false);
    let out = straighten(&route, T0, &motion, &mut chart).unwrap();
    assert_eq!(charts.touches(&out), None);
}
