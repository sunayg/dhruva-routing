// SPDX-License-Identifier: GPL-3.0-or-later
// Written for Dhruva (design routing-plugin §8.5); no upstream code.

//! The planner: legs routed in turn.

use crate::gate::{Crossing, Gate};
use crate::sun::is_dark;
use crate::thin::{MAX_ISOCHRONE_POINTS, build_draft, isochrone_bytes, thin_isochrone};
use crate::via::{Circle, WithCircles, between_gate, round_gate};
use crate::{
    Draft, GateFailure, Leave, LegResult, PointKind, Settings, Trip, TripControl, TripOutcome,
    TripPoint, TripStatus, TripWarning, Waypoint,
};
use isochrone::geo::{LatLon, gc_distance_nm};
use isochrone::hazards::Hazards;
use isochrone::result::{Control, Error, Finish, Isochrone, Progress, RoutePoint};
use isochrone::run::{Request, route};
use isochrone::weather::{Coverage, Weather};

/// The most waypoints a trip may have (a bound on the loops).
pub const MAX_WAYPOINTS: usize = 64;
/// The longest stay at a stop that is believed: a year, seconds.
const MAX_STAY_S: i64 = 365 * 86_400;
/// Bytes a finished leg's route point is counted at.
const ROUTE_POINT_BYTES: u64 = 160;

/// Hands the engine the caller's control.
struct Pass<'a>(&'a mut dyn TripControl);

impl Control for Pass<'_> {
    fn cancelled(&mut self) -> bool {
        self.0.cancelled()
    }
    fn progress(&mut self, p: &Progress) {
        self.0.progress(p);
    }
}

fn finite(p: LatLon) -> bool {
    p.lat_deg.is_finite()
        && p.lon_deg.is_finite()
        && p.lat_deg.abs() <= 90.0
        && p.lon_deg.abs() <= 180.0
}

fn reference(w: &Waypoint) -> LatLon {
    match w {
        Waypoint::Stop { at, .. } => *at,
        Waypoint::PassThrough(at) => *at,
        Waypoint::Round { mark, .. } => *mark,
        Waypoint::Between { a, b, .. } => LatLon {
            lat_deg: (a.lat_deg + b.lat_deg) / 2.0,
            lon_deg: (a.lon_deg + b.lon_deg) / 2.0,
        },
    }
}

fn validate(trip: &Trip) -> Result<(), String> {
    if trip.waypoints.len() > MAX_WAYPOINTS {
        return Err(format!("more than {MAX_WAYPOINTS} waypoints"));
    }
    if !finite(trip.start) || !finite(trip.end) {
        return Err("the start or the end is not a position".to_string());
    }
    for (i, w) in trip.waypoints.iter().enumerate() {
        let n = i + 1;
        let ok = match w {
            Waypoint::Stop { at, leave } => {
                finite(*at)
                    && match leave {
                        Leave::After { stay_s } => (0..=MAX_STAY_S).contains(stay_s),
                        Leave::At { .. } => true,
                    }
            }
            Waypoint::PassThrough(at) => finite(*at),
            Waypoint::Round {
                mark, clearance_nm, ..
            } => finite(*mark) && *clearance_nm > 0.0 && *clearance_nm <= 50.0,
            Waypoint::Between { a, b, clearance_nm } => {
                finite(*a) && finite(*b) && *clearance_nm > 0.0 && *clearance_nm <= 50.0
            }
        };
        if !ok {
            return Err(format!("waypoint {n} has a number that cannot be used"));
        }
    }
    Ok(())
}

fn default_name(w: &Waypoint, i: usize) -> String {
    match w {
        Waypoint::Stop { .. } => format!("Stop {}", i + 1),
        _ => format!("Via {}", i + 1),
    }
}

/// The last time the forecast covers, between `lo` (not past it) and `hi`
/// (past it), by halving.
fn forecast_end(weather: &dyn Weather, with_current: bool, mut lo: i64, mut hi: i64) -> i64 {
    if lo >= hi {
        return lo;
    }
    for _ in 0..64 {
        if hi - lo <= 1 {
            break;
        }
        let mid = lo + (hi - lo) / 2;
        if weather.covers(mid, with_current) == Coverage::After {
            hi = mid;
        } else {
            lo = mid;
        }
    }
    lo
}

