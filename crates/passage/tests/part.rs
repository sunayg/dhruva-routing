// SPDX-License-Identifier: GPL-3.0-or-later
//! A forecast that ends before arrival still gives the route so far.

mod common;

use common::charts::{TestCharts, ll};
use common::go::go;
use common::sky::{HOUR_MS, Sky, T0, boat};
use isochrone::geo::{LatLon, gc_distance_nm};
use isochrone::result::Finish;
use isochrone::run::Request;

fn cut(to: LatLon, hours: f64, charts: &TestCharts) -> f64 {
    let from = ll(15.0, 65.0);
    let sky = Sky {
        hours,
        ..Sky::steady(0.0, 14.0)
    };
    let (out, tally, s) = go(&Request::new(from, to, T0, boat()), &sky, charts);
    println!("{:?} {tally:?} {s:.2} s", out.finish);
    let Finish::ForecastEnded { short_by_nm, at_ms } = out.finish else {
        panic!("{:?}", out.finish)
    };
    assert_eq!(out.arrival_ms, None);
    let path: Vec<LatLon> = out.route.iter().map(|p| p.at).collect();
    assert_eq!(charts.touches(&path), None);
    let last = out.route.last().expect("a route");
    assert_eq!((path[0], last.time_ms), (from, at_ms));
    let end_ms = T0 + (hours * HOUR_MS as f64) as i64;
    assert!(at_ms <= end_ms && at_ms > end_ms - HOUR_MS, "{at_ms}");
    let straight = gc_distance_nm(last.at, to);
    assert!(short_by_nm >= straight - 0.1 && short_by_nm < 1.5 * straight + 1.0);
    s
}

#[test]
fn the_route_so_far_is_given() {
    cut(ll(15.0, 66.0), 3.0, &TestCharts::open());
}

#[test]
fn it_goes_round_what_is_in_the_way() {
    let mut charts = TestCharts::open();
    charts.rocks.push((ll(15.0, 65.15), 2.0));
    cut(ll(15.0, 66.0), 4.5, &charts);
}

#[test]
fn a_very_long_trip_with_a_short_forecast_is_quick() {
    let s = cut(ll(15.0, 90.9), 48.0, &TestCharts::open());
    assert!(s < if cfg!(debug_assertions) { 120.0 } else { 10.0 }, "{s}");
}
