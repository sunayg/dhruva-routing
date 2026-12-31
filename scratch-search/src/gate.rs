// SPDX-License-Identifier: GPL-3.0-or-later
//! Water only, no wind: can the sketch be followed by water? Where it cannot,
//! say which hint cells to shut.
use crate::chartmap::{CHECK, ChartMap, OPEN, UNCH};
use crate::host::Host;
use crate::new::Grid;
use isochrone::geo::{LatLon, gc_destination, gc_distance_nm, gc_inverse};
use std::cmp::Reverse;
use std::collections::{BinaryHeap, HashSet};

const MAX_NODES: usize = 1_500_000;

/// (fine?, x, y): a 0.01 degree cell, or a 0.001 one inside a cell to check.
type Node = (bool, i32, i32);

pub fn samples(route: &[LatLon], step_nm: f64) -> Vec<LatLon> {
    let mut v = vec![route[0]];
    for l in route.windows(2) {
        let (brg, d) = gc_inverse(l[0], l[1]);
        let n = (d / step_nm).ceil().max(1.0) as usize;
        for k in 1..=n { v.push(if k == n { l[1] } else { gc_destination(l[0], brg, d * k as f64 / n as f64) }); }
    }
    v
}

struct W<'a> { chart: &'a mut ChartMap, host: &'a Host, x: (i32, i32), y: (i32, i32) }

fn open(v: u8) -> bool { v == OPEN || v == UNCH }

impl W<'_> {
    fn inside(&self, ix: i32, iy: i32) -> bool { ix >= self.x.0 && ix <= self.x.1 && iy >= self.y.0 && iy <= self.y.1 }
    fn coarse(&mut self, ix: i32, iy: i32) -> u8 {
        // the gate takes nothing on trust: a made-up open cell at the end of a
        // stretch would shut good water
        self.chart.ask_if_unasked(self.host, (ix.div_euclid(25), iy.div_euclid(25)));
        self.chart.coarse_at(self.host, &|_, _| false, ix, iy).unwrap_or(OPEN)
    }
    fn fine(&mut self, x: i32, y: i32) -> bool { open(self.chart.fine_at(self.host, x, y).unwrap_or(OPEN)) }
    fn node(&mut self, p: LatLon) -> Node {
        let (ix, iy) = ((p.lon_deg * 100.0).floor() as i32, (p.lat_deg * 100.0).floor() as i32);
        if self.coarse(ix, iy) == CHECK { (true, (p.lon_deg * 1000.0).floor() as i32, (p.lat_deg * 1000.0).floor() as i32) } else { (false, ix, iy) }
    }
    fn neighbours(&mut self, n: Node, out: &mut Vec<Node>) {
        out.clear();
        for dx in -1..=1 {
            for dy in -1..=1 {
                if dx == 0 && dy == 0 { continue; }
                if n.0 {
                    let (x, y) = (n.1 + dx, n.2 + dy);
                    let (px, py) = (x.div_euclid(10), y.div_euclid(10));
                    if !self.inside(px, py) { continue; }
                    let v = self.coarse(px, py);
                    if open(v) { out.push((false, px, py)); } else if v == CHECK && self.fine(x, y) { out.push((true, x, y)); }
                } else {
                    let (x, y) = (n.1 + dx, n.2 + dy);
                    if !self.inside(x, y) { continue; }
                    let v = self.coarse(x, y);
                    if open(v) { out.push((false, x, y)); continue; }
                    if v != CHECK { continue; }
                    // its fine cells along the shared side or corner
                    let span = |d: i32, o: i32| match d { -1 => (o * 10 + 9)..=(o * 10 + 9), 1 => (o * 10)..=(o * 10), _ => (o * 10)..=(o * 10 + 9) };
                    for fx in span(dx, x) { for fy in span(dy, y) { if self.fine(fx, fy) { out.push((true, fx, fy)); } } }
                }
            }
        }
    }
    /// Everything reachable from the seeds; stops early on reaching `goal`.
    fn flood(&mut self, seeds: &[Node], goal: Option<Node>) -> (HashSet<Node>, bool) {
        let dist = |n: Node| goal.map_or(0u64, |g| {
            let at = |n: Node| if n.0 { (i64::from(n.1), i64::from(n.2)) } else { (i64::from(n.1) * 10 + 5, i64::from(n.2) * 10 + 5) };
            let (a, b) = (at(n), at(g));
            (a.0 - b.0).abs().max((a.1 - b.1).abs()) as u64
        });
        let mut seen: HashSet<Node> = seeds.iter().copied().collect();
        let mut q: BinaryHeap<Reverse<(u64, Node)>> = seeds.iter().map(|&s| Reverse((dist(s), s))).collect();
        let mut nb = Vec::new();
        while let Some(Reverse((_, n))) = q.pop() {
            if Some(n) == goal { return (seen, true); }
            if seen.len() > MAX_NODES { return (seen, true); }
            self.neighbours(n, &mut nb);
            for &m in &nb { if seen.insert(m) { q.push(Reverse((dist(m), m))); } }
        }
        (seen, false)
    }
}

