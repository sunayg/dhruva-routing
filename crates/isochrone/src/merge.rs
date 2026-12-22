// SPDX-License-Identifier: GPL-3.0-or-later
//
// Ported from weather_routing_pi v1.15.45.7 (commit
// ed07e567c22e5c65d1711f7a4ded654101912043), src/IsoRoute.cpp:
//   Copyright (C) 2015 by OpenCPN development team
//   This program is free software; you can redistribute it and/or modify
//   it under the terms of the GNU General Public License as published by
//   the Free Software Foundation; either version 3 of the License, or
//   (at your option) any later version.
//
//! Merging rings: the classic `Merge` and `Normalize`.
//!
//! `Normalize` is the heart of the isochrone method. It walks the skip
//! lists of two rings (or of one ring, against itself) looking for two
//! segments that cross, and at the first crossing it swaps the tails of the
//! two segments. Two rings become one outline; a ring that crosses itself
//! falls apart into outer and inner loops. The skip lists are repaired on
//! the way (`FixSkipList`), and the walk carries on from where it was.
//!
//! The port follows the C++ line for line. Where the C++ uses `goto` the
//! Rust uses labelled blocks and loops, named as the C++ labels are
//! (`reset`, `startnormalizing`, `skip`, `done`, `skipmerge`, `skippr`).
//! The C++ keeps its working variables (`s`, `sx`, `state`, ...) in one
//! scope and reads them after jumps with values that do not always match
//! (for example `sx` after `s` changed). That is kept as it is: the
//! results depend on it.
//!
//! Differences, all in `PORTING.md`: a work budget on every loop (the
//! classic code trusts its lists), `exit(1)` on two inverted rings is a
//! refusal, and deleted points are freed where the classic code leaks.

use crate::ring::{IsoPoint, NONE, Pool, PosId, RouteId, RouteList, SkipId};

/// What a merge gave back.
#[derive(Debug, PartialEq, Eq)]
pub enum MergeResult {
    /// The two rings do not touch (or the bounds say so). Nothing was
    /// consumed; both rings are still there (the classic code may have
    /// rotated their skip heads or dropped a point too close to another).
    Unmerged,
    /// The rings were joined, or one lay inside the other. The inputs are
    /// consumed; these are the rings that remain, in the classic order.
    Merged(RouteList),
}

/// How much work a merge may do before it gives up: a few thousand steps
/// per point on top of a floor. A merge that runs out stops where it is.
fn fuel_for(points: usize) -> u64 {
    let n = points as u64;
    3_000_000u64.saturating_add(n.saturating_mul(n).saturating_mul(20))
}

// ---------------------------------------------------------- segment test --

/// `TestIntersectionXY`: do the segments (x1,y1)-(x2,y2) and
/// (x3,y3)-(x4,y4) cross? `0` no; `1` or `-1` yes (the sign says which way
/// the second crosses the first); `±2`, `±3`: too close to call, and the
/// point that must go: -2 first point of the first segment, -3 its second,
/// 2 first point of the second segment, 3 its second.
///
/// Every expression keeps the classic order of operations.
#[allow(clippy::too_many_arguments)]
#[doc(hidden)]
pub fn test_intersection_xy(
    x1: f64,
    y1: f64,
    x2: f64,
    y2: f64,
    x3: f64,
    y3: f64,
    x4: f64,
    y4: f64,
) -> i32 {
    let ax = x2 - x1;
    let ay = y2 - y1;
    let bx = x3 - x4;
    let by = y3 - y4;
    let cx = x1 - x3;
    let cy = y1 - y3;

    let denom = ay * bx - ax * by;

    const EPS: f64 = 2e-16;
    const EPS2: f64 = 2e-8;
    const EPS3: f64 = 1e-5;
    const PEPS: f64 = 2e-14;
    if denom.abs() < EPS {
        if ax.abs() < EPS3 && ay.abs() < EPS3 {
            return -2;
        }
        if bx.abs() < EPS3 && by.abs() < EPS3 {
            return 2;
        }
        if ((y1 * ax - ay * x1) * bx - (y3 * bx - by * x3) * ax).abs() > PEPS {
            return 0;
        }
        let dx = x2 - x3;
        let dy = y2 - y3;
        // `da` adds ax² and bx² (not ay²): kept as upstream has it.
        let da = ax * ax + bx * bx;
        let db = cx * cx + cy * cy;
        let dc = dx * dx + dy * dy;
        if db <= da && dc <= da {
            return 2;
        }
        return 3;
    }

    let recip = 1.0 / denom;
    let na = (by * cx - bx * cy) * recip;
    if !(-EPS2..=1.0 + EPS2).contains(&na) {
        return 0;
    }
    let nb = (ax * cy - ay * cx) * recip;
    if !(-EPS2..=1.0 + EPS2).contains(&nb) {
        return 0;
    }
    if na < EPS2 {
        return -2;
    }
    if na > 1.0 - EPS2 {
        return -3;
    }
    if nb < EPS2 {
        return 2;
    }
    if nb > 1.0 - EPS2 {
        return 3;
    }
    if denom < 0.0 { -1 } else { 1 }
}

// ------------------------------------------------- bounding box machinery --

/// `COMPUTE_MIN_MAX(quadrant, A, B, N)`: the box of a segment `A → B`
/// that heads `quadrant`: `(minx, maxx, miny, maxy)`.
fn compute_min_max(quadrant: i32, ax: f64, ay: f64, bx: f64, by: f64) -> [f64; 4] {
    match quadrant {
        1 => [ax, bx, by, ay],
        2 => [bx, ax, ay, by],
        3 => [ax, bx, ay, by],
        _ => [bx, ax, by, ay],
    }
}

