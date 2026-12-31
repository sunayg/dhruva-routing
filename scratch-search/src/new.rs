// SPDX-License-Identifier: GPL-3.0-or-later
//! Best-first search over (place, time): sketch on a hint, refine in a
//! corridor against the chart map, prove the result.
use crate::chartmap::{ChartMap, Leg, arc};
use crate::host::{GIVE_UP_S, Host};
use crate::sail::{Wind, angle, end_h, speed};
use crate::world::World;
use dhruva_plugin_protocol as p;
use isochrone::geo::{LatLon, gc_destination, gc_distance_nm, gc_inverse};
use polar::Polar;
use std::cmp::Reverse;
use std::collections::{BinaryHeap, HashMap, HashSet};

#[derive(Clone, Copy)]
pub struct Params {
    pub weight: f64,
    pub sketch_div: f64,
    pub refine_div: f64,
    pub lmin: f64,
    /// shortest leg for the near-a-closed-cell rule (the ends keep `lmin`)
    pub coast_lmin: f64,
    pub corridor_steps: f64,
    pub trust_nm: f64,
}
impl Default for Params {
    fn default() -> Self { Params { weight: 1.0, sketch_div: 40.0, refine_div: 120.0, lmin: 0.05, coast_lmin: 0.25, corridor_steps: 2.0, trust_nm: 0.0 } }
}

const MAX_LABELS: usize = 8_000_000;

struct Grid {
    res: f64, south: f64, west: f64, cols: usize, rows: usize,
    /// 0 water, 1 base-map land, 2 closed by the charts
    land: Vec<u8>,
    h: Vec<f32>,
    next: Vec<u32>,
    dclosed: Vec<f32>,
}

const N8: [(i64, i64); 8] = [(1, 0), (-1, 0), (0, 1), (0, -1), (1, 1), (1, -1), (-1, 1), (-1, -1)];
const N16: [(i64, i64); 16] = [(1, 0), (-1, 0), (0, 1), (0, -1), (1, 1), (1, -1), (-1, 1), (-1, -1), (2, 1), (2, -1), (-2, 1), (-2, -1), (1, 2), (1, -2), (-1, 2), (-1, -2)];

impl Grid {
    fn new(w: &World, a: LatLon, b: LatLon, grow: f64) -> Grid {
        let ext = (a.lat_deg - b.lat_deg).abs().max((a.lon_deg - b.lon_deg).abs());
        let m = ext.max(2.0) * grow;
        let s = ((a.lat_deg.min(b.lat_deg) - m).max(-85.0) * 10.0).floor() / 10.0;
        let n = ((a.lat_deg.max(b.lat_deg) + m).min(85.0) * 10.0).ceil() / 10.0;
        let we = ((a.lon_deg.min(b.lon_deg) - m).max(-180.0) * 10.0).floor() / 10.0;
        let e = ((a.lon_deg.max(b.lon_deg) + m).min(180.0) * 10.0).ceil() / 10.0;
        let res = if (n - s) * (e - we) / 0.0004 <= 4.0e6 { 0.02 } else { 0.1 };
        let cols = ((e - we) / res).round() as usize;
        let rows = ((n - s) / res).round() as usize;
        let mut land = vec![0u8; cols * rows];
        for r in 0..rows {
            for c in 0..cols {
                let (lat, lon) = (s + (r as f64 + 0.5) * res, we + (c as f64 + 0.5) * res);
                let is = if res < 0.05 { w.land_fine(lat, lon) } else {
                    w.land01((((lat + 90.0) * 10.0) as usize).min(1799), (((lon + 180.0) * 10.0) as usize).min(3599))
                };
                land[r * cols + c] = u8::from(is);
            }
        }
        Grid { res, south: s, west: we, cols, rows, land, h: Vec::new(), next: Vec::new(), dclosed: Vec::new() }
    }
    fn cell(&self, p: LatLon) -> Option<usize> {
        let r = ((p.lat_deg - self.south) / self.res).floor();
        let c = ((p.lon_deg - self.west) / self.res).floor();
        (r >= 0.0 && c >= 0.0 && (r as usize) < self.rows && (c as usize) < self.cols).then(|| r as usize * self.cols + c as usize)
    }
    fn centre(&self, i: usize) -> LatLon {
        LatLon { lat_deg: self.south + ((i / self.cols) as f64 + 0.5) * self.res, lon_deg: self.west + ((i % self.cols) as f64 + 0.5) * self.res }
    }
    fn cell_nm(&self) -> f64 { self.res * 60.0 }

