// SPDX-License-Identifier: GPL-3.0-or-later
//
// Ported from weather_routing_pi v1.15.45.7 (commit
// ed07e567c22e5c65d1711f7a4ded654101912043), src/IsoRoute.cpp,
// include/IsoRoute.h and the SkipPosition parts of src/Position.cpp:
//   Copyright (C) 2015 by OpenCPN development team
//   This program is free software; you can redistribute it and/or modify
//   it under the terms of the GNU General Public License as published by
//   the Free Software Foundation; either version 3 of the License, or
//   (at your option) any later version.
//
//! Rings of points and their skip lists: the classic `IsoRoute` storage.
//!
//! The classic code keeps each closed ring of positions as a circular
//! doubly linked list, and over it a second circular list (the *skip
//! list*) with one entry per run of segments that head the same way. Here
//! every node lives in a [`Pool`] and links are indices. The pool is one
//! index space shared by all rings that can be merged, so "the same
//! pointer" in the C++ is "the same index" here.
//!
//! What the classic code reads and writes on a `Position` is only its
//! latitude and longitude, plus two flags it never decides on (`copied`,
//! `drawn`). That is the whole of [`IsoPoint`]. The payload (the real
//! `Position` of the routing run) rides along untouched; its coordinates
//! are read once, when the ring is made, and checked to be finite.
//!
//! Nothing here panics on odd shapes: duplicate points, zero-area rings,
//! collinear runs and rings with fewer than three points are all taken (the
//! classic code deletes or ignores them). Not-a-number and infinite
//! coordinates are refused when a ring is made. Every walk round a ring is
//! capped.

use std::collections::VecDeque;

use crate::geo::LatLon;

/// What the ring code needs from a point.
///
/// `lat_deg` and `lon_deg` are the only things merging reads. The two hooks
/// are the only things it writes on a `Position`: the classic copy
/// constructor sets `copied` (`Position(const Position*)`), and
/// `IsoRoute::ResetDrawnFlag` clears `drawn`. Both default to nothing.
pub trait IsoPoint: Clone {
    /// Latitude, degrees. Must be finite.
    fn lat_deg(&self) -> f64;
    /// Longitude, degrees. Must be finite.
    fn lon_deg(&self) -> f64;
    /// Called on the new point when a ring is copied.
    fn mark_copied(&mut self) {}
    /// Called by [`Pool::reset_drawn_flag`].
    fn set_drawn(&mut self, _drawn: bool) {}
}

impl IsoPoint for LatLon {
    fn lat_deg(&self) -> f64 {
        self.lat_deg
    }
    fn lon_deg(&self) -> f64 {
        self.lon_deg
    }
}

/// Lengths and capacities of a pool's arrays ([`Pool::slots`]).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PoolSlots {
    pub pos_len: usize,
    pub pos_cap: usize,
    pub skip_len: usize,
    pub skip_cap: usize,
    pub route_len: usize,
    pub route_cap: usize,
}

/// What [`Pool::extract`] gives back.
pub struct Extracted<P: IsoPoint> {
    /// The fresh pool.
    pub pool: Pool<P>,
    /// The rings kept, in the order of the roots, as ids in `pool`.
    pub routes: Vec<RouteId>,
    /// Old point id to new point id, for every point that was kept.
    pub pos_map: std::collections::HashMap<PosId, PosId>,
    /// Points left out because their payload was gone.
    pub dead_skipped: usize,
    /// Rings left out because nothing was left of them.
    pub rings_dropped: usize,
}

/// A point of a ring (index into the pool).
pub type PosId = usize;
/// A skip list entry (index into the pool).
pub type SkipId = usize;
/// A ring (`IsoRoute`), index into the pool.
pub type RouteId = usize;
/// The classic `IsoRouteList` (`std::list<IsoRoute*>`). Order matters: the
/// merge code pushes at both ends and appends whole lists.
pub type RouteList = VecDeque<RouteId>;

/// "No point": stands in for a null `Position*` where the classic code
/// uses one inside `Normalize`.
pub(crate) const NONE: usize = usize::MAX;

/// Rings nest at most this deep (a ring, its holes: two levels in
/// practice). Guards against loops made by hand.
const MAX_DEPTH: u32 = 64;

/// A ring that cannot be made.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum RingError {
    /// The classic code never makes a ring of fewer than three points.
    TooFewPoints,
    /// A latitude or longitude is not a finite number.
    NotFinite,
    /// The direction must be `1` (normal) or `-1` (inverted: a hole).
    BadDirection,
}

impl core::fmt::Display for RingError {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        match self {
            RingError::TooFewPoints => write!(f, "a ring needs at least 3 points"),
            RingError::NotFinite => write!(f, "a latitude or longitude is not a finite number"),
            RingError::BadDirection => write!(f, "ring direction must be 1 or -1"),
        }
    }
}

impl std::error::Error for RingError {}

pub(crate) struct PosNode<P> {
    pub(crate) lat: f64,
    pub(crate) lon: f64,
    pub(crate) prev: PosId,
    pub(crate) next: PosId,
    /// `None` once the point is deleted (the slot stays, so an index is
    /// never given out twice).
    pub(crate) data: Option<P>,
}

#[derive(Clone, Copy)]
pub(crate) struct SkipNode {
    pub(crate) point: PosId,
    pub(crate) quadrant: i32,
    pub(crate) prev: SkipId,
    pub(crate) next: SkipId,
    pub(crate) live: bool,
}