/// Cuts a leg's route where it first crosses its gate.
fn apply_crossing(route: &mut Vec<RoutePoint>, c: &Crossing) -> Option<i64> {
    let Crossing::Right {
        segment,
        frac,
        at,
        time_ms,
    } = *c
    else {
        return None;
    };
    if frac >= 1.0 - 1e-12 {
        route.truncate(segment + 2);
        return route.last().map(|p| p.time_ms);
    }
    let next_fuel = route.get(segment + 1).and_then(|p| p.fuel_used_l);
    route.truncate(segment + 1);
    let prev = route.last_mut()?;
    let mut fuel = None;
    if let Some(leg) = prev.leg.as_mut() {
        leg.dt_s = (time_ms - prev.time_ms) as f64 / 1000.0;
    }
    if let (Some(f0), Some(f1)) = (prev.fuel_used_l, next_fuel) {
        fuel = Some(f0 + frac * (f1 - f0));
    }
    let depth = prev.depth + 1;
    route.push(RoutePoint {
        node: None,
        depth,
        time_ms,
        at,
        leg: None,
        fuel_used_l: fuel,
        tacked: false,
        jibed: false,
        sail_plan_changed: false,
        depth_unchecked: false,
        data_mask: 0,
    });
    Some(time_ms)
}

fn route_figures(route: &[RoutePoint]) -> (f64, f64, Option<f64>) {
    let mut dist = 0.0;
    for w in route.windows(2) {
        dist += gc_distance_nm(w[0].at, w[1].at);
    }
    let mut tws = 0.0f64;
    let mut hs: Option<f64> = None;
    for p in route {
        if let Some(l) = &p.leg {
            if l.tws_kn.is_finite() {
                tws = tws.max(l.tws_kn);
            }
            if let Some(h) = l.hs_m
                && h.is_finite()
            {
                hs = Some(hs.map_or(h, |m: f64| m.max(h)));
            }
        }
    }
    (dist, tws, hs)
}

fn thin_all(iso: &[Isochrone]) -> Vec<Isochrone> {
    iso.iter()
        .map(|i| thin_isochrone(i, MAX_ISOCHRONE_POINTS))
        .collect()
}

fn empty_draft() -> Draft {
    Draft {
        name: String::new(),
        note: String::new(),
        points: Vec::new(),
    }
}