    /// Multi-source shortest distances in nm, over cells `pass` allows.
    fn dijkstra(&self, sources: &[usize], cap: f32, nb: &[(i64, i64)], pass: impl Fn(usize) -> bool) -> (Vec<f32>, Vec<u32>) {
        let mut d = vec![f32::INFINITY; self.cols * self.rows];
        let mut from = vec![u32::MAX; self.cols * self.rows];
        let mut q = BinaryHeap::new();
        for &s in sources { d[s] = 0.0; q.push(Reverse((0u32, s as u32))); }
        let costs: Vec<Vec<f32>> = (0..self.rows).map(|r| {
            let k = (self.south + (r as f64 + 0.5) * self.res).to_radians().cos();
            nb.iter().map(|&(dr, dc)| ((dr as f64).hypot(dc as f64 * k) * self.cell_nm()) as f32).collect()
        }).collect();
        while let Some(Reverse((bits, i))) = q.pop() {
            let (i, di) = (i as usize, f32::from_bits(bits));
            if di > d[i] { continue; }
            let (r, c) = ((i / self.cols) as i64, (i % self.cols) as i64);
            for (k, &(dr, dc)) in nb.iter().enumerate() {
                let (nr, nc) = (r + dr, c + dc);
                if nr < 0 || nc < 0 || nr >= self.rows as i64 || nc >= self.cols as i64 { continue; }
                let j = nr as usize * self.cols + nc as usize;
                let nd = di + costs[r as usize][k];
                if nd >= d[j] || nd > cap || !pass(j) { continue; }
                // a knight's move may not jump a coast
                if dr.abs() == 2 && !(pass((r + dr / 2) as usize * self.cols + c as usize) && pass((r + dr / 2) as usize * self.cols + nc as usize)) { continue; }
                if dc.abs() == 2 && !(pass(r as usize * self.cols + (c + dc / 2) as usize) && pass(nr as usize * self.cols + (c + dc / 2) as usize)) { continue; }
                d[j] = nd;
                from[j] = i as u32;
                q.push(Reverse((nd.to_bits(), j as u32)));
            }
        }
        (d, from)
    }

    fn update(&mut self, start: LatLon, end: LatLon, dcap: f64) {
        let near = |i: usize| { let c = self.centre(i); gc_distance_nm(c, start) < 1.5 * self.cell_nm() || gc_distance_nm(c, end) < 1.5 * self.cell_nm() };
        let closed: Vec<usize> = (0..self.land.len()).filter(|&i| self.land[i] != 0).collect();
        let (dc, _) = self.dijkstra(&closed, dcap as f32, &N8, |_| true);
        // the ends are open whatever the hint says
        let mut open: Vec<bool> = self.land.iter().map(|&v| v == 0).collect();
        for p in [start, end] {
            if let Some(i) = self.cell(p) {
                let (r, c) = ((i / self.cols) as i64, (i % self.cols) as i64);
                for dr in -1..=1 { for dcc in -1..=1 {
                    let (nr, nc) = (r + dr, c + dcc);
                    if nr >= 0 && nc >= 0 && nr < self.rows as i64 && nc < self.cols as i64 { let j = nr as usize * self.cols + nc as usize; if near(j) || j == i { open[j] = true; } }
                } }
            }
        }
        let srcs: Vec<usize> = self.cell(end).into_iter().collect();
        let (h, next) = self.dijkstra(&srcs, f32::INFINITY, &N16, |j| open[j]);
        self.h = h;
        self.next = next;
        self.dclosed = dc;
    }

    /// Distance over water to the end at a place, nm.
    fn h_at(&self, p: LatLon) -> f64 {
        let fy = (p.lat_deg - self.south) / self.res - 0.5;
        let fx = (p.lon_deg - self.west) / self.res - 0.5;
        let (r0, c0) = (fy.floor() as i64, fx.floor() as i64);
        let (mut s, mut ws) = (0.0, 0.0);
        for (dr, dc) in [(0, 0), (0, 1), (1, 0), (1, 1)] {
            let (r, c) = (r0 + dr, c0 + dc);
            if r < 0 || c < 0 || r >= self.rows as i64 || c >= self.cols as i64 { continue; }
            let v = self.h[r as usize * self.cols + c as usize];
            if !v.is_finite() { continue; }
            let w = (1.0 - (fy - r as f64).abs()).max(0.0) * (1.0 - (fx - c as f64).abs()).max(0.0) + 1e-6;
            s += w * f64::from(v);
            ws += w;
        }
        if ws > 0.0 { s / ws } else { f64::INFINITY }
    }