pub(crate) struct RouteNode {
    pub(crate) skippoints: Option<SkipId>,
    pub(crate) direction: i32,
    pub(crate) parent: Option<RouteId>,
    pub(crate) children: VecDeque<RouteId>,
    pub(crate) live: bool,
}

/// The arena all rings live in. Deleted nodes stay as empty slots; use
/// [`Pool::extract`] to move the rings you keep into a fresh pool.
pub struct Pool<P: IsoPoint> {
    pub(crate) pos: Vec<PosNode<P>>,
    pub(crate) skips: Vec<SkipNode>,
    pub(crate) routes: Vec<RouteNode>,
    pub(crate) live_points: usize,
    /// Work left for the merge code (see `merge.rs`). Every long loop
    /// there spends from it; at zero the merge gives up.
    pub(crate) fuel: u64,
    /// Work the last `merge` call used (for `reduce_list`'s total budget).
    pub(crate) last_work: u64,
    /// The last `merge`/`normalize` call ran out of work and left rings as
    /// they were (see `merge.rs`).
    pub(crate) last_truncated: bool,
    /// Tests only: an upper limit for the work a merge gets.
    #[cfg(test)]
    pub(crate) fuel_cap: Option<u64>,
}

impl<P: IsoPoint> Default for Pool<P> {
    fn default() -> Self {
        Self::new()
    }
}

impl<P: IsoPoint> Pool<P> {
    pub fn new() -> Self {
        Pool {
            pos: Vec::new(),
            skips: Vec::new(),
            routes: Vec::new(),
            live_points: 0,
            fuel: 0,
            last_work: 0,
            last_truncated: false,
            #[cfg(test)]
            fuel_cap: None,
        }
    }

    // ------------------------------------------------------------ nodes --

    pub(crate) fn alloc_pos(&mut self, lat: f64, lon: f64, data: P) -> PosId {
        let id = self.pos.len();
        self.pos.push(PosNode {
            lat,
            lon,
            prev: id,
            next: id,
            data: Some(data),
        });
        self.live_points += 1;
        id
    }

    /// `new SkipPosition(p, q)`: a one-entry ring until the caller links it.
    pub(crate) fn alloc_skip(&mut self, point: PosId, quadrant: i32) -> SkipId {
        let id = self.skips.len();
        self.skips.push(SkipNode {
            point,
            quadrant,
            prev: id,
            next: id,
            live: true,
        });
        id
    }

    fn alloc_route(&mut self, skippoints: Option<SkipId>, direction: i32) -> RouteId {
        let id = self.routes.len();
        self.routes.push(RouteNode {
            skippoints,
            direction,
            parent: None,
            children: VecDeque::new(),
            live: true,
        });
        id
    }

    pub(crate) fn free_pos(&mut self, p: PosId) {
        if let Some(n) = self.pos.get_mut(p)
            && n.data.take().is_some()
        {
            self.live_points = self.live_points.saturating_sub(1);
        }
    }

    pub(crate) fn free_skip(&mut self, s: SkipId) {
        if let Some(n) = self.skips.get_mut(s) {
            n.live = false;
        }
    }

    /// The most steps any walk round one ring may take.
    pub(crate) fn walk_cap(&self) -> usize {
        self.pos.len() + 2
    }

    /// `DeletePoints`: delete a whole ring of positions.
    pub(crate) fn delete_points(&mut self, point: PosId) {
        let cap = self.walk_cap();
        let mut p = point;
        for _ in 0..cap {
            let dp = p;
            p = self.pos[p].next;
            self.free_pos(dp);
            if p == point {
                break;
            }
        }
    }

    /// `DeleteSkipPoints`.
    pub(crate) fn delete_skip_points(&mut self, skippoints: SkipId) {
        let cap = self.skips.len() + 2;
        let mut s = skippoints;
        for _ in 0..cap {
            let ds = s;
            s = self.skips[s].next;
            self.free_skip(ds);
            if s == skippoints {
                break;
            }
        }
    }

    /// `SkipPosition::Remove`: take one entry out of its ring.
    pub(crate) fn skip_remove(&mut self, s: SkipId) {
        let (pr, nx) = (self.skips[s].prev, self.skips[s].next);
        self.skips[pr].next = nx;
        self.skips[nx].prev = pr;
        self.free_skip(s);
    }

    /// `delete route`: the children, then the ring and its skip list.
    pub(crate) fn free_route(&mut self, route: RouteId) {
        let mut stack = vec![route];
        let mut steps = 0usize;
        while let Some(r) = stack.pop() {
            steps += 1;
            if steps > self.routes.len() + 2 {
                break;
            }
            let children = core::mem::take(&mut self.routes[r].children);
            stack.extend(children);
            if let Some(s) = self.routes[r].skippoints.take() {
                let head = self.skips[s].point;
                self.delete_points(head);
                self.delete_skip_points(s);
            }
            self.routes[r].live = false;
        }
    }

    /// Take `child` out of `parent`'s holes and free it (the classic does
    /// not copy a hole that did not move).
    pub(crate) fn detach_child(&mut self, parent: RouteId, child: RouteId) {
        self.routes[parent].children.retain(|&c| c != child);
        self.free_route(child);
    }

    // -------------------------------------------------------- skip lists --

    /// `ComputeQuadrantFast`: which way the segment `p → q` heads.
    /// 0: down and west, 1: down and east, 2: up (or level) and west,
    /// 3: up (or level) and east.
    pub(crate) fn quadrant(&self, p: PosId, q: PosId) -> i32 {
        let (pn, qn) = (&self.pos[p], &self.pos[q]);
        let mut quadrant = if qn.lat < pn.lat { 0 } else { 2 };
        if pn.lon < qn.lon {
            quadrant += 1;
        }
        quadrant
    }

