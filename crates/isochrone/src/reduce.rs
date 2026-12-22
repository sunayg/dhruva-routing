// SPDX-License-Identifier: GPL-3.0-or-later
//
// Ported from weather_routing_pi v1.15.45.7 (commit
// ed07e567c22e5c65d1711f7a4ded654101912043), src/RouteMap.cpp
// (`RouteMap::ReduceList`) and src/IsoRoute.cpp (`IsoRoute::ReduceClosePoints`):
//   Copyright (C) 2015 by OpenCPN development team
//   This program is free software; you can redistribute it and/or modify
//   it under the terms of the GNU General Public License as published by
//   the Free Software Foundation; either version 3 of the License, or
//   (at your option) any later version.
//
//! Reducing the rings of one isochrone: merge them all, drop points that
//! sit on top of each other, and (not classic) thin to a point budget.

use crate::ring::{IsoPoint, Pool, RouteId, RouteList};

use crate::merge::MergeResult;

/// Default for the per-isochrone point cap (see [`Pool::thin_to_max_points`]).
pub const DEFAULT_MAX_POINTS: usize = 5_000;

/// `ReduceClosePoints` treats points closer than this (degrees, both
/// latitude and longitude) as one: about 2 m.
pub const CLOSE_POINTS_EPS_DEG: f64 = 2e-5;

/// Why [`Pool::reduce_list`] stopped.
#[derive(Debug, PartialEq, Eq)]
pub enum ReduceError {
    /// The caller's abort test said stop (`RouteMap::TestAbort`). All the
    /// rings that were being reduced are deleted.
    Aborted,
}

/// The rings that came out of [`Pool::reduce_list`].
#[derive(Debug, PartialEq, Eq)]
pub struct Reduced {
    pub routes: RouteList,
    /// A budget (merge attempts, or total work) ran out, which the classic
    /// loop has no notion of, so the rest were left as they were: some may
    /// still overlap.
    pub truncated: bool,
}

/// A ring is never thinned below this many points (or its own size, if it
/// has fewer).
pub const MIN_RING_POINTS: usize = 8;

/// What [`Pool::thin_to_max_points`] did.
#[derive(Debug, PartialEq, Eq, Clone, Copy)]
pub struct Thinned {
    pub before: usize,
    pub after: usize,
}

impl<P: IsoPoint> Pool<P> {
    /// Points in a ring and all rings below it.
    pub(crate) fn tree_points(&self, route: RouteId) -> usize {
        // most rings have no holes: no list to make
        if self.routes[route].children.is_empty() {
            return self.count(route);
        }
        let mut total = 0;
        let mut stack = vec![route];
        let mut steps = 0;
        while let Some(r) = stack.pop() {
            steps += 1;
            if steps > self.routes.len() + 2 {
                break;
            }
            total += self.count(r);
            stack.extend(self.routes[r].children.iter().copied());
        }
        total
    }

    /// `RouteMap::ReduceList`: merge a list of rings until none of the
    /// remaining ones overlap. The classic code takes the first ring,
    /// tries to merge each of the others into it in order, and on a hit
    /// puts the result at the back of the list and starts again; rings
    /// that did not merge go back behind it, in order. The same order
    /// here, so the same rings come out in the same places.
    ///
    /// `abort` is asked before every merge attempt (`TestAbort`).
    pub fn reduce_list(
        &mut self,
        routes: RouteList,
        inverted_regions: bool,
        abort: &mut dyn FnMut() -> bool,
    ) -> Result<Reduced, ReduceError> {
        let mut routelist = routes;
        // a merge ran out of work and cut something off
        let mut cut_off = false;
        let mut merged = RouteList::new();
        let mut unmerged = RouteList::new();
        // The classic loop has no cap, and some inputs make it go round
        // for ever (merge, split, merge again). Two budgets: the number of
        // merge attempts, and the total work the merges do.
        let n0 = routelist.len() as u64;
        let mut budget = 64u64
            .saturating_mul(n0)
            .saturating_mul(n0)
            .saturating_add(10_000);
        let points: u64 = routelist.iter().map(|&r| self.tree_points(r) as u64).sum();
        let mut work_left =
            200_000_000u64.saturating_add(points.saturating_mul(points).saturating_mul(40));
        while let Some(r1) = routelist.pop_front() {
            let mut remerge = false;
            while let Some(r2) = routelist.pop_front() {
                if abort() {
                    self.free_route(r1);
                    self.free_route(r2);
                    for r in routelist
                        .drain(..)
                        .chain(unmerged.drain(..))
                        .chain(merged.drain(..))
                    {
                        self.free_route(r);
                    }
                    return Err(ReduceError::Aborted);
                }
                if budget == 0 || work_left == 0 {
                    merged.push_back(r1);
                    merged.push_back(r2);
                    merged.append(&mut unmerged);
                    merged.append(&mut routelist);
                    return Ok(Reduced {
                        routes: merged,
                        truncated: true,
                    });
                }
                budget -= 1;
                let result = self.merge(r1, r2, inverted_regions);
                work_left = work_left.saturating_sub(self.last_work);
                cut_off |= self.last_truncated;
                match result {
                    MergeResult::Merged(mut rl) => {
                        routelist.append(&mut rl);
                        remerge = true;
                        break;
                    }
                    MergeResult::Unmerged => unmerged.push_back(r2),
                }
            }
            if !remerge {
                // none more in the list, so nothing left to merge with
                merged.push_back(r1);
            }
            // put any unmerged back in the list to continue
            routelist.append(&mut unmerged);
        }
        Ok(Reduced {
            routes: merged,
            truncated: cut_off,
        })
    }