/// Plans a trip: legs routed in turn (design §8.5).
///
/// Leg `i` runs from where the one before ended, at the time it ended (plus
/// a stay), to waypoint `i`; the last leg goes to the trip's end. A stop
/// ends a leg at its place and the next leg leaves after the stay or at the
/// set time (on arrival, with a warning, if that is later). A pass-through
/// is a stop with no stay. A mark to round or a gap to pass between gives
/// the leg a gate and, for this leg and the next, a no-go circle (the
/// caller's `hazards` wrapped in [`WithCircles`]).
///
/// How a leg ends at a gate: the engine routes to one point, so the leg is
/// routed to the gate's `target` and the route is then cut where it first
/// crosses the gate line in the right direction; a route that never does,
/// or comes at it the wrong way, stops the trip with
/// [`TripStatus::GateFailed`].
///
/// Legs whose departure is past the end of the forecast are not routed (and
/// neither is anything after a leg that did not reach its end): nothing can
/// be said of their weather. Never panics on input; the loops are bounded
/// by [`MAX_WAYPOINTS`].
pub fn plan(
    trip: &Trip,
    settings: &Settings,
    weather: &dyn Weather,
    hazards: &dyn Hazards,
    ctl: &mut dyn TripControl,
) -> TripOutcome {
    let n_way = trip.waypoints.len();
    let n_legs = n_way + 1;
    let mut out = TripOutcome {
        status: TripStatus::Complete,
        legs: Vec::new(),
        not_routed: Vec::new(),
        warnings: Vec::new(),
        gates: vec![None; n_way],
        points: Vec::new(),
        draft: empty_draft(),
        partial_isochrones: Vec::new(),
    };
    if let Err(why) = validate(trip) {
        out.status = TripStatus::Invalid(why);
        return out;
    }

    let name_of = |i: usize| -> String {
        trip.names
            .get(i)
            .cloned()
            .flatten()
            .unwrap_or_else(|| default_name(&trip.waypoints[i], i))
    };
    let end_name = trip.end_name.clone().unwrap_or_else(|| "End".to_string());
    let leg_name = |k: usize| -> String {
        if k < n_way {
            name_of(k)
        } else {
            end_name.clone()
        }
    };

    // places along the trip, to give each mark its course in and out
    let refs: Vec<LatLon> = std::iter::once(trip.start)
        .chain(trip.waypoints.iter().map(reference))
        .chain(std::iter::once(trip.end))
        .collect();
    // gates, drawn before anything is routed
    for (i, w) in trip.waypoints.iter().enumerate() {
        let (prev, next) = (refs[i], refs[i + 2]);
        let gate = match w {
            Waypoint::Round {
                mark,
                side,
                clearance_nm,
            } => round_gate(prev, *mark, *side, *clearance_nm, next, hazards),
            Waypoint::Between { a, b, clearance_nm } => {
                between_gate(prev, *a, *b, *clearance_nm, next)
            }
            _ => continue,
        };
        match gate {
            Ok(g) => out.gates[i] = Some(g),
            Err(why) => {
                out.status = TripStatus::Invalid(format!("{}: {why}", name_of(i)));
                return out;
            }
        }
    }
    let circles_of = |i: usize| -> Vec<Circle> {
        match &trip.waypoints[i] {
            Waypoint::Round {
                mark, clearance_nm, ..
            } => vec![Circle::of_mark(*mark, *clearance_nm)],
            Waypoint::Between { a, b, clearance_nm } => vec![
                Circle::of_mark(*a, *clearance_nm),
                Circle::of_mark(*b, *clearance_nm),
            ],
            _ => Vec::new(),
        }
    };

    let with_current = settings.config.currents;
    let mut pos = trip.start;
    let mut t_ms = trip.departure_ms;
    let mut held_bytes: u64 = 0;
    let mut stopped = false;
    out.points.push(TripPoint {
        waypoint: None,
        name: "Start".to_string(),
        kind: PointKind::Start,
        at: trip.start,
        arrival_ms: t_ms,
        departure_ms: t_ms,
    });
    if is_dark(trip.start, t_ms) {
        out.warnings.push(TripWarning::NightDeparture {
            name: "Start".to_string(),
            time_ms: t_ms,
        });
    }
    let mut first_past: Option<usize> = None;
    let mut forecast_ends_ms: Option<i64> = None;
    let mut last_covered = t_ms;

    for k in 0..n_legs {
        if stopped {
            out.not_routed.push(k);
            continue;
        }
        if weather.covers(t_ms, with_current) == Coverage::After {
            let ends = forecast_end(weather, with_current, last_covered, t_ms);
            forecast_ends_ms = Some(ends);
            first_past = Some(k);
            stopped = true;
            out.status = TripStatus::ForecastEnded {
                first_not_routed: k,
                forecast_ends_ms: ends,
            };
            out.not_routed.push(k);
            continue;
        }
        last_covered = last_covered.max(t_ms);

        let wp = (k < n_way).then(|| &trip.waypoints[k]);
        let gate: Option<&Gate> = if k < n_way {
            out.gates[k].as_ref()
        } else {
            None
        };
        let target = match (wp, gate) {
            (_, Some(g)) => g.target,
            (Some(w), None) => reference(w),
            (None, None) => trip.end,
        };
        let mut circles = if k < n_way { circles_of(k) } else { Vec::new() };
        if k > 0 {
            circles.extend(circles_of(k - 1));
        }
        let wrapped = WithCircles {
            inner: hazards,
            circles,
        };
        ctl.leg_started(k, n_legs, t_ms);
        let mut req = Request::new(pos, target, t_ms, settings.config.clone());
        req.budget_bytes = settings.budget_bytes.saturating_sub(held_bytes);
        req.max_points = settings.max_points;
        req.max_steps = settings.max_steps;
        let res = route(&req, weather, &wrapped, &mut Pass(ctl));
        let o = match res {
            Ok(o) => o,
            Err(Error::Cancelled(p)) => {
                out.status = TripStatus::Cancelled { leg: k };
                out.partial_isochrones = thin_all(&p.isochrones);
                break;
            }
            Err(Error::TooBig {
                needed_bytes,
                limit_bytes,
                partial,
                ..
            }) => {
                out.status = TripStatus::TooBig {
                    leg: k,
                    needed_bytes,
                    limit_bytes,
                };
                out.partial_isochrones = thin_all(&partial.isochrones);
                break;
            }
            Err(Error::Unsupported(why)) => {
                out.status = TripStatus::Unsupported(why);
                break;
            }
        };

        let mut route_pts = o.route;
        let mut arrival = o.arrival_ms;
        let mut gate_failure = None;
        if let (Finish::Reached, Some(g)) = (&o.finish, gate) {
            let pts: Vec<(LatLon, i64)> = route_pts.iter().map(|p| (p.at, p.time_ms)).collect();
            let c = g.first_crossing(&pts);
            match c {
                Crossing::Right { .. } => arrival = apply_crossing(&mut route_pts, &c),
                Crossing::WrongWay { .. } => {
                    arrival = None;
                    gate_failure = Some(GateFailure::WrongWay);
                }
                Crossing::None => {
                    arrival = None;
                    gate_failure = Some(GateFailure::NotCrossed);
                }
            }
        }
        // a leg after a gate must not come back across it
        if k > 0
            && let Some(prev_gate) = &out.gates[k - 1]
        {
            let pts: Vec<(LatLon, i64)> = route_pts.iter().map(|p| (p.at, p.time_ms)).collect();
            if prev_gate.wrong_way_count(&pts) > 0 {
                out.warnings.push(TripWarning::GateCrossedBack {
                    name: name_of(k - 1),
                });
            }
        }

        let (distance_nm, max_tws_kn, max_hs_m) = route_figures(&route_pts);
        let iso = thin_all(&o.isochrones);
        held_bytes = held_bytes
            .saturating_add(iso.iter().map(isochrone_bytes).sum::<u64>())
            .saturating_add(route_pts.len() as u64 * ROUTE_POINT_BYTES);
        let finish = o.finish.clone();
        out.legs.push(LegResult {
            index: k,
            to_waypoint: (k < n_way).then_some(k),
            from: pos,
            departure_ms: t_ms,
            arrival_ms: arrival,
            finish: finish.clone(),
            route: route_pts,
            isochrones: iso,
            warnings: o.warnings,
            counts: o.counts,
            work: o.work,
            distance_nm,
            max_tws_kn,
            max_hs_m,
        });

        if let Some(why) = gate_failure {
            out.status = TripStatus::GateFailed { leg: k, why };
            stopped = true;
            continue;
        }
        let Some(arr) = arrival else {
            // the leg did not get to its end
            match finish {
                Finish::ForecastEnded { at_ms, .. } => {
                    let ends = forecast_end(weather, with_current, t_ms, at_ms);
                    forecast_ends_ms = Some(ends);
                    first_past = Some(k + 1);
                    out.status = TripStatus::ForecastEnded {
                        first_not_routed: k + 1,
                        forecast_ends_ms: ends,
                    };
                }
                other => {
                    out.status = TripStatus::Blocked {
                        leg: k,
                        finish: other,
                    };
                }
            }
            stopped = true;
            continue;
        };
        last_covered = last_covered.max(arr);

        // where the boat is, and when it goes on
        // a stop, a pass-through or the end is the place named, exactly (the
        // route's last point is that place snapped to the engine's grid, and
        // the next leg must start from the place, as a run of its own
        // would); a via mark is where the route crossed its gate
        let here = if gate.is_some() {
            out.legs
                .last()
                .and_then(|l| l.route.last())
                .map_or(target, |p| p.at)
        } else {
            target
        };
        pos = here;
        let name = leg_name(k);
        let mut depart = arr;
        let kind = match wp {
            None => PointKind::End,
            Some(Waypoint::Stop { leave, .. }) => {
                match leave {
                    Leave::After { stay_s } => {
                        depart = arr.saturating_add(stay_s.saturating_mul(1000))
                    }
                    Leave::At { leave_at_ms } => {
                        if *leave_at_ms < arr {
                            out.warnings.push(TripWarning::LeftAfterPlanned {
                                name: name.clone(),
                                planned_ms: *leave_at_ms,
                                arrival_ms: arr,
                            });
                        } else {
                            depart = *leave_at_ms;
                        }
                    }
                }
                PointKind::Stop
            }
            Some(Waypoint::PassThrough(_)) => PointKind::Via,
            Some(_) => PointKind::Via,
        };
        if matches!(kind, PointKind::Stop | PointKind::End) && is_dark(here, arr) {
            out.warnings.push(TripWarning::NightArrival {
                name: name.clone(),
                time_ms: arr,
            });
        }
        if kind == PointKind::Stop && is_dark(here, depart) {
            out.warnings.push(TripWarning::NightDeparture {
                name: name.clone(),
                time_ms: depart,
            });
        }
        out.points.push(TripPoint {
            waypoint: (k < n_way).then_some(k),
            name,
            kind,
            at: here,
            arrival_ms: arr,
            departure_ms: depart,
        });
        t_ms = depart;
    }

    if let (Some(first), Some(ends)) = (first_past, forecast_ends_ms)
        && first < n_legs
    {
        out.warnings.push(TripWarning::LegsPastForecast {
            first_leg: first,
            last_leg: n_legs - 1,
            forecast_ends_ms: ends,
        });
    }
    out.draft = build_draft(trip, &out.legs, &out.points, n_legs);
    out
}