    /// `Position::BuildSkipList`: skip entries for the ring that `this` is
    /// on, starting the walk at `this`.
    pub(crate) fn build_skip_list(&mut self, this: PosId) -> SkipId {
        let cap = self.walk_cap();
        let mut skippoints: Option<SkipId> = None;
        let mut p = this;
        let (mut firstquadrant, mut lastquadrant, mut quadrant) = (0, -1, 0);
        for _ in 0..cap {
            let q = self.pos[p].next;
            quadrant = self.quadrant(p, q);
            if lastquadrant == -1 {
                firstquadrant = quadrant;
                lastquadrant = quadrant;
            } else if quadrant != lastquadrant {
                let rs = self.alloc_skip(p, quadrant);
                if let Some(h) = skippoints {
                    let hp = self.skips[h].prev;
                    self.skips[rs].prev = hp;
                    self.skips[rs].next = h;
                    self.skips[hp].next = rs;
                    self.skips[h].prev = rs;
                } else {
                    skippoints = Some(rs);
                }
                lastquadrant = quadrant;
            }
            p = q;
            if p == this {
                break;
            }
        }
        match skippoints {
            None => self.alloc_skip(p, quadrant),
            Some(h) if quadrant != firstquadrant => {
                let rs = self.alloc_skip(p, firstquadrant);
                let hp = self.skips[h].prev;
                self.skips[rs].prev = hp;
                self.skips[rs].next = h;
                self.skips[hp].next = rs;
                self.skips[h].prev = rs;
                rs
            }
            Some(h) => h,
        }
    }

    // ---------------------------------------------------------- making ----

    /// A new ring from points in order (the last one joins the first).
    /// `direction` is `1` for a normal region and `-1` for an inverted one
    /// (a hole). In the classic code's frame a normal region is wound
    /// clockwise seen with longitude to the right and latitude up.
    ///
    /// Refused: fewer than three points, a coordinate that is not finite,
    /// a direction other than ±1.
    pub fn add_ring<I: IntoIterator<Item = P>>(
        &mut self,
        points: I,
        direction: i32,
    ) -> Result<RouteId, RingError> {
        if direction != 1 && direction != -1 {
            return Err(RingError::BadDirection);
        }
        let mut items: Vec<(f64, f64, P)> = Vec::new();
        for d in points {
            let (lat, lon) = (d.lat_deg(), d.lon_deg());
            if !lat.is_finite() || !lon.is_finite() {
                return Err(RingError::NotFinite);
            }
            items.push((lat, lon, d));
        }
        if items.len() < 3 {
            return Err(RingError::TooFewPoints);
        }
        let first = self.pos.len();
        let n = items.len();
        for (i, (lat, lon, d)) in items.into_iter().enumerate() {
            let id = self.alloc_pos(lat, lon, d);
            self.pos[id].prev = first + (i + n - 1) % n;
            self.pos[id].next = first + (i + 1) % n;
        }
        let skip = self.build_skip_list(first);
        Ok(self.new_route(skip, direction))
    }

    /// A ring of ONE point, linked to itself (the classic start of a run:
    /// `np->prev = np->next = np; new IsoRoute(np->BuildSkipList())`).
    /// [`Pool::add_ring`] refuses such a ring; the first isochrone of a run
    /// is one, and merging deletes it (or keeps it, if the bounds do not
    /// overlap) exactly as the classic code does.
    pub(crate) fn add_single_point_ring(&mut self, data: P) -> RouteId {
        let (lat, lon) = (data.lat_deg(), data.lon_deg());
        let id = self.alloc_pos(lat, lon, data);
        self.pos[id].prev = id;
        self.pos[id].next = id;
        let skip = self.build_skip_list(id);
        self.new_route(skip, 1)
    }

    /// `IsoRoute::IsoRoute(SkipPosition*, dir)`: takes over a skip list and
    /// makes it start at the minimum latitude.
    pub(crate) fn new_route(&mut self, skip: SkipId, direction: i32) -> RouteId {
        let id = self.alloc_route(Some(skip), direction);
        self.minimize_lat(id);
        id
    }

    /// Make `child` a child (an inner, inverted region) of `parent`.
    pub fn add_child(&mut self, parent: RouteId, child: RouteId) {
        self.routes[child].parent = Some(parent);
        self.routes[parent].children.push_back(child);
    }

