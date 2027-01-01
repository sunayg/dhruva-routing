// SPDX-License-Identifier: GPL-3.0-or-later
//! A forecast that ends before arrival still gives the route so far.

mod common;

use common::charts::{TestCharts, ll};
use common::go::go;
use common::sky::{HOUR_MS, Sky, T0, boat};
use isochrone::end_line::End;
use isochrone::geo::{LatLon, gc_distance_nm};
use isochrone::result::{Finish, Outcome};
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

/// A forecast of `hours` from `T0` for a trip of 58 nm east to `end`.
fn east_to(end: End, hours: f64, after_ms: i64) -> (Outcome, Vec<LatLon>) {
    let charts = TestCharts::open();
    let sky = Sky {
        hours,
        ..Sky::steady(0.0, 14.0)
    };
    let mut req = Request::new(ll(15.0, 65.0), ll(15.0, 66.0), T0 + after_ms, boat());
    req.end = end;
    let (out, tally, _) = go(&req, &sky, &charts);
    println!("{hours} h: {:?} {tally:?}", out.finish);
    assert_eq!(tally.chart_failures, 0);
    let path = out.route.iter().map(|p| p.at).collect();
    (out, path)
}

fn line() -> End {
    End::Line {
        a: ll(14.9, 66.0),
        b: ll(15.1, 66.0),
        forward_deg: 90.0,
    }
}

#[test]
fn a_goal_line_and_a_short_forecast_give_the_route_so_far() {
    for hours in [3.0, 6.0] {
        let (out, path) = east_to(line(), hours, 0);
        assert!(
            matches!(out.finish, Finish::ForecastEnded { .. }),
            "{:?}",
            out.finish
        );
        assert!(path.len() >= 2, "{path:?}");
        assert!(path.iter().all(|p| p.lon_deg < 66.0), "{path:?}");
        assert!(path[path.len() - 1].lon_deg > 65.1, "{path:?}");
    }
}

/// The forecast ends round about the arrival: the route either ends on the
/// line, or is a part that has not crossed it.
#[test]
fn a_route_cut_near_a_goal_line_is_not_carried_past_it() {
    let (out, _) = east_to(line(), 2000.0, 0);
    let takes = (out.arrival_ms.expect("arrival") - T0) as f64 / HOUR_MS as f64;
    for k in -4..=4 {
        let (out, path) = east_to(line(), takes + f64::from(k) * 0.08, 0);
        let last = path[path.len() - 1];
        match out.finish {
            Finish::Reached => assert!((last.lon_deg - 66.0).abs() < 1e-4, "{last:?}"),
            Finish::ForecastEnded { .. } => {
                assert!(path.iter().all(|p| p.lon_deg < 66.0), "{path:?}")
            }
            other => panic!("{other:?}"),
        }
    }
}

#[test]
fn leaving_just_before_the_forecast_ends_says_so() {
    for end in [End::Point(ll(15.0, 66.0)), line()] {
        for min in [5, 15, 19, 25, 40] {
            let after = 10 * HOUR_MS - min * 60_000;
            let (out, path) = east_to(end, 10.0, after);
            assert!(
                matches!(out.finish, Finish::ForecastEnded { .. }),
                "{min} min: {:?}",
                out.finish
            );
            // less than 20 min is no route at all
            assert!(min >= 20 || path.is_empty(), "{min} min: {path:?}");
        }
    }
}
