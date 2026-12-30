// SPDX-License-Identifier: GPL-3.0-or-later
//
// Ported from weather_routing_pi v1.15.45.7 (commit
// ed07e567c22e5c65d1711f7a4ded654101912043), src/RouteMap.cpp
// (`RouteMap::Propagate`, `DetermineDeltaTime`, `ClosestPosition`),
// src/IsoRoute.cpp (`IsoChron::PropagateIntoList`, `IsoRoute::Propagate`,
// `IsoRoute::PropagateToEnd`), src/Position.cpp (`Position::PropagateToEnd`)
// and src/RouteMapOverlay.cpp (`UpdateDestination`, `GetPlotData`):
//   Copyright (C) 2015 by OpenCPN development team (GPL-3.0-or-later).
//
//! A whole run: isochrone after isochrone until the front holds the end.

use std::collections::VecDeque;

use crate::boat_speed::{
    Ctx, ground_to_water_frame, heading_resolve, power_leg_check, read_weather,
};
use crate::budget::{
    Budget, EXTRACT_TEMP_BYTES, HEADING_TEMP_BYTES, ISO_BYTES, LAST_LEG_POINT_BYTES, NODE_BYTES,
    POS_NODE_BYTES, RING_BYTES, ROUTE_NODE_BYTES, SKIP_NODE_BYTES, STORED_POINT_BYTES,
    WALK_POINT_BYTES, growth_bytes,
};
use crate::config::{BoatModel, Config, Step};
pub use crate::end_line::End;
use crate::end_line::LineGeom;
use crate::follow_water::{FollowWater, MAX_BATCH, Masked, passage_floor_s, speed_bound_kn};
use crate::geo::{LatLon, gc_destination, gc_distance_nm, gc_inverse};
use crate::hazards::{CheckOptions, Hazards, MaskRequest, Segment, SegmentCheck};
use crate::mask::{DistanceGrid, MAX_MASK_CELLS, Mask};

/// The deepest a route can ask for, metres: an infinite or absurd setting
/// is held to this, never dropped to nothing.
const MAX_DEPTH_M: f64 = 10_000.0;
use crate::position::{DataMask, Position, PropagationError};
use crate::propagate::{
    Counts, Fan, check_options, finish_fan, make_fan, propagate_to_end, verdict, wrapped_segment,
};
use crate::reduce::{DEFAULT_MAX_POINTS, ReduceError};
use crate::result::{
    BlockReason, Control, Error, Finish, FuelField, Isochrone, Leg, Outcome, Partial, Progress,
    Ring, RouteCheck, RouteFailure, RoutePoint, Warning, Work,
};
use crate::ring::{IsoPoint, Pool, RouteId, RouteList};
use crate::weather::{Coverage, Weather};

/// The default for [`Request::fine_reach_steps`]: the fine fan is used
/// where a hazard is within four steps' sailing. Measured on a coastal
/// run (`docs/perf-notes.md`): about the same route as the fine fan
/// everywhere, in less than half the time.
pub const FINE_REACH_STEPS: f64 = 4.0;

/// The default for [`Request::step_floor_isochrones`]. A 40 nm coastal trip
/// stays at the 5 min shortest step; a 300 nm passage along a coast gets
/// about 20 min instead of 241 isochrones at 10 min and the budget gone at
/// 5 min (`docs/perf-notes.md`).
pub const STEP_FLOOR_ISOCHRONES: f64 = 200.0;

/// The most points of a ring whose legs are asked about in one call. The
/// chart engine takes a limited number of calls a second, so a call a point
/// is slow near a coast.
const BATCH_POINTS: usize = 64;

/// And the most legs: a chart call has a few seconds before the service
/// gives it up as busy, and a cancel waits for the call in hand.
const BATCH_LEGS: usize = 1_000;

/// A point's fan waiting for its step to be applied.
struct Ready {
    /// The node it was made for: a fan is never applied to another.
    id: u32,
    fan: Fan,
    point: Position,
    /// Its legs are in the batch's call (else `answers` has them already).
    asks: bool,
    answers: Option<Vec<SegmentCheck>>,
}

/// The fans of the next points of a ring, made ahead of the pass that
/// applies them in order.
struct Batch {
    ready: VecDeque<Ready>,
    /// The legs of the fans that ask, one after another, until asked.
    segments: Vec<Segment>,
    points: u32,
}

/// What to route.
#[derive(Clone, Debug)]
pub struct Request {
    pub start: LatLon,
    /// Where to: a point (the classic) or a line to cross (design §8.5).
    pub end: End,
    /// UTC milliseconds.
    pub departure_ms: i64,
    /// The settings. [`route`] sets the route on a copy
    /// ([`Config::set_route`]), so `start` and `end` here win over any in
    /// the config.
    pub config: Config,
    /// What the host gave the run, bytes; the run holds at most 80% of it.
    pub budget_bytes: u64,
    /// The cap on points in one isochrone (not classic).
    pub max_points: usize,
    /// The most isochrones to make, the start included. The classic code
    /// has no limit.
    pub max_steps: u32,
    /// Where the step follows the water, the fan of headings is finer
    /// within this many steps' sailing of a hazard (the step being sailed,
    /// at the fastest the boat goes), never wider than two longest steps'
    /// sailing. Not classic. `f64::INFINITY` is that outer limit.
    pub fine_reach_steps: f64,
    /// Where the step follows the water: about how many isochrones the
    /// shortest step may make over the passage. A passage whose estimated
    /// time over this is more than the shortest step gets that longer one
    /// ([`Warning::ShortestStepRaised`]). Not classic.
    /// `f64::INFINITY` keeps the setting whatever it costs.
    pub step_floor_isochrones: f64,
}

impl Request {
    /// The same request, going to `end` (a point or a line).
    pub fn with_end(mut self, end: End) -> Request {
        self.end = end;
        self
    }

    /// A request with the usual limits: 256 MiB, 5,000 points an
    /// isochrone, 1,000 isochrones.
    pub fn new(start: LatLon, end: LatLon, departure_ms: i64, config: Config) -> Request {
        Request {
            start,
            end: End::Point(end),
            departure_ms,
            config,
            budget_bytes: 256 * 1024 * 1024,
            max_points: DEFAULT_MAX_POINTS,
            max_steps: 1000,
            fine_reach_steps: FINE_REACH_STEPS,
            step_floor_isochrones: STEP_FLOOR_ISOCHRONES,
        }
    }
}

// ------------------------------------------------------------ the tree ----

const NO_NODE: u32 = u32::MAX;

/// What the ring code carries for a point: where it is, and which node of
/// the route tree it is. A copy of a point in the next isochrone keeps the
/// node (the classic copy keeps `parent` and every field).
#[derive(Clone, Copy, Debug)]
struct Pt {
    lat: f64,
    lon: f64,
    id: u32,
}

impl IsoPoint for Pt {
    fn lat_deg(&self) -> f64 {
        self.lat
    }
    fn lon_deg(&self) -> f64 {
        self.lon
    }
}

/// A point of the route tree (the classic `Position`, less what can be read
/// from the parent). Nodes live for the whole run and are numbered in the
/// order they are made; the ones a merge threw away are dropped after each
/// step, so the numbers stay small.
#[derive(Clone, Copy, Debug)]
struct Node {
    at: LatLon,
    parent: u32,
    /// Isochrones between the start and this point.
    depth: u32,
    heading_deg: f64,
    bearing_deg: f64,
    polar: i32,
    tacks: u32,
    jibes: u32,
    sail_plan_changes: u32,
    data_mask: DataMask,
    error: PropagationError,
    tacked: bool,
    jibed: bool,
    sail_plan_changed: bool,
    data_deficient: bool,
    propagated: bool,
    depth_unchecked: bool,
}

impl Node {
    fn from_position(p: &Position, depth: u32) -> Node {
        Node {
            at: p.at,
            parent: p
                .parent
                .and_then(|i| u32::try_from(i).ok())
                .unwrap_or(NO_NODE),
            depth,
            heading_deg: p.parent_heading_deg,
            bearing_deg: p.parent_bearing_deg,
            polar: p.polar.and_then(|i| i32::try_from(i).ok()).unwrap_or(-1),
            tacks: p.tacks,
            jibes: p.jibes,
            sail_plan_changes: p.sail_plan_changes,
            data_mask: p.data_mask,
            error: p.error,
            tacked: p.tacked,
            jibed: p.jibed,
            sail_plan_changed: p.sail_plan_changed,
            data_deficient: p.data_deficient,
            propagated: p.propagated,
            depth_unchecked: p.depth_unchecked,
        }
    }

    fn position(&self, nodes: &[Node]) -> Position {
        let parent = (self.parent != NO_NODE).then_some(self.parent as usize);
        Position {
            at: self.at,
            parent,
            parent_at: parent.and_then(|i| nodes.get(i)).map(|n| n.at),
            parent_heading_deg: self.heading_deg,
            parent_bearing_deg: self.bearing_deg,
            polar: usize::try_from(self.polar).ok(),
            tacks: self.tacks,
            jibes: self.jibes,
            sail_plan_changes: self.sail_plan_changes,
            tacked: self.tacked,
            jibed: self.jibed,
            sail_plan_changed: self.sail_plan_changed,
            data_mask: self.data_mask,
            data_deficient: self.data_deficient,
            propagated: self.propagated,
            error: self.error,
            depth_unchecked: self.depth_unchecked,
        }
    }
}

/// A leg of the newest step that crosses the end line the right way.
#[derive(Clone, Copy, Debug)]
struct LineHit {
    /// The node the leg leaves (in the second-last isochrone).
    parent: u32,
    /// How far along the leg the crossing is, 0…1.
    frac: f64,
    /// The crossing.
    at: LatLon,
    /// The node at the leg's end, as the step made it (it may not survive
    /// the merge).
    child: Node,
}

/// The newest isochrone as the ring code holds it.
struct Live {
    pool: Pool<Pt>,
    roots: Vec<RouteId>,
}

/// A longitude continuous with its parent's: the classic ring code compares
/// plain numbers, so a front must not jump 360° (design: A7 call sites).
fn unwrap_lon(parent_lon: f64, lon: f64) -> f64 {
    let mut d = lon - parent_lon;
    let mut laps = 0;
    while d > 180.0 && laps < 4 {
        d -= 360.0;
        laps += 1;
    }
    while d < -180.0 && laps < 8 {
        d += 360.0;
        laps += 1;
    }
    parent_lon + d
}

/// The rings of a pool, a ring then its holes (the classic order), as an
/// [`Isochrone`].
fn collect(pool: &Pool<Pt>, roots: &[RouteId], time_ms: i64, delta_s: f64) -> Isochrone {
    let mut rings: Vec<Ring> = Vec::new();
    // (ring, index of its parent ring)
    let mut stack: Vec<(RouteId, Option<usize>)> = roots.iter().rev().map(|&r| (r, None)).collect();
    let mut steps = 0usize;
    while let Some((r, parent)) = stack.pop() {
        steps += 1;
        if steps > pool.count_slots() + roots.len() + 2 {
            break;
        }
        let idx = rings.len();
        let pts = pool.ring_points(r);
        let mut points = Vec::with_capacity(pts.len());
        let mut nodes = Vec::with_capacity(pts.len());
        for p in pts {
            if let Some(d) = pool.payload(p) {
                points.push(LatLon {
                    lat_deg: pool.lat_deg(p),
                    lon_deg: pool.lon_deg(p),
                });
                nodes.push(d.id);
            }
        }
        rings.push(Ring {
            inverted: pool.direction(r) == -1,
            parent,
            points,
            nodes,
        });
        for c in pool.children(r).into_iter().rev() {
            stack.push((c, Some(idx)));
        }
    }
    rings.shrink_to_fit();
    Isochrone {
        time_ms,
        delta_s,
        rings,
    }
}

