// SPDX-License-Identifier: GPL-3.0-or-later
//! Out of and into a harbour with a narrow mouth. Places are nautical miles
//! from 50°N 5°W, x east, y north.

mod common;

use common::charts::{Box4, TestCharts, ll};
use common::go::{go, sound};
use common::sky::{Sky, T0, boat};
use isochrone::config::{BoatModel, Config};
use isochrone::geo::LatLon;
use isochrone::run::Request;
use passage::{Hint, HintGrid};
use polar::PowerProfile;

fn at(x_nm: f64, y_nm: f64) -> LatLon {
    ll(
        50.0 + y_nm / 60.0,
        -5.0 + x_nm / (60.0 * 50f64.to_radians().cos()),
    )
}

fn land(x0: f64, y0: f64, x1: f64, y1: f64) -> Box4 {
    let (a, b) = (at(x0, y0), at(x1, y1));
    Box4(a.lat_deg, a.lon_deg, b.lat_deg, b.lon_deg)
}

/// Walls 0.6 nm round (0, 0), a 0.25 nm mouth in the side `face` (0 north,
/// 1 east, 2 south, 3 west), and a coast 3 nm to the south.
fn harbour(face: u32) -> TestCharts {
    let mut c = TestCharts::open();
    for side in 0..4 {
        // as if the side were the north one, then turned
        let mut parts = vec![(-0.8, 0.6, 0.8, 0.8)];
        if side == face {
            parts = vec![(-0.8, 0.6, -0.125, 0.8), (0.125, 0.6, 0.8, 0.8)];
        }
        for (x0, y0, x1, y1) in parts {
            c.walls.push(match side {
                0 => land(x0, y0, x1, y1),
                1 => land(y0, x0, y1, x1),
                2 => land(x0, -y1, x1, -y0),
                _ => land(-y1, x0, -y0, x1),
            });
        }
    }
    c.walls.push(land(-200.0, -20.0, 200.0, -3.0));
    c
}

fn motor() -> Config {
    Config::new_route_defaults(BoatModel::Power(PowerProfile {
        cruise_kn: 6.0,
        burn_l_h: 4.0,
        wave_table: None,
        wind_table: None,
        max_hs_m: None,
        max_hs_head_m: None,
        max_hs_beam_m: None,
        max_tws_kn: None,
        tank_l: 400.0,
        reserve_l: 20.0,
    }))
}

fn run(face: u32, mut cfg: Config, from: LatLon, to: LatLon) -> bool {
    let charts = harbour(face);
    cfg.hazard.clearance_m = 185.2;
    let req = Request::new(from, to, T0, cfg);
    // on the beam in the mouth: a boat with no motor cannot tack in 100 m
    let sky = Sky::steady(f64::from(face) * 90.0 + 90.0, 12.0);
    let (out, tally, s) = go(&req, &sky, &charts);
    println!(
        "face {face} {to:?}: {:?} {tally:?} {s:.2} s, {} calls",
        out.finish,
        charts.calls()
    );
    let reached = out.finish == isochrone::result::Finish::Reached;
    if reached {
        sound(&req, &sky, &charts, &out);
    }
    reached
}

#[test]
fn a_long_coastal_run_out_of_a_harbour() {
    assert!(run(0, motor(), at(0.0, 0.0), at(40.0, 0.0)));
}

#[test]
fn every_way_out_and_in() {
    let mut failed = Vec::new();
    for (name, cfg) in [("motor", motor()), ("sail", boat())] {
        for face in 0..4 {
            for nm in [5.0, 40.0, 150.0] {
                if !run(face, cfg.clone(), at(0.0, 0.0), at(nm, 0.0)) {
                    failed.push((name, face, nm, "out"));
                }
                if !run(face, cfg.clone(), at(nm, 0.0), at(0.0, 0.0)) {
                    failed.push((name, face, nm, "in"));
                }
            }
        }
    }
    assert!(failed.is_empty(), "{failed:?}");
}

/// The same mouth where the land map has only land round it.
#[test]
fn a_harbour_on_hint_land() {
    let (a, b) = (ll(19.2, 73.0), ll(19.2, 72.2));
    let grid = HintGrid::over(a, b, 1.0);
    assert_eq!(grid.hint(grid.cell(a).expect("on the grid")), Hint::Land);
    let mut charts = TestCharts::open();
    let place = |x: f64, y: f64| {
        ll(
            19.2 + y / 60.0,
            73.0 + x / (60.0 * 19.2f64.to_radians().cos()),
        )
    };
    for (x0, y0, x1, y1) in [
        (-0.8, -0.8, 0.8, -0.6),
        (-0.8, 0.6, 0.8, 0.8),
        (0.6, -0.8, 0.8, 0.8),
        (-0.8, -0.8, -0.6, -0.125),
        (-0.8, 0.125, -0.6, 0.8),
    ] {
        let (s, n) = (place(x0, y0), place(x1, y1));
        charts
            .walls
            .push(Box4(s.lat_deg, s.lon_deg, n.lat_deg, n.lon_deg));
    }
    let mut cfg = motor();
    cfg.hazard.clearance_m = 185.2;
    for (from, to) in [(a, b), (b, a)] {
        let req = Request::new(from, to, T0, cfg.clone());
        let sky = Sky::steady(0.0, 12.0);
        let (out, tally, s) = go(&req, &sky, &charts);
        println!("hint land {:?} {tally:?} {s:.2} s", out.finish);
        sound(&req, &sky, &charts, &out);
    }
}
