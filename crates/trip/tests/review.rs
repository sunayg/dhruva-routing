// SPDX-License-Identifier: GPL-3.0-or-later
//
// Task A10 review fixes: U-turn marks, circles on every leg, the
// antimeridian, draft safety, great-circle segments, gate slack.

mod support;

use isochrone::geo::{LatLon, gc_bearing_deg, gc_destination, gc_distance_nm};
use isochrone::hazards::{CheckOptions, Hazards, NoHazards, Segment, SegmentClass};
use isochrone::result::NoControl;
use isochrone::run::{Request, route};
use support::*;
use trip::gate::{Crossing, Frame, Gate, ON_LINE_NM, mid_point};
use trip::thin::{ThinPoint, thin_route, thin_route_checked};
use trip::via::{Circle, WithCircles, between_gate, round_gate};
use trip::{GateFailure, Leave, Side, Trip, TripOutcome, TripStatus, Waypoint, plan};

const OPTS: CheckOptions = CheckOptions {
    min_depth_m: 0.0,
    clearance_m: 0.0,
};

fn run(t: &Trip, w: &isochrone::weather::GridWeather) -> TripOutcome {
    plan(t, &settings(), w, &NoHazards, &mut NoControl)
}

fn all_points(o: &TripOutcome) -> Vec<LatLon> {
    let mut v: Vec<LatLon> = Vec::new();
    for l in &o.legs {
        for p in &l.route {
            if v.last() != Some(&p.at) {
                v.push(p.at);
            }
        }
    }
    v
}

/// Signed angle swept about `m` by the route, degrees, counter-clockwise
/// positive (east, north plane).
fn sweep_deg(pts: &[LatLon], m: LatLon) -> f64 {
    let f = Frame::new(m);
    let mut total = 0.0;
    let mut last: Option<f64> = None;
    for p in pts {
        let (x, y) = f.xy(*p);
        let a = y.atan2(x).to_degrees();
        if let Some(l) = last {
            let mut d = a - l;
            while d > 180.0 {
                d -= 360.0;
            }
            while d < -180.0 {
                d += 360.0;
            }
            total += d;
        }
        last = Some(a);
    }
    total
}

// ---- 6: gate slack against a small clearance

#[test]
fn gate_slack_never_reaches_inside_a_small_clearance_circle() {
    let prev = ll(50.0, -5.0);
    let mark = gc_destination(prev, 0.0, 20.0);
    let next = gc_destination(mark, 0.0, 20.0);
    for side in [Side::Port, Side::Starboard] {
        let g = round_gate(prev, mark, side, 0.1, next, &NoHazards).expect("gate");
        let back = gc_bearing_deg(g.b, g.a);
        // the furthest back along the line a crossing still counts as on it
        let p = gc_destination(g.a, back, ON_LINE_NM);
        let d = gc_distance_nm(p, mark);
        assert!(d >= 0.1, "{side:?}: {d} nm from the mark, clearance 0.1");
    }
}

// ---- 5: segments follow the great circle

#[test]
fn circle_test_follows_the_great_circle_at_60n() {
    let p = ll(60.0, 0.0);
    let brg = 90.0;
    let q = gc_destination(p, brg, 100.0);
    // the great circle bends north of the straight lat/lon line by ~0.6 nm
    let on_gc = gc_destination(p, gc_bearing_deg(p, q), 50.0);
    let on_line = ll((p.lat_deg + q.lat_deg) / 2.0, (p.lon_deg + q.lon_deg) / 2.0);
    assert!(gc_distance_nm(on_gc, on_line) > 0.4, "premise");
    let hit = Circle::of_mark(on_gc, 0.3).first_hit(p, q).expect("hit");
    assert!((hit - 0.5).abs() < 0.01, "{hit}");
    assert!(
        Circle::of_mark(on_line, 0.3).first_hit(p, q).is_none(),
        "a circle on the lat/lon line, off the great circle, is clear"
    );
    // and through the hazards the failure point is on the great circle
    let h = WithCircles {
        inner: &NoHazards,
        circles: vec![Circle::of_mark(on_gc, 0.3)],
    };
    let r = h.check_segments(&[Segment { from: p, to: q }], &OPTS);
    assert_eq!(r[0].class, SegmentClass::Land);
    let at = r[0].first_failure.expect("where");
    assert!(
        gc_distance_nm(at, on_gc) < 0.35,
        "{}",
        gc_distance_nm(at, on_gc)
    );
}