/// What a stored isochrone takes: its arrays by capacity.
fn iso_bytes(iso: &Isochrone) -> u64 {
    iso.rings.capacity() as u64 * RING_BYTES
        + iso
            .rings
            .iter()
            .map(|r| r.points.capacity().max(r.nodes.capacity()) as u64 * STORED_POINT_BYTES)
            .sum::<u64>()
}

/// What a ring pool takes: its arrays by capacity (a `Vec` that grew by
/// doubling holds room it does not use).
fn pool_bytes(pool: &Pool<Pt>) -> u64 {
    let s = pool.slots();
    s.pos_cap as u64 * POS_NODE_BYTES
        + s.skip_cap as u64 * SKIP_NODE_BYTES
        + s.route_cap as u64 * ROUTE_NODE_BYTES
}

/// Where the run is going, for the distances the run asks of it.
#[derive(Clone, Copy)]
struct Goal<'a> {
    /// The classic's `end`: the end point, or for a line its point nearest
    /// to the start.
    end: LatLon,
    line: Option<&'a LineGeom>,
}

impl Goal<'_> {
    /// The distance the step rule uses (`DistGreatCircle`).
    fn classic_nm(&self, p: LatLon) -> f64 {
        self.line
            .map_or_else(|| gc_distance_nm(p, self.end), |l| l.distance_nm(p))
    }

    /// The distance of the progress report and the forecast end.
    fn inverse_nm(&self, p: LatLon) -> f64 {
        self.line
            .map_or_else(|| gc_inverse(p, self.end).1, |l| l.distance_nm(p))
    }
}

/// `RouteMap::DetermineDeltaTime`'s factor: within 40 nm of the start or
/// the end the step shrinks to between 10% and 100% of the set step, by
/// how close the newest isochrone is. For the first step (no isochrone) it
/// is the minimum, 10%.
fn classic_factor(newest: Option<&Isochrone>, cfg: &Config, goal: &Goal) -> f64 {
    const PROXIMITY_NM: f64 = 40.0;
    const MIN_REDUCTION: f64 = 0.1;
    let Some(iso) = newest else {
        return MIN_REDUCTION;
    };
    let mut min_dist_to_end = f64::INFINITY;
    let mut max_dist_from_start = f64::NEG_INFINITY;
    for ring in iso.rings.iter().filter(|r| r.parent.is_none()) {
        for &p in &ring.points {
            let from_start = gc_distance_nm(p, cfg.start);
            let to_end = goal.classic_nm(p);
            // std::min / std::max with their argument order
            if to_end < min_dist_to_end {
                min_dist_to_end = to_end;
            }
            if max_dist_from_start < from_start {
                max_dist_from_start = from_start;
            }
        }
    }
    let mut start_factor = 1.0;
    let mut end_factor = 1.0;
    if max_dist_from_start < PROXIMITY_NM {
        start_factor = MIN_REDUCTION + (0.9 * max_dist_from_start / PROXIMITY_NM);
    }
    if min_dist_to_end < PROXIMITY_NM {
        end_factor = MIN_REDUCTION + (0.9 * min_dist_to_end / PROXIMITY_NM);
    }
    if end_factor < start_factor {
        end_factor
    } else {
        start_factor
    }
}

/// `RouteMap::DetermineDeltaTime`: the step for the next isochrone, from the
/// newest one. Within 40 nm of the start or the end it shrinks, to 10% of
/// the set step, and it is never under 10 s (the plan says 60 s; the code
/// says 10).
fn determine_delta_s(newest: Option<&Isochrone>, set_s: f64, cfg: &Config, goal: &Goal) -> f64 {
    let d = set_s * classic_factor(newest, cfg, goal);
    if d < 10.0 { 10.0 } else { d }
}

/// The step the isochrone `iso` is stepped from, where the step follows the
/// water (design §3.3): `0.5 · d / v` held between the shortest and longest
/// step, and no longer than the classic start-and-end rule allows with the
/// longest step as its set step.
fn water_delta_s(
    w: &FollowWater,
    cfg: &Config,
    goal: &Goal,
    weather: &dyn Weather,
    iso: &Isochrone,
) -> f64 {
    let d = w.nearest_nm(iso);
    let v = speed_bound_kn(cfg, weather, iso, w.max_s);
    let cap = (w.max_s * classic_factor(Some(iso), cfg, goal)).max(10.0);
    w.step_s(d, v, cap)
}

/// What the run keeps of each isochrone for the nearest-point search, made
/// while the ring pool of that isochrone is alive (the classic walks the
/// skip lists of the rings, so ties are broken as it breaks them).
#[derive(Clone, Copy, Debug)]
struct Front {
    /// `IsoChron::ClosestPosition` to the end: the node and its squared
    /// distance in degrees. Holes (inverted regions) are searched too: the
    /// classic `IsoRoute::ClosestPosition` goes through its children.
    closest: Option<(u32, f64)>,
    /// `IsoChron::Contains` the end point.
    contains: bool,
}

/// The front of a pool: its nearest point to `end` and whether it holds it.
fn front_of(pool: &Pool<Pt>, roots: &[RouteId], end: LatLon) -> Front {
    let closest = pool
        .chron_closest_position(roots, end.lat_deg, end.lon_deg)
        .and_then(|(p, d)| pool.payload(p).map(|pt| (pt.id, d)));
    let ringed: Vec<RouteId> = roots
        .iter()
        .copied()
        .filter(|&r| pool.count(r) >= 3)
        .collect();
    Front {
        closest,
        contains: pool.chron_contains(&ringed, end.lat_deg, end.lon_deg),
    }
}

/// `RouteMap::ClosestPosition` (with no time asked for): from the newest
/// isochrone back, the nearest point; it goes on to an older isochrone only
/// while the isochrone it just looked at holds the end point, and takes an
/// older point on a tie (`dist <= mindist`).
fn closest_in_front(fronts: &[Front]) -> Option<u32> {
    let mut best: Option<u32> = None;
    let mut mindist = f64::INFINITY;
    for f in fronts.iter().rev() {
        let (pos, dist) = f
            .closest
            .map_or((None, f64::INFINITY), |(n, d)| (Some(n), d));
        if dist > mindist {
            break;
        }
        if let Some(n) = pos
            && dist <= mindist
        {
            best = Some(n);
            mindist = dist;
        }
        if !f.contains {
            break;
        }
    }
    best
}

/// The node of the newest front nearest to the goal: for a point, the
/// classic's `ClosestPosition`; for a line, by distance to the line.
fn closest_node(goal: &Goal, isos: &[Isochrone], fronts: &[Front]) -> Option<u32> {
    let Some(line) = goal.line else {
        return closest_in_front(fronts);
    };
    let iso = isos.last()?;
    let mut best: Option<(u32, f64)> = None;
    for ring in &iso.rings {
        for (&p, &id) in ring.points.iter().zip(&ring.nodes) {
            let d = line.distance_nm(p);
            if d.is_finite() && best.is_none_or(|b| d < b.1) {
                best = Some((id, d));
            }
        }
    }
    best.map(|b| b.0)
}

fn nearest_nm(iso: &Isochrone, goal: &Goal) -> f64 {
    iso.rings
        .iter()
        .flat_map(|r| r.points.iter())
        .map(|&p| goal.inverse_nm(p))
        .fold(f64::INFINITY, |a, b| if b < a { b } else { a })
}

/// What a pool of `fan` more points needs in the moment it grows.
fn pool_growth(pool: &Pool<Pt>, add_points: usize, add_rings: usize) -> u64 {
    let s = pool.slots();
    growth_bytes(s.pos_cap, s.pos_len, add_points, POS_NODE_BYTES)
        + growth_bytes(s.skip_cap, s.skip_len, add_points, SKIP_NODE_BYTES)
        + growth_bytes(s.route_cap, s.route_len, add_rings, ROUTE_NODE_BYTES)
}

#[cfg(test)]
thread_local! {
    /// Tests only: an upper limit for the work of each merge, to make
    /// `Reduced::truncated` happen.
    static MERGE_FUEL_CAP: std::cell::Cell<Option<u64>> = const { std::cell::Cell::new(None) };
}

/// How the length of a step is chosen.
#[derive(Clone, Copy)]
enum Stepping {
    /// The classic: one set length, shortened near the start and end.
    Fixed(f64),
    /// Design §3.3: from the water ahead.
    Water { min_s: f64, max_s: f64 },
}

fn validate(req: &Request) -> Result<Stepping, Error> {
    let bad = |what: &str| Err(Error::Unsupported(what.to_string()));
    let place = |p: LatLon| {
        p.lat_deg.is_finite()
            && p.lon_deg.is_finite()
            && p.lat_deg.abs() <= 90.0
            && p.lon_deg.abs() <= 360.0
    };
    if !place(req.start) {
        return bad("the start point is not a place");
    }
    match req.end {
        End::Point(p) if !place(p) => return bad("the end point is not a place"),
        End::Line { a, b, forward_deg } => {
            if !place(a) || !place(b) {
                return bad("an end of the end line is not a place");
            }
            if LineGeom::new(a, b, forward_deg).is_none() {
                return bad("the end line has no length or no direction");
            }
        }
        End::Point(_) => {}
    }
    if req.max_steps == 0 {
        return bad("max_steps must be at least 1");
    }
    match req.config.step {
        Step::Fixed(s) if s.is_finite() && s > 0.0 => Ok(Stepping::Fixed(s)),
        Step::Fixed(_) => bad("the time step must be a number above 0 seconds"),
        Step::FollowWater { min_s, max_s }
            if min_s.is_finite() && max_s.is_finite() && min_s >= 10.0 && max_s >= min_s =>
        {
            Ok(Stepping::Water { min_s, max_s })
        }
        Step::FollowWater { .. } => bad(
            "the shortest and longest step must be numbers, the shortest at least 10 seconds \
             and no more than the longest",
        ),
    }
}