    /// `IsoRoute::ReduceClosePoints`: drop a point when the one before it
    /// is closer than [`CLOSE_POINTS_EPS_DEG`] in both latitude and
    /// longitude. Like the classic code it never compares the last point
    /// with the first, it rebuilds the skip list starting at the last
    /// point kept (and does not minimise the latitude), and it goes on into
    /// the children.
    pub fn reduce_close_points(&mut self, route: RouteId) {
        let mut stack = vec![route];
        let mut steps = 0;
        while let Some(r) = stack.pop() {
            steps += 1;
            if steps > self.routes.len() + 2 {
                break;
            }
            self.reduce_close_points_one(r);
            // children in order (the stack pops last first, so push reversed)
            stack.extend(self.routes[r].children.iter().rev().copied());
        }
    }

    fn reduce_close_points_one(&mut self, route: RouteId) {
        let Some(sk) = self.routes[route].skippoints else {
            return;
        };
        let head = self.skips[sk].point;
        let mut p = head;
        for _ in 0..self.walk_cap() {
            if p == self.pos[head].prev {
                break;
            }
            let n = self.pos[p].next;
            let dlat = self.pos[p].lat - self.pos[n].lat;
            let dlon = self.pos[p].lon - self.pos[n].lon;
            if dlat.abs() < CLOSE_POINTS_EPS_DEG && dlon.abs() < CLOSE_POINTS_EPS_DEG {
                let nn = self.pos[n].next;
                self.pos[p].next = nn;
                self.pos[nn].prev = p;
                self.free_pos(n);
            } else {
                p = n;
            }
        }
        self.delete_skip_points(sk);
        let ns = self.build_skip_list(p);
        self.routes[route].skippoints = Some(ns);
    }

    /// The per-isochrone point cap. **Not in the classic code**, which has
    /// no cap and so can grow without bound on a long run.
    ///
    /// If the rings of `routes` (with their holes) hold more than
    /// `max_points` points together, every ring is thinned by the same
    /// fraction, evenly: a ring of `n` points keeps `k = n·max/total`
    /// (at least [`MIN_RING_POINTS`], or all of them if it has fewer) of them, the ones at indices `⌊i·n/k⌋` counted from the
    /// head of the ring, so gaps are `⌊n/k⌋` or `⌈n/k⌉` points. The skip
    /// lists are rebuilt and each ring starts at its lowest latitude again.
    ///
    /// A ring never goes under [`MIN_RING_POINTS`], so with very many small
    /// rings the total can stay above the cap. Returns the counts before and after.
    pub fn thin_to_max_points(&mut self, routes: &RouteList, max_points: usize) -> Thinned {
        let mut rings: Vec<RouteId> = Vec::new();
        let mut stack: Vec<RouteId> = routes.iter().rev().copied().collect();
        let mut steps = 0;
        while let Some(r) = stack.pop() {
            steps += 1;
            if steps > self.routes.len() + 2 {
                break;
            }
            rings.push(r);
            stack.extend(self.routes[r].children.iter().rev().copied());
        }
        let counts: Vec<usize> = rings.iter().map(|&r| self.count(r)).collect();
        let total: usize = counts.iter().sum();
        if total <= max_points || total == 0 {
            return Thinned {
                before: total,
                after: total,
            };
        }
        let mut after = 0;
        for (&r, &n) in rings.iter().zip(&counts) {
            let k = ((n as u128 * max_points as u128 / total as u128) as usize)
                .max(n.min(MIN_RING_POINTS));
            if k >= n {
                after += n;
                continue;
            }
            self.thin_ring(r, k);
            after += k;
        }
        Thinned {
            before: total,
            after,
        }
    }

    /// Keep `k` evenly spaced points of a ring (`3 <= k < n`).
    fn thin_ring(&mut self, route: RouteId, k: usize) {
        let pts = self.ring_points(route);
        let n = pts.len();
        if k < 3 || k >= n {
            return;
        }
        let Some(sk) = self.routes[route].skippoints else {
            return;
        };
        let mut keep = vec![false; n];
        for i in 0..k {
            keep[(i as u128 * n as u128 / k as u128) as usize] = true;
        }
        let kept: Vec<usize> = (0..n).filter(|&i| keep[i]).map(|i| pts[i]).collect();
        let m = kept.len();
        for (i, &p) in kept.iter().enumerate() {
            self.pos[p].prev = kept[(i + m - 1) % m];
            self.pos[p].next = kept[(i + 1) % m];
        }
        for (i, &p) in pts.iter().enumerate() {
            if !keep[i] {
                self.free_pos(p);
            }
        }
        self.delete_skip_points(sk);
        let ns = self.build_skip_list(kept[0]);
        self.routes[route].skippoints = Some(ns);
        self.minimize_lat(route);
    }
}