    /// `IsoRoute::IsoRoute(IsoRoute*, IsoRoute*)` with `SkipPosition::Copy`:
    /// a deep copy of the ring and its skip list (not of the children).
    /// The new points are marked copied.
    pub fn copy_route(&mut self, route: RouteId, parent: Option<RouteId>) -> Option<RouteId> {
        let start = self.routes[route].skippoints?;
        let direction = self.routes[route].direction;
        let cap = self.skips.len() + 2;
        let pcap = self.walk_cap();
        let mut first_skip: Option<SkipId> = None;
        let mut last_skip: Option<SkipId> = None;
        let mut first_pos: Option<PosId> = None;
        let mut last_pos: Option<PosId> = None;
        let mut s = start;
        let mut p = self.skips[s].point;
        for _ in 0..cap {
            let mut nsp: Option<PosId> = None;
            let end = self.skips[self.skips[s].next].point;
            for _ in 0..pcap {
                let (lat, lon) = (self.pos[p].lat, self.pos[p].lon);
                let mut data = self.pos[p].data.clone()?;
                data.mark_copied();
                let nnp = self.alloc_pos(lat, lon, data);
                if nsp.is_none() {
                    nsp = Some(nnp);
                }
                if let Some(lp) = last_pos {
                    self.pos[lp].next = nnp;
                    self.pos[nnp].prev = lp;
                } else {
                    first_pos = Some(nnp);
                }
                last_pos = Some(nnp);
                p = self.pos[p].next;
                if p == end {
                    break;
                }
            }
            let nns = self.alloc_skip(nsp?, self.skips[s].quadrant);
            if let Some(ls) = last_skip {
                self.skips[ls].next = nns;
                self.skips[nns].prev = ls;
            } else {
                first_skip = Some(nns);
            }
            last_skip = Some(nns);
            s = self.skips[s].next;
            if s == start {
                break;
            }
        }
        let (fs, ns, fp, np) = (first_skip?, last_skip?, first_pos?, last_pos?);
        self.skips[fs].prev = ns;
        self.skips[ns].next = fs;
        self.pos[fp].prev = np;
        self.pos[np].next = fp;
        let id = self.alloc_route(Some(fs), direction);
        self.routes[id].parent = parent;
        Some(id)
    }

    // --------------------------------------------------------- queries ----

    /// Is this ring still there (not deleted by a merge)?
    pub fn is_live(&self, route: RouteId) -> bool {
        self.routes.get(route).is_some_and(|r| r.live)
    }

    /// `1` for a normal region, `-1` for an inverted one.
    pub fn direction(&self, route: RouteId) -> i32 {
        self.routes[route].direction
    }

    /// The head of the ring's skip list (the classic `skippoints`), or
    /// `None` for a ring that merging emptied.
    pub fn skip_head(&self, route: RouteId) -> Option<SkipId> {
        self.routes[route].skippoints
    }

    pub fn parent(&self, route: RouteId) -> Option<RouteId> {
        self.routes[route].parent
    }

    pub fn children(&self, route: RouteId) -> Vec<RouteId> {
        self.routes[route].children.iter().copied().collect()
    }

    /// Points in use over the whole pool.
    pub fn live_points(&self) -> usize {
        self.live_points
    }

    /// How many slots the pool's three arrays hold and have room for: the
    /// memory the pool takes is the capacity, not the length (a `Vec`
    /// grows by doubling).
    pub fn slots(&self) -> PoolSlots {
        PoolSlots {
            pos_len: self.pos.len(),
            pos_cap: self.pos.capacity(),
            skip_len: self.skips.len(),
            skip_cap: self.skips.capacity(),
            route_len: self.routes.len(),
            route_cap: self.routes.capacity(),
        }
    }

    /// Point slots in the pool, deleted ones included (compare with
    /// [`Pool::live_points`] to see how much [`Pool::extract`] would save).
    pub fn count_slots(&self) -> usize {
        self.pos.len()
    }

    pub fn lat_deg(&self, p: PosId) -> f64 {
        self.pos[p].lat
    }

    pub fn lon_deg(&self, p: PosId) -> f64 {
        self.pos[p].lon
    }

    /// The payload of a point (`None` if it was deleted).
    pub fn payload(&self, p: PosId) -> Option<&P> {
        self.pos.get(p).and_then(|n| n.data.as_ref())
    }

    /// The payload, for the code that marks points propagated.
    pub fn payload_mut(&mut self, p: PosId) -> Option<&mut P> {
        self.pos.get_mut(p).and_then(|n| n.data.as_mut())
    }

    /// The points of a ring in order, from the head of its skip list.
    /// Points whose payload is gone (deleted) are left out.
    pub fn ring_points(&self, route: RouteId) -> Vec<PosId> {
        let mut v = self.ring_points_all(route);
        v.retain(|&p| self.pos[p].data.is_some());
        v
    }

    /// Every node on the ring's `next` chain, dead ones too.
    fn ring_points_all(&self, route: RouteId) -> Vec<PosId> {
        let mut out = Vec::new();
        let Some(s) = self.routes[route].skippoints else {
            return out;
        };
        let head = self.skips[s].point;
        let mut p = head;
        for _ in 0..self.walk_cap() {
            out.push(p);
            p = self.pos[p].next;
            if p == head {
                break;
            }
        }
        out
    }

    /// `(lat_deg, lon_deg)` of the ring's points, in order.
    pub fn ring_coords(&self, route: RouteId) -> Vec<(f64, f64)> {
        self.ring_points(route)
            .into_iter()
            .map(|p| (self.pos[p].lat, self.pos[p].lon))
            .collect()
    }

    /// The skip list as `(index of the point in ring_points, quadrant)`.
    pub fn skip_entries(&self, route: RouteId) -> Vec<(usize, i32)> {
        let mut out = Vec::new();
        let Some(start) = self.routes[route].skippoints else {
            return out;
        };
        let pts = self.ring_points(route);
        let mut s = start;
        for _ in 0..self.skips.len() + 2 {
            let idx = pts
                .iter()
                .position(|&p| p == self.skips[s].point)
                .unwrap_or(usize::MAX);
            out.push((idx, self.skips[s].quadrant));
            s = self.skips[s].next;
            if s == start {
                break;
            }
        }
        out
    }

    /// `IsoRoute::SkipCount`.
    pub fn skip_count(&self, route: RouteId) -> usize {
        let Some(start) = self.routes[route].skippoints else {
            return 0;
        };
        let mut s = start;
        let mut count = 0;
        for _ in 0..self.skips.len() + 2 {
            count += 1;
            s = self.skips[s].next;
            if s == start {
                break;
            }
        }
        count
    }