/// What to ask the chart engine for as the safety mask (design §6.2): the
/// area of the passage with a margin, in cells of about 1/100 of its width,
/// between 0.005° and 0.05°, and never more than the cap of cells. `None`
/// if no such mask can be asked for.
fn mask_request(
    cfg: &Config,
    line: Option<(LatLon, LatLon)>,
    options: CheckOptions,
) -> Option<MaskRequest> {
    // a margin as wide as the passage is long (at least half a degree),
    // since the front fans out to both sides and a point outside the mask
    // is not cleared by it
    const MIN_MARGIN_DEG: f64 = 0.5;
    let (s, e) = (cfg.start, cfg.end);
    let (mut lat0, mut lat1) = (s.lat_deg.min(e.lat_deg), s.lat_deg.max(e.lat_deg));
    let (mut lon0, mut lon1) = (s.lon_deg.min(e.lon_deg), s.lon_deg.max(e.lon_deg));
    // the ends of an end line too (its longitudes, taken the near way
    // round from the end's, as the mask runs east past 180)
    if let Some((a, b)) = line {
        for p in [a, b] {
            let mut lon = p.lon_deg;
            while lon - e.lon_deg > 180.0 {
                lon -= 360.0;
            }
            while lon - e.lon_deg < -180.0 {
                lon += 360.0;
            }
            lat0 = lat0.min(p.lat_deg);
            lat1 = lat1.max(p.lat_deg);
            lon0 = lon0.min(lon);
            lon1 = lon1.max(lon);
        }
    }
    let mid_cos = libm::cos(((lat0 + lat1) / 2.0).to_radians()).max(0.05);
    let ext = (lat1 - lat0).max((lon1 - lon0) * mid_cos);
    let margin = ext.max(MIN_MARGIN_DEG);
    let south = (lat0 - margin).max(-89.9);
    let north = (lat1 + margin).min(89.9);
    let (west, east) = (lon0 - margin / mid_cos, lon1 + margin / mid_cos);
    let (h, w) = (north - south, east - west);
    if !(h > 0.0 && w > 0.0 && w <= 360.0) || !h.is_finite() {
        return None;
    }
    let mut cell = (h.max(w) / 100.0).clamp(0.005, 0.05);
    // over the cap: coarser cells, never more cells
    for _ in 0..4 {
        let cells = (h / cell).ceil() * (w / cell).ceil();
        if cells <= MAX_MASK_CELLS as f64 {
            // the far edges sit a quarter cell short of the last column and
            // row, so a host that rounds up gets exactly these
            let cols = (w / cell).ceil();
            let rows = (h / cell).ceil();
            return Some(MaskRequest {
                south_deg: south,
                west_deg: west,
                north_deg: south + (rows - 0.25) * cell,
                east_deg: west + (cols - 0.25) * cell,
                cell_deg: cell,
                options,
            });
        }
        cell *= (cells / MAX_MASK_CELLS as f64).sqrt() * 1.01;
    }
    None
}