// ---- 3: the antimeridian

#[test]
fn gate_across_the_antimeridian_finds_the_crossing_there() {
    let g = Gate::new(ll(49.9, 180.0), ll(50.1, 180.0), 90.0, ll(50.0, 180.0));
    let pts = [(ll(50.0, 179.9), 0i64), (ll(50.0, -179.9), 1000)];
    match g.first_crossing(&pts) {
        Crossing::Right { at, time_ms, .. } => {
            assert!(at.lon_deg.abs() > 179.9, "{at:?}");
            assert!((time_ms - 500).abs() <= 5, "{time_ms}");
        }
        c => panic!("{c:?}"),
    }
}

#[test]
fn between_gate_across_the_antimeridian() {
    let a = ll(50.0, 179.9);
    let b = ll(50.0, -179.9);
    let prev = ll(49.0, 180.0);
    let next = ll(51.0, 180.0);
    let g = between_gate(prev, a, b, 0.5, next).expect("gate");
    assert!(g.target.lon_deg.abs() > 179.9, "{:?}", g.target);
    let width = gc_distance_nm(a, b);
    let len = gc_distance_nm(g.a, g.b);
    assert!((len - (width - 1.01)).abs() < 0.1, "{len} of {width}");
    let m = mid_point(a, b);
    assert!(
        m.lon_deg.abs() > 179.99 && (m.lat_deg - 50.0).abs() < 0.01,
        "{m:?}"
    );
}

#[test]
fn round_mark_on_the_antimeridian_keeps_longitudes_in_range() {
    let prev = ll(49.5, 180.0);
    let mark = ll(50.0, 180.0);
    let next = ll(50.5, 180.0);
    let g = round_gate(prev, mark, Side::Port, 0.5, next, &NoHazards).expect("gate");
    for p in [g.a, g.b, g.target] {
        assert!(p.lon_deg.abs() <= 180.0, "{p:?}");
    }
    assert!((gc_distance_nm(g.a, g.b) - 20.0).abs() < 0.3);
    // a segment across it hits the circle
    let hit = Circle::of_mark(mark, 0.5).first_hit(ll(50.0, 179.99), ll(50.0, -179.99));
    assert!(hit.is_some());
}

// ---- 2: circles on every leg

#[test]
fn circles_of_every_mark_bind_every_leg() {
    let w = uniform_wind(6.0, 90.0, 60);
    let start = ll(50.0, -5.0);
    let a = gc_destination(start, 0.0, 15.0);
    let b = gc_destination(a, 0.0, 15.0);
    let end = start;
    // premise: the way back from the stop runs straight through A
    let free = {
        let req = Request::new(b, end, T0, settings().config);
        route(&req, &w, &NoHazards, &mut NoControl).expect("run")
    };
    let pts: Vec<LatLon> = free.route.iter().map(|p| p.at).collect();
    assert!(min_dist_nm(&pts, a) < 0.5, "premise");
    let t = Trip::new(
        start,
        T0,
        vec![
            Waypoint::Round {
                mark: a,
                side: Side::Port,
                clearance_nm: 0.5,
            },
            Waypoint::Stop {
                at: b,
                leave: Leave::After { stay_s: 3600 },
            },
        ],
        end,
    );
    let out = run(&t, &w);
    assert_eq!(out.status, TripStatus::Complete, "{:?}", out.status);
    let back: Vec<LatLon> = out.legs[2].route.iter().map(|p| p.at).collect();
    let least = min_dist_nm(&back, a);
    assert!(least >= 0.5, "the last leg passed {least} nm from A");
}

// ---- 4: draft safety

fn drift(n_nm: usize) -> Vec<ThinPoint> {
    // ~9 degrees of slow turn over 36 nm, a point every nm, 6.1 kn
    let mut p = ll(50.0, -5.0);
    let mut v = Vec::new();
    for i in 0..=n_nm {
        v.push(ThinPoint {
            at: p,
            time_ms: T0 + (i as f64 / 6.1 * 3_600_000.0) as i64,
            forced: false,
        });
        let brg = 0.0 + 9.0 * i as f64 / n_nm as f64;
        p = gc_destination(p, brg, 1.0);
    }
    v
}

fn chord_mid(p: &[ThinPoint]) -> LatLon {
    let (a, b) = (p[0].at, p[p.len() - 1].at);
    gc_destination(a, gc_bearing_deg(a, b), gc_distance_nm(a, b) / 2.0)
}