    /// `IsoRoute::Count`: points in the ring (not its children).
    pub fn count(&self, route: RouteId) -> usize {
        // as `ring_points(route).len()`, without making the list
        let Some(s) = self.routes[route].skippoints else {
            return 0;
        };
        let head = self.skips[s].point;
        let mut p = head;
        let mut n = 0;
        for _ in 0..self.walk_cap() {
            if self.pos[p].data.is_some() {
                n += 1;
            }
            p = self.pos[p].next;
            if p == head {
                break;
            }
        }
        n
    }

    /// `IsoRoute::UpdateStatistics`, children one level deep as upstream.
    pub fn update_statistics(
        &self,
        route: RouteId,
        routes: &mut usize,
        invroutes: &mut usize,
        skippositions: &mut usize,
        positions: &mut usize,
    ) {
        let kids = &self.routes[route].children;
        *invroutes += kids.len();
        *routes += kids.len() + 1;
        for &c in kids {
            *skippositions += self.skip_count(c);
        }
        *skippositions += self.skip_count(route);
        for &c in kids {
            *positions += self.count(c);
        }
        *positions += self.count(route);
    }

    /// `IsoRoute::ResetDrawnFlag`.
    pub fn reset_drawn_flag(&mut self, route: RouteId) {
        let mut stack = vec![route];
        let mut steps = 0;
        while let Some(r) = stack.pop() {
            steps += 1;
            if steps > self.routes.len() + 2 {
                break;
            }
            for p in self.ring_points(r) {
                if let Some(d) = self.pos[p].data.as_mut() {
                    d.set_drawn(false);
                }
            }
            stack.extend(self.routes[r].children.iter().copied());
        }
    }

    /// `IsoRoute::MinimizeLat`: start the skip list at the lowest point
    /// (the first one, if several share the lowest latitude).
    pub fn minimize_lat(&mut self, route: RouteId) {
        let Some(start) = self.routes[route].skippoints else {
            return;
        };
        let mut min = start;
        let mut cur = start;
        for _ in 0..self.skips.len() + 2 {
            if self.pos[self.skips[cur].point].lat < self.pos[self.skips[min].point].lat {
                min = cur;
            }
            cur = self.skips[cur].next;
            if cur == start {
                break;
            }
        }
        self.routes[route].skippoints = Some(min);
    }

    /// `IsoRoute::FindIsoRouteBounds`: `[min_lon, max_lon, min_lat,
    /// max_lat]` over the skip points only. Like the classic code it also
    /// moves the head of the skip list to the last skip point at the
    /// highest latitude (merging wants the outside).
    pub fn find_bounds(&mut self, route: RouteId) -> Option<[f64; 4]> {
        let start = self.routes[route].skippoints?;
        let mut maxlat = start;
        let p0 = self.skips[start].point;
        let mut b = [
            self.pos[p0].lon,
            self.pos[p0].lon,
            self.pos[p0].lat,
            self.pos[p0].lat,
        ];
        let mut s = self.skips[start].next;
        for _ in 0..self.skips.len() + 2 {
            if s == start {
                break;
            }
            let p = self.skips[s].point;
            let (lat, lon) = (self.pos[p].lat, self.pos[p].lon);
            b[2] = if lat < b[2] { lat } else { b[2] };
            b[3] = if lat > b[3] { lat } else { b[3] };
            b[0] = if lon < b[0] { lon } else { b[0] };
            b[1] = if lon > b[1] { lon } else { b[1] };
            if lat == b[3] {
                maxlat = s;
            }
            s = self.skips[s].next;
        }
        self.routes[route].skippoints = Some(maxlat);
        Some(b)
    }

    /// `IsoRoute::RemovePosition`: delete point `p`, which lies in the run
    /// that starts at skip entry `s`.
    pub fn remove_position(&mut self, route: RouteId, s: SkipId, p: PosId) {
        let (pp, pn) = (self.pos[p].prev, self.pos[p].next);
        self.pos[pn].prev = pp;
        self.pos[pp].next = pn;
        if self.skips[s].point == p {
            if s == self.skips[s].next {
                // The classic code drops the skip list and leaks the rest
                // of the ring. We free it.
                self.free_skip(s);
                self.routes[route].skippoints = None;
                if pn != p {
                    self.delete_points(pn);
                }
            } else if let Some(sk) = self.routes[route].skippoints {
                let mut points = self.skips[sk].point;
                if p == points {
                    points = self.pos[points].next;
                }
                self.delete_skip_points(sk);
                let ns = self.build_skip_list(points);
                self.routes[route].skippoints = Some(ns);
                self.minimize_lat(route);
            }
        }
        self.free_pos(p);
    }

    // ------------------------------------------------------ containment ---