/// Route from `start` to `end` as the classic plugin does.
///
/// `weather` answers for the whole run; `hazards` says where the boat may
/// not go ([`crate::hazards::NoHazards`] for reference runs); `ctl` gets
/// the progress and is asked whether to stop.
///
/// The run follows `RouteMap::Propagate` step by step: the step for the next
/// isochrone is worked out from the newest one, every point that has not
/// been stepped from steps (the weather at the newest isochrone's time), the
/// old front (without the points that did not move) and the new rings are
/// merged, and the front is complete when it contains the end point.
/// Then, as `RouteMapOverlay::UpdateDestination` does, the second-last front
/// is asked how fast each point gets to the end.
///
/// Never panics on odd numbers; stops with [`Error::TooBig`] before it holds
/// more than 80% of the budget.
pub fn route(
    req: &Request,
    weather: &dyn Weather,
    hazards: &dyn Hazards,
    ctl: &mut dyn Control,
) -> Result<Outcome, Error> {
    let stepping = validate(req)?;
    let mut cfg = req.config.clone();
    // the line, and the point the settings see as the end (the classic's
    // `end`): for a line, its nearest point to the start
    let line: Option<LineGeom> = match req.end {
        End::Line { a, b, forward_deg } => LineGeom::new(a, b, forward_deg),
        End::Point(_) => None,
    };
    let target = match (req.end, &line) {
        (End::Point(p), _) => p,
        (End::Line { a, .. }, None) => a,
        (End::Line { .. }, Some(l)) => l.nearest_point(req.start),
    };
    cfg.set_route(req.start, target);
    cfg.end_is_line = line.is_some();
    cfg.end_line = line;
    let line_ends = match req.end {
        End::Line { a, b, .. } => Some((a, b)),
        End::Point(_) => None,
    };
    if let Stepping::Fixed(set_s) = stepping {
        cfg.step = Step::Fixed(set_s);
    }
    let budget = Budget::new(req.budget_bytes);
    let active = hazards.active();
    // the depth the route needs: the chart's safety depth (G17 (d)), raised
    // by the setting if it asks for more
    if active {
        let chart = hazards
            .safety_depth_m()
            .filter(|d| d.is_finite() && *d > 0.0)
            .unwrap_or(0.0);
        // a setting that is not a number, or is infinite, asks for the
        // deepest there is: never for none (fail safe)
        let set = if cfg.hazard.min_depth_m.is_nan() {
            MAX_DEPTH_M
        } else {
            cfg.hazard.min_depth_m.min(MAX_DEPTH_M)
        };
        cfg.hazard.min_depth_m = chart.max(set).min(MAX_DEPTH_M);
    }
    let options = CheckOptions {
        min_depth_m: cfg.hazard.min_depth_m,
        clearance_m: cfg.hazard.clearance_m,
    };
    // the safety mask (design §6.2), and from it the distance to hazards
    let mask: Option<Mask> = if active {
        mask_request(&cfg, line_ends, options).and_then(|r| hazards.mask(&r))
    } else {
        None
    };
    // the grid takes 4 bytes a cell: refuse before making it if it is too big
    if matches!(stepping, Stepping::Water { .. })
        && let Some(m) = &mask
    {
        let needed = m.bytes() + u64::from(m.columns()) * u64::from(m.rows()) * 4;
        if !budget.allows(needed) {
            return Err(Error::TooBig {
                step: 0,
                needed_bytes: needed,
                limit_bytes: budget.limit(),
                partial: Box::new(Partial {
                    isochrones: Vec::new(),
                    work: Work::default(),
                }),
            });
        }
    }
    let mut water: Option<FollowWater> = match stepping {
        Stepping::Water { min_s, max_s } => Some(FollowWater {
            min_s,
            max_s,
            active,
            grid: mask.as_ref().map(DistanceGrid::from_mask),
        }),
        Stepping::Fixed(_) => None,
    };
    // what the mask and the grid hold for the whole run
    let static_bytes: u64 = mask.as_ref().map_or(0, Mask::bytes)
        + water
            .as_ref()
            .and_then(|w| w.grid.as_ref())
            .map_or(0, DistanceGrid::bytes);
    let raw_hazards = hazards;
    let masked = Masked::new(hazards, mask.as_ref(), options);
    let hazards: &dyn Hazards = &masked;
    let options_of_a_leg = check_options(&cfg);
    let goal = Goal {
        end: cfg.end,
        line: line.as_ref(),
    };
    let end_query = Position::snap(cfg.end);
    let total_nm = goal.inverse_nm(cfg.start);
    let power = matches!(cfg.boat, BoatModel::Power(_));
    // the fan, at its finest where the step follows the water (near
    // hazards the headings go by 5°)
    let fan = if power {
        let n = cfg.power_headings().len();
        if water.is_some() {
            n.max(
                cfg.power_headings_by(cfg.fine_step_deg(cfg.power_heading_step_deg))
                    .len(),
            )
        } else {
            n
        }
    } else {
        let n = cfg.degree_steps().len();
        if water.is_some() {
            n.max(cfg.degree_steps_by(cfg.fine_step_deg(cfg.by_deg)).len())
        } else {
            n
        }
    } as u64;
    // fans made ahead are not in what the memory checks count: keep them
    // to a small part (under a twentieth) of what the run was given
    let batch_points = usize::try_from(req.budget_bytes / 20 / (fan.max(1) * HEADING_TEMP_BYTES))
        .unwrap_or(BATCH_POINTS)
        .clamp(1, BATCH_POINTS);

    let mut nodes: Vec<Node> = Vec::new();
    let mut isos: Vec<Isochrone> = Vec::new();
    let mut fronts: Vec<Front> = Vec::new();
    let mut live = Live {
        pool: Pool::new(),
        roots: Vec::new(),
    };
    let mut new_time_ms = req.departure_ms;
    let mut work = Work::default();
    let mut counts = Counts::default();
    let mut warnings: Vec<Warning> = Vec::new();
    // the legs of the last step that crossed the end line (a line run)
    let mut line_hits: Vec<LineHit> = Vec::new();
    // bytes of the stored isochrones (by capacity), and the most the run
    // has counted itself holding at any check
    let mut stored: u64 = 0;
    let mut peak: u64 = 0;
    let mut last_report: u64 = 0;
    let mut waves_missing = false;

    // What the run holds now, by capacity: the route tree, the stored
    // isochrones and the list of them, and `$pool`.
    macro_rules! held {
        ($pool:expr) => {
            static_bytes
                + nodes.capacity() as u64 * NODE_BYTES
                + stored
                + isos.capacity() as u64 * ISO_BYTES
                + pool_bytes($pool)
        };
    }
    macro_rules! cancelled {
        () => {
            Error::Cancelled(Box::new(Partial {
                isochrones: std::mem::take(&mut isos),
                work,
            }))
        };
    }

    macro_rules! too_big {
        ($step:expr, $needed:expr) => {
            Error::TooBig {
                step: $step,
                needed_bytes: $needed,
                limit_bytes: budget.limit(),
                partial: Box::new(Partial {
                    isochrones: std::mem::take(&mut isos),
                    work,
                }),
            }
        };
    }

    // Stop before the run holds more than it may: `$needed` is what it
    // would hold at the worst moment of what comes next.
    macro_rules! check {
        ($step:expr, $needed:expr) => {{
            let needed: u64 = $needed;
            peak = peak.max(needed);
            work.peak_bytes = peak;
            if !budget.allows(needed) {
                return Err(too_big!($step, needed));
            }
        }};
    }

    let finish_step =
        |k: u32, isos: &[Isochrone], work: &Work, last_report: &mut u64, ctl: &mut dyn Control| {
            let nm = isos.last().map_or(total_nm, |i| nearest_nm(i, &goal));
            let fraction = if total_nm > 0.0 && nm.is_finite() {
                (1.0 - nm / total_nm).clamp(0.0, 1.0)
            } else {
                0.0
            };
            if let Some(iso) = isos.last() {
                ctl.isochrone(iso);
            }
            ctl.progress(&Progress {
                step: k,
                time_ms: isos.last().map_or(req.departure_ms, |i| i.time_ms),
                fraction,
                nm_to_go: nm,
                candidates: work.candidates,
            });
            *last_report = work.candidates;
        };

    let finish: Finish;
    loop {
        let k = isos.len() as u32;
        if k >= req.max_steps {
            finish = Finish::StepLimit {
                max_steps: req.max_steps,
            };
            break;
        }
        if ctl.cancelled() {
            return Err(cancelled!());
        }

        // ---- the first isochrone: the start alone ----
        if k == 0 {
            let time_ms = new_time_ms;
            let mut delta = match stepping {
                Stepping::Fixed(set_s) => determine_delta_s(None, set_s, &cfg, &goal),
                // set once the isochrone is made, from its own points
                Stepping::Water { .. } => 0.0,
            };
            if matches!(stepping, Stepping::Fixed(_)) {
                new_time_ms = new_time_ms.saturating_add((delta as i64).saturating_mul(1000));
            }
            let start = Position::start(cfg.start);
            check!(
                0,
                held!(&live.pool)
                    + growth_bytes(nodes.capacity(), nodes.len(), 1, NODE_BYTES)
                    + pool_growth(&live.pool, 1, 1)
                    + NODE_BYTES
                    + POS_NODE_BYTES
                    + SKIP_NODE_BYTES
                    + ROUTE_NODE_BYTES
                    + RING_BYTES
                    + STORED_POINT_BYTES
                    + ISO_BYTES
            );
            nodes.push(Node::from_position(&start, 0));
            let r = live.pool.add_single_point_ring(Pt {
                lat: start.at.lat_deg,
                lon: start.at.lon_deg,
                id: 0,
            });
            live.pool.reduce_close_points(r);
            live.roots = vec![r];
            fronts.push(front_of(&live.pool, &live.roots, end_query));
            let mut iso = collect(&live.pool, &live.roots, time_ms, delta);
            if let Some(w) = &mut water {
                // a long passage along a coast must not make hundreds of
                // short steps: raise the shortest one (never over the
                // longest)
                let v = speed_bound_kn(&cfg, weather, &iso, w.max_s);
                let floor_s = passage_floor_s(total_nm, v, req.step_floor_isochrones);
                if w.active && floor_s > w.min_s {
                    let used_s = floor_s.min(w.max_s);
                    if used_s > w.min_s {
                        warnings.push(Warning::ShortestStepRaised {
                            set_s: w.min_s,
                            used_s,
                        });
                        w.min_s = used_s;
                    }
                }
                delta = water_delta_s(w, &cfg, &goal, weather, &iso);
                iso.delta_s = delta;
                new_time_ms = new_time_ms.saturating_add((delta as i64).saturating_mul(1000));
            }
            stored += iso_bytes(&iso);
            isos.push(iso);
            work.isochrones = 1;
            finish_step(0, &isos, &work, &mut last_report, ctl);
            continue;
        }

        // ---- every later one: the newest front steps ----
        let prev_time_ms = isos[k as usize - 1].time_ms;
        let prev_delta_s = isos[k as usize - 1].delta_s;
        match weather.covers(prev_time_ms, cfg.currents) {
            Coverage::Covered => {}
            Coverage::Before => {
                // nothing to start from: the forecast begins after the
                // departure
                finish = Finish::Blocked {
                    step: k,
                    reasons: Counts::default(),
                    reason: BlockReason::DepartureBeforeForecast,
                };
                break;
            }
            Coverage::After => {
                // the classic: "Isochrone exceeds GRIB data range"
                let nm = nearest_nm(&isos[k as usize - 1], &goal);
                finish = Finish::ForecastEnded {
                    short_by_nm: nm,
                    at_ms: prev_time_ms,
                };
                break;
            }
        }
        let time_ms = new_time_ms;
        let mut delta_s = match stepping {
            Stepping::Fixed(set_s) => determine_delta_s(isos.last(), set_s, &cfg, &goal),
            // set once the isochrone is made, from its own points
            Stepping::Water { .. } => 0.0,
        };
        if matches!(stepping, Stepping::Fixed(_)) {
            new_time_ms = new_time_ms.saturating_add((delta_s as i64).saturating_mul(1000));
        }
        // where the step follows the water, the fan is finer near hazards:
        // `step_v_kn` is the fastest the boat goes in this step
        let step_v_kn = if water.is_some() {
            speed_bound_kn(
                &cfg,
                weather,
                &isos[k as usize - 1],
                water.as_ref().map_or(0.0, |w| w.max_s),
            )
        } else {
            0.0
        };

        let tail = nodes.len();
        let mut pool = std::mem::take(&mut live.pool);
        #[cfg(test)]
        {
            pool.fuel_cap = MERGE_FUEL_CAP.with(|c| c.get());
        }
        let roots = std::mem::take(&mut live.roots);
        // walking the old front makes lists of its points
        let walk_bytes = pool.live_points() as u64 * WALK_POINT_BYTES;
        let mut routelist: RouteList = VecDeque::new();
        let mut step_counts = Counts::default();
        let mut dropped_nonfinite: u32 = 0;
        let mut answer_wrong_length = false;
        let mut step_hits: Vec<LineHit> = Vec::new();

        // `IsoChron::PropagateIntoList`, over the routes of the newest front
        for &route in &roots {
            let mut propagated = false;
            // the route itself, then its holes
            let mut rings: Vec<RouteId> = vec![route];
            rings.extend(pool.children(route));
            for (n, &ring) in rings.iter().enumerate() {
                let mut ring_propagated = false;
                let ids: Vec<u32> = pool
                    .ring_points(ring)
                    .into_iter()
                    .filter_map(|p| pool.payload(p).map(|d| d.id))
                    .collect();
                let mut batch = Batch {
                    ready: VecDeque::new(),
                    segments: Vec::new(),
                    points: 0,
                };
                for (at, &id) in ids.iter().enumerate() {
                    let id_us = id as usize;
                    if nodes[id_us].propagated {
                        // already stepped from: a copy from an older front
                        nodes[id_us].error = PropagationError::AlreadyPropagated;
                        continue;
                    }
                    // never allocate past the limit: what this point's fan
                    // could add
                    check!(
                        k,
                        held!(&pool)
                            + growth_bytes(nodes.capacity(), nodes.len(), fan as usize, NODE_BYTES)
                            + pool_growth(&pool, fan as usize, 1)
                            + fan * HEADING_TEMP_BYTES
                            + walk_bytes
                    );
                    // progress and cancel every 2,000 headings
                    if work.candidates - last_report + fan > 2000 {
                        finish_step(k, &isos, &work, &mut last_report, ctl);
                        if ctl.cancelled() {
                            return Err(cancelled!());
                        }
                    }
                    // another point's answers would pass legs nothing
                    // checked: make the batch again from here
                    if batch.ready.front().is_some_and(|r| r.id as usize != id_us) {
                        batch.ready.clear();
                        batch.segments.clear();
                        batch.points = 0;
                    }
                    if batch.ready.is_empty() {
                        // make the fans of this point and the ones after it
                        let room = hazards.points_left().max(1);
                        let mut taken: Vec<u32> = Vec::with_capacity(batch_points);
                        for &next in &ids[at..] {
                            let n = next as usize;
                            if nodes[n].propagated || taken.contains(&next) {
                                continue;
                            }
                            if taken.len() >= batch_points {
                                break;
                            }
                            let point = nodes[n].position(&nodes);
                            let fine = water.as_ref().is_some_and(|w| {
                                w.is_near(point.at, step_v_kn, prev_delta_s, req.fine_reach_steps)
                            });
                            let made = make_fan(
                                &point,
                                n,
                                prev_delta_s,
                                prev_time_ms,
                                &cfg,
                                weather,
                                hazards.active(),
                                fine,
                            );
                            let asks = made
                                .segments
                                .iter()
                                .any(|s| !masked.clears(s, &options_of_a_leg));
                            if asks
                                && (batch.points >= room
                                    || batch.segments.len() + made.segments.len() > BATCH_LEGS)
                            {
                                break;
                            }
                            // legs the mask clears do not wait for the call
                            let answers = if asks {
                                batch.points += 1;
                                batch.segments.extend_from_slice(&made.segments);
                                None
                            } else if made.segments.is_empty() {
                                Some(Vec::new())
                            } else {
                                Some(hazards.check_segments(&made.segments, &options_of_a_leg))
                            };
                            taken.push(next);
                            batch.ready.push_back(Ready {
                                id: next,
                                fan: made,
                                point,
                                asks,
                                answers,
                            });
                        }
                    }
                    // (not empty: this point is the first taken)
                    let Some(front) = batch.ready.front() else {
                        continue;
                    };
                    if front.asks && front.answers.is_none() {
                        // one call for every fan of the batch that asks,
                        // made where the first of them would have asked
                        let answers = hazards.check_points(
                            &batch.segments,
                            std::mem::take(&mut batch.points),
                            &options_of_a_leg,
                        );
                        let matched = answers.len() == batch.segments.len();
                        let mut from = 0;
                        for r in batch.ready.iter_mut().filter(|r| r.asks) {
                            let to = from + r.fan.segments.len();
                            // wrong length: none of it is trusted, and every
                            // leg of the batch is refused
                            r.answers = Some(if matched {
                                answers[from..to].to_vec()
                            } else {
                                Vec::new()
                            });
                            from = to;
                        }
                        batch.segments.clear();
                    }
                    let Some(Ready {
                        fan: made,
                        point,
                        answers,
                        ..
                    }) = batch.ready.pop_front()
                    else {
                        continue;
                    };
                    let out = finish_fan(made, &point, &cfg, answers.as_deref());
                    nodes[id_us].propagated = true;
                    nodes[id_us].error = out.error;
                    work.candidates += u64::from(out.headings_tried);
                    step_counts.add(&out.rejections);
                    waves_missing |= out.waves_missing;
                    answer_wrong_length |= out.hazard_answer_wrong_length;
                    let mut candidates = out.candidates;
                    // dropped for fewer than three children, but one of
                    // them crosses the end line: that is an arrival, so the
                    // point is kept
                    if candidates.is_empty()
                        && let Some(l) = &line
                        && out.held_back.iter().any(|c| {
                            let lon = unwrap_lon(point.at.lon_deg, c.at.lon_deg);
                            !c.propagated
                                && l.crossing(
                                    point.at,
                                    LatLon {
                                        lat_deg: c.at.lat_deg,
                                        lon_deg: lon,
                                    },
                                )
                                .is_some()
                        })
                    {
                        candidates = out.held_back;
                        step_counts.fewer_than_three =
                            step_counts.fewer_than_three.saturating_sub(1);
                        nodes[id_us].error = PropagationError::NoError;
                    }
                    if candidates.is_empty() {
                        continue;
                    }
                    // the children, as nodes and as a ring
                    let mut pts: Vec<Pt> = Vec::with_capacity(candidates.len());
                    let mut fresh: Vec<Node> = Vec::with_capacity(candidates.len());
                    let mut bad = 0u32;
                    // legs of this point that cross the end line: (index
                    // in `fresh`, fraction, place)
                    let mut crossing: Vec<(usize, f64, LatLon)> = Vec::new();
                    for mut c in candidates {
                        let parent_lon = c.parent_at.map_or(point.at.lon_deg, |a| a.lon_deg);
                        let lon = unwrap_lon(parent_lon, c.at.lon_deg);
                        let unwrapped = LatLon {
                            lat_deg: c.at.lat_deg,
                            lon_deg: lon,
                        };
                        // the classic's first-avoid point is a copy, never snapped
                        c.at = if c.propagated {
                            unwrapped
                        } else {
                            Position::snap(unwrapped)
                        };
                        if !c.at.lat_deg.is_finite() || !c.at.lon_deg.is_finite() {
                            bad += 1;
                            continue;
                        }
                        let depth = c
                            .parent
                            .and_then(|i| nodes.get(i))
                            .map_or(0, |n| n.depth + 1);
                        // a leg from this point (not the copy the search
                        // angle rule adds) that crosses the end line
                        if let Some(l) = &line
                            && !c.propagated
                            && let Some(x) = l.crossing(point.at, c.at)
                        {
                            crossing.push((fresh.len(), x.frac, x.at));
                        }
                        fresh.push(Node::from_position(&c, depth));
                    }
                    dropped_nonfinite += bad;
                    // a point goes on with 1–2 children if it is the start of
                    // the run (when asked), or if one of them crosses the line
                    let keep_start = (cfg.keep_start_with_any_child
                        && point.parent.is_none()
                        && !fresh.is_empty())
                        || !crossing.is_empty();
                    if fresh.len() < 3 && !keep_start {
                        continue;
                    }
                    for (i, frac, at) in crossing {
                        step_hits.push(LineHit {
                            parent: id,
                            frac,
                            at,
                            child: fresh[i],
                        });
                    }
                    for n in fresh {
                        let id = nodes.len() as u32;
                        pts.push(Pt {
                            lat: n.at.lat_deg,
                            lon: n.at.lon_deg,
                            id,
                        });
                        nodes.push(n);
                    }
                    // a ring needs 3 points: the start's one or two children
                    // are joined by the start itself, then by the last child
                    // again (no new node: a copy of a point of the front)
                    if keep_start && pts.len() < 3 {
                        pts.push(Pt {
                            lat: point.at.lat_deg,
                            lon: point.at.lon_deg,
                            id,
                        });
                        while pts.len() < 3 {
                            let last = pts[pts.len() - 2];
                            pts.insert(pts.len() - 1, last);
                        }
                    }
                    if let Ok(nr) = pool.add_ring(pts, 1) {
                        routelist.push_back(nr);
                        ring_propagated = true;
                    }
                }
                if n == 0 {
                    propagated |= ring_propagated;
                } else if ring_propagated {
                    propagated = true;
                } else {
                    // a hole that did not move is not copied
                    pool.detach_child(route, ring);
                }
            }
            if propagated {
                // the copy of the old route (here: the route itself), in
                // front, so nothing is lost behind the new front
                routelist.push_front(route);
            } else {
                pool.free_route(route);
            }
        }
        counts.add(&step_counts);
        if dropped_nonfinite > 0 {
            warnings.push(Warning::NonFinitePositions {
                step: k,
                dropped: dropped_nonfinite,
            });
        }
        if answer_wrong_length {
            warnings.push(Warning::HazardAnswerWrongLength { step: k });
        }

        if routelist.is_empty() {
            // no further propagation possible
            finish = Finish::Blocked {
                step: k,
                reasons: step_counts,
                reason: BlockReason::NoPointCouldMove,
            };
            break;
        }

        // Merging takes new skip entries (the pool never reuses a slot), and
        // so do the skip lists that `reduce_close_points` and the cap
        // build again: allow one more for every point.
        {
            let s = pool.slots();
            check!(
                k,
                held!(&pool)
                    + growth_bytes(s.skip_cap, s.skip_len, pool.live_points(), SKIP_NODE_BYTES)
                    + growth_bytes(
                        s.route_cap,
                        s.route_len,
                        routelist.len() + 8,
                        ROUTE_NODE_BYTES
                    )
            );
        }

        // `RouteMap::ReduceList`, `ReduceClosePoints`, then the cap
        work.points_merged += routelist
            .iter()
            .map(|&r| pool.tree_points(r) as u64)
            .sum::<u64>();
        let reduced =
            match pool.reduce_list(routelist, cfg.inverted_regions, &mut || ctl.cancelled()) {
                Ok(r) => r,
                Err(ReduceError::Aborted) => return Err(cancelled!()),
            };
        if reduced.truncated {
            warnings.push(Warning::MergeTruncated { step: k });
        }
        for &r in &reduced.routes {
            pool.reduce_close_points(r);
        }
        let thinned = pool.thin_to_max_points(&reduced.routes, req.max_points);
        if thinned.after < thinned.before {
            warnings.push(Warning::Thinned {
                step: k,
                before: thinned.before,
                after: thinned.after,
            });
        }
        let merged: Vec<RouteId> = reduced.routes.iter().copied().collect();
        // `extract` makes the second pool while this one is still there,
        // and the step then lists the points and stores the isochrone
        check!(
            k,
            held!(&pool)
                + pool.live_points() as u64
                    * (POS_NODE_BYTES + SKIP_NODE_BYTES + EXTRACT_TEMP_BYTES + STORED_POINT_BYTES)
                + merged.len() as u64 * (ROUTE_NODE_BYTES + RING_BYTES)
        );
        let ex = pool.extract(&merged);
        drop(pool);
        let mut pool = ex.pool;
        let roots = ex.routes;

        // keep the nodes that are in the new front; number them again
        let mut used = vec![false; nodes.len() - tail];
        let mut point_ids: Vec<(usize, u32)> = Vec::new();
        {
            let mut stack: Vec<RouteId> = roots.iter().rev().copied().collect();
            let mut guard = 0usize;
            while let Some(r) = stack.pop() {
                guard += 1;
                if guard > pool.count_slots() + roots.len() + 2 {
                    break;
                }
                for p in pool.ring_points(r) {
                    if let Some(d) = pool.payload(p) {
                        point_ids.push((p, d.id));
                        if (d.id as usize) >= tail {
                            used[d.id as usize - tail] = true;
                        }
                    }
                }
                stack.extend(pool.children(r).into_iter().rev());
            }
        }
        let mut remap = vec![NO_NODE; used.len()];
        let mut next = tail as u32;
        let mut keep: Vec<Node> = Vec::new();
        for (i, &u) in used.iter().enumerate() {
            if u {
                remap[i] = next;
                next += 1;
                keep.push(nodes[tail + i]);
            }
        }
        nodes.truncate(tail);
        nodes.extend(keep);
        for (p, id) in point_ids {
            if (id as usize) >= tail
                && let Some(d) = pool.payload_mut(p)
            {
                d.id = remap[id as usize - tail];
            }
        }

        let mut iso = collect(&pool, &roots, time_ms, delta_s);
        if let Some(w) = &water {
            delta_s = water_delta_s(w, &cfg, &goal, weather, &iso);
            iso.delta_s = delta_s;
            new_time_ms = new_time_ms.saturating_add((delta_s as i64).saturating_mul(1000));
        }
        stored += iso_bytes(&iso);
        isos.push(iso);
        work.isochrones += 1;
        // the front holds the end: the route has arrived
        let contains = if line.is_some() {
            // a line is reached by a leg crossing it, not by the front
            // holding a point
            fronts.push(Front {
                closest: None,
                contains: false,
            });
            line_hits = step_hits;
            !line_hits.is_empty()
        } else {
            let front = front_of(&pool, &roots, end_query);
            fronts.push(front);
            front.contains
        };
        let after = held!(&pool);
        live = Live { pool, roots };
        check!(k, after);
        finish_step(k, &isos, &work, &mut last_report, ctl);
        if contains {
            finish = Finish::Reached;
            break;
        }
    }
    if waves_missing {
        warnings.push(Warning::WavesMissing);
    }

    // the last leg looks at every point of the second-last isochrone
    let last_leg_points: u64 = if matches!(finish, Finish::Reached) && isos.len() >= 2 {
        isos[isos.len() - 2]
            .rings
            .iter()
            .map(|r| r.points.len() as u64)
            .sum()
    } else {
        0
    };
    check!(
        (isos.len() as u32).saturating_sub(1),
        held!(&live.pool) + last_leg_points * LAST_LEG_POINT_BYTES
    );

    // ---- the best route ----
    let best = match best_route(
        &cfg,
        weather,
        hazards,
        ctl,
        &nodes,
        &isos,
        &fronts,
        matches!(finish, Finish::Reached),
        &goal,
        &line_hits,
    ) {
        Ok(b) => b,
        Err(Stopped) => return Err(cancelled!()),
    };
    let BestRoute {
        route: route_pts,
        arrival_ms,
        estimated,
        wrong_length,
        no_answer,
        fuel_estimated,
        power_limit_legs,
    } = best;
    if wrong_length {
        warnings.push(Warning::HazardAnswerWrongLength {
            step: (isos.len() as u32).saturating_sub(1),
        });
        counts.hazard_no_answer = counts.hazard_no_answer.saturating_add(no_answer);
    }
    if estimated {
        warnings.push(Warning::ArrivalEstimated);
    }
    // the final check of the route, leg by leg, straight to the chart engine
    // (the mask only filters; it is not trusted here)
    let mut route_pts = route_pts;
    let route_check = if active {
        match final_check(&cfg, raw_hazards, ctl, &mut route_pts) {
            Ok(rc) => Some(rc),
            Err(Stopped) => return Err(cancelled!()),
        }
    } else {
        None
    };
    if let Some(rc) = &route_check {
        if !rc.complete {
            let step = (isos.len() as u32).saturating_sub(1);
            if !warnings.contains(&Warning::HazardAnswerWrongLength { step }) {
                warnings.push(Warning::HazardAnswerWrongLength { step });
            }
        }
        if let Some(f) = &rc.first_failure {
            warnings.push(Warning::RouteHitsHazard {
                leg: f.leg,
                class: f.class,
                at: f.at,
            });
        }
    }
    if let BoatModel::Power(p) = &cfg.boat {
        warnings.extend(fuel_input_warnings(p));
        if let Some(w) = fuel_warning(p, &route_pts) {
            warnings.push(w);
        }
        warnings.extend(
            fuel_estimated
                .iter()
                .map(|&leg| Warning::FuelEstimated { leg }),
        );
        warnings.extend(
            power_limit_legs
                .iter()
                .map(|&leg| Warning::PowerLimitOnLeg { leg }),
        );
    }
    work.segments_asked = masked.asked.get();
    work.segments_masked_open = masked.cleared.get();
    let unchecked = route_pts.iter().filter(|p| p.depth_unchecked).count() as u32;
    if unchecked > 0 {
        warnings.push(Warning::DepthNotChecked { legs: unchecked });
    }
    Ok(Outcome {
        finish,
        isochrones: isos,
        route: route_pts,
        arrival_ms,
        warnings,
        counts,
        work,
        route_check,
    })
}

