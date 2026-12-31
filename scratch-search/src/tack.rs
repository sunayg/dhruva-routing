// SPDX-License-Identifier: GPL-3.0-or-later
//! After polish: where the wind does not let the boat hold a drawn leg, draw
//! the tacks (upwind) or gybes (downwind) as legs of their own.
use crate::chartmap::{ChartMap, Leg, arc};
use crate::host::Host;
use crate::new::Trust;
use crate::sail::{Env, LegOut, angle, speed};
use dhruva_plugin_protocol as p;
use isochrone::geo::{LatLon, gc_destination, gc_distance_nm, gc_inverse};

/// Shortest board where the chart ends them, and how far short of closed.
const MIN_NM: f64 = 0.05;
const MARGIN_NM: f64 = 0.02;
const SLICE: f64 = 1.0 / 12.0;

pub struct Tacked { pub route: Vec<LatLon>, pub waits: Vec<f64>, pub tacks: u32, pub cut: u32, pub untacked: u32 }

struct Boards { pts: Vec<LatLon>, t: f64, side: i8, cut: u32 }

struct T<'a> { env: &'a Env<'a>, chart: &'a mut ChartMap, host: &'a Host, trust: &'a Trust }

impl T<'_> {
    /// Exactly as the referee sails it.
    fn walk(&self, a: LatLon, b: LatLon, t: f64, side: i8) -> LegOut {
        self.env.leg(a, b, t, SLICE, false, false, false, f64::INFINITY, side).expect("a lax leg")
    }
    fn open(&mut self, a: LatLon, b: LatLon) -> bool {
        matches!(self.chart.leg(&arc(a, b), Some(self.host), &|lat, lon| self.trust.at(lat, lon)), Leg::Open)
    }
    fn exact(&self, a: LatLon, pts: &[LatLon]) -> bool {
        let mut from = a;
        let segs: Vec<p::ChartSegment> = pts.iter().map(|&to| {
            let s = p::ChartSegment { from: ll(from), to: ll(to) };
            from = to;
            s
        }).collect();
        self.host.check(&segs).is_some_and(|r| r.iter().all(|r| !matches!(r.class, p::SegmentClass::Land | p::SegmentClass::Shallow)))
    }
    /// The angle to the wind with the best speed made good.
    fn best(&self, up: bool, tws: f64) -> f64 {
        let (lo, hi) = if up { (40, 90) } else { (90, 160) };
        let vmg = |a: i32| speed(self.env.polar, f64::from(a), tws) * f64::from(a).to_radians().cos().abs();
        f64::from((lo..=hi).max_by(|&a, &b| vmg(a).total_cmp(&vmg(b))).unwrap_or(lo))
    }
    /// The longest open way from `a` on `course`, up to `len`, less a margin.
    fn reach(&mut self, a: LatLon, course: f64, len: f64) -> (f64, bool) {
        if self.open(a, gc_destination(a, course, len)) { return (len, false); }
        let (mut lo, mut hi) = (0.0, len);
        while hi - lo > 0.01 {
            let m = (lo + hi) / 2.0;
            if self.open(a, gc_destination(a, course, m)) { lo = m } else { hi = m }
        }
        (lo - MARGIN_NM, true)
    }
    /// From a to b in boards, the first on side `first` (+1: the wind angle
    /// counted clockwise from where it blows). `n`: about that many equal
    /// ones; none: each goes on until the chart or the layline ends it.
    fn boards(&mut self, a: LatLon, b: LatLon, t0: f64, entry: i8, n: Option<u32>, first: f64) -> Option<Boards> {
        let (mut pos, mut t, mut side, mut left) = (a, t0, first, n.unwrap_or(1));
        let mut out = Boards { pts: vec![], t: t0, side: entry, cut: 0 };
        let mut flips = 0;
        for _ in 0..n.map_or(150, |n| 2 * n + 6) {
            let (brg, d) = gc_inverse(pos, b);
            let direct = self.walk(pos, b, t, out.side);
            let c = self.env.cond(pos, t.min(self.env.wind.horizon_h()))?;
            let mut cut = false;
            let (end, o) = if direct.stuck.is_none() && (n.is_some() || self.open(pos, b)) {
                (b, direct)
            } else {
                let up = angle(brg, c.from) < 90.0;
                let twa = self.best(up, c.tws);
                // ground courses of the two boards
                let cog = |s: f64| self.env.head(&c, (c.from + s * twa).rem_euclid(360.0), false).map(|x| x.0);
                let (u, v) = (cog(side)?.to_radians(), cog(-side)?.to_radians());
                // the way left = x along this board + y along the other
                let (rx, ry) = (d * brg.to_radians().sin(), d * brg.to_radians().cos());
                let det = u.sin() * v.cos() - v.sin() * u.cos();
                if det.abs() < 1e-3 { return None; }
                let x = (rx * v.cos() - v.sin() * ry) / det;
                let course = u.to_degrees().rem_euclid(360.0);
                let (len, least) = match n {
                    Some(_) => (x / f64::from(left.div_ceil(2).max(1)), 0.005),
                    None if x >= MIN_NM => { let r = self.reach(pos, course, x); cut = r.1; (r.0, MIN_NM) }
                    None => (x, MIN_NM),
                };
                // nothing to gain on this side: take the other
                if len < least {
                    flips += 1;
                    if flips > 1 { return None; }
                    side = -side;
                    left = left.saturating_sub(1).max(1);
                    continue;
                }
                let mut q = gc_destination(pos, course, len);
                let mut o = self.walk(pos, q, t, out.side);
                if let Some((done, _)) = o.stuck {
                    // the wind moved: the board ends where it can no longer be held
                    if done < 0.005 { return None; }
                    cut = false;
                    q = gc_destination(pos, course, done);
                    o = self.walk(pos, q, t, out.side);
                    if o.stuck.is_some() { return None; }
                }
                (q, o)
            };
            flips = 0;
            // close enough: end on the point itself, if that can be held too
            let (end, o) = match (end != b && gc_distance_nm(end, b) < 0.02).then(|| self.walk(pos, b, t, out.side)) {
                Some(x) if x.stuck.is_none() => (b, x),
                _ => (end, o),
            };
            if !self.open(pos, end) { return None; }
            out.cut += u32::from(cut);
            out.pts.push(end);
            out.side = o.side;
            t = o.t1;
            if end == b { out.t = t; return Some(out); }
            pos = end;
            side = -side;
            left = left.saturating_sub(1).max(1);
        }
        None
    }
    /// The soonest set of boards that is open all the way.
    fn tack(&mut self, a: LatLon, b: LatLon, t: f64, entry: i8) -> Option<Boards> {
        let mut found = Vec::new();
        for n in [Some(2), Some(4), Some(8), Some(16), None] {
            for first in [1.0, -1.0] {
                if let Some(x) = self.boards(a, b, t, entry, n, first) { found.push(x); }
            }
        }
        found.sort_by(|x, y| x.t.total_cmp(&y.t));
        found.into_iter().find(|x| self.exact(a, &x.pts))
    }
}

