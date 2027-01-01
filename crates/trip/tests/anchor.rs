// SPDX-License-Identifier: GPL-3.0-or-later
//! A wait at anchor in the draft: never thinned away, never moved.

mod support;

use isochrone::geo::LatLon;
use isochrone::hazards::CheckOptions;
use isochrone::result::{NoControl, RoutePoint};
use support::*;
use trip::thin::build_draft;
use trip::{DraftKind, LegResult, Trip, TripOutcome, plan};

const H: i64 = HOUR_MS;

fn planned() -> (Trip, TripOutcome) {
    let trip = Trip::new(ll(50.0, -5.0), T0, Vec::new(), ll(50.0, -4.0));
    let wind = uniform_wind(8.0, 0.0, 48);
    let out = plan(
        &trip,
        &settings(),
        &wind,
        &BoxLand(Vec::new()),
        &mut NoControl,
    );
    assert_eq!(out.legs.len(), 1);
    assert!(out.legs[0].arrival_ms.is_some());
    (trip, out)
}

fn mid(a: &RoutePoint, b: &RoutePoint) -> (LatLon, i64) {
    let at = ll(
        (a.at.lat_deg + b.at.lat_deg) / 2.0,
        (a.at.lon_deg + b.at.lon_deg) / 2.0,
    );
    (at, (a.time_ms + b.time_ms) / 2)
}

/// `leg` with a wait of `hours` after point `i`'s arrival.
fn wait_at(leg: &mut LegResult, i: usize, hours: i64) {
    let mut arrive = leg.route[i].clone();
    let mut leave = arrive.clone();
    arrive.leg = None;
    leave.anchored = true;
    leave.time_ms += hours * H;
    for p in &mut leg.route[i + 1..] {
        p.time_ms += hours * H;
    }
    leg.route[i] = arrive;
    leg.route.insert(i + 1, leave);
}

fn draft(trip: &Trip, out: &TripOutcome, legs: &[LegResult]) -> trip::Draft {
    let options = CheckOptions {
        min_depth_m: 0.0,
        clearance_m: 0.0,
    };
    build_draft(
        trip,
        legs,
        &out.points,
        1,
        &BoxLand(Vec::new()),
        &options,
        0.1,
    )
}

#[test]
fn a_wait_in_the_middle_of_a_straight_leg_is_kept_where_it_is() {
    let (trip, out) = planned();
    let mut leg = out.legs[0].clone();
    // a point on the straight line, which thinning would drop
    let (at, time_ms) = mid(&leg.route[0], &leg.route[1]);
    let mut p = leg.route[0].clone();
    (p.at, p.time_ms) = (at, time_ms);
    leg.route.insert(1, p);
    wait_at(&mut leg, 1, 4);

    let d = draft(&trip, &out, &[leg]);
    let anchors: Vec<_> = d.points.iter().filter(|p| p.anchor_s.is_some()).collect();
    assert_eq!(anchors.len(), 1, "{:?}", d.points);
    let a = anchors[0];
    assert_eq!((a.at, a.time_ms), (at, time_ms));
    assert_eq!(a.anchor_s, Some(4 * 3600));
    assert_eq!(a.kind, DraftKind::Stop);
    assert_eq!(a.name.as_deref(), Some("Anchor"));
    // one point at the place, not two
    assert_eq!(d.points.iter().filter(|p| p.at == at).count(), 1);
}

#[test]
fn a_wait_before_leaving_stays_on_the_start() {
    let (trip, out) = planned();
    let mut leg = out.legs[0].clone();
    wait_at(&mut leg, 0, 2);
    let d = draft(&trip, &out, &[leg]);
    assert_eq!(d.points[0].kind, DraftKind::Start);
    assert_eq!(d.points[0].anchor_s, Some(2 * 3600));
    assert_eq!(d.points[0].time_ms, T0);
    assert_ne!(d.points[1].at, d.points[0].at);
}

#[test]
fn a_draft_without_a_wait_has_no_anchor() {
    let (trip, out) = planned();
    let d = draft(&trip, &out, &out.legs);
    assert!(d.points.iter().all(|p| p.anchor_s.is_none()));
}