/// `COMPUTE_STATE`: which of the 3×3 cells around a box the point is in
/// (x part 0, 4, 8; y part 0, 12, 24).
fn compute_state(sx: f64, sy: f64, b: &[f64; 4]) -> i32 {
    let mut state = 0;
    if sx >= b[0] {
        state += 4;
    }
    if sx > b[1] {
        state += 4;
    }
    if sy >= b[2] {
        state += 12;
    }
    if sy > b[3] {
        state += 12;
    }
    state
}

/// `UPDATE_STATE`: move `state` on to the cell of the next point, knowing
/// the segment heads `quadrant`. Returns `true` for "goto skip" (the
/// segment cannot reach the box); `false` where the C++ `break`s out of the
/// switch, or no case matches, and the intersection work goes on.
///
/// The C++ is a `switch` with fall-through and `goto`s into the middle of
/// other cases (`skipc1`, `skipc8`, `skipc27`, `skipc34`); each case is
/// written out here in full. The tests run every state and position
/// against the C++ macro.
#[doc(hidden)]
pub fn update_state(state: &mut i32, quadrant: i32, sx: f64, sy: f64, b: &[f64; 4]) -> bool {
    let (minx, maxx, miny, maxy) = (b[0], b[1], b[2], b[3]);
    // The shared tails.
    let c1 = |st: &mut i32| *st = if sx > maxx { 8 } else { 4 };
    let c8 = |st: &mut i32| *st = if sx < minx { 0 } else { 4 };
    let c27 = |st: &mut i32| *st = if sx > maxx { 32 } else { 28 };
    let c34 = |st: &mut i32| *st = if sx < minx { 24 } else { 28 };
    let case2 = |st: &mut i32| {
        if sy >= miny {
            *st = if sy > maxy { 24 } else { 12 };
        }
    };
    let case4 = |st: &mut i32| {
        if sx < minx {
            *st = 0;
        }
    };
    let case5 = |st: &mut i32| {
        if sx > maxx {
            *st = 8;
        }
    };
    let case11 = |st: &mut i32| {
        if sy >= miny {
            *st = if sy > maxy { 32 } else { 20 };
        }
    };
    let case12 = |st: &mut i32| {
        if sy < miny {
            *st = 0;
        }
    };
    let case14 = |st: &mut i32| {
        if sy > maxy {
            *st = 24;
        }
    };
    let case21 = |st: &mut i32| {
        if sy < miny {
            *st = 8;
        }
    };
    let case23 = |st: &mut i32| {
        if sy > maxy {
            *st = 32;
        }
    };
    let case24 = |st: &mut i32| {
        if sy <= maxy {
            *st = if sy < miny { 0 } else { 12 };
        }
    };
    let case30 = |st: &mut i32| {
        if sx < minx {
            *st = 24;
        }
    };
    let case31 = |st: &mut i32| {
        if sx > maxx {
            *st = 32;
        }
    };
    let case33 = |st: &mut i32| {
        if sy <= maxy {
            *st = if sy < miny { 8 } else { 20 };
        }
    };
    match *state + quadrant {
        0 | 9 | 26 | 35 => true,
        1 => {
            if sx >= minx {
                c1(state);
            }
            true
        }
        2 => {
            case2(state);
            true
        }
        3 => {
            if sx >= minx {
                if sy >= miny {
                    return false;
                }
                c1(state);
            } else {
                case2(state);
            }
            true
        }
        4 => {
            case4(state);
            true
        }
        5 => {
            case5(state);
            true
        }
        6 => {
            if sy >= miny {
                return false;
            }
            case4(state);
            true
        }
        7 => {
            if sy >= miny {
                return false;
            }
            case5(state);
            true
        }
        8 => {
            if sx <= maxx {
                c8(state);
            }
            true
        }
        10 => {
            if sx <= maxx {
                if sy >= miny {
                    return false;
                }
                c8(state);
            } else {
                case11(state);
            }
            true
        }
        11 => {
            case11(state);
            true
        }
        12 => {
            case12(state);
            true
        }
        13 => {
            if sx >= minx {
                return false;
            }
            case12(state);
            true
        }
        14 => {
            case14(state);
            true
        }
        15 => {
            if sx >= minx {
                return false;
            }
            case14(state);
            true
        }
        // 16 to 19: no case in the C++; the segment test goes on.
        20 => {
            if sx <= maxx {
                return false;
            }
            case21(state);
            true
        }
        21 => {
            case21(state);
            true
        }
        22 => {
            if sx <= maxx {
                return false;
            }
            case23(state);
            true
        }
        23 => {
            case23(state);
            true
        }
        24 => {
            case24(state);
            true
        }
        25 => {
            if sx >= minx {
                if sy <= maxy {
                    return false;
                }
                c27(state);
            } else {
                case24(state);
            }
            true
        }
        27 => {
            if sx >= minx {
                c27(state);
            }
            true
        }
        28 => {
            if sy <= maxy {
                return false;
            }
            case30(state);
            true
        }
        29 => {
            if sy <= maxy {
                return false;
            }
            case31(state);
            true
        }
        30 => {
            case30(state);
            true
        }
        31 => {
            case31(state);
            true
        }
        32 => {
            if sx <= maxx {
                if sy <= maxy {
                    return false;
                }
                c34(state);
            } else {
                case33(state);
            }
            true
        }
        33 => {
            case33(state);
            true
        }
        34 => {
            if sx <= maxx {
                c34(state);
            }
            true
        }
        _ => false,
    }
}