fn ll(a: LatLon) -> p::LatLon { p::LatLon { lat_deg: a.lat_deg, lon_deg: a.lon_deg } }

/// The pass moves the times a little, which can leave a slice over the line:
/// go over the result again, three times at most.
#[allow(clippy::too_many_arguments)]
pub fn pass(env: &Env, host: &Host, chart: &mut ChartMap, trust: &Trust, route: &[LatLon], waits: &[f64], dep: f64) -> Tacked {
    let mut out = once(env, host, chart, trust, route, waits, dep);
    for _ in 0..2 {
        if crate::sail::referee(&out.route, &out.waits, dep, env).clamped == 0 { break; }
        let next = once(env, host, chart, trust, &out.route, &out.waits, dep);
        out = Tacked { tacks: out.tacks + next.tacks, cut: out.cut + next.cut, ..next };
    }
    out
}

#[allow(clippy::too_many_arguments)]
fn once(env: &Env, host: &Host, chart: &mut ChartMap, trust: &Trust, route: &[LatLon], waits: &[f64], dep: f64) -> Tacked {
    let mut w = T { env, chart, host, trust };
    let mut out = Tacked { route: vec![route[0]], waits: vec![], tacks: 0, cut: 0, untacked: 0 };
    let mut t = dep;
    let mut side = 0;
    let wait_at = |i: usize| waits.get(i).copied().unwrap_or(0.0);
    let mut i = 0;
    while i + 1 < route.len() {
        let (a, mut b) = (route[i], route[i + 1]);
        out.waits.push(wait_at(i));
        t += wait_at(i);
        let o = w.walk(a, b, t, side);
        let mut fixed = None;
        let mut next = i + 1;
        if let Some((done, at_t)) = o.stuck {
            // the part before the wind turned stays as drawn
            // (a sliver at either end is no stretch to tack in)
            let (from, from_t) = if done < 0.05 || gc_distance_nm(a, b) - done < 0.05 { (a, t) } else { (gc_destination(a, gc_inverse(a, b).0, done), at_t) };
            let entry = if from == a { side } else { w.walk(a, from, t, side).side };
            // the legs after it that cannot be held either are one stretch
            let (mut last, mut tt, mut ss) = (i + 1, o.t1, o.side);
            while last + 1 < route.len() && wait_at(last) == 0.0 {
                let n = w.walk(route[last], route[last + 1], tt, ss);
                if n.stuck.is_none() { break; }
                (last, tt, ss) = (last + 1, n.t1, n.side);
            }
            // tack to its far end, else to half way, and so on
            loop {
                if let Some(x) = w.tack(from, route[last], from_t, entry) {
                    next = last;
                    b = route[last];
                    fixed = Some((from, x));
                    break;
                }
                if last == i + 1 { break; }
                last = i + (last - i) / 2;
            }
            if fixed.is_none() { out.untacked += 1; }
        }
        match fixed {
            Some((from, x)) => {
                if from != a { out.route.push(from); out.waits.push(0.0); }
                out.tacks += x.pts.len() as u32;
                out.cut += x.cut;
                side = x.side;
                out.waits.extend(std::iter::repeat_n(0.0, x.pts.len() - 1));
                out.route.extend(x.pts);
                t = x.t;
            }
            None => { out.route.push(b); t = o.t1; side = o.side; }
        }
        i = next;
    }
    out.waits.push(0.0);
    out
}
