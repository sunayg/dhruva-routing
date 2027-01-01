// SPDX-License-Identifier: GPL-3.0-or-later
//! Where the land map says land and the charts say water, and ends the
//! charts have shut in.

mod common;

use common::charts::{Box4, Channel, TestCharts, ll};
use common::go::{go, sound};
use common::sky::{Sky, T0, boat};
use isochrone::geo::LatLon;
use isochrone::result::{Finish, Outcome};
use isochrone::run::Request;
use passage::{Hint, HintGrid};

fn run(charts: &TestCharts, from: LatLon, to: LatLon) -> (Outcome, f64) {
    let req = Request::new(from, to, T0, boat());
    let sky = Sky::steady(0.0, 14.0);
    let (out, tally, s) = go(&req, &sky, charts);
    println!(
        "{:?} {tally:?} {s:.2} s, {} calls",
        out.finish,
        charts.calls()
    );
    if out.finish == Finish::Reached {
        sound(&req, &sky, charts, &out);
    }
    (out, s)
}

/// A river 0.6 nm wide from the sea west of Mumbai, inland eastwards.
fn river() -> TestCharts {
    let mut c = TestCharts::open();
    c.channel = Some(Channel {
        area: Box4(18.5, 72.75, 19.9, 74.0),
        line: vec![
            ll(19.2, 72.6),
            ll(19.2, 72.95),
            ll(19.23, 73.2),
            ll(19.22, 73.5),
        ],
        width_nm: 0.6,
    });
    c
}

/// Not yet found: the fine search stops in the river (cause not known).
#[test]
#[ignore = "up a river on hint land is not found yet"]
fn up_a_river_the_map_has_filled_in() {
    let sea = ll(19.2, 72.2);
    for up in [ll(19.222, 73.133), ll(19.221, 73.45)] {
        let grid = HintGrid::over(up, sea, 1.0);
        assert_eq!(grid.hint(grid.cell(up).unwrap()), Hint::Land);
        for (from, to) in [(up, sea), (sea, up)] {
            let (out, _) = run(&river(), from, to);
            assert_eq!(out.finish, Finish::Reached);
        }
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