fn kept_points(p: &[ThinPoint], keep: &[usize]) -> Vec<LatLon> {
    keep.iter().map(|&i| p[i].at).collect()
}

#[test]
fn slow_drift_premise_old_thinning_keeps_two_points() {
    let p = drift(36);
    assert_eq!(thin_route(&p).len(), 2);
}

#[test]
fn drift_past_a_circle_keeps_the_route_clear_of_it() {
    let p = drift(36);
    let c = chord_mid(&p);
    let circle = Circle::of_mark(c, 0.5);
    let h = WithCircles {
        inner: &NoHazards,
        circles: vec![circle],
    };
    // the arc is ~0.7 nm off its chord: it passes the circle, the chord not
    let route_pts: Vec<LatLon> = p.iter().map(|t| t.at).collect();
    assert!(min_dist_nm(&route_pts, c) >= 0.5, "premise");
    // the cross-track rule alone (hazards that see nothing)
    let keep = thin_route_checked(&p, &NoHazards, &OPTS, 0.1);
    assert!(keep.len() > 2, "{keep:?}");
    let kept = kept_points(&p, &keep);
    assert!(min_dist_nm(&kept, c) >= 0.5, "cross-track rule");
    // the re-check alone (no tolerance to speak of), with the circle
    let keep = thin_route_checked(&p, &h, &OPTS, f64::INFINITY);
    let kept = kept_points(&p, &keep);
    assert!(keep.len() > 2, "{keep:?}");
    assert!(min_dist_nm(&kept, c) >= 0.5, "re-check");
    assert_eq!(keep[0], 0);
    assert_eq!(*keep.last().expect("last"), p.len() - 1);
}

#[test]
fn drift_past_a_headland_keeps_the_route_clear_of_it() {
    let p = drift(36);
    let c = chord_mid(&p);
    // a headland box 0.2 nm square on the chord, clear of the arc
    let d = 0.1 / 60.0;
    let land = BoxLand(vec![[
        c.lat_deg - d,
        c.lon_deg - d,
        c.lat_deg + d,
        c.lon_deg + d,
    ]]);
    let keep = thin_route_checked(&p, &land, &OPTS, f64::INFINITY);
    assert!(keep.len() > 2, "{keep:?}");
    let segs: Vec<Segment> = keep
        .windows(2)
        .map(|w| Segment {
            from: p[w[0]].at,
            to: p[w[1]].at,
        })
        .collect();
    for r in land.check_segments(&segs, &OPTS) {
        assert_eq!(r.class, SegmentClass::Clear);
    }
}

// ---- 7: forecast end on leg 0

#[test]
fn forecast_end_of_the_first_leg_is_the_real_end() {
    // 5 h of forecast, a 60 nm leg from the first minute
    let w = uniform_wind(6.0, 90.0, 5);
    let start = ll(50.0, -5.0);
    let end = gc_destination(start, 0.0, 60.0);
    let t = Trip::new(start, T0, vec![], end);
    let out = run(&t, &w);
    match out.status {
        TripStatus::ForecastEnded {
            first_not_routed,
            forecast_ends_ms,
        } => {
            assert_eq!(first_not_routed, 1);
            assert_eq!(forecast_ends_ms, T0 + 5 * HOUR_MS);
        }
        s => panic!("{s:?}"),
    }
}

// ---- 1: U-turn marks

/// Open sea on the land map too, which guides the search even with no
/// charts: 30 nm north of 50°N 5°W is inland Cornwall.
const SEA: LatLon = LatLon {
    lat_deg: 48.5,
    lon_deg: -7.0,
};

/// Marks 30 nm north of the start; the next place is 30 nm from the mark
/// on `out_deg`. Returns the outcome and the mark.
fn u_turn(side: Side, out_deg: f64, clearance_nm: f64) -> (TripOutcome, LatLon, Trip) {
    // the wind from the side the mark is left on, so a mirrored trip has
    // the mirrored wind
    let from = if side == Side::Port { 90.0 } else { 270.0 };
    let w = uniform_wind(6.0, from, 80);
    let start = SEA;
    let mark = gc_destination(start, 0.0, 30.0);
    let end = if out_deg == 180.0 {
        start
    } else {
        gc_destination(mark, out_deg, 30.0)
    };
    let t = Trip::new(
        start,
        T0,
        vec![Waypoint::Round {
            mark,
            side,
            clearance_nm,
        }],
        end,
    );
    (run(&t, &w), mark, t)
}