/// The reserve warning (design §5.2): the route burns more than the tank
/// less the reserve. The warning names where on the route the fuel left
/// falls below the reserve. `None` when no tank is given, or the fuel
/// is enough.
pub fn fuel_warning(p: &polar::PowerProfile, route: &[RoutePoint]) -> Option<Warning> {
    if !(p.tank_l.is_finite() && p.tank_l > 0.0) || !setting_ok(p.reserve_l) {
        return None;
    }
    let reserve = p.reserve_l;
    let usable_l = (p.tank_l - reserve).max(0.0);
    let needed_l = route.last().and_then(|r| r.fuel_used_l)?;
    if needed_l <= usable_l {
        return None;
    }
    // the first leg that ends with the reserve gone
    let j = route
        .windows(2)
        .position(|w| w[1].fuel_used_l.is_some_and(|f| f > usable_l))?;
    let (a, b) = (&route[j], &route[j + 1]);
    let f0 = a.fuel_used_l.unwrap_or(0.0);
    let f1 = b.fuel_used_l.unwrap_or(f0);
    let frac = if f1 > f0 {
        ((usable_l - f0) / (f1 - f0)).clamp(0.0, 1.0)
    } else {
        1.0
    };
    let (bearing, dist) = gc_inverse(a.at, b.at);
    let at = if frac >= 1.0 {
        b.at
    } else {
        gc_destination(a.at, bearing, dist * frac)
    };
    let time_ms = a.time_ms + ((b.time_ms - a.time_ms) as f64 * frac).round() as i64;
    Some(Warning::FuelBelowReserve {
        needed_l,
        usable_l,
        leg: j as u32,
        at,
        time_ms,
    })
}