    /// `IsoRoute::IntersectionCount`: how many times a ray from the point
    /// crosses this ring (children are not counted). Odd means inside.
    pub fn intersection_count(&self, route: RouteId, lat: f64, lon: f64) -> i32 {
        let Some(head) = self.routes[route].skippoints else {
            return 0;
        };
        let cap = self.skips.len() + 2;
        let pcap = self.walk_cap();
        let mut numintsct = 0;
        let mut s1 = head;
        let mut state1 = lon < self.pos[self.skips[s1].point].lon;
        for _ in 0..cap {
            let s2 = self.skips[s1].next;
            let s2plon = self.pos[self.skips[s2].point].lon;
            let state0 = state1;
            state1 = lon < s2plon;
            if state0 != state1 {
                let s1plat = self.pos[self.skips[s1].point].lat;
                let s2plat = self.pos[self.skips[s2].point].lat;
                let state = (lat < s1plat) as i32 + (lat < s2plat) as i32;
                match state {
                    1 => {
                        // must test every point: the point falls in the
                        // bounds of the skip segment
                        let mut p1 = self.skips[s1].point;
                        let mut pstate1 = lon < self.pos[p1].lon;
                        let mut hit = false;
                        for _ in 0..pcap {
                            let p2 = self.pos[p1].next;
                            let p2lon = self.pos[p2].lon;
                            let pstate0 = pstate1;
                            pstate1 = lon < p2lon;
                            if pstate0 != pstate1 {
                                let (p1lat, p2lat) = (self.pos[p1].lat, self.pos[p2].lat);
                                let st = (lat < p1lat) as i32 + (lat < p2lat) as i32;
                                match st {
                                    1 => {
                                        let p1lon = self.pos[p1].lon;
                                        let m1 = (lat - p1lat) * (p2lon - p1lon);
                                        let m2 = (lon - p1lon) * (p2lat - p1lat);
                                        if self.skips[s1].quadrant & 1 != 0 {
                                            if m1 < m2 {
                                                hit = true;
                                            }
                                        } else if m1 > m2 {
                                            hit = true;
                                        }
                                    }
                                    2 => hit = true,
                                    _ => {}
                                }
                                if hit {
                                    break;
                                }
                            }
                            p1 = p2;
                            if p1 == self.skips[s2].point {
                                break;
                            }
                        }
                        if hit {
                            numintsct += 1;
                        }
                    }
                    2 => numintsct += 1,
                    _ => {}
                }
            }
            s1 = s2;
            if s1 == head {
                break;
            }
        }
        numintsct
    }

    /// `IsoRoute::Contains`: `1` inside, `0` outside. With
    /// `test_children` the inner (inverted) regions count too, so a point
    /// in a hole is outside. (The classic code can say `-1` for "too close
    /// to call"; its count never actually does, and neither does this.)
    pub fn contains(&self, route: RouteId, lat: f64, lon: f64, test_children: bool) -> i32 {
        self.contains_depth(route, lat, lon, test_children, 0)
    }

    fn contains_depth(
        &self,
        route: RouteId,
        lat: f64,
        lon: f64,
        test_children: bool,
        depth: u32,
    ) -> i32 {
        let mut numintsct = self.intersection_count(route, lat, lon);
        if test_children && depth < MAX_DEPTH {
            for &c in &self.routes[route].children {
                let cn = self.contains_depth(c, lat, lon, test_children, depth + 1);
                if cn == -1 {
                    return -1;
                }
                numintsct += cn;
            }
        }
        numintsct & 1
    }

    /// `IsoRoute::CompletelyContained`: is every point of `r` inside
    /// `route` (children ignored)?
    pub fn completely_contained(&self, route: RouteId, r: RouteId) -> bool {
        for p in self.ring_points(r) {
            if self.contains(route, self.pos[p].lat, self.pos[p].lon, false) != 1 {
                return false;
            }
        }
        true
    }

    /// `IsoRoute::ContainsRoute`: try the points of `r` until one gives a
    /// clear answer. If none does, the answer is yes.
    pub fn contains_route(&self, route: RouteId, r: RouteId) -> bool {
        for p in self.ring_points(r) {
            match self.contains(route, self.pos[p].lat, self.pos[p].lon, false) {
                0 => return false,
                1 => return true,
                _ => {}
            }
        }
        true
    }

    /// `IsoRoute::ClosestPosition`: the point nearest to `(lat, lon)` in
    /// the ring and its children, and its squared distance in degrees.
    /// The skip list lets whole runs be passed over, exactly as upstream.
    pub fn closest_position(&self, route: RouteId, lat: f64, lon: f64) -> Option<(PosId, f64)> {
        self.closest_depth(route, lat, lon, 0)
    }

    fn closest_depth(
        &self,
        route: RouteId,
        lat: f64,
        lon: f64,
        depth: u32,
    ) -> Option<(PosId, f64)> {
        let head = self.routes[route].skippoints?;
        let cap = self.skips.len() + 2;
        let pcap = self.walk_cap();
        let mut mindist = f64::INFINITY;
        let mut minpos = self.skips[head].point;
        let mut s = head;
        for _ in 0..cap {
            let p = self.skips[s].point;
            let (plat, plon) = (self.pos[p].lat, self.pos[p].lon);
            let dlat = lat - plat;
            let dlon = lon - plon;
            let dist = dlat * dlat + dlon * dlon;
            if dist < mindist {
                minpos = p;
                mindist = dist;
            }
            let sn = self.skips[s].next;
            let q = self.skips[sn].point;
            let (qlat, qlon) = (self.pos[q].lat, self.pos[q].lon);
            let skip = match self.skips[s].quadrant {
                0 => (lon > plon && lat > plat) || (lon < qlon && lat < qlat),
                1 => (lon < plon && lat > plat) || (lon > qlon && lat < qlat),
                2 => (lat < plat && lon > plon) || (lat > qlat && lon < qlon),
                3 => (lat < plat && lon < plon) || (lat > qlat && lon > qlon),
                _ => false,
            };
            if !skip {
                let e = q;
                let mut pp = self.pos[p].next;
                for _ in 0..pcap {
                    if pp == e {
                        break;
                    }
                    let dlat = lat - self.pos[pp].lat;
                    let dlon = lon - self.pos[pp].lon;
                    let dist = dlat * dlat + dlon * dlon;
                    if dist < mindist {
                        minpos = pp;
                        mindist = dist;
                    }
                    pp = self.pos[pp].next;
                }
            }
            s = sn;
            if s == head {
                break;
            }
        }
        for &c in &self.routes[route].children {
            if depth >= MAX_DEPTH {
                break;
            }
            if let Some((p, dist)) = self.closest_depth(c, lat, lon, depth + 1)
                && dist < mindist
            {
                minpos = p;
                mindist = dist;
            }
        }
        Some((minpos, mindist))
    }