/// Walk `route`; for every stretch over cells that are not open, look for a way
/// by water round it. Returns the hint cells to shut.
#[allow(clippy::too_many_arguments)]
/// `from`: stretches ending before this sample (at 0.2 nm) are left alone.
pub fn gate(grid: &Grid, chart: &mut ChartMap, host: &Host, route: &[LatLon], from: usize, start: LatLon, end: LatLon, log: &mut Vec<String>) -> Vec<usize> {
    let pts = samples(route, 0.2);
    let mut w = W { chart, host, x: (0, 0), y: (0, 0) };
    let is_open: Vec<bool> = pts.iter().map(|p| { let v = w.coarse((p.lon_deg * 100.0).floor() as i32, (p.lat_deg * 100.0).floor() as i32); open(v) }).collect();
    let mut shut: HashSet<usize> = HashSet::new();
    let mut i = 0;
    while i < pts.len() {
        if is_open[i] { i += 1; continue; }
        let mut j = i;
        while j < pts.len() && !is_open[j] { j += 1; }
        let (a, b) = (i.saturating_sub(1), j.min(pts.len() - 1));
        i = j;
        if j <= from { continue; }
        let mut bb = [f64::MAX, f64::MAX, f64::MIN, f64::MIN];
        for p in &pts[a..=b] { bb = [bb[0].min(p.lon_deg), bb[1].min(p.lat_deg), bb[2].max(p.lon_deg), bb[3].max(p.lat_deg)]; }
        let half = (1.5 * (bb[2] - bb[0]).max(bb[3] - bb[1])).max(0.15);
        let (cx, cy) = ((bb[0] + bb[2]) / 2.0, (bb[1] + bb[3]) / 2.0);
        let cell = |v: f64| (v * 100.0).floor() as i32;
        w.x = (cell(cx - half), cell(cx + half));
        w.y = (cell(cy - half), cell(cy + half));
        let (na, nb) = (w.node(pts[a]), w.node(pts[b]));
        let (from_a, found) = w.flood(&[na], Some(nb));
        if found { continue; }
        let (from_b, _) = w.flood(&[nb], None);
        let mut edge = Vec::new();
        for ix in w.x.0..=w.x.1 {
            for iy in w.y.0..=w.y.1 {
                if ix != w.x.0 && ix != w.x.1 && iy != w.y.0 && iy != w.y.1 { continue; }
                let v = w.coarse(ix, iy);
                if open(v) { edge.push((false, ix, iy)); } else if v == CHECK {
                    for k in 0..100 { let (x, y) = (ix * 10 + k % 10, iy * 10 + k / 10); if w.fine(x, y) { edge.push((true, x, y)); } }
                }
            }
        }
        let (from_edge, _) = w.flood(&edge, None);
        // which hint cells each flood touched
        let mut flags: std::collections::HashMap<usize, u8> = std::collections::HashMap::new();
        for (set, bit) in [(&from_a, 1u8), (&from_b, 2), (&from_edge, 4)] {
            for &n in set {
                let s = if n.0 { 0.001 } else { 0.01 };
                if let Some(c) = grid.cell(LatLon { lat_deg: (f64::from(n.2) + 0.5) * s, lon_deg: (f64::from(n.1) + 0.5) * s }) { *flags.entry(c).or_default() |= bit; }
            }
        }
        // whole hint cells inside the box only, and never at the ends
        let (west, east) = (f64::from(w.x.0) * 0.01 + grid.res / 2.0, f64::from(w.x.1 + 1) * 0.01 - grid.res / 2.0);
        let (south, north) = (f64::from(w.y.0) * 0.01 + grid.res / 2.0, f64::from(w.y.1 + 1) * 0.01 - grid.res / 2.0);
        let may = |c: usize| {
            let p = grid.centre(c);
            grid.land[c] == 0 && p.lon_deg >= west - 1e-9 && p.lon_deg <= east + 1e-9 && p.lat_deg >= south - 1e-9 && p.lat_deg <= north + 1e-9
                && gc_distance_nm(p, start) > 2.0 * grid.cell_nm() && gc_distance_nm(p, end) > 2.0 * grid.cell_nm()
        };
        let before = shut.len();
        let first = grid.cell(LatLon { lat_deg: south, lon_deg: west });
        let last = grid.cell(LatLon { lat_deg: north, lon_deg: east });
        if let (Some(f), Some(l)) = (first, last) {
            for r in f / grid.cols..=l / grid.cols {
                for c in f % grid.cols..=l % grid.cols {
                    let k = r * grid.cols + c;
                    let v = flags.get(&k).copied().unwrap_or(0);
                    if (v == 0 || v & 3 == 3) && may(k) { shut.insert(k); }
                }
            }
        }
        // a wall one cell thick at least between the two sides
        for (&k, &v) in &flags {
            if v & 3 != 1 { continue; }
            let (r, c) = ((k / grid.cols) as i64, (k % grid.cols) as i64);
            for dr in -1..=1 {
                for dc in -1..=1 {
                    let (y, x) = (r + dr, c + dc);
                    if y < 0 || x < 0 || y as usize >= grid.rows || x as usize >= grid.cols { continue; }
                    let m = y as usize * grid.cols + x as usize;
                    if flags.get(&m).is_some_and(|&u| u & 3 == 2) && may(m) { shut.insert(m); }
                }
            }
        }
        log.push(format!("gate: no way by water {:.2},{:.2} -> {:.2},{:.2}; box {:.2} deg, shut {}", pts[a].lat_deg, pts[a].lon_deg, pts[b].lat_deg, pts[b].lon_deg, 2.0 * half, shut.len() - before));
    }
    shut.into_iter().collect()
}