// ------------------------------------------------------------ the pool ----

impl<P: IsoPoint> Pool<P> {
    /// `SwapSegments`: cross the position links of segments `p → q` and
    /// `r → s`.
    fn swap_segments(&mut self, p: PosId, q: PosId, r: PosId, s: PosId) {
        self.pos[p].next = s;
        self.pos[s].prev = p;
        self.pos[r].next = q;
        self.pos[q].prev = r;
    }

    /// `SwapSkipSegments`.
    fn swap_skip_segments(&mut self, sp: SkipId, sq: SkipId, sr: SkipId, ss: SkipId) {
        self.skips[sp].next = ss;
        self.skips[ss].prev = sp;
        self.skips[sr].next = sq;
        self.skips[sq].prev = sr;
    }

    /// `InsertSkipPosition`: a new entry for point `p` between `sp` and `sn`.
    fn insert_skip_position(&mut self, sp: SkipId, sn: SkipId, p: PosId, quadrant: i32) {
        let s = self.alloc_skip(p, quadrant);
        self.skips[s].prev = sp;
        self.skips[sp].next = s;
        self.skips[s].next = sn;
        self.skips[sn].prev = s;
    }

    /// The `remove:` tail of `FixSkipList`.
    fn fix_remove(&mut self, ss: SkipId, spend: &mut SkipId, ssend: &mut SkipId) {
        // (the classic code prints "sp == ss.. this is bad" when sp == ss)
        if ss == *spend {
            *spend = self.skips[ss].next;
        }
        if ss == *ssend {
            *ssend = self.skips[ss].next;
        }
        self.skip_remove(ss);
    }

    /// `FixSkipList`: after the segments `p → s` and the tail of the other
    /// ring were swapped, put the skip entries between `sp` and `ss` right
    /// again: add, remove or shift entries. `ss` is a local copy, as in
    /// the C++ (it passes the pointer by value).
    #[allow(clippy::too_many_arguments)]
    fn fix_skip_list(
        &mut self,
        sp: SkipId,
        mut ss: SkipId,
        p: PosId,
        s: PosId,
        rquadrant: i32,
        spend: &mut SkipId,
        ssend: &mut SkipId,
    ) {
        let quadrant = self.quadrant(p, s);
        if self.skips[sp].point == p {
            self.skips[sp].quadrant = quadrant; // reuse p with this quadrant
            let spprev = self.skips[sp].prev;
            if quadrant == self.skips[spprev].quadrant && sp != ss {
                self.skips[sp].point = self.skips[spprev].point;
                if spprev == *spend {
                    *spend = sp;
                }
                if spprev == *ssend {
                    *ssend = sp;
                }
                if ss == spprev {
                    if *ssend == ss {
                        *ssend = sp;
                    }
                    ss = sp;
                }
                self.skip_remove(spprev);
            }
            // DUPLICATE START
            if quadrant == rquadrant {
                if rquadrant == self.skips[ss].quadrant {
                    self.fix_remove(ss, spend, ssend);
                }
            } else if self.skips[ss].point == s {
                if quadrant == self.skips[ss].quadrant {
                    self.fix_remove(ss, spend, ssend);
                }
            } else if rquadrant == self.skips[ss].quadrant {
                self.skips[ss].point = s; // shift ss to s
            } else {
                self.insert_skip_position(sp, ss, s, rquadrant);
            }
            // DUPLICATE END
        } else if self.skips[sp].quadrant == quadrant {
            if quadrant == rquadrant {
                if rquadrant == self.skips[ss].quadrant {
                    self.fix_remove(ss, spend, ssend);
                }
            } else if self.skips[ss].point == s {
                if quadrant == self.skips[ss].quadrant {
                    self.fix_remove(ss, spend, ssend);
                }
            } else if rquadrant == self.skips[ss].quadrant {
                self.skips[ss].point = s;
            } else {
                self.insert_skip_position(sp, ss, s, rquadrant);
            }
        } else if quadrant == rquadrant {
            if rquadrant == self.skips[ss].quadrant {
                self.skips[ss].point = p; // shift ss to p
            } else {
                self.insert_skip_position(sp, ss, p, quadrant);
            }
        } else if self.skips[ss].point == s {
            if quadrant == self.skips[ss].quadrant {
                self.skips[ss].point = p;
            } else {
                self.insert_skip_position(sp, ss, p, quadrant);
            }
        } else {
            self.insert_skip_position(sp, ss, p, quadrant);
            if rquadrant == self.skips[ss].quadrant {
                self.skips[ss].point = s;
            } else {
                let spn = self.skips[sp].next;
                self.insert_skip_position(spn, ss, s, rquadrant);
            }
        }
    }

    /// `UpdateEnd`: is `spend` on the skip ring that `sr` is on?
    fn update_end(&self, spend: SkipId, sr: SkipId) -> bool {
        let mut nsr = sr;
        for _ in 0..self.skips.len() + 2 {
            if nsr == spend {
                return true;
            }
            nsr = self.skips[nsr].next;
            if nsr == sr {
                break;
            }
        }
        false
    }