/// The final check of the route (design §6.2): every leg goes to the chart
/// engine, in batches of at most 10,000, whatever the mask says. The first
/// leg that fails is named, with the first point of it where it fails. Legs
/// kept with an unknown depth are marked `depth_unchecked`.
fn final_check(
    cfg: &Config,
    hazards: &dyn Hazards,
    ctl: &mut dyn Control,
    route: &mut [RoutePoint],
) -> Result<RouteCheck, Stopped> {
    let options = CheckOptions {
        min_depth_m: cfg.hazard.min_depth_m,
        clearance_m: cfg.hazard.clearance_m,
    };
    let legs = route.len().saturating_sub(1);
    let segments: Vec<Segment> = (0..legs)
        .map(|j| wrapped_segment(route[j].at, route[j + 1].at))
        .collect();
    let mut rc = RouteCheck {
        min_depth_m: options.min_depth_m,
        legs: legs as u32,
        unchecked_legs: 0,
        first_failure: None,
        complete: true,
    };
    for (n, chunk) in segments.chunks(MAX_BATCH).enumerate() {
        if ctl.cancelled() {
            return Err(Stopped);
        }
        let answers = hazards.check_segments(chunk, &options);
        if answers.len() != chunk.len() {
            // not matched to the legs: the route is not checked
            rc.complete = false;
            break;
        }
        for (k, a) in answers.iter().enumerate() {
            let leg = n * MAX_BATCH + k;
            match verdict(cfg, a) {
                Ok(true) => {
                    rc.unchecked_legs += 1;
                    route[leg + 1].depth_unchecked = true;
                }
                Ok(false) => {}
                Err(class) => {
                    if rc.first_failure.is_none() {
                        rc.first_failure = Some(RouteFailure {
                            leg: leg as u32,
                            class,
                            at: a.first_failure.unwrap_or(route[leg].at),
                            from: route[leg].at,
                            to: route[leg + 1].at,
                        });
                    }
                }
            }
        }
    }
    Ok(rc)
}

/// `RouteMapOverlay::UpdateDestination` and `GetPlotData`: the route to the
/// end (when the front holds it), or to the nearest point of the newest
/// front. Returns the route, the arrival time and whether the arrival is an
/// estimate (the last leg could not be worked out).
#[allow(clippy::too_many_arguments)]
fn best_route(
    cfg: &Config,
    weather: &dyn Weather,
    hazards: &dyn Hazards,
    ctl: &mut dyn Control,
    nodes: &[Node],
    isos: &[Isochrone],
    fronts: &[Front],
    reached: bool,
    goal: &Goal,
    line_hits: &[LineHit],
) -> Result<BestRoute, Stopped> {
    if isos.is_empty() {
        return Ok(BestRoute::default());
    }
    let mut wrong_length = false;
    let mut no_answer = 0u32;
    let end_at = Position::snap(cfg.end);
    // the chain of nodes, newest first, and the legs' lengths in seconds
    let mut arrival_ms: Option<i64> = None;
    let mut estimated = false;
    let mut dest: Option<(Node, f64)> = None; // the end point and the last leg's seconds
    let last_node: Option<u32>;

    if reached && isos.len() >= 2 {
        let iso = &isos[isos.len() - 2];
        let mut end_cfg = cfg.clone();
        end_cfg.optimize_tacking = true;
        // every point of the front that can sail to the end, with its time
        let mut cands: Vec<LastLegCandidate> = Vec::new();
        if ctl.cancelled() {
            return Err(Stopped);
        }
        let mut seen = 0usize;
        for hit in line_hits.iter().filter(|_| goal.line.is_some()) {
            seen += 1;
            if seen.is_multiple_of(2000) && ctl.cancelled() {
                return Err(Stopped);
            }
            let Some(node) = nodes.get(hit.parent as usize) else {
                continue;
            };
            let pos = node.position(nodes);
            // the leg to the crossing, from the step's own leg (time along
            // it), or solved properly when asked (the heading to the
            // crossing, the current included)
            let solved = (cfg.exact_arrival || power(cfg))
                .then(|| {
                    propagate_to_end(&pos, hit.at, &end_cfg, weather, iso.time_ms, iso.delta_s)
                })
                .flatten();
            let (dt, heading, tacked, jibed, mask, polar) = match solved {
                Some(r) => {
                    let mut dt = r.dt_s;
                    let (mut tacked, mut jibed) = (false, false);
                    if !power(cfg) && !dt.is_nan() {
                        if node.heading_deg * r.heading < 0.0
                            && (node.heading_deg - r.heading).abs() < 180.0
                        {
                            tacked = true;
                            dt += cfg.tacking_time_s;
                        }
                        if node.heading_deg * r.heading > 0.0
                            && (node.heading_deg - r.heading).abs() > 180.0
                        {
                            jibed = true;
                            dt += cfg.jibing_time_s;
                        }
                    }
                    (
                        dt,
                        r.heading,
                        tacked,
                        jibed,
                        r.mask,
                        r.polar.and_then(|p| i32::try_from(p).ok()).unwrap_or(-1),
                    )
                }
                None => (
                    hit.frac * iso.delta_s,
                    hit.child.heading_deg,
                    hit.child.tacked,
                    hit.child.jibed,
                    hit.child.data_mask,
                    hit.child.polar,
                ),
            };
            if dt.is_nan() {
                continue;
            }
            cands.push(LastLegCandidate {
                dt_s: dt,
                id: hit.parent,
                heading,
                tacked,
                jibed,
                mask,
                polar,
                to: hit.at,
                check: hazards.active().then(|| wrapped_segment(pos.at, hit.at)),
            });
        }
        for ring in iso.rings.iter().filter(|_| goal.line.is_none()) {
            for &id in &ring.nodes {
                seen += 1;
                if seen.is_multiple_of(2000) && ctl.cancelled() {
                    return Err(Stopped);
                }
                let Some(node) = nodes.get(id as usize) else {
                    continue;
                };
                let pos = node.position(nodes);
                let Some(r) =
                    propagate_to_end(&pos, cfg.end, &end_cfg, weather, iso.time_ms, iso.delta_s)
                else {
                    continue;
                };
                let mut dt = r.dt_s;
                // did we tack through the wind? apply penalty
                let mut tacked = false;
                let mut jibed = false;
                if !power(cfg) {
                    if !dt.is_nan()
                        && node.heading_deg * r.heading < 0.0
                        && (node.heading_deg - r.heading).abs() < 180.0
                    {
                        tacked = true;
                        dt += cfg.tacking_time_s;
                    }
                    // did we jibe?
                    if !dt.is_nan()
                        && node.heading_deg * r.heading > 0.0
                        && (node.heading_deg - r.heading).abs() > 180.0
                    {
                        jibed = true;
                        dt += cfg.jibing_time_s;
                    }
                }
                if dt.is_nan() {
                    continue;
                }
                // landfall test if we are within 60 miles (otherwise it is
                // very slow)
                let check = (hazards.active() && r.dist_nm < 60.0)
                    .then(|| wrapped_segment(pos.at, cfg.end));
                cands.push(LastLegCandidate {
                    dt_s: dt,
                    id,
                    heading: r.heading,
                    tacked,
                    jibed,
                    mask: r.mask,
                    polar: r.polar.and_then(|p| i32::try_from(p).ok()).unwrap_or(-1),
                    to: cfg.end,
                    check,
                });
            }
        }
        // one batch for all of them (more than 10,000 go in turn, and the
        // caller may stop between them)
        let segments: Vec<Segment> = cands.iter().filter_map(|c| c.check).collect();
        let mut verdicts: Vec<bool> = Vec::new();
        if !segments.is_empty() {
            let options = CheckOptions {
                min_depth_m: cfg.hazard.min_depth_m,
                clearance_m: cfg.hazard.clearance_m,
            };
            for chunk in segments.chunks(MAX_BATCH) {
                if ctl.cancelled() {
                    return Err(Stopped);
                }
                let answers = hazards.check_segments(chunk, &options);
                if answers.len() != chunk.len() {
                    // cannot be matched to the segments: none is trusted
                    wrong_length = true;
                    no_answer = segments.len() as u32;
                    verdicts = vec![false; segments.len()];
                    break;
                }
                verdicts.extend(answers.iter().map(|a| verdict(cfg, a).is_ok()));
            }
        }
        let mut best: Option<&LastLegCandidate> = None;
        let mut next_verdict = 0usize;
        for c in &cands {
            if c.check.is_some() {
                let ok = verdicts.get(next_verdict).copied().unwrap_or(false);
                next_verdict += 1;
                if !ok {
                    continue;
                }
            }
            if best.is_none_or(|b| c.dt_s < b.dt_s) {
                best = Some(c);
            }
        }
        match best {
            Some(&LastLegCandidate {
                dt_s: mindt,
                id,
                heading: h,
                tacked,
                jibed,
                mask,
                polar,
                to,
                ..
            }) if mindt.is_finite() => {
                let endp = &nodes[id as usize];
                let end_node = Node {
                    at: if goal.line.is_some() {
                        Position::snap(to)
                    } else {
                        end_at
                    },
                    parent: id,
                    depth: endp.depth + 1,
                    heading_deg: h,
                    bearing_deg: f64::NAN,
                    polar,
                    tacks: endp.tacks + u32::from(tacked),
                    jibes: endp.jibes + u32::from(jibed),
                    sail_plan_changes: endp.sail_plan_changes,
                    data_mask: mask,
                    error: PropagationError::NoError,
                    tacked,
                    jibed,
                    sail_plan_changed: false,
                    data_deficient: false,
                    propagated: false,
                    depth_unchecked: false,
                };
                arrival_ms = Some(iso.time_ms.saturating_add((mindt * 1000.0) as i64));
                dest = Some((end_node, mindt));
                last_node = Some(id);
            }
            _ => {
                // between two isochrones, but the end cannot be sailed to
                // from any point: an upper bound
                arrival_ms = Some(
                    iso.time_ms
                        .saturating_add((iso.delta_s as i64).saturating_mul(1000)),
                );
                estimated = true;
                last_node = closest_node(goal, isos, fronts);
            }
        }
    } else {
        last_node = closest_node(goal, isos, fronts);
    }

    // the chain of node numbers from the start
    let mut ids: Vec<u32> = Vec::new();
    {
        let mut id = last_node;
        let mut guard = 0usize;
        while let Some(i) = id {
            guard += 1;
            if guard > nodes.len() + 2 {
                break;
            }
            let Some(n) = nodes.get(i as usize) else {
                break;
            };
            ids.push(i);
            id = (n.parent != NO_NODE).then_some(n.parent);
        }
        ids.reverse();
    }
    let mut chain: Vec<Node> = ids
        .iter()
        .filter_map(|&i| nodes.get(i as usize).copied())
        .collect();
    let mut node_ids: Vec<Option<u32>> = ids.iter().map(|&i| Some(i)).collect();
    if let Some((end_node, _)) = &dest {
        chain.push(*end_node);
        node_ids.push(None);
    }

    let mut out: Vec<RoutePoint> = Vec::with_capacity(chain.len());
    let mut fuel = 0.0;
    let mut fuel_estimated: Vec<u32> = Vec::new();
    let mut power_limit_legs: Vec<u32> = Vec::new();
    let fuel_counted = matches!(&cfg.boat, BoatModel::Power(p) if burn_ok(p));
    for (j, node) in chain.iter().enumerate() {
        let is_end = dest.is_some() && j + 1 == chain.len();
        let time_ms = if is_end {
            arrival_ms.unwrap_or(0)
        } else {
            isos.get(node.depth as usize).map_or(0, |i| i.time_ms)
        };
        // the next point, the time of this one and the leg's length in time
        let next_leg = chain.get(j + 1).and_then(|next| {
            let iso = isos.get(node.depth as usize)?;
            let last_leg = dest.is_some() && j + 2 == chain.len();
            let dt_s = match (&dest, last_leg) {
                (Some((_, mindt)), true) => *mindt,
                _ => iso.delta_s,
            };
            Some((next, iso.time_ms, dt_s))
        });
        // the heading the boat was told to steer on the leg is the one
        // the next node was reached with
        let leg = next_leg.and_then(|(next, t, dt_s)| {
            leg_data(
                cfg,
                weather,
                node.at,
                next.at,
                t,
                dt_s,
                Some(next.heading_deg),
            )
        });
        // fuel used up to this point: the leg that leaves it is not in it
        let fuel_here = fuel;
        if let Some((_, _, dt_s)) = next_leg
            && let Some((f, estimated)) = leg_fuel(cfg, leg.as_ref(), dt_s)
        {
            fuel += f;
            if estimated {
                fuel_estimated.push(j as u32);
            }
        }
        // the final check of a power boat's leg against its limits
        if let (BoatModel::Power(p), Some((next, t, dt_s))) = (&cfg.boat, next_leg)
            && (p.uses_waves() || p.uses_wind())
            && next.heading_deg.is_finite()
        {
            let (bearing, dist) = gc_inverse(node.at, next.at);
            let ctx = Ctx {
                cfg,
                weather,
                t_ms: t,
            };
            if power_leg_check(&ctx, p, node.at, bearing, dist, dt_s, next.heading_deg).is_err() {
                power_limit_legs.push(j as u32);
            }
        }
        out.push(RoutePoint {
            node: node_ids.get(j).copied().flatten(),
            depth: node.depth,
            time_ms,
            at: node.at,
            leg,
            fuel_used_l: fuel_counted.then_some(fuel_here),
            tacked: node.tacked,
            jibed: node.jibed,
            sail_plan_changed: node.sail_plan_changed,
            depth_unchecked: node.depth_unchecked,
            data_mask: node.data_mask.0,
        });
    }
    Ok(BestRoute {
        route: out,
        arrival_ms,
        estimated,
        wrong_length,
        no_answer,
        fuel_estimated,
        power_limit_legs,
    })
}