    /// `IsoChron::Contains`: is the coordinate inside any ring of the
    /// list? "Too close to call" counts as outside.
    pub fn chron_contains<'a, I: IntoIterator<Item = &'a RouteId>>(
        &self,
        routes: I,
        lat: f64,
        lon: f64,
    ) -> bool {
        for &r in routes {
            match self.contains(r, lat, lon, true) {
                -1 | 0 => continue,
                _ => return true,
            }
        }
        false
    }

    /// `IsoChron::ClosestPosition`.
    pub fn chron_closest_position<'a, I: IntoIterator<Item = &'a RouteId>>(
        &self,
        routes: I,
        lat: f64,
        lon: f64,
    ) -> Option<(PosId, f64)> {
        let mut best: Option<(PosId, f64)> = None;
        let mut mindist = f64::INFINITY;
        for &r in routes {
            if let Some((p, d)) = self.closest_position(r, lat, lon)
                && d < mindist
            {
                best = Some((p, d));
                mindist = d;
            }
        }
        best
    }

    /// Move the rings you keep (with their children) into a fresh pool,
    /// in the same order, without the empty slots left by deletions.
    /// Payloads are cloned as they are (no `mark_copied`).
    ///
    /// `pos_map` says where every kept point went (old id to new id), so
    /// a caller that holds point ids (parent links) can remap them. A
    /// point whose payload is gone is skipped and counted, never the whole
    /// ring.
    pub fn extract(&self, roots: &[RouteId]) -> Extracted<P> {
        let mut ex = Extracted {
            pool: Pool::new(),
            routes: Vec::new(),
            pos_map: std::collections::HashMap::new(),
            dead_skipped: 0,
            rings_dropped: 0,
        };
        // Room for what is kept, asked for once and exactly: no doubling
        // slack, and the caller can count the bytes (`budget.rs`). The skip
        // lists are at most the live entries of this pool.
        let points: usize = roots.iter().map(|&r| self.tree_points(r)).sum();
        let rings: usize = roots.iter().map(|&r| self.tree_rings(r)).sum();
        let skips = self.skips.iter().filter(|s| s.live).count();
        ex.pool.pos.reserve_exact(points);
        ex.pool.skips.reserve_exact(skips.min(points));
        ex.pool.routes.reserve_exact(rings);
        for &r in roots {
            if let Some(n) = self.extract_one(&mut ex, r, None) {
                ex.routes.push(n);
            }
        }
        ex
    }

    fn extract_one(
        &self,
        ex: &mut Extracted<P>,
        r: RouteId,
        parent: Option<RouteId>,
    ) -> Option<RouteId> {
        let all = self.ring_points_all(r);
        if all.is_empty() {
            return None;
        }
        let pts: Vec<PosId> = all
            .iter()
            .copied()
            .filter(|&p| self.pos[p].data.is_some())
            .collect();
        let dead = all.len() - pts.len();
        ex.dead_skipped += dead;
        if pts.is_empty() {
            ex.rings_dropped += self.tree_rings(r);
            return None;
        }
        let sk = self.routes[r].skippoints?;
        let out = &mut ex.pool;
        let first = out.pos.len();
        let n = pts.len();
        let mut map = std::collections::HashMap::new();
        for (i, &p) in pts.iter().enumerate() {
            let Some(data) = self.pos[p].data.clone() else {
                continue; // filtered above
            };
            let id = out.alloc_pos(self.pos[p].lat, self.pos[p].lon, data);
            out.pos[id].prev = first + (i + n - 1) % n;
            out.pos[id].next = first + (i + 1) % n;
            map.insert(p, id);
        }
        // The skip list, entry for entry; if a dead point took part in it,
        // build a new one on the points that are left.
        let mut copied: Option<(SkipId, SkipId)> = None;
        if dead == 0 {
            let mut first_s: Option<SkipId> = None;
            let mut last_s: Option<SkipId> = None;
            let mut s = sk;
            let mut whole = true;
            for _ in 0..self.skips.len() + 2 {
                let Some(&pid) = map.get(&self.skips[s].point) else {
                    whole = false;
                    break;
                };
                let ns = out.alloc_skip(pid, self.skips[s].quadrant);
                if let Some(l) = last_s {
                    out.skips[l].next = ns;
                    out.skips[ns].prev = l;
                } else {
                    first_s = Some(ns);
                }
                last_s = Some(ns);
                s = self.skips[s].next;
                if s == sk {
                    break;
                }
            }
            if let (true, Some(fs), Some(ls)) = (whole, first_s, last_s) {
                out.skips[fs].prev = ls;
                out.skips[ls].next = fs;
                copied = Some((fs, ls));
            }
        }
        let fs = match copied {
            Some((fs, _)) => fs,
            None => out.build_skip_list(first),
        };
        let id = out.alloc_route(Some(fs), self.routes[r].direction);
        out.routes[id].parent = parent;
        ex.pos_map.extend(map);
        for &c in &self.routes[r].children {
            if let Some(cid) = self.extract_one(ex, c, Some(id)) {
                ex.pool.routes[id].children.push_back(cid);
            }
        }
        Some(id)
    }

