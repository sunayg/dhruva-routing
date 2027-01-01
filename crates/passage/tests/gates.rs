// SPDX-License-Identifier: GPL-3.0-or-later
//! Lines to be crossed, and weather to go round.

mod common;

use common::charts::{Box4, TestCharts, ll};
use common::go::{go, hours, sound};
use common::sky::{Sky, T0, boat};
use common::tide::Tide;
use isochrone::end_line::{End, LineGeom};
use isochrone::geo::LatLon;
use isochrone::run::Request;

const LINE_A: LatLon = LatLon {
    lat_deg: 14.9,
    lon_deg: 65.3,
};
const LINE_B: LatLon = LatLon {
    lat_deg: 15.1,
    lon_deg: 65.3,
};

fn crossed(start: LatLon, wind_from: f64) -> Vec<LatLon> {
    let charts = TestCharts::open();
    let sky = Sky::steady(wind_from, 14.0);
    let mut req = Request::new(start, LINE_A, T0, boat());
    // eastward
    req.end = End::Line {
        a: LINE_A,
        b: LINE_B,
        forward_deg: 90.0,
    };
    let (out, tally, s) = go(&req, &sky, &charts);
    println!("{:.2} h {s:.1} s {tally:?}", hours(&out, T0));
    let path = sound(&req, &sky, &charts, &out);
    let line = LineGeom::new(LINE_A, LINE_B, 90.0).unwrap();
    let end = path[path.len() - 1];
    assert!(line.distance_nm(end) < 0.01, "{end:?}");
    let first = path
        .windows(2)
        .position(|w| line.crossing(w[0], w[1]).is_some());
    assert_eq!(first, Some(path.len() - 2), "{path:?}");
    path
}

#[test]
fn gate_is_crossed_the_right_way() {
    crossed(ll(15.0, 65.0), 180.0);
    // starting beyond it: back round, then through
    let path = crossed(ll(15.0, 65.5), 180.0);
    assert!(path.iter().any(|p| p.lon_deg < 65.3), "{path:?}");
    // and with the wind on the nose at the end
    crossed(ll(15.02, 65.0), 90.0);
}

fn gale(band: Box4, start: LatLon, end: LatLon) {
    let charts = TestCharts::open();
    let sky = Tide {
        gale: Some((band, 45.0)),
        ..Tide::still(180.0, 14.0)
    };
    let mut cfg = boat();
    cfg.max_true_wind_kn = 30.0;
    let req = Request::new(start, end, T0, cfg);
    let (out, tally, s) = go(&req, &sky, &charts);
    println!(
        "{:.2} h {s:.1} s {} points {tally:?}",
        hours(&out, T0),
        out.work.candidates
    );
    let path = sound(&req, &sky, &charts, &out);
    assert!(path.iter().any(|p| p.lat_deg > band.2), "{path:?}");
}

#[test]
fn a_band_of_gale_is_gone_round() {
    // 15 nm wide across the way, ending 18 nm north of it
    gale(
        Box4(13.0, 65.4, 15.3, 65.65),
        ll(15.0, 65.0),
        ll(15.0, 66.0),
    );
}

#[test]
fn a_thin_band_on_a_long_trip_is_gone_round() {
    // 3 nm wide, where the sketch's steps are over 20 nm
    gale(
        Box4(11.0, 64.0, 16.0, 64.05),
        ll(15.0, 58.0),
        ll(15.0, 70.0),
    );
}
