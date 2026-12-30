// SPDX-License-Identifier: GPL-3.0-or-later
// Written for Dhruva (design routing-plugin §8.5); no upstream code.

//! The planner: legs routed in turn.

use crate::gate::{Crossing, Gate, mid_point, sweep_deg};
use crate::sun::is_dark;
use crate::thin::{MAX_ISOCHRONE_POINTS, build_draft, isochrone_bytes, thin_isochrone};
use crate::via::{Circle, RoundGates, WithBarriers, WithCircles, between_gate, round_gates};
use crate::{
    Draft, GateFailure, Leave, LegResult, PointKind, Settings, Side, Trip, TripControl,
    TripOutcome, TripPoint, TripStatus, TripWarning, Waypoint,
};
use isochrone::config::{BoatModel, Config};
use isochrone::geo::{LatLon, gc_distance_nm};
use isochrone::hazards::{CheckOptions, Hazards, MaskRequest, Segment, SegmentCheck, SegmentClass};
use isochrone::mask::Mask;
use isochrone::propagate::Counts;
use isochrone::result::{
    BlockReason, Control, Error, Finish, Isochrone, Outcome, Partial, Progress, RoutePoint,
    Warning, Work,
};
use isochrone::run::{End, Request, fuel_warning, route};
use isochrone::weather::{Coverage, Weather};
use std::cell::Cell;

/// Less wind than this is none, m/s.
pub const CALM_MPS: f64 = 0.05;
/// The most waypoints a trip may have (a bound on the loops).
pub const MAX_WAYPOINTS: usize = 64;
/// The longest stay at a stop that is believed: a year, seconds.
const MAX_STAY_S: i64 = 365 * 86_400;
/// The most a draft may stray from the route, nm.
const DRAFT_TOLERANCE_NM: f64 = 0.1;
/// Bytes a finished leg's route point is counted at.
const ROUTE_POINT_BYTES: u64 = 160;

/// Hands the engine the caller's control, and stops a second run that has
/// used up its chart calls.
struct Pass<'a>(&'a mut dyn TripControl, Option<&'a Capped<'a>>);

impl Control for Pass<'_> {
    fn cancelled(&mut self) -> bool {
        self.0.cancelled() || self.1.is_some_and(|c| c.spent.get())
    }
    fn progress(&mut self, p: &Progress) {
        self.0.progress(p);
    }
    fn isochrone(&mut self, iso: &Isochrone) {
        self.0.isochrone(iso);
    }
}

/// The charts, for a limited number of questions: one for each point of the
/// search that needs them (however many points a call carries), and one for
/// each other call. After the last one every question goes unanswered, which the engine takes as refused: nothing is
/// ever passed as clear.
struct Capped<'a> {
    inner: &'a dyn Hazards,
    left: Cell<u32>,
    spent: Cell<bool>,
}

impl Capped<'_> {
    fn take(&self, n: u32) -> bool {
        match self.left.get().checked_sub(n) {
            Some(n) => self.left.set(n),
            None => self.spent.set(true),
        }
        !self.spent.get()
    }
}

impl Hazards for Capped<'_> {
    fn active(&self) -> bool {
        self.inner.active()
    }
    fn check_segments(&self, segments: &[Segment], options: &CheckOptions) -> Vec<SegmentCheck> {
        if !self.take(1) {
            return Vec::new();
        }
        self.inner.check_segments(segments, options)
    }
    fn check_points(
        &self,
        segments: &[Segment],
        points: u32,
        options: &CheckOptions,
    ) -> Vec<SegmentCheck> {
        if !self.take(points) {
            return Vec::new();
        }
        self.inner.check_points(segments, points, options)
    }
    fn points_left(&self) -> u32 {
        if self.spent.get() { 0 } else { self.left.get() }
    }
    fn mask(&self, request: &MaskRequest) -> Option<Mask> {
        if !self.take(1) {
            return None;
        }
        self.inner.mask(request)
    }
    fn safety_depth_m(&self) -> Option<f64> {
        self.inner.safety_depth_m()
    }
}

