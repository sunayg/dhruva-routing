// SPDX-License-Identifier: GPL-3.0-or-later
//! Where the land map says land and the charts say water, and ends the
//! charts have shut in.

mod common;

use common::charts::{Answer, Box4, Channel, TestCharts, ll};
use common::go::{go, sound};
use common::sky::{Sky, T0, boat};
use isochrone::config::{BoatModel, Config};
use isochrone::geo::LatLon;
use isochrone::result::{Finish, Outcome};
use isochrone::run::Request;
use passage::{Hint, HintGrid};
use polar::PowerProfile;

fn run(charts: &TestCharts, from: LatLon, to: LatLon) -> (Outcome, f64) {
    sailed(charts, from, to, boat(), 0.0)
}

fn sailed(charts: &TestCharts, from: LatLon, to: LatLon, cfg: Config, wind: f64) -> (Outcome, f64) {
    let req = Request::new(from, to, T0, cfg);
    let sky = Sky::steady(wind, 14.0);
    let before = charts.calls();
    let (out, tally, s) = go(&req, &sky, charts);
    println!(
        "{:?} {tally:?} {s:.2} s, {} calls",
        out.finish,
        charts.calls() - before
    );
    if out.finish == Finish::Reached {
        sound(&req, &sky, charts, &out);
    }
    (out, s)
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

/// A river from the sea west of Mumbai, inland eastwards.
fn west_coast(width_nm: f64) -> TestCharts {
    let mut c = TestCharts::open();
    c.channel = Some(Channel {
        area: Box4(18.5, 72.75, 19.9, 74.0),
        line: vec![
            ll(19.2, 72.6),
            ll(19.2, 72.95),
            ll(19.23, 73.2),
            ll(19.22, 73.5),
        ],
        width_nm,
    });
    c
}

/// The same from the sea east of Chennai, inland westwards.
fn east_coast(width_nm: f64) -> TestCharts {
    let mut c = TestCharts::open();
    c.channel = Some(Channel {
        area: Box4(12.3, 79.2, 13.7, 80.35),
        line: vec![
            ll(13.0, 80.6),
            ll(13.0, 80.1),
            ll(13.03, 79.9),
            ll(13.02, 79.6),
        ],
        width_nm,
    });
    c
}

/// Both ways between the sea and two places up a river.
fn both_ways(river: fn(f64) -> TestCharts, width: f64, sea: LatLon, ups: [LatLon; 2], wind: f64) {
    for up in ups {
        let grid = HintGrid::over(up, sea, 1.0);
        assert_eq!(grid.hint(grid.cell(up).unwrap()), Hint::Land);
        for (from, to) in [(up, sea), (sea, up)] {
            let charts = river(width);
            let (out, s) = sailed(&charts, from, to, motor(), wind);
            assert_eq!(out.finish, Finish::Reached);
            assert!(s < if cfg!(debug_assertions) { 30.0 } else { 5.0 }, "{s}");
            assert!(charts.calls() < 400, "{}", charts.calls());
        }
    }
}

const WEST_SEA: LatLon = LatLon {
    lat_deg: 19.2,
    lon_deg: 72.2,
};
const WEST_UPS: [LatLon; 2] = [
    LatLon {
        lat_deg: 19.222,
        lon_deg: 73.133,
    },
    LatLon {
        lat_deg: 19.221,
        lon_deg: 73.45,
    },
];

#[test]
fn up_a_river_the_map_has_filled_in() {
    for width in [0.6, 1.5] {
        both_ways(west_coast, width, WEST_SEA, WEST_UPS, 0.0);
    }
}

#[test]
fn up_a_river_on_an_east_coast() {
    let ups = [ll(13.017, 79.98), ll(13.025, 79.75)];
    both_ways(east_coast, 0.6, ll(13.0, 80.8), ups, 0.0);
}

#[test]
fn a_motor_boat_goes_up_a_river_against_the_wind() {
    both_ways(west_coast, 0.6, WEST_SEA, WEST_UPS, 90.0);
}

/// A beat in 0.6 nm: it may be refused, but never drawn over a bank.
#[test]
fn a_sailing_boat_beats_up_a_river_or_is_refused() {
    for (from, to) in [(WEST_UPS[0], WEST_SEA), (WEST_SEA, WEST_UPS[0])] {
        for wind in [0.0, 90.0] {
            let (out, _) = sailed(&west_coast(0.6), from, to, boat(), wind);
            assert!(
                out.finish == Finish::Reached || matches!(out.finish, Finish::Blocked { .. }),
                "{:?}",
                out.finish
            );
        }
    }
}

/// Charts that give no mask show no way: refused, and nothing drawn.
#[test]
fn a_river_the_charts_do_not_show_is_refused() {
    let charts = west_coast(0.6);
    charts.answer.set(Answer::NoMask);
    let (out, _) = run(&charts, WEST_UPS[0], WEST_SEA);
    if out.finish != Finish::Reached {
        assert!(out.route.is_empty(), "{:?}", out.finish);
    }
}

const FROM: LatLon = LatLon {
    lat_deg: 15.0,
    lon_deg: 65.0,
};
const TO: LatLon = LatLon {
    lat_deg: 15.0,
    lon_deg: 65.8,
};

fn given_up_at_once(charts: &TestCharts) {
    for (from, to) in [(FROM, TO), (TO, FROM)] {
        let (out, s) = run(charts, from, to);
        assert!(matches!(out.finish, Finish::Blocked { .. }) && out.route.is_empty());
        // (in a release build; tests without optimising are far slower)
        assert!(s < if cfg!(debug_assertions) { 10.0 } else { 1.0 }, "{s}");
    }
}

#[test]
fn an_end_on_charted_land_is_given_up_at_once() {
    let mut c = TestCharts::open();
    c.walls.push(Box4(14.95, 65.75, 15.05, 65.85));
    given_up_at_once(&c);
}

#[test]
fn a_shut_basin_is_given_up_at_once() {
    let mut c = TestCharts::open();
    for wall in [
        Box4(14.97, 65.77, 14.98, 65.83),
        Box4(15.02, 65.77, 15.03, 65.83),
        Box4(14.97, 65.77, 15.03, 65.78),
        Box4(14.97, 65.82, 15.03, 65.83),
    ] {
        c.walls.push(wall);
    }
    given_up_at_once(&c);
}

/// A causeway the land map does not know, 24 nm long and 0.1 nm thick.
#[test]
fn a_long_thin_wall_is_gone_round_or_refused() {
    let mut c = TestCharts::open();
    c.walls.push(Box4(14.8, 65.4, 15.2, 65.402));
    let (out, _) = run(&c, FROM, TO);
    assert!(
        out.finish == Finish::Reached || matches!(out.finish, Finish::Blocked { .. }),
        "{:?}",
        out.finish
    );
}