/// A point of the second-last front that can sail to the end.
struct LastLegCandidate {
    dt_s: f64,
    id: u32,
    heading: f64,
    tacked: bool,
    jibed: bool,
    mask: DataMask,
    polar: i32,
    /// Where the leg ends: the end point, or the crossing of the end line.
    to: LatLon,
    /// The segment to the end, to check against the hazards.
    check: Option<Segment>,
}

/// The caller said stop while the route was being worked out.
struct Stopped;

/// What [`best_route`] found.
#[derive(Default)]
struct BestRoute {
    route: Vec<RoutePoint>,
    arrival_ms: Option<i64>,
    /// The last leg could not be worked out; the arrival is an estimate.
    estimated: bool,
    /// The hazard check answered the last leg's batch with the wrong
    /// number of results.
    wrong_length: bool,
    no_answer: u32,
    /// Power boats: the route points whose leg could not be read again, so
    /// that its fuel is the step length times the burn.
    fuel_estimated: Vec<u32>,
    /// Power boats: the route points whose leg breaks a limit when it is
    /// sampled along its length again (the final check).
    power_limit_legs: Vec<u32>,
}

fn power(cfg: &Config) -> bool {
    matches!(cfg.boat, BoatModel::Power(_))
}

/// A fuel setting that can be used: a number, not below 0.
fn setting_ok(x: f64) -> bool {
    x.is_finite() && x >= 0.0
}

/// The burn can be used for a fuel figure.
fn burn_ok(p: &polar::PowerProfile) -> bool {
    setting_ok(p.burn_l_h)
}

/// The fuel settings of a power boat that cannot be used (design §5.2): a
/// burn that is not a number or is below 0 means no fuel figure; a tank or
/// reserve that is not a number or is below 0 means the reserve is not
/// judged. A tank of 0 is "not given", not an error.
pub fn fuel_input_warnings(p: &polar::PowerProfile) -> Vec<Warning> {
    let mut out = Vec::new();
    for (ok, field) in [
        (burn_ok(p), FuelField::Burn),
        (setting_ok(p.tank_l), FuelField::Tank),
        (setting_ok(p.reserve_l), FuelField::Reserve),
    ] {
        if !ok {
            out.push(Warning::FuelInputInvalid { field });
        }
    }
    out
}

/// The fuel of one leg of the route, litres, and whether it is an estimate:
/// the leg's own figure, or, when the leg could not be read again (`leg`
/// is `None`), the step length times the burn. `None` for a sail boat or a
/// burn that cannot be used.
fn leg_fuel(cfg: &Config, leg: Option<&Leg>, dt_s: f64) -> Option<(f64, bool)> {
    let BoatModel::Power(p) = &cfg.boat else {
        return None;
    };
    if !burn_ok(p) {
        return None;
    }
    match leg {
        Some(l) => l.fuel_l.map(|f| (f, false)),
        None => Some((p.burn_l_h * dt_s / 3600.0, true)),
    }
}