/// The engine says the end is reached when the front holds it, even if no
/// leg to it is clear: the route then stops at a point near by. Unless the
/// straight leg from there to the end passes the run's own checks, the end
/// was not reached, and it is the same as a leg no point could leave.
fn shut_off(o: &mut Outcome, end: LatLon, config: &Config, hazards: &dyn Hazards) {
    if !matches!(o.finish, Finish::Reached)
        || !o.warnings.contains(&Warning::ArrivalEstimated)
        || !hazards.active()
    {
        return;
    }
    let Some(last) = o.route.last() else {
        return;
    };
    // the depth the engine used: the chart's, or the setting if deeper
    let set = config.hazard.min_depth_m;
    let set = if set.is_nan() { f64::INFINITY } else { set };
    let options = CheckOptions {
        min_depth_m: set.max(hazards.safety_depth_m().unwrap_or(0.0)),
        clearance_m: config.hazard.clearance_m,
    };
    let chord = Segment {
        from: last.at,
        to: end,
    };
    let answer = hazards.check_segments(&[chord], &options);
    let clear = match answer[..] {
        [a] => match a.class {
            SegmentClass::Clear => true,
            SegmentClass::Unknown => !config.hazard.avoid_unknown,
            SegmentClass::Shallow | SegmentClass::Land => false,
        },
        _ => false,
    };
    if clear {
        return;
    }
    o.finish = Finish::Blocked {
        step: o.isochrones.len().saturating_sub(1) as u32,
        reasons: o.counts.clone(),
        reason: BlockReason::NoPointCouldMove,
    };
    o.arrival_ms = None;
    o.warnings.retain(|w| *w != Warning::ArrivalEstimated);
}

/// What a run's result holds while another is made, bytes.
fn held_by(o: &Outcome) -> u64 {
    o.isochrones
        .iter()
        .map(isochrone_bytes)
        .sum::<u64>()
        .saturating_add(o.route.len() as u64 * ROUTE_POINT_BYTES)
}