    /// `Normalize` on one ring (`route1 == route2`) takes a ring that may
    /// cross itself and gives back rings that do not. On two rings it
    /// merges them if they cross. See the module notes.
    ///
    /// The result goes to the end of `rl`. Returns `true` if it did
    /// something with the rings (they are then consumed), `false` if the
    /// two rings do not cross.
    ///
    /// `level` is 0 for the top, and rises for loops cut off inside (which
    /// are all siblings). `inverted_regions` keeps loops of the other
    /// direction as holes (children) instead of dropping them.
    pub(crate) fn normalize(
        &mut self,
        rl: &mut RouteList,
        route1: RouteId,
        mut route2: RouteId,
        level: i32,
        inverted_regions: bool,
    ) -> bool {
        let mut normalizing: bool;
        // The ring we were working on when the budget ran out.
        let mut spend: SkipId = NONE;

        // Every loop pays from the budget; at zero the whole function stops.
        macro_rules! burn {
            ($lbl:lifetime) => {
                if self.fuel == 0 {
                    break $lbl;
                }
                self.fuel -= 1;
            };
        }

        // `reset:`
        'reset: loop {
            burn!('reset);
            let s1 = self.routes[route1].skippoints;
            spend = match s1 {
                Some(s) if self.skips[s].prev != self.skips[s].next => s,
                _ => {
                    // less than 3 items
                    self.free_route(route1);
                    if route1 != route2 {
                        rl.push_back(route2);
                    }
                    return true;
                }
            };
            let mut ssend: SkipId;
            if route1 == route2 {
                normalizing = true;
                ssend = self.routes[route2].skippoints.unwrap_or(spend);
            } else {
                match self.routes[route2].skippoints {
                    Some(s) if self.skips[s].prev != self.skips[s].next => ssend = s,
                    _ => {
                        // less than 3 items
                        self.free_route(route2);
                        rl.push_back(route1);
                        return true;
                    }
                }
                normalizing = false;
            }

            let mut sp = spend;
            // `startnormalizing:` is the top of this loop; `continue
            // 'sp_loop` is the goto.
            'sp_loop: loop {
                burn!('reset);
                let sq = self.skips[sp].next;
                let mut ss = if normalizing { sp } else { ssend };
                let mut sr: SkipId;

                let mut p: PosId = self.skips[sp].point;
                let mut q: PosId = self.skips[sq].point;
                let (mut px, mut qx, mut py, mut qy) = (
                    self.pos[p].lon,
                    self.pos[q].lon,
                    self.pos[p].lat,
                    self.pos[q].lat,
                );
                let bnd = compute_min_max(self.skips[sp].quadrant, px, py, qx, qy);

                let mut s: PosId = self.skips[ss].point;
                let mut r: PosId;
                let mut dir: i32;
                let mut rx: f64;
                let mut ry: f64;
                let mut sx = self.pos[s].lon;
                let mut sy = self.pos[s].lat;

                let mut state = compute_state(sx, sy, &bnd);
                let mut rstate: i32;
                let mut pstate: i32;

                let mut nr: i32;
                let mut pstart: PosId;
                let mut pend: PosId;
                let mut rstart: PosId;
                let mut rend: PosId;

                loop {
                    burn!('reset);
                    // `skip:` is the end of this block
                    'skip: {
                        sr = ss;
                        ss = self.skips[sr].next;

                        s = self.skips[ss].point;
                        sx = self.pos[s].lon;
                        sy = self.pos[s].lat;

                        if update_state(&mut state, self.skips[sr].quadrant, sx, sy, &bnd) {
                            break 'skip;
                        }

                        nr = 0;
                        pstart = NONE;
                        pend = NONE;
                        rstart = NONE;
                        rend = NONE;
                        let mut with_bounds = true;
                        if normalizing {
                            if sp == sr {
                                nr = 1; // only occurs during normalizing (first round)
                                // overlapping round: no smaller bounds
                                pstart = self.skips[sp].point;
                                pend = self.skips[sq].point;
                                rstart = self.skips[sr].point;
                                rend = self.skips[ss].point;
                                with_bounds = false;
                            } else if sq == sr {
                                nr = 2; // normalizing, second round
                            } else if ss == sp {
                                nr = 3; // normalizing, last round
                            }
                        }

                        // `done:` is the end of this block
                        'done: {
                            if with_bounds {
                                // bounds for these skip segments
                                rx = self.pos[self.skips[sr].point].lon;
                                ry = self.pos[self.skips[sr].point].lat;
                                let rbnd = compute_min_max(self.skips[sr].quadrant, rx, ry, sx, sy);

                                pstart = NONE;
                                pend = NONE;
                                q = self.skips[sp].point;
                                qx = self.pos[q].lon;
                                qy = self.pos[q].lat;
                                pstate = compute_state(qx, qy, &rbnd);
                                let sq_point = self.skips[sq].point;
                                loop {
                                    burn!('reset);
                                    p = q;
                                    q = self.pos[q].next;
                                    qx = self.pos[q].lon;
                                    qy = self.pos[q].lat;
                                    if update_state(
                                        &mut pstate,
                                        self.skips[sp].quadrant,
                                        qx,
                                        qy,
                                        &rbnd,
                                    ) {
                                        // `skipp:`
                                        if pstart != NONE {
                                            break; // have start, must be done
                                        }
                                    } else {
                                        if pstart == NONE {
                                            pstart = p;
                                        }
                                        pend = q;
                                        pstate = compute_state(qx, qy, &rbnd);
                                    }
                                    // `startingp:`
                                    if q == sq_point {
                                        break;
                                    }
                                }
                                if pstart == NONE {
                                    break 'done;
                                }

                                rstart = NONE;
                                rend = NONE;
                                s = self.skips[sr].point;
                                rstate = state; // still valid from before
                                let ss_point = self.skips[ss].point;
                                loop {
                                    burn!('reset);
                                    r = s;
                                    s = self.pos[s].next;
                                    sx = self.pos[s].lon;
                                    sy = self.pos[s].lat;
                                    if update_state(
                                        &mut rstate,
                                        self.skips[sr].quadrant,
                                        sx,
                                        sy,
                                        &bnd,
                                    ) {
                                        // `skipr:`
                                        if rstart != NONE {
                                            break;
                                        }
                                    } else {
                                        if rstart == NONE {
                                            rstart = r;
                                        }
                                        rend = s;
                                        rstate = compute_state(sx, sy, &bnd);
                                    }
                                    // `startingr:`
                                    if s == ss_point {
                                        break;
                                    }
                                }
                                if rstart == NONE {
                                    break 'done;
                                }
                            }

                            // `skip_bounds_compute:`
                            p = pstart;
                            loop {
                                burn!('reset);
                                q = self.pos[p].next;

                                match nr {
                                    1 => {
                                        s = q;
                                        if s == rend {
                                            break 'done;
                                        }
                                        s = self.pos[s].next;
                                    }
                                    2 => {
                                        s = rstart;
                                        if s == q {
                                            s = self.pos[s].next;
                                        }
                                    }
                                    3 => {
                                        s = rstart;
                                        if rend == p {
                                            rend = self.pos[rend].prev;
                                        }
                                    }
                                    _ => s = rstart,
                                }

                                if s == rend {
                                    break 'done;
                                }

                                px = self.pos[p].lon;
                                py = self.pos[p].lat;
                                qx = self.pos[q].lon;
                                qy = self.pos[q].lat;

                                let pq = compute_min_max(self.skips[sp].quadrant, px, py, qx, qy);

                                sx = self.pos[s].lon;
                                sy = self.pos[s].lat;
                                state = compute_state(sx, sy, &pq);
                                loop {
                                    burn!('reset);
                                    r = s;
                                    s = self.pos[r].next;

                                    sx = self.pos[s].lon;
                                    sy = self.pos[s].lat;
                                    // `skippr:` is the end of this block
                                    'skippr: {
                                        if update_state(
                                            &mut state,
                                            self.skips[sr].quadrant,
                                            sx,
                                            sy,
                                            &pq,
                                        ) {
                                            break 'skippr;
                                        }

                                        rx = self.pos[r].lon;
                                        ry = self.pos[r].lat;
                                        dir = test_intersection_xy(px, py, qx, qy, rx, ry, sx, sy);
                                        match dir {
                                            -2 => {
                                                self.routes[route1].skippoints = Some(spend);
                                                self.routes[route2].skippoints = Some(ssend);
                                                self.remove_position(route1, sp, p);
                                                continue 'reset;
                                            }
                                            -3 => {
                                                self.routes[route1].skippoints = Some(spend);
                                                self.routes[route2].skippoints = Some(ssend);
                                                self.remove_position(route1, sq, q);
                                                continue 'reset;
                                            }
                                            2 => {
                                                self.routes[route1].skippoints = Some(spend);
                                                self.routes[route2].skippoints = Some(ssend);
                                                self.remove_position(route2, sr, r);
                                                continue 'reset;
                                            }
                                            3 => {
                                                self.routes[route1].skippoints = Some(spend);
                                                self.routes[route2].skippoints = Some(ssend);
                                                self.remove_position(route2, ss, s);
                                                continue 'reset;
                                            }
                                            -1 | 1 => {
                                                // `skipmerge:` is the end of this block
                                                'skipmerge: {
                                                    if !normalizing {
                                                        // sanity check for merging
                                                        if dir == -1 {
                                                            if self.routes[route1].direction != 1
                                                                || self.routes[route2].direction
                                                                    != -1
                                                            {
                                                                // we crossed on the wrong side: a
                                                                // segment passing right through a
                                                                // region. Look for the crossing we want.
                                                                break 'skipmerge;
                                                            }
                                                        } else if self.routes[route1].direction == 1
                                                            && self.routes[route2].direction == -1
                                                        {
                                                            // inverted invalid test
                                                            break 'skipmerge;
                                                        }
                                                    } else if level == 0
                                                        && dir == -1
                                                        && self.routes[route1].direction == 1
                                                    {
                                                        break 'skipmerge;
                                                    }

                                                    self.swap_segments(p, q, r, s);
                                                    self.swap_skip_segments(sp, sq, sr, ss);

                                                    // now update the skip list properly
                                                    let orig_sppoint = self.skips[sp].point;
                                                    if self.skips[sp].quadrant
                                                        != self.skips[sr].quadrant
                                                    {
                                                        let rquadrant = self.skips[sr].quadrant;
                                                        let pquadrant = self.skips[sp].quadrant;
                                                        self.fix_skip_list(
                                                            sp, ss, p, s, rquadrant, &mut spend,
                                                            &mut ssend,
                                                        );
                                                        self.fix_skip_list(
                                                            sr, sq, r, q, pquadrant, &mut spend,
                                                            &mut ssend,
                                                        );
                                                    }

                                                    if normalizing {
                                                        // did the end end up in the subroute? move it back out
                                                        if self.update_end(spend, sr) {
                                                            spend = self.skips[sp].next;
                                                        }
                                                        if self.update_end(ssend, sr) {
                                                            ssend = self.skips[sp].next;
                                                        }

                                                        let srn = self.skips[sr].next;
                                                        let tiny = self.skips[srn].next == sr;
                                                        if level == 0 {
                                                            // slight numerical error, or outer inversion
                                                            if dir != self.routes[route1].direction
                                                                || tiny
                                                            {
                                                                self.delete_points(r);
                                                                self.delete_skip_points(sr);
                                                            } else {
                                                                let x = self.new_route(sr, dir);
                                                                let mut sub = RouteList::new();
                                                                self.normalize(
                                                                    &mut sub,
                                                                    x,
                                                                    x,
                                                                    level + 1,
                                                                    inverted_regions,
                                                                );
                                                                if inverted_regions {
                                                                    for it in sub {
                                                                        if !self.routes[it]
                                                                            .children
                                                                            .is_empty()
                                                                        {
                                                                            // grandchild detected
                                                                            self.free_route(it);
                                                                        } else if self.routes
                                                                            [route1]
                                                                            .direction
                                                                            == self.routes[it]
                                                                                .direction
                                                                        {
                                                                            rl.push_back(it); // sibling
                                                                        } else if self.count(it)
                                                                            < 24
                                                                        {
                                                                            // too small to be a useful child
                                                                            self.free_route(it);
                                                                        } else {
                                                                            self.routes[route1]
                                                                                .skippoints =
                                                                                Some(spend);
                                                                            if !self.completely_contained(route1, it) {
                                                                                // not correct to be a child
                                                                                self.free_route(it);
                                                                            } else {
                                                                                // different direction, contained: a child
                                                                                self.routes[it].parent = Some(route1);
                                                                                self.routes[route1].children.push_back(it);
                                                                            }
                                                                        }
                                                                    }
                                                                } else {
                                                                    // no inverted regions mode
                                                                    for it in sub {
                                                                        if self.routes[route1]
                                                                            .direction
                                                                            == self.routes[it]
                                                                                .direction
                                                                        {
                                                                            rl.push_back(it); // sibling
                                                                        } else {
                                                                            self.free_route(it); // inversion
                                                                        }
                                                                    }
                                                                }
                                                            }
                                                        } else if tiny {
                                                            // all subregions are siblings for inner levels;
                                                            // slight numerical error, or outer inversion
                                                            self.delete_points(r);
                                                            self.delete_skip_points(sr);
                                                        } else {
                                                            let x = self.new_route(sr, dir);
                                                            let mut sub = RouteList::new();
                                                            self.normalize(
                                                                &mut sub,
                                                                x,
                                                                x,
                                                                level + 1,
                                                                inverted_regions,
                                                            );
                                                            rl.append(&mut sub);
                                                        }
                                                    } else {
                                                        // merging
                                                        let kids: Vec<RouteId> = self.routes
                                                            [route2]
                                                            .children
                                                            .iter()
                                                            .copied()
                                                            .collect();
                                                        for k in kids {
                                                            self.routes[k].parent = Some(route1);
                                                        }
                                                        // (the classic code prints "both have
                                                        // children" here; children are appended)
                                                        let mut moved = core::mem::take(
                                                            &mut self.routes[route2].children,
                                                        );
                                                        self.routes[route1]
                                                            .children
                                                            .append(&mut moved);
                                                        self.routes[route2].skippoints = None; // all points are now in route1
                                                        self.free_route(route2);
                                                        route2 = route1;
                                                        ssend = spend;
                                                        spend = self.skips[sr].next; // after old sq we are done
                                                        // continue from here and begin to normalize
                                                        normalizing = true;
                                                    }

                                                    if self.skips[sp].point != orig_sppoint {
                                                        // we may no longer be on the outside because the
                                                        // skip list got contracted: minimise latitude again
                                                        self.routes[route1].skippoints = Some(sp);
                                                        self.minimize_lat(route1);
                                                        continue 'reset;
                                                    }

                                                    continue 'sp_loop; // goto startnormalizing
                                                }
                                            }
                                            _ => {}
                                        }
                                        // `skipmerge:`
                                        state = compute_state(sx, sy, &pq);
                                    }
                                    // `skippr:`
                                    if s == rend {
                                        break;
                                    }
                                }
                                p = q;
                                if p == pend {
                                    break;
                                }
                            }
                        }
                        // `done:`
                        state = compute_state(sx, sy, &bnd);
                    }
                    // `skip:`
                    if ss == ssend {
                        break;
                    }
                }
                sp = sq;
                if sp == spend {
                    break;
                }
            }

            if normalizing {
                self.routes[route1].skippoints = Some(spend);

                // make sure the skip points start at the minimum latitude
                // so we know we are on the outside
                self.minimize_lat(route1);
                rl.push_back(route1);
                return true;
            }
            return false;
        }

        // Only a break out of 'reset gets here: the budget ran out. Leave the rings as they are: one ring that
        // was being normalised goes on as it stands; two that were not
        // yet joined are not.
        self.last_truncated = true;
        if route1 == route2 {
            // A cut-off ring must never vanish: the caller of a nested
            // call has nothing else to free it. If we had not yet picked
            // a start (the budget was gone on entry), it keeps its own.
            if spend != NONE && self.skips[spend].live {
                self.routes[route1].skippoints = Some(spend);
            }
            if self.routes[route1].skippoints.is_some() {
                rl.push_back(route1);
                return true;
            }
        }
        false
    }

    /// `Merge` (`level` 0 at the top; the hole-masking pass uses 1): join
    /// two rings if they overlap. The result rings go to the end of `rl`.
    /// Returns `false` if nothing was merged (see [`MergeResult::Unmerged`]).
    pub(crate) fn merge_into(
        &mut self,
        rl: &mut RouteList,
        mut route1: RouteId,
        mut route2: RouteId,
        level: i32,
        inverted_regions: bool,
    ) -> bool {
        if self.routes[route1].direction == -1 && self.routes[route2].direction == -1 {
            // the classic code prints "cannot merge two inverted routes"
            // and exits; we refuse
            return false;
        }

        // quick test to make sure we could possibly intersect with bounds
        let (Some(bounds1), Some(bounds2)) = (self.find_bounds(route1), self.find_bounds(route2))
        else {
            return false;
        };
        // [min_lon, max_lon, min_lat, max_lat]
        if bounds1[2] > bounds2[3]
            || bounds1[3] < bounds2[2]
            || bounds1[0] > bounds2[1]
            || bounds1[1] < bounds2[0]
        {
            return false;
        }

        // make sure route1 is on the outside
        let (Some(h1), Some(h2)) = (
            self.routes[route1].skippoints,
            self.routes[route2].skippoints,
        ) else {
            return false;
        };
        if self.pos[self.skips[h2].point].lat > self.pos[self.skips[h1].point].lat {
            core::mem::swap(&mut route1, &mut route2);
        }

        if self.normalize(rl, route1, route2, level, inverted_regions) {
            return true;
        }

        // no intersection found: is the second route completely inside the first?
        if self.routes[route1].skippoints.is_some()
            && self.routes[route2].skippoints.is_some()
            && self.contains_route(route1, route2)
        {
            if inverted_regions {
                let (d1, d2) = (self.routes[route1].direction, self.routes[route2].direction);
                if d1 == 1 && d2 == 1 {
                    // remove all of route2's children; route1 clears them
                    // (unless they intersected with route1's children,
                    // which is not handled yet)
                    let kids = core::mem::take(&mut self.routes[route2].children);
                    for k in kids {
                        self.free_route(k);
                    }

                    // now see if route2 affects any of route1's children:
                    // if there are intersections it masks away that area.
                    let mut childrenmask = RouteList::new(); // non-inverted
                    let mut mergedchildren = RouteList::new(); // inverted
                    childrenmask.push_back(route2);
                    let mut rounds = 0usize;
                    while let Some(r1) = childrenmask.pop_front() {
                        rounds += 1;
                        if rounds > 100_000 {
                            self.free_route(r1);
                            break;
                        }
                        let mut merged_one = false;
                        while let Some(r2) = self.routes[route1].children.pop_front() {
                            let mut childrl = RouteList::new(); // see if there is a merge
                            if self.merge_into(&mut childrl, r1, r2, 1, true) {
                                for cit in childrl {
                                    if self.routes[cit].direction == self.routes[route1].direction {
                                        childrenmask.push_back(cit);
                                    } else {
                                        self.routes[cit].parent = Some(route1);
                                        self.routes[route1].children.push_back(cit);
                                    }
                                }
                                merged_one = true;
                                break; // goto remerge_children
                            } else {
                                mergedchildren.push_back(r2);
                            }
                        }
                        if !merged_one {
                            self.free_route(r1); // all children tried: done with this mask
                        }
                        // remerge_children:
                        self.routes[route1].children.append(&mut mergedchildren);
                    }
                } else if d1 == -1 && d2 == -1 {
                    self.free_route(route1); // keep smaller region if both inverted
                    route1 = route2;
                } else {
                    // route1 normal and route2 inverted, or the contrived
                    // case of a normal route inside a child route
                    self.free_route(route2);
                }
            } else {
                // no inverted regions mode: it covers a sub area, delete it
                self.free_route(route2);
            }

            rl.push_back(route1); // no need to normalize
            return true;
        }

        // routes close enough to pass the initial rectangle test but no
        // actual intersection or overlap occurs, so no merge takes place
        false
    }

    /// Join two rings if they overlap (the classic `Merge`, level 0).
    ///
    /// On `Merged` both inputs are consumed and the ids must not be used
    /// again. On `Unmerged` both are still there, to try against others.
    /// Two inverted rings are never merged.
    pub fn merge(&mut self, a: RouteId, b: RouteId, inverted_regions: bool) -> MergeResult {
        self.merge_level(a, b, 0, inverted_regions)
    }

    /// As [`Pool::merge`], at a given level (1 is what the classic code
    /// uses when it masks holes).
    pub fn merge_level(
        &mut self,
        a: RouteId,
        b: RouteId,
        level: i32,
        inverted_regions: bool,
    ) -> MergeResult {
        let start = fuel_for(self.tree_points(a) + self.tree_points(b));
        self.fuel = start;
        #[cfg(test)]
        if let Some(cap) = self.fuel_cap {
            self.fuel = self.fuel.min(cap);
        }
        self.last_truncated = false;
        let mut rl = RouteList::new();
        let merged = self.merge_into(&mut rl, a, b, level, inverted_regions);
        self.last_work = start - self.fuel.min(start);
        if merged {
            MergeResult::Merged(rl)
        } else {
            MergeResult::Unmerged
        }
    }

    /// The classic `Normalize` of one ring against itself (the upstream
    /// tests call it so): take a ring that may cross itself and return rings
    /// that do not. The input is consumed.
    pub fn normalize_ring(
        &mut self,
        route: RouteId,
        level: i32,
        inverted_regions: bool,
    ) -> RouteList {
        self.fuel = fuel_for(self.tree_points(route));
        self.last_truncated = false;
        let mut rl = RouteList::new();
        self.normalize(&mut rl, route, route, level, inverted_regions);
        rl
    }

    /// The classic `Normalize` of two rings (not through `Merge`, so no
    /// bounds test and no swap of the outer ring). `None` if they do not
    /// cross.
    pub fn normalize_pair(
        &mut self,
        a: RouteId,
        b: RouteId,
        level: i32,
        inverted_regions: bool,
    ) -> Option<RouteList> {
        self.fuel = fuel_for(self.tree_points(a) + self.tree_points(b));
        self.last_truncated = false;
        let mut rl = RouteList::new();
        if self.normalize(&mut rl, a, b, level, inverted_regions) {
            Some(rl)
        } else {
            None
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::geo::LatLon;

    fn ring(pool: &mut Pool<LatLon>, pts: &[(f64, f64)], dir: i32) -> RouteId {
        let v: Vec<LatLon> = pts
            .iter()
            .map(|&(x, y)| LatLon {
                lat_deg: y,
                lon_deg: x,
            })
            .collect();
        pool.add_ring(v, dir).unwrap()
    }

    /// Every point still alive is in a ring of `rl` (or a hole of one).
    fn assert_nothing_lost(pool: &Pool<LatLon>, rl: &RouteList, ctx: &str) {
        let held: usize = rl.iter().map(|&r| pool.tree_points(r)).sum();
        assert_eq!(pool.live_points(), held, "{ctx}: a ring was lost");
    }

    #[test]
    fn a_nested_loop_cut_off_by_the_work_limit_is_kept_and_flagged() {
        // a square whose top edge twists into a loop: level 0 finds the loop
        // and normalizes it at level 1, which may find the budget gone
        let pig = [
            (0.0, 0.0),
            (0.0, 4.0),
            (1.5, 4.0),
            (2.5, 5.0),
            (2.5, 3.5),
            (1.8, 4.8),
            (4.0, 4.0),
            (4.0, 0.0),
        ];
        let mut saw_flag = false;
        let mut saw_clean = false;
        for rev in [false, true] {
            let mut pts = pig.to_vec();
            if rev {
                pts.reverse();
            }
            for fuel in 0..400u64 {
                let mut pool: Pool<LatLon> = Pool::new();
                let r = ring(&mut pool, &pts, 1);
                pool.fuel = fuel;
                pool.last_truncated = false;
                let mut rl = RouteList::new();
                let did = pool.normalize(&mut rl, r, r, 0, false);
                let ctx = format!("rev={rev} fuel={fuel}");
                if did {
                    assert_nothing_lost(&pool, &rl, &ctx);
                }
                if pool.last_truncated {
                    saw_flag = true;
                } else if did {
                    saw_clean = true;
                }
            }
        }
        assert!(saw_flag && saw_clean);
    }

    #[test]
    fn reduce_list_reports_a_cut_off_nested_loop() {
        let pig = [
            (0.0, 0.0),
            (0.0, 4.0),
            (1.5, 4.0),
            (2.5, 5.0),
            (2.5, 3.5),
            (1.8, 4.8),
            (4.0, 4.0),
            (4.0, 0.0),
        ];
        let sq = [(1.0, 1.0), (1.0, 3.0), (5.0, 3.0), (5.0, 1.0)];
        let (mut flagged, mut clean) = (false, false);
        for cap in 0..400u64 {
            let mut pool: Pool<LatLon> = Pool::new();
            let a = ring(&mut pool, &pig, 1);
            let b = ring(&mut pool, &sq, 1);
            pool.fuel_cap = Some(cap);
            let red = pool
                .reduce_list([a, b].into_iter().collect(), false, &mut || false)
                .unwrap();
            assert_nothing_lost(&pool, &red.routes, &format!("cap={cap}"));
            if red.truncated {
                flagged = true;
            } else {
                clean = true;
            }
        }
        assert!(flagged && clean);
    }

    #[test]
    fn a_normalize_that_runs_out_of_work_stops_with_the_ring_intact() {
        for fuel in 0..40u64 {
            let mut pool: Pool<LatLon> = Pool::new();
            let r = ring(
                &mut pool,
                &[(0.0, 0.0), (2.0, 2.0), (2.0, 0.0), (0.0, 2.0)],
                1,
            );
            pool.fuel = fuel;
            let mut rl = RouteList::new();
            let did = pool.normalize(&mut rl, r, r, 0, false);
            // never a panic: either the ring (or its parts) is in the
            // list, or nothing was done and the ring is still ours
            if did {
                assert!(!rl.is_empty());
                for &x in &rl {
                    assert!(pool.count(x) >= 1);
                }
            } else {
                assert!(rl.is_empty());
                assert_eq!(pool.count(r), 4);
            }
        }
    }

    #[test]
    fn a_merge_that_runs_out_of_work_leaves_both_rings() {
        for fuel in 0..40u64 {
            let mut pool: Pool<LatLon> = Pool::new();
            let a = ring(
                &mut pool,
                &[(0.0, 0.0), (0.0, 2.0), (2.0, 2.0), (2.0, 0.0)],
                1,
            );
            let b = ring(
                &mut pool,
                &[(1.0, 1.0), (1.0, 3.0), (3.0, 3.0), (3.0, 1.0)],
                1,
            );
            pool.fuel = fuel;
            let mut rl = RouteList::new();
            let did = pool.normalize(&mut rl, a, b, 0, false);
            if !did {
                assert!(pool.count(a) >= 3 && pool.count(b) >= 3);
            } else {
                assert!(!rl.is_empty());
            }
        }
    }
}
