// SPDX-License-Identifier: GPL-3.0-or-later
//! Last pass over a found route: cut corners by dynamic programming over its
//! own points, then nudge points sideways, then cut again.
use crate::chartmap::{ChartMap, Leg, arc};
use crate::host::Host;
use crate::new::Trust;
use crate::sail::Env;
use isochrone::geo::{LatLon, gc_destination, gc_distance_nm, gc_inverse};
use std::collections::HashSet;

const SLICE: f64 = 1.0 / 6.0;

pub fn leg_key(a: LatLon, b: LatLon) -> [u64; 4] { [a.lat_deg.to_bits(), a.lon_deg.to_bits(), b.lat_deg.to_bits(), b.lon_deg.to_bits()] }

#[derive(Clone, Copy)]
struct At { t: f64, cost: f64, side: i8 }

struct P<'a> {
    env: &'a Env<'a>,
    hard: bool,
    vmax: f64,
    host: &'a Host,
    chart: &'a mut ChartMap,
    banned: &'a HashSet<[u64; 4]>,
    trust: &'a Trust,
}

impl P<'_> {
    fn open(&mut self, a: LatLon, b: LatLon) -> bool {
        !self.banned.contains(&leg_key(a, b)) && matches!(self.chart.leg(&arc(a, b), Some(self.host), &|lat, lon| self.trust.at(lat, lon)), Leg::Open)
    }
    /// Arrive at b leaving a at `from`, if that beats `best`. `own` is a leg
    /// the route already has: taken as proved, sailed as the referee does.
    fn go(&mut self, a: LatLon, b: LatLon, from: At, wait: f64, own: bool, best: f64) -> Option<At> {
        let t0 = from.t + wait;
        let lower = from.cost + wait + gc_distance_nm(a, b) / self.vmax;
        if lower >= best { return None; }
        let stop = t0 + (best - from.cost - wait);
        let o = self.env.leg(a, b, t0, SLICE, !own, self.hard && !own, false, stop, from.side)?;
        if !own && o.t1 > self.env.wind.horizon_h() { return None; }
        let pen = if self.hard { 0.0 } else { 5.0 * o.over_h };
        let cost = from.cost + wait + (o.t1 - t0) + pen;
        if cost >= best { return None; }
        if !own && !self.open(a, b) { return None; }
        Some(At { t: o.t1, cost, side: o.side })
    }

    fn shortcut(&mut self, pts: &mut Vec<LatLon>, waits: &mut Vec<f64>, dep: f64) {
        let n = pts.len();
        let passage = gc_distance_nm(pts[0], pts[n - 1]);
        let longest = passage / 3.0;
        // at most ~200 points to jump from
        let every = n.div_ceil(200);
        let from: Vec<bool> = (0..n).map(|i| i % every == 0 || waits[i] > 0.0).collect();
        let mut at = vec![At { t: dep, cost: 0.0, side: 0 }; n];
        let mut par = vec![0usize; n];
        for j in 1..n {
            let mut best = At { t: f64::INFINITY, cost: f64::INFINITY, side: 0 };
            let mut bi = j - 1;
            if let Some(a) = self.go(pts[j - 1], pts[j], at[j - 1], waits[j - 1], true, f64::INFINITY) { best = a; }
            let mut tried = 0;
            for i in (0..j.saturating_sub(1)).rev() {
                if !from[i] { continue; }
                tried += 1;
                if tried > 80 || gc_distance_nm(pts[i], pts[j]) > longest { break; }
                // a jump that leaves a place where we waited keeps the wait
                if let Some(a) = self.go(pts[i], pts[j], at[i], waits[i], false, best.cost) { best = a; bi = i; }
            }
            at[j] = best;
            par[j] = bi;
        }
        let mut keep = vec![n - 1];
        while *keep.last().unwrap() != 0 { let k = *keep.last().unwrap(); keep.push(par[k]); }
        keep.reverse();
        *pts = keep.iter().map(|&i| pts[i]).collect();
        *waits = keep.iter().map(|&i| waits[i]).collect();
    }

    fn nudge(&mut self, pts: &mut [LatLon], waits: &[f64], dep: f64) {
        for _sweep in 0..3 {
            let mut moved = 0;
            let mut here = At { t: dep, cost: 0.0, side: 0 };
            // whether the leg into the current point is one the route came with
            let mut own_in = true;
            for k in 1..pts.len().saturating_sub(1) {
                let (a, b) = (pts[k - 1], pts[k + 1]);
                let (mut mid, mut next) = match self.go(a, pts[k], here, waits[k - 1], own_in, f64::INFINITY) {
                    Some(m) => match self.go(pts[k], b, m, waits[k], true, f64::INFINITY) { Some(n) => (m, n), None => return },
                    None => return,
                };
                let mut d = gc_distance_nm(a, pts[k]).min(gc_distance_nm(pts[k], b)) / 4.0;
                let across = gc_inverse(a, b).0 + 90.0;
                let mut changed = false;
                while d >= 0.05 {
                    for side in [1.0, -1.0] {
                        let q = gc_destination(pts[k], (across + if side < 0.0 { 180.0 } else { 0.0 }) % 360.0, d);
                        let Some(m) = self.go(a, q, here, waits[k - 1], false, next.cost) else { continue };
                        let Some(n) = self.go(q, b, m, waits[k], false, next.cost - 1e-4) else { continue };
                        pts[k] = q;
                        mid = m;
                        next = n;
                        moved += 1;
                        changed = true;
                        break;
                    }
                    d /= 2.0;
                }
                here = mid;
                own_in = !changed;
            }
            if moved == 0 { break; }
        }
    }
}

#[allow(clippy::too_many_arguments)]
pub fn polish(env: &Env, hard: bool, vmax: f64, host: &Host, chart: &mut ChartMap, trust: &Trust, route: &[LatLon], waits: &[f64], dep: f64, banned: &HashSet<[u64; 4]>) -> Option<(Vec<LatLon>, Vec<f64>)> {
    if route.len() < 3 { return None; }
    let mut pts = route.to_vec();
    let mut waits = waits.to_vec();
    let mut p = P { env, hard, vmax, host, chart, banned, trust };
    p.shortcut(&mut pts, &mut waits, dep);
    p.nudge(&mut pts, &waits, dep);
    p.shortcut(&mut pts, &mut waits, dep);
    Some((pts, waits))
}