    fn bytes(&self) -> usize { self.cols * self.rows * (1 + 4 + 4 + 4) }
}

#[derive(Clone, Copy)]
struct Label { at: LatLon, t: f64, parent: u32, key: u64, len: f32, is_end: bool }

pub struct Found { pub route: Vec<LatLon>, pub t_h: f64 }

#[derive(Default, Clone, Copy)]
pub struct Stats { pub labels: u64, pub popped: u64, pub peak_bytes: usize, pub cut: u64, pub short_nm: f64 }

struct Ctx<'a> {
    grid: &'a Grid,
    wind: &'a Wind,
    polar: &'a Polar,
    start: LatLon,
    end: LatLon,
    dep_h: f64,
    vmax: f64,
    par: Params,
    lmax: f64,
    lmin: f64,
    coast: f64,
    head_step: f64,
}

impl Ctx<'_> {
    fn leg_len(&self, p: LatLon) -> f64 {
        let d = self.grid.cell(p).map_or(0.0, |i| f64::from(self.grid.dclosed[i]));
        let mut l = (0.5 * d).clamp(self.coast.min(self.lmax), self.lmax);
        l = l.min((0.5 * gc_distance_nm(p, self.start)).max(self.lmin));
        l.min((0.5 * gc_distance_nm(p, self.end)).max(self.lmin))
    }
    fn key(&self, p: LatLon, l: f64) -> u64 {
        let level = l.log2().floor() as i32;
        let side = 2f64.powi(level) / 2.0;
        let row = (p.lat_deg * 60.0 / side).floor();
        let k = ((row + 0.5) * side / 60.0).to_radians().cos();
        let col = (p.lon_deg * 60.0 * k / side).floor() as i64;
        (((level + 32) as u64) << 58) | (((row as i64 + (1 << 28)) as u64) << 29) | ((col + (1 << 28)) as u64)
    }
    /// Sail `len` nm on `hdg` from p at time t: (where, when, length).
    fn sail(&self, p: LatLon, t: f64, hdg: f64, len: f64) -> Option<(LatLon, f64, f64)> {
        let (tws, from) = self.wind.at(p, t)?;
        let twa = angle(hdg, from);
        if !(39.9..=160.1).contains(&twa) { return None; }
        let v0 = speed(self.polar, twa, tws);
        if v0 < 0.3 { return None; }
        let len0 = len.min(3.0 * v0);
        // again with the wind at the middle
        let mid = gc_destination(p, hdg, len0 / 2.0);
        let (tws, from) = self.wind.at(mid, (t + len0 / v0 / 2.0).min(end_h()))?;
        let v = speed(self.polar, angle(hdg, from).clamp(40.0, 160.0), tws);
        if v < 0.3 { return None; }
        let len = len.min(3.0 * v);
        Some((gc_destination(p, hdg, len), t + len / v, len))
    }
}

/// How legs are judged.
enum Mode<'a> {
    Sketch,
    Refine { corridor: &'a [f32], chart: &'a mut ChartMap, host: &'a Host, exact_near: f64, rejected: &'a mut HashSet<usize>, accepted: &'a mut HashSet<usize> },
}

enum Out { Found(Found), None, GaveUp }

