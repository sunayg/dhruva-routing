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

use crate::boat_speed::{Ctx, ground_to_water_frame, heading_resolve, read_weather};
use crate::budget::{Budget, NODE_BYTES, POOL_POINT_BYTES, RING_BYTES, STORED_POINT_BYTES};
use crate::config::{BoatModel, Config, Step};
use crate::geo::{LatLon, gc_distance_nm, gc_inverse};
use crate::hazards::Hazards;
use crate::position::{DataMask, Position, PropagationError};
use crate::propagate::{Counts, propagate_to_end, propagate_with_hazards};
use crate::reduce::{DEFAULT_MAX_POINTS, ReduceError};
use crate::result::{
    Control, Error, Finish, Isochrone, Leg, Outcome, Partial, Progress, Ring, RoutePoint, Warning,
    Work,
};
use crate::ring::{IsoPoint, Pool, RouteId, RouteList};
use crate::weather::Weather;

/// What to route.
#[derive(Clone, Debug)]
pub struct Request {
    pub start: LatLon,
    pub end: LatLon,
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
}

impl Request {
    /// A request with the usual limits: 256 MiB, 5,000 points an
    /// isochrone, 1,000 isochrones.
    pub fn new(start: LatLon, end: LatLon, departure_ms: i64, config: Config) -> Request {
        Request {
            start,
            end,
            departure_ms,
            config,
            budget_bytes: 256 * 1024 * 1024,
            max_points: DEFAULT_MAX_POINTS,
            max_steps: 1000,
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
    Isochrone {
        time_ms,
        delta_s,
        rings,
    }
}

fn stored_points(iso: &Isochrone) -> u64 {
    iso.rings.iter().map(|r| r.points.len() as u64).sum()
}

/// `RouteMap::DetermineDeltaTime`: the step for the next isochrone, from the
/// newest one. Within 40 nm of the start or the end it shrinks, to 10% of
/// the set step, and it is never under 10 s (the plan says 60 s; the code
/// says 10).
fn determine_delta_s(newest: Option<&Isochrone>, set_s: f64, cfg: &Config) -> f64 {
    const PROXIMITY_NM: f64 = 40.0;
    const MIN_REDUCTION: f64 = 0.1;
    let Some(iso) = newest else {
        // the first step: the minimum reduction
        let d = set_s * MIN_REDUCTION;
        return if d < 10.0 { 10.0 } else { d };
    };
    let mut min_dist_to_end = f64::INFINITY;
    let mut max_dist_from_start = f64::NEG_INFINITY;
    for ring in iso.rings.iter().filter(|r| r.parent.is_none()) {
        for &p in &ring.points {
            let from_start = gc_distance_nm(p, cfg.start);
            let to_end = gc_distance_nm(p, cfg.end);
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
    let factor = if end_factor < start_factor {
        end_factor
    } else {
        start_factor
    };
    let d = set_s * factor;
    if d < 10.0 { 10.0 } else { d }
}

/// The point of the isochrone nearest to `at` by squared difference in
/// degrees, as the classic `IsoRoute::ClosestPosition` measures it: the node
/// and that squared distance. The first one wins a tie.
fn closest_node(iso: &Isochrone, at: LatLon) -> Option<(u32, f64)> {
    let mut best: Option<(u32, f64)> = None;
    for ring in &iso.rings {
        for (p, &id) in ring.points.iter().zip(&ring.nodes) {
            let dlat = at.lat_deg - p.lat_deg;
            let dlon = at.lon_deg - p.lon_deg;
            let d = dlat * dlat + dlon * dlon;
            if best.is_none_or(|(_, bd)| d < bd) {
                best = Some((id, d));
            }
        }
    }
    best
}

/// `RouteMap::ClosestPosition`: the nearest point of the newest isochrone
/// and, while the isochrone holds the end point (`reached`), of the one
/// before it: a point of the old front that the new front swallowed can be
/// nearer (`dist <= mindist` picks the older one on a tie too).
fn closest_in_front(isos: &[Isochrone], at: LatLon, reached: bool) -> Option<u32> {
    let (newest, rest) = isos.split_last()?;
    let (mut node, mindist) = closest_node(newest, at)?;
    if reached
        && let Some(older) = rest.last()
        && let Some((n, d)) = closest_node(older, at)
        && d <= mindist
    {
        node = n;
    }
    Some(node)
}

fn nearest_nm(iso: &Isochrone, end: LatLon) -> f64 {
    iso.rings
        .iter()
        .flat_map(|r| r.points.iter())
        .map(|&p| gc_inverse(p, end).1)
        .fold(f64::INFINITY, |a, b| if b < a { b } else { a })
}

/// Bytes the run holds (design §7.3).
struct Held {
    nodes: usize,
    stored_points: u64,
    rings: u64,
    live_points: usize,
}

impl Held {
    fn bytes(&self) -> u64 {
        (self.nodes as u64) * NODE_BYTES
            + self.stored_points * STORED_POINT_BYTES
            + self.rings * RING_BYTES
            + (self.live_points as u64) * POOL_POINT_BYTES
    }
}

#[cfg(test)]
thread_local! {
    /// Tests only: an upper limit for the work of each merge, to make
    /// `Reduced::truncated` happen.
    static MERGE_FUEL_CAP: std::cell::Cell<Option<u64>> = const { std::cell::Cell::new(None) };
}

fn validate(req: &Request) -> Result<f64, Error> {
    let bad = |what: &str| Err(Error::Unsupported(what.to_string()));
    for (name, p) in [("start", req.start), ("end", req.end)] {
        if !p.lat_deg.is_finite()
            || !p.lon_deg.is_finite()
            || p.lat_deg.abs() > 90.0
            || p.lon_deg.abs() > 360.0
        {
            return bad(&format!("the {name} point is not a place"));
        }
    }
    if req.max_steps == 0 {
        return bad("max_steps must be at least 1");
    }
    match req.config.step {
        Step::Fixed(s) if s.is_finite() && s > 0.0 => Ok(s),
        Step::Fixed(_) => bad("the time step must be a number above 0 seconds"),
        Step::FollowWater { .. } => {
            bad("Step::FollowWater is not there yet (Task A9): use Step::Fixed")
        }
    }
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
    let set_step_s = validate(req)?;
    let mut cfg = req.config.clone();
    cfg.set_route(req.start, req.end);
    cfg.step = Step::Fixed(set_step_s);
    let budget = Budget::new(req.budget_bytes);
    let end_query = Position::snap(cfg.end);
    let total_nm = gc_inverse(cfg.start, cfg.end).1;
    let power = matches!(cfg.boat, BoatModel::Power(_));
    let fan = if power {
        cfg.power_headings().len()
    } else {
        cfg.degree_steps().len()
    } as u64;

    let mut nodes: Vec<Node> = Vec::new();
    let mut isos: Vec<Isochrone> = Vec::new();
    let mut live = Live {
        pool: Pool::new(),
        roots: Vec::new(),
    };
    let mut new_time_ms = req.departure_ms;
    let mut work = Work::default();
    let mut counts = Counts::default();
    let mut warnings: Vec<Warning> = Vec::new();
    let mut stored: u64 = 0;
    let mut ring_count: u64 = 0;
    let mut last_report: u64 = 0;
    let mut waves_missing = false;

    macro_rules! held {
        ($live_points:expr) => {
            Held {
                nodes: nodes.len(),
                stored_points: stored,
                rings: ring_count,
                live_points: $live_points,
            }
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

    let finish_step =
        |k: u32, isos: &[Isochrone], work: &Work, last_report: &mut u64, ctl: &mut dyn Control| {
            let nm = isos.last().map_or(total_nm, |i| nearest_nm(i, cfg.end));
            let fraction = if total_nm > 0.0 && nm.is_finite() {
                (1.0 - nm / total_nm).clamp(0.0, 1.0)
            } else {
                0.0
            };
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
    let mut step_limit_hit = false;
    loop {
        let k = isos.len() as u32;
        if k >= req.max_steps {
            step_limit_hit = true;
            finish = Finish::Blocked {
                step: k,
                reasons: Counts::default(),
            };
            break;
        }
        if ctl.cancelled() {
            return Err(cancelled!());
        }

        // ---- the first isochrone: the start alone ----
        if k == 0 {
            let time_ms = new_time_ms;
            let delta = determine_delta_s(None, set_step_s, &cfg);
            new_time_ms = new_time_ms.saturating_add((delta as i64).saturating_mul(1000));
            let start = Position::start(cfg.start);
            let needed = held!(1).bytes() + NODE_BYTES + POOL_POINT_BYTES + STORED_POINT_BYTES;
            if !budget.allows(needed) {
                return Err(Error::TooBig {
                    step: 0,
                    needed_bytes: needed,
                    limit_bytes: budget.limit(),
                });
            }
            nodes.push(Node::from_position(&start, 0));
            let r = live.pool.add_single_point_ring(Pt {
                lat: start.at.lat_deg,
                lon: start.at.lon_deg,
                id: 0,
            });
            live.pool.reduce_close_points(r);
            live.roots = vec![r];
            let iso = collect(&live.pool, &live.roots, time_ms, delta);
            stored += stored_points(&iso);
            ring_count += iso.rings.len() as u64;
            isos.push(iso);
            work.isochrones = 1;
            finish_step(0, &isos, &work, &mut last_report, ctl);
            continue;
        }

        // ---- every later one: the newest front steps ----
        let prev_time_ms = isos[k as usize - 1].time_ms;
        let prev_delta_s = isos[k as usize - 1].delta_s;
        if !weather.covers(prev_time_ms) {
            // the classic: "Isochrone exceeds GRIB data range"
            let nm = nearest_nm(&isos[k as usize - 1], cfg.end);
            finish = Finish::ForecastEnded {
                short_by_nm: nm,
                at_ms: prev_time_ms,
            };
            break;
        }
        let time_ms = new_time_ms;
        let delta_s = determine_delta_s(isos.last(), set_step_s, &cfg);
        new_time_ms = new_time_ms.saturating_add((delta_s as i64).saturating_mul(1000));

        let tail = nodes.len();
        let mut pool = std::mem::take(&mut live.pool);
        #[cfg(test)]
        {
            pool.fuel_cap = MERGE_FUEL_CAP.with(|c| c.get());
        }
        let roots = std::mem::take(&mut live.roots);
        let old_points = pool.live_points();
        let mut routelist: RouteList = VecDeque::new();
        let mut step_counts = Counts::default();
        let mut new_children: usize = 0;
        let mut dropped_nonfinite: u32 = 0;
        let mut answer_short = false;

        // `IsoChron::PropagateIntoList`, over the routes of the newest front
        for &route in &roots {
            let mut propagated = false;
            // the route itself, then its holes
            let mut rings: Vec<RouteId> = vec![route];
            rings.extend(pool.children(route));
            for (n, &ring) in rings.iter().enumerate() {
                let mut ring_propagated = false;
                for p in pool.ring_points(ring) {
                    let Some(id) = pool.payload(p).map(|d| d.id) else {
                        continue;
                    };
                    let id_us = id as usize;
                    if nodes[id_us].propagated {
                        // already stepped from: a copy from an older front
                        nodes[id_us].error = PropagationError::AlreadyPropagated;
                        continue;
                    }
                    // never allocate past the limit: what this point's fan
                    // could add
                    let could_add = held!(old_points + new_children).bytes()
                        + fan * (NODE_BYTES + POOL_POINT_BYTES);
                    if !budget.allows(could_add) {
                        return Err(Error::TooBig {
                            step: k,
                            needed_bytes: could_add,
                            limit_bytes: budget.limit(),
                        });
                    }
                    // progress and cancel every 2,000 headings
                    if work.candidates - last_report + fan > 2000 {
                        finish_step(k, &isos, &work, &mut last_report, ctl);
                        if ctl.cancelled() {
                            return Err(cancelled!());
                        }
                    }
                    let point = nodes[id_us].position(&nodes);
                    let out = propagate_with_hazards(
                        &point,
                        id_us,
                        prev_delta_s,
                        prev_time_ms,
                        &cfg,
                        weather,
                        hazards,
                    );
                    nodes[id_us].propagated = true;
                    nodes[id_us].error = out.error;
                    work.candidates += u64::from(out.headings_tried);
                    step_counts.add(&out.rejections);
                    waves_missing |= out.waves_missing;
                    answer_short |= out.hazard_answer_short;
                    if out.candidates.is_empty() {
                        continue;
                    }
                    // the children, as nodes and as a ring
                    let mut pts: Vec<Pt> = Vec::with_capacity(out.candidates.len());
                    let mut fresh: Vec<Node> = Vec::with_capacity(out.candidates.len());
                    let mut bad = 0u32;
                    for mut c in out.candidates {
                        let parent_lon = c.parent_at.map_or(point.at.lon_deg, |a| a.lon_deg);
                        let lon = unwrap_lon(parent_lon, c.at.lon_deg);
                        c.at = Position::snap(LatLon {
                            lat_deg: c.at.lat_deg,
                            lon_deg: lon,
                        });
                        if !c.at.lat_deg.is_finite() || !c.at.lon_deg.is_finite() {
                            bad += 1;
                            continue;
                        }
                        let depth = c
                            .parent
                            .and_then(|i| nodes.get(i))
                            .map_or(0, |n| n.depth + 1);
                        fresh.push(Node::from_position(&c, depth));
                    }
                    dropped_nonfinite += bad;
                    if fresh.len() < 3 {
                        continue;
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
                    new_children += pts.len();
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
        if answer_short {
            warnings.push(Warning::HazardAnswerShort { step: k });
        }

        if routelist.is_empty() {
            // no further propagation possible
            finish = Finish::Blocked {
                step: k,
                reasons: step_counts,
            };
            break;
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

        let iso = collect(&pool, &roots, time_ms, delta_s);
        stored += stored_points(&iso);
        ring_count += iso.rings.len() as u64;
        let live_points = pool.live_points();
        isos.push(iso);
        work.isochrones += 1;
        // the front holds the end: the route has arrived
        let ringed: Vec<RouteId> = roots
            .iter()
            .copied()
            .filter(|&r| pool.count(r) >= 3)
            .collect();
        let contains = pool.chron_contains(&ringed, end_query.lat_deg, end_query.lon_deg);
        let after = held!(live_points).bytes();
        live = Live { pool, roots };
        if !budget.allows(after) {
            return Err(Error::TooBig {
                step: k,
                needed_bytes: after,
                limit_bytes: budget.limit(),
            });
        }
        finish_step(k, &isos, &work, &mut last_report, ctl);
        if contains {
            finish = Finish::Reached;
            break;
        }
    }
    if step_limit_hit {
        warnings.push(Warning::StepLimit {
            max_steps: req.max_steps,
        });
    }
    if waves_missing {
        warnings.push(Warning::WavesMissing);
    }

    // ---- the best route ----
    let (route_pts, arrival_ms, estimated) = best_route(
        &cfg,
        weather,
        hazards,
        &nodes,
        &isos,
        matches!(finish, Finish::Reached),
    );
    if estimated {
        warnings.push(Warning::ArrivalEstimated);
    }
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
    })
}

/// `RouteMapOverlay::UpdateDestination` and `GetPlotData`: the route to the
/// end (when the front holds it), or to the nearest point of the newest
/// front. Returns the route, the arrival time and whether the arrival is an
/// estimate (the last leg could not be worked out).
fn best_route(
    cfg: &Config,
    weather: &dyn Weather,
    hazards: &dyn Hazards,
    nodes: &[Node],
    isos: &[Isochrone],
    reached: bool,
) -> (Vec<RoutePoint>, Option<i64>, bool) {
    if isos.is_empty() {
        return (Vec::new(), None, false);
    }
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
        let mut best: Option<(f64, u32, f64, bool, bool, DataMask, i32)> = None;
        for ring in &iso.rings {
            for &id in &ring.nodes {
                let Some(node) = nodes.get(id as usize) else {
                    continue;
                };
                let pos = node.position(nodes);
                let Some(r) = propagate_to_end(
                    &pos,
                    cfg.end,
                    &end_cfg,
                    weather,
                    hazards,
                    iso.time_ms,
                    iso.delta_s,
                ) else {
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
                if !dt.is_nan() && best.is_none_or(|b| dt < b.0) {
                    best = Some((
                        dt,
                        id,
                        r.heading,
                        tacked,
                        jibed,
                        r.mask,
                        r.polar.and_then(|p| i32::try_from(p).ok()).unwrap_or(-1),
                    ));
                }
            }
        }
        match best {
            Some((mindt, id, h, tacked, jibed, mask, polar)) if mindt.is_finite() => {
                let endp = &nodes[id as usize];
                let end_node = Node {
                    at: end_at,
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
                last_node = closest_in_front(isos, end_at, true);
            }
        }
    } else {
        last_node = closest_in_front(isos, end_at, reached);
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
    for (j, node) in chain.iter().enumerate() {
        let is_end = dest.is_some() && j + 1 == chain.len();
        let time_ms = if is_end {
            arrival_ms.unwrap_or(0)
        } else {
            isos.get(node.depth as usize).map_or(0, |i| i.time_ms)
        };
        let leg = chain.get(j + 1).and_then(|next| {
            let iso = isos.get(node.depth as usize)?;
            let last_leg = dest.is_some() && j + 2 == chain.len();
            let dt_s = match (&dest, last_leg) {
                (Some((_, mindt)), true) => *mindt,
                _ => iso.delta_s,
            };
            leg_data(cfg, weather, node.at, next.at, iso.time_ms, dt_s)
        });
        if let (Some(l), BoatModel::Power(p)) = (&leg, &cfg.boat) {
            fuel += p.burn_l_h * l.dt_s / 3600.0;
        }
        out.push(RoutePoint {
            node: node_ids.get(j).copied().flatten(),
            time_ms,
            at: node.at,
            leg,
            fuel_used_l: matches!(cfg.boat, BoatModel::Power(_)).then_some(fuel),
            tacked: node.tacked,
            jibed: node.jibed,
            sail_plan_changed: node.sail_plan_changed,
            depth_unchecked: node.depth_unchecked,
            data_mask: node.data_mask.0,
        });
    }
    (out, arrival_ms, estimated)
}

fn power(cfg: &Config) -> bool {
    matches!(cfg.boat, BoatModel::Power(_))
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
    let hs = weather
        .waves(at, t_ms)
        .map(|w| w.hs_m)
        .filter(|h| h.is_finite());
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
        use crate::ring::{PosNode, SkipNode};
        let point = size_of::<PosNode<Pt>>() + size_of::<SkipNode>();
        assert!(POOL_POINT_BYTES as usize >= point, "{point}");
        assert!(NODE_BYTES as usize >= size_of::<Node>());
        assert!(STORED_POINT_BYTES as usize >= size_of::<LatLon>() + size_of::<u32>());
        assert!(RING_BYTES as usize >= size_of::<Ring>());
        let _ = Position::start(LatLon {
            lat_deg: 0.0,
            lon_deg: 0.0,
        });
    }
}