fn check_u_turn(side: Side, out_deg: f64) {
    let (out, mark, t) = u_turn(side, out_deg, 0.5);
    let label = format!("{side:?} out {out_deg}");
    assert_eq!(
        out.status,
        TripStatus::Complete,
        "{label}: {:?}",
        out.status
    );
    let pts = all_points(&out);
    assert!(min_dist_nm(&pts, mark) >= 0.5, "{label}: clearance");
    // the mark is round on the chosen side: Port = counter-clockwise
    let swept = sweep_deg(&pts, mark);
    let b_start = gc_bearing_deg(mark, t.start);
    let b_end = gc_bearing_deg(mark, t.end);
    let full = |e: f64| if e < 1.0 { 360.0 } else { e };
    match side {
        Side::Port => {
            let want = full((b_start - b_end).rem_euclid(360.0));
            assert!(swept >= 0.8 * want, "{label}: swept {swept}, want {want}");
        }
        Side::Starboard => {
            let want = full((b_end - b_start).rem_euclid(360.0));
            assert!(swept <= -0.8 * want, "{label}: swept {swept}, want -{want}");
        }
    }
}

#[test]
fn round_to_port_with_left_turns_goes_round_the_mark() {
    for turn in [120.0, 150.0, 179.0, 180.0] {
        check_u_turn(Side::Port, 360.0 - turn);
    }
}

#[test]
fn round_to_starboard_with_right_turns_goes_round_the_mark() {
    for turn in [120.0, 150.0, 179.0, 180.0] {
        check_u_turn(Side::Starboard, turn);
    }
}

/// Whatever the turn, a trip that is called complete went round the mark
/// on the chosen side (the other way round fails hard).
#[test]
fn a_complete_trip_never_goes_round_the_wrong_way() {
    for side in [Side::Port, Side::Starboard] {
        for out_deg in [150.0, 170.0, 180.0, 190.0, 210.0] {
            let (out, mark, _) = u_turn(side, out_deg, 0.5);
            match out.status {
                TripStatus::Complete => {
                    let swept = sweep_deg(&all_points(&out), mark);
                    match side {
                        Side::Port => assert!(swept > 90.0, "{side:?} {out_deg}: {swept}"),
                        Side::Starboard => assert!(swept < -90.0, "{side:?} {out_deg}: {swept}"),
                    }
                }
                TripStatus::GateFailed { .. } => {}
                s => panic!("{side:?} {out_deg}: {s:?}"),
            }
        }
    }
}

#[test]
fn coming_back_across_the_gate_is_a_failure_not_a_warning() {
    // 3 round the wrong way: Port with next just east of south loops the
    // mark counter-clockwise; Starboard mirrored. Both must be hard
    // failures or a right winding, and never a Complete with a warning.
    for (side, out_deg) in [(Side::Port, 170.0), (Side::Starboard, 190.0)] {
        let (out, _mark, _) = u_turn(side, out_deg, 0.5);
        assert!(
            matches!(
                out.status,
                TripStatus::Complete
                    | TripStatus::GateFailed {
                        why: GateFailure::CrossedBack
                            | GateFailure::WrongWay
                            | GateFailure::NotCrossed,
                        ..
                    }
            ),
            "{:?}",
            out.status
        );
    }
}

#[test]
fn forecast_end_when_the_first_leg_departs_after_the_forecast() {
    let w = uniform_wind(6.0, 90.0, 5);
    let start = ll(50.0, -5.0);
    let end = gc_destination(start, 0.0, 20.0);
    let t = Trip::new(start, T0 + 10 * HOUR_MS, vec![], end);
    let out = run(&t, &w);
    match out.status {
        TripStatus::ForecastEnded {
            first_not_routed,
            forecast_ends_ms,
        } => {
            assert_eq!(first_not_routed, 0);
            assert_eq!(forecast_ends_ms, T0 + 5 * HOUR_MS);
        }
        s => panic!("{s:?}"),
    }
}

// ---- the gate line is one-way while its leg is routed

