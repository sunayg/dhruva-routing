// SPDX-License-Identifier: GPL-3.0-or-later
//! A forecast that ends during a trip keeps what was routed before.

mod support;

use isochrone::hazards::NoHazards;
use isochrone::result::NoControl;
use support::*;
use trip::{Leave, Side, Trip, TripOutcome, TripStatus, Waypoint, plan};

/// About 15 nm east of the start.
const VIA_LON: f64 = -4.6;

/// Leaving `after_ms` after `T0` into a forecast of `hours`.
fn run(waypoints: Vec<Waypoint>, hours: usize, after_ms: i64) -> TripOutcome {
    let w = uniform_wind(6.0, 0.0, hours);
    let t = Trip::new(ll(50.0, -5.0), T0 + after_ms, waypoints, ll(50.0, -2.0));
    plan(&t, &settings(), &w, &NoHazards, &mut NoControl)
}

#[test]
fn a_mark_past_the_forecast_keeps_the_leg_before_and_the_part() {
    let waypoints = vec![
        Waypoint::Stop {
            at: ll(50.0, VIA_LON),
            leave: Leave::After { stay_s: 0 },
        },
        Waypoint::Round {
            mark: ll(50.0, -2.8),
            side: Side::Port,
            clearance_nm: 0.2,
        },
    ];
    let out = run(waypoints, 12, 0);
    assert!(
        matches!(out.status, TripStatus::ForecastEnded { .. }),
        "{:?}",
        out.status
    );
    assert_eq!(out.legs.len(), 2);
    assert!(out.legs[0].arrival_ms.is_some());
    assert!(out.legs[1].arrival_ms.is_none() && out.legs[1].route.len() >= 2);
}

#[test]
fn a_via_point_passed_just_before_the_end_keeps_the_leg_to_it() {
    let via = vec![Waypoint::PassThrough(ll(50.0, VIA_LON))];
    let first = run(via.clone(), 48, 0).legs[0].arrival_ms.expect("via") - T0;
    for min in [10, 30] {
        let after = 12 * HOUR_MS - first - min * 60_000;
        let out = run(via.clone(), 12, after);
        assert!(
            matches!(out.status, TripStatus::ForecastEnded { .. }),
            "{min} min: {:?}",
            out.status
        );
        assert!(out.legs[0].arrival_ms.is_some(), "{min} min");
    }
}