fn add_work(to: &mut Work, w: Work) {
    to.isochrones += w.isochrones;
    to.candidates += w.candidates;
    to.points_merged += w.points_merged;
    to.peak_bytes = to.peak_bytes.max(w.peak_bytes);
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
        Waypoint::Between { a, b, .. } => mid_point(*a, *b),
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

/// A time at or before `hint` the forecast does not end before: `hint`
/// itself if it is covered or before the forecast, else found by stepping
/// back (doubling, from an hour) to `hi` less up to about 100 years.
fn not_after(weather: &dyn Weather, with_current: bool, hint: i64, hi: i64) -> i64 {
    if weather.covers(hint, with_current) != Coverage::After {
        return hint;
    }
    let mut back: i64 = 3_600_000;
    for _ in 0..40 {
        let t = hi.saturating_sub(back);
        if weather.covers(t, with_current) != Coverage::After {
            return t;
        }
        back = back.saturating_mul(2);
    }
    hint
}

fn no_point_could_move(f: &Finish) -> bool {
    matches!(
        f,
        Finish::Blocked {
            reason: BlockReason::NoPointCouldMove,
            ..
        }
    )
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
    route.truncate(segment + 1);
    let prev = route.last_mut()?;
    // the leg is cut at the crossing: its time and fuel are the part sailed
    if let Some(leg) = prev.leg.as_mut() {
        let old_dt = leg.dt_s;
        let new_dt = (time_ms - prev.time_ms) as f64 / 1000.0;
        leg.dt_s = new_dt;
        if let Some(f) = leg.fuel_l.as_mut() {
            *f = if old_dt > 0.0 {
                *f * new_dt / old_dt
            } else {
                0.0
            };
        }
    }
    let fuel = match (prev.fuel_used_l, prev.leg.as_ref().and_then(|l| l.fuel_l)) {
        (Some(f0), Some(f)) => Some(f0 + f),
        _ => None,
    };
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

/// The fuel of a power boat's trip: the total over the legs routed, and
/// the reserve warning counted over all of them (a stop does not refuel).
fn add_fuel(out: &mut TripOutcome, boat: &BoatModel) {
    let BoatModel::Power(profile) = boat else {
        return;
    };
    // a burn that cannot be used gives no fuel figure (the legs' own
    // warnings say so)
    if !(profile.burn_l_h.is_finite() && profile.burn_l_h >= 0.0) {
        return;
    }
    let total: f64 = out.legs.iter().filter_map(|l| l.fuel_l).sum();
    out.fuel_total_l = Some(total);
    let mut before = 0.0;
    for l in &out.legs {
        let leg_fuel = l.fuel_l.unwrap_or(0.0);
        // the leg's route with the fuel of the legs before it added
        let shifted: Vec<RoutePoint> = l
            .route
            .iter()
            .cloned()
            .map(|mut p| {
                p.fuel_used_l = p.fuel_used_l.map(|f| f + before);
                p
            })
            .collect();
        if let Some(Warning::FuelBelowReserve {
            usable_l,
            at,
            time_ms,
            ..
        }) = fuel_warning(profile, &shifted)
        {
            out.warnings.push(TripWarning::FuelBelowReserve {
                leg: l.index,
                needed_l: total,
                usable_l,
                at,
                time_ms,
            });
            break;
        }
        before += leg_fuel;
    }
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
/// the leg a gate and a no-go circle, and the circles of all the marks bind
/// every leg (the caller's `hazards` wrapped in [`WithCircles`]).
///
/// A turn of 150° or more at a mark to round is a U-turn: the leg is routed
/// in two steps, abeam the mark on the passing side and then to the far
/// side of the circle (one leg in the result), and the leg after it may not
/// cross the half-way gate back ([`WithBarriers`]). The leg must have swept
/// round the mark the right way (counter-clockwise for `Port`), and any
/// leg after a gate that crosses it back fails the trip
/// ([`GateFailure::CrossedBack`]).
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
        fuel_total_l: None,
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
    let mut pre_gates: Vec<Option<Gate>> = vec![None; n_way];
    for (i, w) in trip.waypoints.iter().enumerate() {
        let (prev, next) = (refs[i], refs[i + 2]);
        let gate = match w {
            Waypoint::Round {
                mark,
                side,
                clearance_nm,
            } => round_gates(prev, *mark, *side, *clearance_nm, next, hazards),
            Waypoint::Between { a, b, clearance_nm } => {
                between_gate(prev, *a, *b, *clearance_nm, next)
                    .map(|gate| RoundGates { pre: None, gate })
            }
            _ => continue,
        };
        match gate {
            Ok(g) => {
                out.gates[i] = Some(g.gate);
                pre_gates[i] = g.pre;
            }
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

    // every mark's circle binds every leg: a leg that comes back past a
    // mark must keep clear of it too
    let all_circles: Vec<Circle> = (0..n_way).flat_map(circles_of).collect();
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
            let lo = not_after(weather, with_current, last_covered, t_ms);
            let ends = forecast_end(weather, with_current, lo, t_ms);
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
        // a U-turn mark has an abeam gate too (`pre`): only its existence
        // is used, to tell the turn from a plain gate
        let u_turn = k < n_way && pre_gates[k].is_some();
        let circled = WithCircles {
            inner: hazards,
            circles: all_circles.clone(),
        };
        // after a U-turn's half-way gate the leg must not come back across
        // it
        let mut barriers: Vec<Gate> = Vec::new();
        if k > 0
            && pre_gates[k - 1].is_some()
            && let Some(g) = &out.gates[k - 1]
        {
            barriers.push(g.clone());
        }
        let wrapped: &dyn Hazards = &WithBarriers {
            inner: &circled,
            gates: barriers,
            own: gate.cloned().into_iter().collect(),
        };
        ctl.leg_started(k, n_legs, t_ms);

        let mut route_pts: Vec<RoutePoint> = Vec::new();
        let mut iso: Vec<Isochrone> = Vec::new();
        let mut warnings = Vec::new();
        let mut counts = Counts::default();
        let mut work = Work::default();
        let mut finish = Finish::Reached;
        let mut arrival: Option<i64> = None;
        let mut gate_failure = None;
        let mut fatal = false;
        // one run to the gate line, a U-turn's included: only a crossing
        // the right way (round the mark, for a U-turn) ends it
        'run: {
            // a leg's start goes on with any surviving heading: a start
            // hemmed in by a circle and a one-way gate has few
            let mut config = settings.config.clone();
            config.keep_start_with_any_child = true;
            let mut req = Request::new(pos, target, t_ms, config);
            // a gate is a line: the leg ends at the first crossing, the
            // fastest one anywhere along it
            if let Some(g) = gate {
                req = req.with_end(End::Line {
                    a: g.a,
                    b: g.b,
                    forward_deg: g.forward_deg,
                });
            }
            let stage_held = held_bytes
                .saturating_add(iso.iter().map(isochrone_bytes).sum::<u64>())
                .saturating_add(route_pts.len() as u64 * ROUTE_POINT_BYTES);
            req.budget_bytes = settings.budget_bytes.saturating_sub(stage_held);
            req.max_points = settings.max_points;
            req.max_steps = settings.max_steps;
            // In a harbour an hour's step can miss the mouth, and one that
            // opens away from the destination is left only by going back.
            // If no point could move, the leg is run once more with the
            // retry step and any diverted course; the checks are the same.
            // Only then: the retry step asks the charts far more.
            let mut tried = Work::default();
            let mut run = route(&req, weather, wrapped, &mut Pass(ctl, None));
            // a leg to a place (not to a gate line) must be able to get there
            if let (Ok(o), None) = (&mut run, gate) {
                shut_off(o, target, &req.config, wrapped);
            }
            // Not for a sailing boat in a flat calm: the polar is read
            // below its lightest wind, and it would creep off with none.
            // That holds for shorter steps too, so neither is tried.
            let becalmed = matches!(req.config.boat, BoatModel::Sail(_))
                && weather
                    .wind(pos, t_ms)
                    .is_some_and(|(u, v)| u * u + v * v < CALM_MPS * CALM_MPS);
            let step = settings.retry_step.unwrap_or(req.config.step);
            if let Ok(first) = &mut run
                && no_point_could_move(&first.finish)
                && (req.config.max_diverted_course_deg < 180.0 || step != req.config.step)
                && !becalmed
            {
                // the first result is kept, so what it holds is not free
                first.isochrones = thin_all(&first.isochrones);
                req.budget_bytes = req.budget_bytes.saturating_sub(held_by(first));
                req.config.step = step;
                req.config.max_diverted_course_deg = 180.0;
                ctl.leg_again(k);
                let capped = Capped {
                    inner: wrapped,
                    left: Cell::new(settings.retry_max_chart_calls),
                    spent: Cell::new(false),
                };
                let second = route(&req, weather, &capped, &mut Pass(ctl, Some(&capped)));
                // The second result counts only if it gets to the end: one
                // that was given up, did not fit or got stuck says less than
                // the first. A cancel is the person's, and stands.
                if ctl.cancelled() {
                    let (isochrones, work) = match second {
                        Ok(o) => (o.isochrones, o.work),
                        Err(Error::Cancelled(p)) => (p.isochrones, p.work),
                        Err(_) => (Vec::new(), Work::default()),
                    };
                    run = Err(Error::Cancelled(Box::new(Partial { isochrones, work })));
                } else {
                    match second {
                        Ok(mut o) => {
                            if gate.is_none() {
                                shut_off(&mut o, target, &req.config, wrapped);
                            }
                            if !capped.spent.get() && matches!(o.finish, Finish::Reached) {
                                tried = first.work;
                                run = Ok(o);
                            } else {
                                tried = o.work;
                            }
                        }
                        Err(Error::TooBig { partial, .. }) => tried = partial.work,
                        Err(Error::Cancelled(p)) => tried = p.work,
                        Err(Error::Unsupported(_)) => {}
                    }
                }
            }
            let o = match run {
                Ok(o) => o,
                Err(Error::Cancelled(p)) => {
                    out.status = TripStatus::Cancelled { leg: k };
                    out.partial_isochrones = thin_all(&p.isochrones);
                    fatal = true;
                    break 'run;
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
                    fatal = true;
                    break 'run;
                }
                Err(Error::Unsupported(why)) => {
                    out.status = TripStatus::Unsupported(why);
                    fatal = true;
                    break 'run;
                }
            };
            let mut stage_route = o.route;
            let mut stage_arrival = o.arrival_ms;
            if let (Finish::Reached, Some(g)) = (&o.finish, gate) {
                let pts: Vec<(LatLon, i64)> =
                    stage_route.iter().map(|p| (p.at, p.time_ms)).collect();
                let c = g.first_crossing(&pts);
                match c {
                    Crossing::Right { .. } => stage_arrival = apply_crossing(&mut stage_route, &c),
                    Crossing::WrongWay { .. } => {
                        stage_arrival = None;
                        gate_failure = Some(GateFailure::WrongWay);
                    }
                    Crossing::None => {
                        stage_arrival = None;
                        gate_failure = Some(GateFailure::NotCrossed);
                    }
                }
            }
            route_pts.extend(stage_route);
            iso.extend(thin_all(&o.isochrones));
            // a stage's reserve warning counts that stage alone; the trip
            // counts every leg from the start (below)
            warnings.extend(
                o.warnings
                    .into_iter()
                    .filter(|w| !matches!(w, Warning::FuelBelowReserve { .. })),
            );
            counts.add(&o.counts);
            add_work(&mut work, tried);
            add_work(&mut work, o.work);
            finish = o.finish;
            arrival = stage_arrival;
        }
        if fatal {
            break;
        }
        // a U-turn must have gone round the mark the chosen way
        if let (Some(Waypoint::Round { mark, side, .. }), true, None, Some(_)) =
            (wp, u_turn, gate_failure, arrival)
        {
            let pts: Vec<LatLon> = route_pts.iter().map(|p| p.at).collect();
            let swept = sweep_deg(&pts, *mark);
            let right = match side {
                Side::Port => swept > 0.0,
                Side::Starboard => swept < 0.0,
            };
            if !right {
                arrival = None;
                gate_failure = Some(GateFailure::WrongWay);
            }
        }
        // a leg after a gate must not come back across it
        if k > 0
            && gate_failure.is_none()
            && let Some(prev_gate) = &out.gates[k - 1]
        {
            let pts: Vec<(LatLon, i64)> = route_pts.iter().map(|p| (p.at, p.time_ms)).collect();
            if prev_gate.wrong_way_count(&pts) > 0 {
                arrival = None;
                gate_failure = Some(GateFailure::CrossedBack);
            }
        }

        let (distance_nm, max_tws_kn, max_hs_m) = route_figures(&route_pts);
        let leg_fuel_l = route_pts.last().and_then(|p| p.fuel_used_l);
        if warnings.contains(&Warning::WavesMissing) {
            out.warnings.push(TripWarning::NoWaveForecast { leg: k });
        }
        held_bytes = held_bytes
            .saturating_add(iso.iter().map(isochrone_bytes).sum::<u64>())
            .saturating_add(route_pts.len() as u64 * ROUTE_POINT_BYTES);
        out.legs.push(LegResult {
            index: k,
            to_waypoint: (k < n_way).then_some(k),
            from: pos,
            departure_ms: t_ms,
            arrival_ms: arrival,
            finish: finish.clone(),
            route: route_pts,
            isochrones: iso,
            warnings,
            counts,
            work,
            distance_nm,
            max_tws_kn,
            max_hs_m,
            fuel_l: leg_fuel_l,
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

    add_fuel(&mut out, &settings.config.boat);
    if let (Some(first), Some(ends)) = (first_past, forecast_ends_ms)
        && first < n_legs
    {
        out.warnings.push(TripWarning::LegsPastForecast {
            first_leg: first,
            last_leg: n_legs - 1,
            forecast_ends_ms: ends,
        });
    }
    // the draft may stray from the route by at most min(0.1 nm, half the
    // least clearance asked for), and no chord of it may touch land or a
    // circle
    let least_clearance_nm = trip
        .waypoints
        .iter()
        .filter_map(|w| match w {
            Waypoint::Round { clearance_nm, .. } | Waypoint::Between { clearance_nm, .. } => {
                Some(*clearance_nm)
            }
            _ => None,
        })
        .chain(
            (settings.config.hazard.clearance_m > 0.0)
                .then_some(settings.config.hazard.clearance_m / 1852.0),
        )
        .fold(f64::INFINITY, f64::min);
    let tolerance_nm = (least_clearance_nm / 2.0).min(DRAFT_TOLERANCE_NM);
    let checked = WithCircles {
        inner: hazards,
        circles: all_circles,
    };
    let options = CheckOptions {
        min_depth_m: settings.config.hazard.min_depth_m,
        clearance_m: settings.config.hazard.clearance_m,
    };
    out.draft = build_draft(
        trip,
        &out.legs,
        &out.points,
        n_legs,
        &checked,
        &options,
        tolerance_nm,
    );
    if let Some(total) = out.fuel_total_l {
        let warned = out.warnings.iter().find_map(|w| match w {
            TripWarning::FuelBelowReserve {
                needed_l, usable_l, ..
            } => Some((*needed_l, *usable_l)),
            _ => None,
        });
        let entry = crate::thin::fuel_note_entry(total, warned);
        out.draft.note = crate::thin::draft_note(trip, &out.points, Some(&entry));
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use isochrone::result::Ring;

    #[test]
    fn a_kept_result_counts_its_fronts_and_route() {
        let at = LatLon {
            lat_deg: 0.0,
            lon_deg: 0.0,
        };
        let iso = Isochrone {
            time_ms: 0,
            delta_s: 60.0,
            rings: vec![Ring {
                inverted: false,
                parent: None,
                points: vec![at; 10],
                nodes: vec![0; 10],
            }],
        };
        let point = RoutePoint {
            node: None,
            depth: 0,
            time_ms: 0,
            at,
            leg: None,
            fuel_used_l: None,
            tacked: false,
            jibed: false,
            sail_plan_changed: false,
            depth_unchecked: false,
            data_mask: 0,
        };
        let o = Outcome {
            finish: Finish::Reached,
            isochrones: vec![iso.clone(), iso.clone()],
            route: vec![point; 3],
            arrival_ms: None,
            warnings: Vec::new(),
            counts: Counts::default(),
            work: Work::default(),
            route_check: None,
        };
        assert_eq!(
            held_by(&o),
            2 * isochrone_bytes(&iso) + 3 * ROUTE_POINT_BYTES
        );
    }
}