/// `RoutePoint::GetPlotData` for the leg from `at` to `next`: the weather at
/// the point, and what the boat makes good over the leg.
fn leg_data(
    cfg: &Config,
    weather: &dyn Weather,
    at: LatLon,
    next: LatLon,
    t_ms: i64,
    dt_s: f64,
    heading_deg: Option<f64>,
) -> Option<Leg> {
    let ctx = Ctx { cfg, weather, t_ms };
    let mut mask = DataMask::NONE;
    let wd = read_weather(&ctx, at, at, &mut mask).ok()?;
    let (cog, dist) = gc_inverse(at, next);
    let sog = if dt_s == 0.0 {
        0.0
    } else {
        dist * (3600.0 / dt_s)
    };
    let (ctw, stw) = ground_to_water_frame(cog, sog, wd.current_dir_deg, wd.current_speed_kn);
    let sea = weather.waves(at, t_ms).filter(|w| w.hs_m.is_finite());
    let hs = sea.map(|w| w.hs_m);
    // power boats: how the waves meet the heading, and the fuel burned
    // (hours under way times the profile's burn, fixed as the speed falls)
    // The waves meet the heading the boat was told to steer, which the
    // route carries; the course worked out from the two ends of the leg is
    // only a fallback (it is off by rounding near a class edge, and wrong
    // when the leg went nowhere).
    let (wave_class, fuel_l) = match &cfg.boat {
        BoatModel::Power(p) => (
            sea.and_then(|w| {
                polar::wave_class(
                    heading_deg.filter(|h| h.is_finite()).unwrap_or(ctw),
                    w.dir_from_deg,
                )
            }),
            burn_ok(p).then_some(p.burn_l_h * dt_s / 3600.0),
        ),
        BoatModel::Sail(_) => (None, None),
    };
    Some(Leg {
        cog_deg: cog,
        sog_kn: sog,
        ctw_deg: ctw,
        stw_kn: stw,
        tws_kn: wd.tws_over_water_kn,
        twd_deg: wd.twd_over_water_deg,
        twa_deg: heading_resolve(ctw - wd.twd_over_water_deg),
        current_kn: wd.current_speed_kn,
        current_dir_deg: wd.current_dir_deg,
        hs_m: hs,
        wave_class,
        fuel_l,
        dt_s,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::BoatModel;
    use crate::geo::gc_destination;
    use crate::hazards::NoHazards;
    use crate::position::Position;
    use crate::result::NoControl;
    use crate::weather::Waves;
    use polar::{Boat, Polar};

    /// Wind from the east everywhere, always.
    struct Steady;
    impl Weather for Steady {
        fn covers(&self, _: i64, _: bool) -> Coverage {
            Coverage::Covered
        }
        fn wind(&self, _: LatLon, _: i64) -> Option<(f64, f64)> {
            Some((-6.0, 0.0))
        }
        fn current(&self, _: LatLon, _: i64) -> Option<(f64, f64)> {
            None
        }
        fn waves(&self, _: LatLon, _: i64) -> Option<Waves> {
            None
        }
    }

    fn flat_config() -> Config {
        let bytes = include_bytes!("../../../testdata/polars/flat-6kn.pol");
        let polar = Polar::open_bytes("flat-6kn.pol", bytes).expect("polar");
        let mut cfg = Config::new(BoatModel::Sail(Boat {
            polars: vec![polar],
        }));
        cfg.by_deg = 20.0;
        cfg
    }

    /// 20 kn power boat, no limits; a 2 kn current to the east and waves
    /// from `from_deg`.
    struct SeaAndCurrent {
        from_deg: f64,
    }
    impl Weather for SeaAndCurrent {
        fn covers(&self, _: i64, _: bool) -> Coverage {
            Coverage::Covered
        }
        fn wind(&self, _: LatLon, _: i64) -> Option<(f64, f64)> {
            Some((0.0, -2.0))
        }
        fn current(&self, _: LatLon, _: i64) -> Option<(f64, f64)> {
            // 1.03 m/s ≈ 2 kn flowing east
            Some((1.0288, 0.0))
        }
        fn waves(&self, _: LatLon, _: i64) -> Option<Waves> {
            Some(Waves {
                hs_m: 1.0,
                dir_from_deg: self.from_deg,
            })
        }
    }

    fn power_config() -> Config {
        let mut cfg = Config::new_route_defaults(BoatModel::Power(polar::PowerProfile {
            cruise_kn: 20.0,
            burn_l_h: 60.0,
            wave_table: None,
            wind_table: None,
            max_hs_m: None,
            max_hs_head_m: None,
            max_hs_beam_m: None,
            max_tws_kn: None,
            tank_l: 300.0,
            reserve_l: 60.0,
        }));
        cfg.currents = true;
        cfg
    }

    #[test]
    fn wave_class_is_from_the_commanded_heading_not_the_course_over_ground() {
        use polar::WaveClass;
        let at = LatLon {
            lat_deg: 50.0,
            lon_deg: -5.0,
        };
        let cfg = power_config();
        // heading 0° exactly with waves from 45°: head (45° is included). The
        // leg's positions are a hair off what the heading made good (the
        // rounding of a recomputed leg): the course worked out from them is
        // 359.99°, and from that the waves are 45.01° off: beam.
        let w = SeaAndCurrent { from_deg: 45.0 };
        let (cog, _) = (5.71, 0.0); // 20 kn north, 2 kn east
        let next = gc_destination(at, cog - 0.01, 20.0);
        let leg = leg_data(&cfg, &w, at, next, 0, 3600.0, Some(0.0)).expect("a leg");
        assert_eq!(leg.wave_class, Some(WaveClass::Head), "{leg:?}");
    }

    /// 4 m of sea in a patch 30 to 40 nm north of 50°N, nothing elsewhere.
    struct Patch;
    impl Weather for Patch {
        fn covers(&self, _: i64, _: bool) -> Coverage {
            Coverage::Covered
        }
        fn wind(&self, _: LatLon, _: i64) -> Option<(f64, f64)> {
            Some((0.0, -2.0))
        }
        fn current(&self, _: LatLon, _: i64) -> Option<(f64, f64)> {
            None
        }
        fn waves(&self, at: LatLon, _: i64) -> Option<Waves> {
            let hs = if (50.5..=50.67).contains(&at.lat_deg) {
                4.0
            } else {
                0.0
            };
            Some(Waves {
                hs_m: hs,
                dir_from_deg: 0.0,
            })
        }
    }

    #[test]
    fn the_final_check_of_a_leg_sees_a_patch_between_its_ends() {
        use crate::boat_speed::power_leg_check;
        let mut cfg = power_config();
        let BoatModel::Power(p) = &mut cfg.boat else {
            unreachable!()
        };
        p.max_hs_m = Some(3.0);
        let BoatModel::Power(p) = &cfg.boat else {
            unreachable!()
        };
        let at = LatLon {
            lat_deg: 50.0,
            lon_deg: -5.0,
        };
        let ctx = Ctx {
            cfg: &cfg,
            weather: &Patch,
            t_ms: 0,
        };
        // 60 nm north: both ends are in calm water, the middle is not
        assert!(power_leg_check(&ctx, p, at, 0.0, 60.0, 10_800.0, 0.0).is_err());
        // 25 nm north stops short of it; sideways misses it
        assert!(power_leg_check(&ctx, p, at, 0.0, 25.0, 4500.0, 0.0).is_ok());
        assert!(power_leg_check(&ctx, p, at, 90.0, 60.0, 10_800.0, 90.0).is_ok());
    }

    #[test]
    fn wave_class_with_no_movement_uses_the_heading() {
        use polar::WaveClass;
        let at = LatLon {
            lat_deg: 50.0,
            lon_deg: -5.0,
        };
        let cfg = power_config();
        // the leg went nowhere (SOG 0): the course through the water derived
        // from it is the current's opposite (270°), not the heading 0°.
        // Waves from 90° meet heading 0° abeam; from 270° they would be
        // abeam too, so use 180°: astern of heading 0°, on the bow of 270°+..
        let w = SeaAndCurrent { from_deg: 180.0 };
        let leg = leg_data(&cfg, &w, at, at, 0, 3600.0, Some(0.0)).expect("a leg");
        assert_eq!(leg.wave_class, Some(WaveClass::Following), "{leg:?}");
    }

    #[test]
    fn a_truncated_reduce_surfaces_as_a_warning_and_the_run_goes_on() {
        let start = LatLon {
            lat_deg: 50.0,
            lon_deg: -5.0,
        };
        let end = gc_destination(start, 0.0, 40.0);
        let mut req = Request::new(start, end, 0, flat_config());
        req.max_steps = 12; // a starved merge can leave a front that grows
        // no cap: no warning
        MERGE_FUEL_CAP.with(|c| c.set(None));
        let clean = route(&req, &Steady, &NoHazards, &mut NoControl).expect("a run");
        assert!(
            !clean
                .warnings
                .iter()
                .any(|w| matches!(w, Warning::MergeTruncated { .. }))
        );
        // a starved merge: the run does not panic or hang, loses no
        // isochrone, and says so
        let mut said = false;
        for cap in [0u64, 1, 3, 10, 40] {
            MERGE_FUEL_CAP.with(|c| c.set(Some(cap)));
            let r = route(&req, &Steady, &NoHazards, &mut NoControl);
            MERGE_FUEL_CAP.with(|c| c.set(None));
            // too big is an answer too: starved merges leave overlaps
            let Ok(out) = r else {
                assert!(matches!(r, Err(Error::TooBig { .. })), "{r:?}");
                continue;
            };
            assert!(!out.isochrones.is_empty());
            said |= out
                .warnings
                .iter()
                .any(|w| matches!(w, Warning::MergeTruncated { .. }));
        }
        assert!(said, "no cap made a merge run out of work");
    }

    #[test]
    fn budget_constants_are_not_below_what_the_host_structures_take() {
        use crate::budget::*;
        use crate::hazards::{Segment, SegmentCheck};
        use crate::ring::{PosNode, RouteNode, SkipNode};
        let host = |c: u64, what: usize, name: &str| {
            assert!(c as usize >= what, "{name}: {c} is below {what}");
        };
        host(POS_NODE_BYTES, size_of::<PosNode<Pt>>(), "POS_NODE_BYTES");
        host(SKIP_NODE_BYTES, size_of::<SkipNode>(), "SKIP_NODE_BYTES");
        host(ROUTE_NODE_BYTES, size_of::<RouteNode>(), "ROUTE_NODE_BYTES");
        host(NODE_BYTES, size_of::<Node>(), "NODE_BYTES");
        host(
            STORED_POINT_BYTES,
            size_of::<LatLon>() + size_of::<u32>(),
            "STORED_POINT_BYTES",
        );
        host(RING_BYTES, size_of::<Ring>(), "RING_BYTES");
        host(
            ISO_BYTES,
            size_of::<Isochrone>() + size_of::<Front>(),
            "ISO_BYTES",
        );
        host(
            HEADING_TEMP_BYTES,
            size_of::<Position>()
                + size_of::<Node>()
                + size_of::<Pt>()
                + size_of::<(f64, f64, Pt)>(),
            "HEADING_TEMP_BYTES",
        );
        host(
            EXTRACT_TEMP_BYTES,
            size_of::<Node>()
                + size_of::<(usize, u32)>()
                + size_of::<usize>()
                + 4 * size_of::<(usize, usize)>(),
            "EXTRACT_TEMP_BYTES",
        );
        host(
            LAST_LEG_POINT_BYTES,
            size_of::<LastLegCandidate>() + size_of::<Segment>() + size_of::<SegmentCheck>() + 1,
            "LAST_LEG_POINT_BYTES",
        );
        host(WALK_POINT_BYTES, 2 * size_of::<usize>(), "WALK_POINT_BYTES");
    }

    /// A wind (from, m/s) and a current (towards, m/s east and north) that
    /// do not change.
    struct Fixed {
        wind_from_deg: f64,
        wind_ms: f64,
        current: Option<(f64, f64)>,
    }
    impl Weather for Fixed {
        fn covers(&self, _: i64, _: bool) -> Coverage {
            Coverage::Covered
        }
        fn wind(&self, _: LatLon, _: i64) -> Option<(f64, f64)> {
            let a = self.wind_from_deg.to_radians();
            Some((-self.wind_ms * a.sin(), -self.wind_ms * a.cos()))
        }
        fn current(&self, _: LatLon, _: i64) -> Option<(f64, f64)> {
            self.current
        }
        fn waves(&self, _: LatLon, _: i64) -> Option<Waves> {
            None
        }
    }

    fn to_end(cfg: &Config, w: &Fixed, end: LatLon) -> Option<crate::propagate::ToEnd> {
        let mut cfg = cfg.clone();
        cfg.optimize_tacking = true; // as the run does for the end
        let p = Position::start(LatLon {
            lat_deg: 50.0,
            lon_deg: -5.0,
        });
        propagate_to_end(&p, end, &cfg, w, 0, 3600.0)
    }

    #[test]
    fn exact_arrival_solves_a_northbound_leg_in_a_west_wind() {
        let start = LatLon {
            lat_deg: 50.0,
            lon_deg: -5.0,
        };
        let end = gc_destination(start, 0.0, 5.0);
        let dist_nm = gc_inverse(start, end).1;
        let w = Fixed {
            wind_from_deg: 270.0,
            wind_ms: 6.0,
            current: None,
        };
        let mut cfg = flat_config();
        // the classic: the end is clockwise of the wind direction
        cfg.exact_arrival = false;
        assert!(to_end(&cfg, &w, end).is_none());
        // exact: 6 kn at any angle, so the time is distance over speed
        cfg.exact_arrival = true;
        let r = to_end(&cfg, &w, end).expect("a heading");
        assert!((r.dt_s - 3600.0 * dist_nm / 6.0).abs() < 1.0, "{}", r.dt_s);
    }

    #[test]
    fn exact_arrival_makes_good_the_course_over_the_ground_in_a_current() {
        // 1 kn of current to the east, 6 kn through the water: to go due
        // north the boat steers 9.6 degrees into it and makes
        // sqrt(36 - 1) = 5.916 kn over the ground
        let start = LatLon {
            lat_deg: 50.0,
            lon_deg: -5.0,
        };
        let end = gc_destination(start, 0.0, 5.0);
        let dist_nm = gc_inverse(start, end).1;
        let w = Fixed {
            wind_from_deg: 270.0,
            wind_ms: 6.0,
            current: Some((1.852 / 3.6, 0.0)),
        };
        let mut cfg = flat_config();
        cfg.currents = true;
        cfg.exact_arrival = true;
        let r = to_end(&cfg, &w, end).expect("a heading");
        let expect = 3600.0 * dist_nm / 35.0_f64.sqrt();
        assert!((r.dt_s - expect).abs() < 1.0, "{} vs {expect}", r.dt_s);
    }

    fn pts(ring: &[(f64, f64)], first_id: u32) -> Vec<Pt> {
        ring.iter()
            .enumerate()
            .map(|(i, &(lat, lon))| Pt {
                lat,
                lon,
                id: first_id + i as u32,
            })
            .collect()
    }

    #[test]
    fn the_nearest_point_search_goes_into_holes_as_the_classic_does() {
        // `IsoRoute::ClosestPosition` walks the children of a ring too, so
        // an end point inside a hole is nearest to a point of the hole
        let mut pool: Pool<Pt> = Pool::new();
        let outer = pool
            .add_ring(
                pts(&[(0.0, 0.0), (10.0, 0.0), (10.0, 10.0), (0.0, 10.0)], 0),
                1,
            )
            .unwrap();
        let hole = pool
            .add_ring(
                pts(&[(4.0, 4.0), (6.0, 4.0), (6.0, 6.0), (4.0, 6.0)], 4),
                -1,
            )
            .unwrap();
        pool.add_child(outer, hole);
        let at = LatLon {
            lat_deg: 5.0,
            lon_deg: 5.0,
        };
        let f = front_of(&pool, &[outer], at);
        let (node, _) = f.closest.expect("a nearest point");
        assert!((4..8).contains(&node), "node {node} is not on the hole");
        // the hole is not part of the front
        assert!(!f.contains);
        // and the search over fronts takes it (it is the only front)
        assert_eq!(closest_in_front(&[f]), Some(node));
    }

    #[test]
    fn the_nearest_point_search_goes_back_only_while_the_front_holds_the_end() {
        let at_end = |n: u32, d: f64, contains: bool| Front {
            closest: Some((n, d)),
            contains,
        };
        // (oldest first.) The newest holds the end: an older one that is as
        // near wins a tie, a nearer one wins, and one that is farther stops
        // the search
        let fronts = [
            at_end(1, 4.0, true),
            at_end(2, 1.0, true),
            at_end(3, 1.0, true),
        ];
        assert_eq!(closest_in_front(&fronts), Some(2));
        let fronts = [
            at_end(1, 0.5, true),
            at_end(2, 1.0, true),
            at_end(3, 2.0, true),
        ];
        assert_eq!(closest_in_front(&fronts), Some(1));
        let fronts = [
            at_end(1, 0.5, true),
            at_end(2, 5.0, true),
            at_end(3, 2.0, true),
        ];
        assert_eq!(closest_in_front(&fronts), Some(3));
        // the newest does not hold the end: it alone answers
        let fronts = [at_end(1, 0.0, true), at_end(2, 1.0, false)];
        assert_eq!(closest_in_front(&fronts), Some(2));
        assert_eq!(closest_in_front(&[]), None);
    }

    #[test]
    fn a_pool_that_must_grow_counts_the_new_arrays_beside_the_old() {
        let mut pool: Pool<Pt> = Pool::new();
        let ring = pts(&[(0.0, 0.0), (1.0, 0.0), (1.0, 1.0), (0.0, 1.0)], 0);
        pool.add_ring(ring, 1).unwrap();
        let s = pool.slots();
        // fill the arrays to their capacity, then ask for one more point
        let room = s.pos_cap - s.pos_len;
        let add = room + 1;
        let g = pool_growth(&pool, add, 0);
        assert!(
            g >= (s.pos_cap as u64 * 2) * POS_NODE_BYTES,
            "growth {g} does not hold the doubled position array"
        );
        // with room in every array, nothing
        let room_all = (s.pos_cap - s.pos_len)
            .min(s.skip_cap - s.skip_len)
            .min(s.route_cap - s.route_len);
        assert_eq!(pool_growth(&pool, room_all.min(1), 0), 0);
    }
}