fn search(cx: &Ctx, mode: &mut Mode, st: &mut Stats) -> Out {
    let g = cx.grid;
    let trust_nm = cx.par.trust_nm;
    let trust = |lat: f64, lon: f64| trust_nm > 0.0 && g.cell(LatLon { lat_deg: lat, lon_deg: lon }).is_some_and(|i| f64::from(g.dclosed[i]) > trust_nm + 11.0);
    let mut labels: Vec<Label> = Vec::new();
    let mut heap: BinaryHeap<Reverse<(u64, u32)>> = BinaryHeap::new();
    let mut cells: HashMap<u64, (f64, u32)> = HashMap::new();
    let l0 = cx.leg_len(cx.start);
    let key = cx.key(cx.start, l0);
    labels.push(Label { at: cx.start, t: cx.dep_h, parent: u32::MAX, key, len: l0 as f32, is_end: false });
    cells.insert(key, (0.0, 0));
    heap.push(Reverse((0, 0)));
    let near_end = |p: LatLon, d: f64| gc_distance_nm(p, cx.start) < d || gc_distance_nm(p, cx.end) < d;
    let mut best_left = f64::INFINITY;
    let mut out = Out::None;
    let mut cut = 0;
    while let Some(Reverse((_, idx))) = heap.pop() {
        let lab = labels[idx as usize];
        if !lab.is_end && cells.get(&lab.key).is_none_or(|c| c.1 != idx) { continue; }
        st.popped += 1;
        if st.popped % 4096 == 0 && (matches!(mode, Mode::Refine { host, .. } if host.t0.get().elapsed().as_secs_f64() > GIVE_UP_S) || labels.len() > MAX_LABELS) {
            out = Out::GaveUp;
            break;
        }
        // the leg that leads here is judged only now
        if lab.parent != u32::MAX
            && let Mode::Refine { chart, host, exact_near, rejected, accepted, .. } = mode
        {
            let from = labels[lab.parent as usize].at;
            let pts = arc(from, lab.at);
            match chart.leg(&pts, Some(host), &trust) {
                Leg::Open => { if let Some(i) = g.cell(lab.at) { accepted.insert(i); } }
                Leg::GaveUp => { out = Out::GaveUp; break; }
                Leg::Closed { at, land } => {
                    let exact = !land && *exact_near > 0.0 && (near_end(from, *exact_near) || near_end(lab.at, *exact_near)) && {
                        let seg = [p::ChartSegment { from: ll(from), to: ll(lab.at) }];
                        host.check(&seg).is_some_and(|r| matches!(r[0].class, p::SegmentClass::Clear | p::SegmentClass::Unknown))
                    };
                    if !exact {
                        if let Some(i) = g.cell(at) { rejected.insert(i); }
                        if cells.get(&lab.key).is_some_and(|c| c.1 == idx) { cells.remove(&lab.key); }
                        continue;
                    }
                }
            }
        }
        if lab.is_end {
            let mut route = vec![];
            let mut i = idx;
            while i != u32::MAX { route.push(labels[i as usize].at); i = labels[i as usize].parent; }
            route.reverse();
            out = Out::Found(Found { route, t_h: lab.t - cx.dep_h });
            break;
        }
        let p = lab.at;
        let l = f64::from(lab.len);
        let (brg_end, d_end) = gc_inverse(p, cx.end);
        best_left = best_left.min(d_end);
        let Some((_, from)) = cx.wind.at(p, lab.t) else { cut += 1; continue };
        if d_end <= 2.02 * l
            && let Some((_, t, len)) = cx.sail(p, lab.t, brg_end, d_end)
            && len >= d_end - 1e-9
        {
            let ok = t <= end_h() && match mode { Mode::Sketch => hint_clear(cx, p, cx.end), Mode::Refine { .. } => true };
            if ok {
                let id = labels.len() as u32;
                labels.push(Label { at: cx.end, t, parent: idx, key: 0, len: 0.0, is_end: true });
                heap.push(Reverse(((t - cx.dep_h).to_bits(), id)));
            }
        }
        let mut headings: Vec<f64> = Vec::with_capacity(60);
        let mut twa = 40.0;
        while twa <= 160.0 + 1e-6 { headings.push((from + twa).rem_euclid(360.0)); headings.push((from - twa).rem_euclid(360.0)); twa += cx.head_step; }
        if let Some(mut c) = g.cell(p) {
            let hops = ((l / g.cell_nm()).ceil() as usize).clamp(2, 40);
            for _ in 0..hops { if g.next[c] == u32::MAX { break; } c = g.next[c] as usize; }
            if g.h[c].is_finite() { headings.push(gc_inverse(p, g.centre(c)).0); }
        }
        for hdg in headings {
            let Some((q, t, _)) = cx.sail(p, lab.t, hdg, l) else { continue };
            let Some(qc) = g.cell(q) else { continue };
            let h_nm = g.h_at(q);
            if !h_nm.is_finite() { continue; }
            if t > end_h() { cut += 1; continue; }
            let h_nm = h_nm.max(gc_distance_nm(q, cx.end) * 0.97);
            let f = t - cx.dep_h + cx.par.weight * h_nm / cx.vmax;
            let ql = cx.leg_len(q);
            let key = cx.key(q, ql);
            if cells.get(&key).is_some_and(|c| c.0 <= f) { continue; }
            match mode {
                Mode::Sketch => if !hint_clear(cx, p, q) { continue },
                Mode::Refine { corridor, chart, exact_near, .. } => {
                    if !corridor[qc].is_finite() { continue; }
                    // what is already known to be shut is not kept
                    if !(*exact_near > 0.0 && near_end(p, *exact_near)) && matches!(chart.leg(&[p, q], None, &trust), Leg::Closed { .. }) { continue; }
                }
            }
            let id = labels.len() as u32;
            labels.push(Label { at: q, t, parent: idx, key, len: ql as f32, is_end: false });
            cells.insert(key, (f, id));
            heap.push(Reverse((f.to_bits(), id)));
        }
    }
    st.labels += labels.len() as u64;
    st.cut += cut;
    st.short_nm = best_left;
    let bytes = labels.capacity() * size_of::<Label>() + heap.capacity() * 16 + cells.capacity() * 25 + g.bytes();
    st.peak_bytes = st.peak_bytes.max(bytes);
    out
}