    /// A ring and all rings below it.
    fn tree_rings(&self, route: RouteId) -> usize {
        let mut total = 0;
        let mut stack = vec![route];
        while let Some(r) = stack.pop() {
            total += 1;
            if total > self.routes.len() + 2 {
                break;
            }
            stack.extend(self.routes[r].children.iter().copied());
        }
        total
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn pool_with_ring() -> (Pool<LatLon>, RouteId) {
        let mut pool: Pool<LatLon> = Pool::new();
        let pts = [(0.0, 0.0), (0.0, 4.0), (4.0, 4.0), (4.0, 0.0), (2.0, 0.0)];
        let v: Vec<LatLon> = pts
            .iter()
            .map(|&(x, y)| LatLon {
                lat_deg: y,
                lon_deg: x,
            })
            .collect();
        let r = pool.add_ring(v, 1).unwrap();
        (pool, r)
    }

    fn ll(lat_deg: f64, lon_deg: f64) -> LatLon {
        LatLon { lat_deg, lon_deg }
    }

    fn square(pool: &mut Pool<LatLon>, lat: f64, lon: f64, half: f64) -> RouteId {
        // clockwise with longitude to the right: a normal ring
        let v = vec![
            ll(lat - half, lon - half),
            ll(lat + half, lon - half),
            ll(lat + half, lon + half),
            ll(lat - half, lon + half),
        ];
        pool.add_ring(v, 1).unwrap()
    }

    #[test]
    fn a_one_point_ring_is_a_self_linked_ring_with_one_skip_entry() {
        let mut pool: Pool<LatLon> = Pool::new();
        let r = pool.add_single_point_ring(ll(50.0, -5.0));
        assert_eq!(pool.count(r), 1);
        assert_eq!(pool.ring_points(r).len(), 1);
        assert_eq!(pool.skip_count(r), 1);
        assert_eq!(pool.live_points(), 1);
    }

    #[test]
    fn merge_deletes_a_one_point_ring_inside_a_ring() {
        // what the classic does with the copy of the start point at step 1
        let mut pool: Pool<LatLon> = Pool::new();
        let x = pool.add_single_point_ring(ll(0.0, 0.0));
        let f = square(&mut pool, 0.0, 0.0, 2.0);
        match pool.merge(x, f, false) {
            crate::merge::MergeResult::Merged(rl) => {
                assert_eq!(rl.len(), 1);
                assert_eq!(pool.count(rl[0]), 4);
                assert!(!pool.is_live(x));
            }
            other => panic!("{other:?}"),
        }
    }

    #[test]
    fn merge_keeps_a_one_point_ring_whose_bounds_miss_the_other() {
        // outside the bounding box: `Merge` says false before `Normalize`
        let mut pool: Pool<LatLon> = Pool::new();
        let x = pool.add_single_point_ring(ll(0.0, -9.0));
        let f = square(&mut pool, 0.0, 0.0, 2.0);
        assert_eq!(pool.merge(x, f, false), crate::merge::MergeResult::Unmerged);
        assert!(pool.is_live(x) && pool.is_live(f));
        assert_eq!(pool.count(x), 1);
    }

    #[test]
    fn a_one_point_ring_survives_extract_and_close_point_reduction() {
        let mut pool: Pool<LatLon> = Pool::new();
        let x = pool.add_single_point_ring(ll(0.0, 0.0));
        pool.reduce_close_points(x);
        let ex = pool.extract(&[x]);
        assert_eq!(ex.routes.len(), 1);
        assert_eq!(ex.pool.count(ex.routes[0]), 1);
    }

    #[test]
    fn ring_points_skips_dead_nodes() {
        let (mut pool, r) = pool_with_ring();
        let pts = pool.ring_points(r);
        assert_eq!(pts.len(), 5);
        pool.pos[pts[2]].data = None;
        let after = pool.ring_points(r);
        assert_eq!(after.len(), 4);
        assert!(after.iter().all(|&p| pool.payload(p).is_some()));
        assert_eq!(pool.count(r), 4);
    }

    #[test]
    fn extract_skips_dead_payloads_and_counts_them() {
        let (mut pool, r) = pool_with_ring();
        let pts = pool.ring_points(r);
        pool.pos[pts[1]].data = None;
        let ex = pool.extract(&[r]);
        assert_eq!(ex.routes.len(), 1, "the ring must not vanish");
        assert_eq!(ex.dead_skipped, 1);
        assert_eq!(ex.rings_dropped, 0);
        assert_eq!(ex.pool.count(ex.routes[0]), 4);
        assert!(ex.pool.skip_count(ex.routes[0]) >= 1);
        assert!(!ex.pos_map.contains_key(&pts[1]));
    }

    #[test]
    fn extract_drops_a_ring_with_nothing_left_and_says_so() {
        let (mut pool, r) = pool_with_ring();
        for p in pool.ring_points(r) {
            pool.pos[p].data = None;
        }
        let ex = pool.extract(&[r]);
        assert!(ex.routes.is_empty());
        assert_eq!(ex.rings_dropped, 1);
    }

    #[test]
    fn extract_maps_old_ids_to_new_ids() {
        let (pool, r) = pool_with_ring();
        let ex = pool.extract(&[r]);
        let old = pool.ring_points(r);
        let new = ex.pool.ring_points(ex.routes[0]);
        assert_eq!(old.len(), ex.pos_map.len());
        for (o, n) in old.iter().zip(&new) {
            assert_eq!(ex.pos_map[o], *n);
        }
    }
}