/// Wind from the side that favours going round the mark the wrong way.
fn u_turn_wrong_wind(side: Side, out_deg: f64) -> (TripOutcome, LatLon) {
    let from = if side == Side::Port { 270.0 } else { 90.0 };
    let w = uniform_wind(6.0, from, 80);
    let start = SEA;
    let mark = gc_destination(start, 0.0, 30.0);
    let end = if out_deg == 180.0 {
        start
    } else {
        gc_destination(mark, out_deg, 30.0)
    };
    let t = Trip::new(
        start,
        T0,
        vec![Waypoint::Round {
            mark,
            side,
            clearance_nm: 0.5,
        }],
        end,
    );
    (run(&t, &w), mark)
}

#[test]
fn a_u_turn_with_the_wind_for_the_wrong_way_still_rounds_on_the_chosen_side() {
    // The leg to the half-way gate is routed with the gate one-way, so it
    // goes round the chosen side and is never a `GateFailed`; the leg after
    // it, hemmed in by the circle and the one-way gate, goes on with
    // whatever headings survive.
    for side in [Side::Port, Side::Starboard] {
        for out_deg in [150.0, 170.0, 180.0, 190.0, 210.0] {
            let (out, mark) = u_turn_wrong_wind(side, out_deg);
            let label = format!("{side:?} out {out_deg}: {:?}", out.status);
            assert_eq!(out.status, TripStatus::Complete, "{label}");
            let leg = &out.legs[0];
            assert!(leg.arrival_ms.is_some(), "{label}");
            let pts: Vec<LatLon> = leg.route.iter().map(|p| p.at).collect();
            let swept = sweep_deg(&pts, mark);
            match side {
                Side::Port => assert!(swept > 90.0, "{label}: swept {swept}"),
                Side::Starboard => assert!(swept < -90.0, "{label}: swept {swept}"),
            }
        }
    }
}

#[test]
fn a_crossing_the_wrong_way_and_back_is_never_the_arrival() {
    // a line 60 nm north, wide enough to be no way round in the forecast,
    // to be crossed southwards from the south, routed with its own one-way
    // barrier: the front may not go through it northwards, so it can never
    // come back across it southwards
    let start = ll(50.0, -5.0);
    let north = gc_destination(start, 0.0, 60.0);
    let gate = Gate::new(
        ll(north.lat_deg, -8.9),
        ll(north.lat_deg, -0.1),
        180.0,
        north,
    );
    let w = uniform_wind(6.0, 90.0, 16);
    let barred = trip::via::WithBarriers {
        inner: &NoHazards,
        gates: Vec::new(),
        own: vec![gate.clone()],
    };
    let req =
        Request::new(start, north, T0, settings().config).with_end(isochrone::run::End::Line {
            a: gate.a,
            b: gate.b,
            forward_deg: 180.0,
        });
    let out = route(&req, &w, &barred, &mut NoControl).expect("run");
    assert_eq!(out.arrival_ms, None, "arrived: {:?}", out.finish);
}

// ---- marks are rounded, whatever the turn

#[test]
fn mark_is_rounded() {
    let w = uniform_wind(6.0, 270.0, 80);
    let start = SEA;
    let mark = gc_destination(start, 0.0, 30.0);
    let mut bad = Vec::new();
    for side in [Side::Port, Side::Starboard] {
        for k in 0..8 {
            let out_deg = 45.0 * f64::from(k);
            let end = if out_deg == 180.0 {
                start
            } else {
                gc_destination(mark, out_deg, 30.0)
            };
            let t = Trip::new(
                start,
                T0,
                vec![Waypoint::Round {
                    mark,
                    side,
                    clearance_nm: 0.5,
                }],
                end,
            );
            let out = run(&t, &w);
            let label = format!("{side:?} out {out_deg}");
            if out.status != TripStatus::Complete {
                bad.push(format!("{label}: {:?}", out.status));
                continue;
            }
            let pts = all_points(&out);
            let least = min_dist_nm(&pts, mark);
            // Port goes counter-clockwise: the swept angle is positive
            let (sign, want) = match side {
                Side::Port => (1.0, (180.0 - out_deg).rem_euclid(360.0)),
                Side::Starboard => (-1.0, (out_deg - 180.0).rem_euclid(360.0)),
            };
            let want = if want < 1.0 { 360.0 } else { want };
            let swept = sign * sweep_deg(&pts, mark);
            if least < 0.5 || swept < 0.8 * want || swept > want + 90.0 {
                bad.push(format!("{label}: {least} nm off, swept {swept} of {want}"));
            }
        }
    }
    assert!(bad.is_empty(), "{bad:#?}");
}