fn ll(a: LatLon) -> p::LatLon { p::LatLon { lat_deg: a.lat_deg, lon_deg: a.lon_deg } }

/// Is the leg clear on the hint? (The ends' own cells always are.)
fn hint_clear(cx: &Ctx, a: LatLon, b: LatLon) -> bool {
    let g = cx.grid;
    let d = gc_distance_nm(a, b);
    let n = (d / (g.cell_nm() * 0.5)).ceil().max(1.0) as usize;
    let near = 1.5 * g.cell_nm();
    (1..=n).all(|k| {
        let f = k as f64 / n as f64;
        let p = LatLon { lat_deg: a.lat_deg + (b.lat_deg - a.lat_deg) * f, lon_deg: a.lon_deg + (b.lon_deg - a.lon_deg) * f };
        g.cell(p).is_some_and(|i| g.land[i] == 0 || gc_distance_nm(p, cx.start) < near || gc_distance_nm(p, cx.end) < near)
    })
}

pub struct Result_ {
    pub route: Option<Vec<LatLon>>,
    pub arrival_h: f64,
    pub rounds: u32,
    pub stats: Stats,
    pub note: String,
    pub sketch: Vec<LatLon>,
    pub sketch_h: f64,
    /// corridor half width per round, nm
    pub corridor_nm: Vec<f64>,
    pub res: f64,
    pub prove_failures: u32,
    pub log: Vec<String>,
}

#[allow(clippy::too_many_arguments)]
pub fn route(world: &World, wind: &Wind, polar: &Polar, vmax: f64, host: &Host, chart: &mut ChartMap, start: LatLon, end: LatLon, dep_h: f64, par: Params) -> Result_ {
    let passage = gc_distance_nm(start, end);
    let mut out = Result_ { route: None, arrival_h: f64::NAN, rounds: 0, stats: Stats::default(), note: String::new(), sketch: vec![], sketch_h: f64::NAN, corridor_nm: vec![], res: 0.0, prove_failures: 0, log: vec![] };
    let mut grow = 1.0;
    let mut grid = Grid::new(world, start, end, grow);
    let mut lmax_s = passage / par.sketch_div;
    let lmax_r = passage / par.refine_div;
    let mut peak_extra = 0;
    let mut dirty = true;
    let mut width = 0.0;
    let mut sketch: Option<Found> = None;
    let mut best: Option<Found> = None;
    let mut exact_near = 0.0;
    let mut coast = par.coast_lmin.max(par.lmin);
    while out.rounds < 8 {
        out.rounds += 1;
        if host.t0.get().elapsed().as_secs_f64() > GIVE_UP_S { out.note = "gave up after 15 min".into(); break; }
        if dirty {
            // sketch, on a bigger box if the hint has no way
            loop {
                grid.update(start, end, (2.5 * lmax_s).max(30.0));
                let lmin = lmax_s.min(grid.cell_nm() * 0.5).max(par.lmin);
                let cx = Ctx { grid: &grid, wind, polar, start, end, dep_h, vmax, par, lmax: lmax_s.max(lmin), lmin, coast: lmin, head_step: 10.0 };
                let cut = out.stats.cut;
                match search(&cx, &mut Mode::Sketch, &mut out.stats) {
                    Out::Found(f) => { sketch = Some(f); break; }
                    // no bigger box helps a forecast that is too short
                    _ if out.stats.cut > cut => { sketch = None; break; }
                    _ if grow < 4.0 => { grow *= 2.0; grid = Grid::new(world, start, end, grow); }
                    _ if lmax_s > passage / 320.0 => { lmax_s /= 4.0; }
                    _ => { sketch = None; break; }
                }
            }
            dirty = false;
        }
        let Some(sk) = &sketch else { out.note = if out.stats.cut > 0 { format!("forecast ended {:.0} nm short", out.stats.short_nm) } else { format!("no sketch; nearest {:.1} nm", out.stats.short_nm) }; break };
        out.sketch = sk.route.clone();
        out.sketch_h = sk.t_h;
        out.res = grid.res;
        if width == 0.0 { width = (par.corridor_steps * lmax_s).max(2.0 * grid.cell_nm()); }
        out.corridor_nm.push(width);
        let mut srcs = Vec::new();
        for l in sk.route.windows(2) {
            let d = gc_distance_nm(l[0], l[1]);
            let (brg, _) = gc_inverse(l[0], l[1]);
            let n = (d / (grid.cell_nm() * 0.5)).ceil().max(1.0) as usize;
            for k in 0..=n { if let Some(i) = grid.cell(gc_destination(l[0], brg, d * k as f64 / n as f64)) { srcs.push(i); } }
        }
        let (corridor, _) = grid.dijkstra(&srcs, width as f32, &N8, |_| true);
        let (mut rejected, mut accepted) = (HashSet::new(), HashSet::new());
        let found = {
            let cx = Ctx { grid: &grid, wind, polar, start, end, dep_h, vmax, par, lmax: lmax_r.max(par.lmin), lmin: par.lmin, coast, head_step: 5.0 };
            let mut mode = Mode::Refine { corridor: &corridor, chart, host, exact_near, rejected: &mut rejected, accepted: &mut accepted };
            search(&cx, &mut mode, &mut out.stats)
        };
        peak_extra = peak_extra.max(corridor.len() * 4 + chart.bytes());
        let mut none = false;
        let widen;
        match found {
            Out::GaveUp => { out.note = "gave up (15 min or label cap)".into(); break; }
            Out::None => { none = true; widen = true; out.log.push(format!("r{}: none, nearest {:.1} nm, W {:.1}", out.rounds, out.stats.short_nm, width)); }
            Out::Found(f) => {
                // PROVE
                let segs: Vec<p::ChartSegment> = f.route.windows(2).map(|w| p::ChartSegment { from: ll(w[0]), to: ll(w[1]) }).collect();
                let Some(res) = host.check(&segs) else { out.note = "gave up proving".into(); break };
                let bad: Vec<_> = res.iter().zip(&segs).filter(|(r, _)| matches!(r.class, p::SegmentClass::Land | p::SegmentClass::Shallow)).collect();
                if !bad.is_empty() {
                    out.prove_failures += bad.len() as u32;
                    for (r, s) in &bad {
                        let at = r.first_fail.unwrap_or(s.from);
                        let at = LatLon { lat_deg: at.lat_deg, lon_deg: at.lon_deg };
                        if let Some(i) = grid.cell(at) && gc_distance_nm(at, start) > grid.cell_nm() && gc_distance_nm(at, end) > grid.cell_nm() { grid.land[i] = 2; }
                        // shut the fine cells there
                        let (fx, fy) = ((at.lon_deg * 1000.0).floor() as i32, (at.lat_deg * 1000.0).floor() as i32);
                        let _ = chart.leg(&[at, at], Some(host), &|_, _| false);
                        for dx in -1..=1 { for dy in -1..=1 {
                            let (x, y) = (fx + dx, fy + dy);
                            let (cx_, cy_) = (x.div_euclid(10), y.div_euclid(10));
                            if let Some(b) = chart.coarse.get_mut(&(cx_.div_euclid(25), cy_.div_euclid(25))) {
                                let v = &mut b[(cy_.rem_euclid(25) * 25 + cx_.rem_euclid(25)) as usize];
                                let was = *v;
                                if was != 0 && !chart.fine.contains_key(&(x.div_euclid(50), y.div_euclid(50))) { chart.fine.insert((x.div_euclid(50), y.div_euclid(50)), vec![was; 2500].into_boxed_slice()); }
                                *v = 0;
                            }
                            if let Some(b) = chart.fine.get_mut(&(x.div_euclid(50), y.div_euclid(50))) { b[(y.rem_euclid(50) * 50 + x.rem_euclid(50)) as usize] = 1; }
                        } }
                    }
                    out.log.push(format!("r{}: prove failed on {} legs", out.rounds, bad.len()));
                    dirty = true;
                    continue;
                }
                // along the corridor's edge?
                let (mut all, mut edge) = (0.0, 0.0);
                for l in f.route.windows(2) {
                    let d = gc_distance_nm(l[0], l[1]);
                    all += d;
                    if grid.cell(l[1]).is_some_and(|i| f64::from(corridor[i]) > 0.85 * width) { edge += d; }
                }
                let at_edge = edge > 0.1 * all;
                let late = f.t_h > sk.t_h * 1.03;
                let gain = best.as_ref().is_none_or(|b| f.t_h < b.t_h * 0.995);
                out.log.push(format!("r{}: found {:.2} h, sketch {:.2} h, W {:.1}, edge {:.0}%", out.rounds, f.t_h, sk.t_h, width, 100.0 * edge / all.max(1e-9)));
                let first = best.is_none();
                if best.as_ref().is_none_or(|b| f.t_h < b.t_h) { best = Some(f); }
                // stop when content, or when a wider try gained nothing
                if !(at_edge || late) || (!first && !gain) { break; }
                widen = true;
            }
        }
        // what the charts showed goes into the hint
        let mut closed = 0;
        let k = (grid.res * 100.0).round() as i32;
        let mut seen = HashSet::new();
        for &(bx, by) in chart.coarse.keys() {
            let (lon, lat) = (f64::from(bx) * 0.25, f64::from(by) * 0.25);
            let steps = (0.25 / grid.res).ceil() as usize + 1;
            for r in 0..steps { for c in 0..steps {
                let p = LatLon { lat_deg: lat + (r as f64 + 0.5) * grid.res, lon_deg: lon + (c as f64 + 0.5) * grid.res };
                let Some(i) = grid.cell(p) else { continue };
                if grid.land[i] != 0 || !seen.insert(i) { continue; }
                let cc = grid.centre(i);
                let (x0, y0) = (((cc.lon_deg - grid.res / 2.0) * 100.0).round() as i32, ((cc.lat_deg - grid.res / 2.0) * 100.0).round() as i32);
                if gc_distance_nm(cc, start) > 2.0 * grid.cell_nm() && gc_distance_nm(cc, end) > 2.0 * grid.cell_nm() && (0..k * k).all(|j| chart.shut(x0 + j % k, y0 + j / k)) { grid.land[i] = 2; closed += 1; }
            } }
        }
        if none {
            for &i in rejected.difference(&accepted) {
                let cc = grid.centre(i);
                if grid.land[i] == 0 && gc_distance_nm(cc, start) > 2.0 * grid.cell_nm() && gc_distance_nm(cc, end) > 2.0 * grid.cell_nm() { grid.land[i] = 2; closed += 1; }
            }
            if exact_near == 0.0 && out.stats.short_nm < 1.0 { exact_near = 1.0; }
            if rejected.len() < 4 && accepted.len() < 4 { exact_near = 1.0; }
        }
        if closed > 0 { dirty = true; }
        // no way found: let the steps near closed water get shorter again
        if none { coast = (coast / 2.0).max(par.lmin); }
        if widen { width *= 2.0; }
    }
    out.stats.peak_bytes += peak_extra;
    if let Some(b) = best {
        out.arrival_h = b.t_h;
        out.route = Some(b.route);
    } else if out.note.is_empty() {
        out.note = if out.stats.cut > 0 { format!("forecast ended {:.0} nm short", out.stats.short_nm) } else { format!("no route, nearest {:.1} nm", out.stats.short_nm) };
    }
    out
}
