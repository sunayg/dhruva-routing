// SPDX-License-Identifier: GPL-3.0-or-later
//! Best-first search over (place, time): sketch on a hint, refine in a
//! corridor against the chart map, prove the result.
use crate::chartmap::{ChartMap, Leg, arc};
use crate::host::{GIVE_UP_S, Host};
use crate::sail::{Env, TURN_H, Wind, referee};
use crate::world::World;
use crate::fast::FastMap;
use dhruva_plugin_protocol as p;
use isochrone::geo::{LatLon, gc_destination, gc_distance_nm, gc_inverse};
use std::cmp::Reverse;
use std::collections::{BinaryHeap, HashSet};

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
    pub wait: bool,
    /// time buckets of the dominance key where there is current, h (0 = none)
    pub bucket_h: f64,
    pub gate: bool,
    pub polish: bool,
    /// refine steps may not point where the wind forbids. None: only where
    /// current is under 1 kn (with more, strict steps gave slower routes and
    /// filled the memory on `tide`; the tack pass mends the legs instead)
    pub strict: Option<bool>,
    /// draw tacks and gybes on the finished route
    pub tack: bool,
    /// no search: the tack pass gets one straight line
    pub straight: bool,
}
impl Default for Params {
    fn default() -> Self { Params { weight: 1.0, sketch_div: 40.0, refine_div: 120.0, lmin: 0.05, coast_lmin: 0.25, corridor_steps: 2.0, trust_nm: 12.0, bucket_h: 1.0, gate: true, wait: false, polish: true, strict: None, tack: true, straight: false } }
}

/// Labels, heap, cells, grids and chart blocks together.
const MEM_CAP: usize = 160 * 1024 * 1024;
const WAIT_WINDOW_H: f64 = 12.0;

pub struct Grid {
    pub res: f64, pub south: f64, pub west: f64, pub cols: usize, pub rows: usize,
    /// 0 water, 1 base-map land, 2 closed by the charts
    pub land: Vec<u8>,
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
    pub fn cell(&self, p: LatLon) -> Option<usize> {
        let r = ((p.lat_deg - self.south) / self.res).floor();
        let c = ((p.lon_deg - self.west) / self.res).floor();
        (r >= 0.0 && c >= 0.0 && (r as usize) < self.rows && (c as usize) < self.cols).then(|| r as usize * self.cols + c as usize)
    }
    pub fn centre(&self, i: usize) -> LatLon {
        LatLon { lat_deg: self.south + ((i / self.cols) as f64 + 0.5) * self.res, lon_deg: self.west + ((i % self.cols) as f64 + 0.5) * self.res }
    }
    fn trust(&self, nm: f64) -> Trust { Trust { res: self.res, south: self.south, west: self.west, cols: self.cols, rows: self.rows, far: self.dclosed.iter().map(|&d| nm > 0.0 && f64::from(d) > nm + 11.0).collect() } }
    pub fn cell_nm(&self) -> f64 { self.res * 60.0 }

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

/// Where the hint has no land near: the charts are not asked there.
#[derive(Default, Clone)]
pub struct Trust { res: f64, south: f64, west: f64, cols: usize, rows: usize, far: Vec<bool> }
impl Trust {
    pub fn at(&self, lat: f64, lon: f64) -> bool {
        if self.far.is_empty() { return false; }
        let r = ((lat - self.south) / self.res).floor();
        let c = ((lon - self.west) / self.res).floor();
        r >= 0.0 && c >= 0.0 && (r as usize) < self.rows && (c as usize) < self.cols && self.far[r as usize * self.cols + c as usize]
    }
}

#[derive(Clone, Copy)]
struct Label { at: LatLon, t: f64, parent: u32, key: (u64, u32), len: f32, pen: f32, side: i8, is_end: bool }

/// `t_h`: hours as ordered (with penalties); `real_h` without.
pub struct Found { pub route: Vec<LatLon>, pub waits: Vec<f64>, pub t_h: f64, pub real_h: f64 }

#[derive(Default, Clone, Copy)]
pub struct Stats { pub labels: u64, pub popped: u64, pub peak_bytes: usize, pub cut: u64, pub short_nm: f64, pub mem_full: bool }

struct Ctx<'a> {
    grid: &'a Grid,
    env: Env<'a>,
    wind: &'a Wind,
    /// limits are walls; else each hour over them counts as six
    hard: bool,
    start: LatLon,
    end: LatLon,
    dep_h: f64,
    vmax: f64,
    par: Params,
    lmax: f64,
    lmin: f64,
    coast: f64,
    head_step: f64,
    trust: &'a Trust,
    /// bytes held outside the search
    other: usize,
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
    /// Sail `len` nm from p at time t, on a heading (or holding a course):
    /// (where, when, length, penalty hours).
    fn sail(&self, p: LatLon, c0: &crate::sail::Cond, t: f64, aim: f64, hold: bool, len: f64, strict: bool) -> Step {
        let e = &self.env;
        let go = |c: &crate::sail::Cond, clamp| if hold { e.course(c, aim, clamp).map(|x| (aim, x.0)) } else { e.head(c, aim, clamp).map(|x| (x.0, x.1)) };
        let Some((cog0, v0)) = go(c0, false) else { return Step::No };
        if v0 < 0.3 { return Step::No; }
        let least = 0.75 * len;
        let len0 = len.min((3.0 * v0).max(least));
        // again with the wind at the middle
        let mid = flat(p, cog0, len0 / 2.0);
        let tm = (t + len0 / v0 / 2.0).min(self.wind.horizon_h());
        let Some(c1) = e.cond(mid, tm) else { return Step::No };
        if strict && !e.held(&c1, aim, hold) { return Step::Turned; }
        let Some((cog, v)) = go(&c1, true) else { return Step::No };
        if v < 0.3 { return Step::No; }
        let len = len.min((3.0 * v).max(least));
        let q = if len < 2.0 { flat(p, cog, len) } else { gc_destination(p, cog, len) };
        let t1 = t + len / v;
        if strict && e.motor <= 0.0 && e.cond(q, t1.min(self.wind.horizon_h())).is_some_and(|c| !e.held(&c, aim, hold)) { return Step::Turned; }
        let mut pen = 0.0;
        if e.limited() {
            let te = t1.min(self.wind.horizon_h());
            let over = |p: LatLon, t: f64, tws: f64| tws > e.max_wind || (e.max_wave.is_finite() && self.wind.wave(p, t) > e.max_wave);
            let n = u32::from(over(p, t, c0.tws)) + u32::from(over(mid, tm, c1.tws)) + u32::from(e.cond(q, te).is_some_and(|c| over(q, te, c.tws)));
            if n > 0 {
                if self.hard { return Step::No; }
                pen = 5.0 * (len / v) * f64::from(n) / 3.0;
            }
        }
        Step::To(q, t1, len, pen)
    }
    /// A strict step ends where the wind stops allowing its heading: try it
    /// at full, half and quarter length.
    #[allow(clippy::too_many_arguments)]
    fn step(&self, p: LatLon, c0: &crate::sail::Cond, t: f64, aim: f64, hold: bool, len: f64, strict: bool) -> Option<(LatLon, f64, f64, f64)> {
        for f in [1.0, 0.5, 0.25] {
            match self.sail(p, c0, t, aim, hold, f * len, strict) {
                Step::To(q, t1, len, pen) => return Some((q, t1, len, pen)),
                Step::Turned => {}
                Step::No => return None,
            }
        }
        None
    }
}

/// (where, when, length, penalty hours), or why not.
enum Step { To(LatLon, f64, f64, f64), Turned, No }

/// Good to a few metres for a couple of miles.
fn flat(p: LatLon, brg: f64, d: f64) -> LatLon {
    let (s, c) = brg.to_radians().sin_cos();
    let lat = p.lat_deg + d * c / 60.0;
    LatLon { lat_deg: lat, lon_deg: p.lon_deg + d * s / (60.0 * ((p.lat_deg + lat) / 2.0).to_radians().cos()) }
}

/// How legs are judged.
enum Mode<'a> {
    Sketch,
    Refine { corridor: &'a [f32], chart: &'a mut ChartMap, host: &'a Host, exact_near: f64, rejected: &'a mut HashSet<usize>, accepted: &'a mut HashSet<usize> },
}

enum Out { Found(Found), None, GaveUp }

/// `seen`: hint cells a failed refine reached.
fn search(cx: &Ctx, mode: &mut Mode, st: &mut Stats, seen: &mut Vec<bool>) -> Out {
    let g = cx.grid;
    let trust = |lat: f64, lon: f64| cx.trust.at(lat, lon);
    let mut labels: Vec<Label> = Vec::new();
    let mut heap: BinaryHeap<Reverse<(u64, u32)>> = BinaryHeap::new();
    let mut cells: FastMap<(u64, u32), (f64, u32)> = FastMap::default();
    let end_t = cx.wind.horizon_h();
    let width = if cx.wind.max_current_kn >= 1.0 && cx.par.bucket_h > 0.0 { cx.par.bucket_h } else if cx.par.wait { 3.0 } else { 0.0 };
    let bucketed = width > 0.0;
    let bucket = |t: f64| if bucketed { 2 * ((t - cx.dep_h) / width) as u32 } else { 0 };
    let l0 = cx.leg_len(cx.start);
    let key = (cx.key(cx.start, l0), 0);
    labels.push(Label { at: cx.start, t: cx.dep_h, parent: u32::MAX, key, len: l0 as f32, pen: 0.0, side: 0, is_end: false });
    cells.insert(key, (0.0, 0));
    heap.push(Reverse((0, 0)));
    let near_end = |p: LatLon, d: f64| gc_distance_nm(p, cx.start) < d || gc_distance_nm(p, cx.end) < d;
    let mut best_left = f64::INFINITY;
    let mut out = Out::None;
    let mut cut = 0;
    let mut headings: Vec<(f64, bool)> = Vec::with_capacity(80);
    // with waiting: best ordering time per place, whatever the hour
    let mut first: FastMap<u64, f64> = FastMap::default();
    while let Some(Reverse((_, idx))) = heap.pop() {
        let lab = labels[idx as usize];
        if !lab.is_end && cells.get(&lab.key).is_none_or(|c| c.1 != idx) { continue; }
        st.popped += 1;
        if st.popped % 4096 == 0 && matches!(mode, Mode::Refine { host, .. } if host.t0.get().elapsed().as_secs_f64() > GIVE_UP_S) {
            out = Out::GaveUp;
            break;
        }
        if st.popped % 64 == 0 {
            // a vector about to grow holds old and new at once
            let cap = |len: usize, cap: usize| if len + 8192 >= cap { 3 * cap.max(8192) } else { cap };
            let chart = match mode { Mode::Refine { chart, .. } => chart.bytes(), Mode::Sketch => 0 };
            let now = cap(labels.len(), labels.capacity()) * size_of::<Label>() + cap(heap.len(), heap.capacity()) * 16
                + cap(cells.len(), cells.capacity()) * 38 + cap(first.len(), first.capacity()) * 20 + chart + cx.other;
            if now > MEM_CAP { st.mem_full = true; out = Out::GaveUp; break; }
            st.peak_bytes = st.peak_bytes.max(now);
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
            let mut chain = vec![];
            let mut i = idx;
            while i != u32::MAX { chain.push(labels[i as usize]); i = labels[i as usize].parent; }
            chain.reverse();
            let (mut route, mut waits) = (vec![chain[0].at], vec![0.0]);
            for w in chain.windows(2) {
                if w[1].at == w[0].at { *waits.last_mut().unwrap() += w[1].t - w[0].t; } else { route.push(w[1].at); waits.push(0.0); }
            }
            out = Out::Found(Found { route, waits, t_h: lab.t - cx.dep_h + f64::from(lab.pen), real_h: lab.t - cx.dep_h });
            break;
        }
        let p = lab.at;
        let l = f64::from(lab.len);
        let (brg_end, d_end) = gc_inverse(p, cx.end);
        best_left = best_left.min(d_end);
        let Some(cond) = cx.env.cond(p, lab.t) else { cut += 1; continue };
        let from = cond.from;
        let strict = cx.par.strict.unwrap_or(cx.wind.max_current_kn < 1.0) && matches!(mode, Mode::Refine { .. });
        // the last hop: strict, but for the last half mile any way there will do
        let turn = |side: i8| if lab.side != 0 && side != 0 && side != lab.side { TURN_H } else { 0.0 };
        let end_wait = turn(cx.env.side(&cond, brg_end, true));
        let hop = |strict| match cx.sail(p, &cond, lab.t + end_wait, brg_end, true, d_end, strict) { Step::To(_, t, len, pen) => Some((t, len, pen)), _ => None };
        if d_end <= 2.02 * l
            && let Some((t, len, pen)) = hop(strict).or_else(|| if d_end <= 0.5 { hop(false) } else { None })
            && len >= d_end - 1e-9
        {
            let ok = t <= end_t && match mode { Mode::Sketch => hint_clear(cx, p, cx.end), Mode::Refine { .. } => true };
            if ok {
                let id = labels.len() as u32;
                let pen = f64::from(lab.pen) + pen;
                labels.push(Label { at: cx.end, t, parent: idx, key: (0, 0), len: 0.0, pen: pen as f32, side: 0, is_end: true });
                heap.push(Reverse(((t - cx.dep_h + pen).to_bits(), id)));
            }
        }
        // stay an hour (heaving to or at anchor, wherever that is)
        if cx.par.wait && lab.t + 1.0 <= end_t && !(cx.hard && (cond.tws > cx.env.max_wind || (cx.env.max_wave.is_finite() && cx.wind.wave(p, lab.t) > cx.env.max_wave))) {
            let t = lab.t + 1.0;
            let h_nm = g.h_at(p);
            if h_nm.is_finite() {
                let over = cond.tws > cx.env.max_wind || (cx.env.max_wave.is_finite() && cx.wind.wave(p, lab.t) > cx.env.max_wave);
                let pen = f64::from(lab.pen) + if over { 5.0 } else { 0.0 };
                let f = t - cx.dep_h + pen + cx.par.weight * h_nm.max(d_end * 0.97) / cx.vmax;
                let key = (cx.key(p, l), 2 * (t - cx.dep_h) as u32 + 1);
                if cells.get(&key).is_none_or(|c| c.0 > f) {
                    let id = labels.len() as u32;
                    labels.push(Label { at: p, t, parent: idx, key, len: lab.len, pen: pen as f32, side: lab.side, is_end: false });
                    cells.insert(key, (f, id));
                    heap.push(Reverse((f.to_bits(), id)));
                }
            }
        }
        headings.clear();
        let lo = if cx.env.motor > 0.0 { 0.0 } else { 40.0 };
        let hi = if cx.env.motor > 0.0 { 180.0 } else { 160.0 };
        let mut twa: f64 = lo;
        while twa <= hi + 1e-6 {
            headings.push(((from + twa).rem_euclid(360.0), false));
            if twa > 0.0 && twa < 180.0 { headings.push(((from - twa).rem_euclid(360.0), false)); }
            twa += cx.head_step;
        }
        if let Some(mut c) = g.cell(p) {
            let hops = ((l / g.cell_nm()).ceil() as usize).clamp(2, 40);
            for _ in 0..hops { if g.next[c] == u32::MAX { break; } c = g.next[c] as usize; }
            if g.h[c].is_finite() { headings.push((gc_inverse(p, g.centre(c)).0, cx.wind.has_current)); }
        }
        for &(hdg, hold) in &headings {
            let side = cx.env.side(&cond, hdg, hold);
            let Some((q, t, _, pen)) = cx.step(p, &cond, lab.t + turn(side), hdg, hold, l, strict) else { continue };
            let Some(qc) = g.cell(q) else { continue };
            let h_nm = g.h_at(q);
            if !h_nm.is_finite() { continue; }
            if t > end_t { cut += 1; continue; }
            let h_nm = h_nm.max(gc_distance_nm(q, cx.end) * 0.97);
            let pen = f64::from(lab.pen) + pen;
            let f = t - cx.dep_h + pen + cx.par.weight * h_nm / cx.vmax;
            let ql = cx.leg_len(q);
            let key = (cx.key(q, ql), bucket(t));
            if cells.get(&key).is_some_and(|c| c.0 <= f) { continue; }
            // a later hour of the same place counts only within WAIT_WINDOW_H
            if bucketed && first.get(&key.0).is_some_and(|&b| f > b + WAIT_WINDOW_H) { continue; }
            match mode {
                Mode::Sketch => if !hint_clear(cx, p, q) { continue },
                Mode::Refine { corridor, chart, exact_near, .. } => {
                    if !corridor[qc].is_finite() { continue; }
                    // what is already known to be shut is not kept
                    if !(*exact_near > 0.0 && near_end(p, *exact_near)) && matches!(chart.leg(&[p, q], None, &trust), Leg::Closed { .. }) { continue; }
                }
            }
            let id = labels.len() as u32;
            labels.push(Label { at: q, t, parent: idx, key, len: ql as f32, pen: pen as f32, side, is_end: false });
            cells.insert(key, (f, id));
            if bucketed { let b = first.entry(key.0).or_insert(f); *b = b.min(f); }
            heap.push(Reverse((f.to_bits(), id)));
        }
    }
    st.labels += labels.len() as u64;
    st.cut += cut;
    st.short_nm = best_left;
    if matches!(out, Out::None) {
        *seen = vec![false; g.cols * g.rows];
        for l in &labels { if let Some(i) = g.cell(l.at) { seen[i] = true; } }
    }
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
    pub trust: Trust,
    pub gate_s: f64,
    pub waits: Vec<f64>,
    pub polish_s: f64,
    /// referee hours before and after polishing
    pub unpolished_h: f64,
    pub polished_h: f64,
    pub tacks: u32,
    pub cut: u32,
    pub untacked: u32,
    pub tack_s: f64,
}

impl Result_ {
    fn empty() -> Result_ { Result_ { tacks: 0, cut: 0, untacked: 0, tack_s: 0.0, trust: Trust::default(), gate_s: 0.0, waits: vec![], polish_s: 0.0, unpolished_h: f64::NAN, polished_h: f64::NAN, route: None, arrival_h: f64::NAN, rounds: 0, stats: Stats::default(), note: String::new(), sketch: vec![], sketch_h: f64::NAN, corridor_nm: vec![], res: 0.0, prove_failures: 0, log: vec![] } }
}

#[allow(clippy::too_many_arguments)]
pub fn route(world: &World, env: Env, vmax: f64, host: &Host, chart: &mut ChartMap, start: LatLon, end: LatLon, dep_h: f64, par: Params) -> Result_ {
    let mut out = if par.straight { Result_ { route: Some(vec![start, end]), waits: vec![0.0; 2], ..Result_::empty() } }
        else { rounds(world, env, true, vmax, host, chart, start, end, dep_h, par) };
    let mut hard = true;
    if out.route.is_none() && env.limited() && host.t0.get().elapsed().as_secs_f64() < GIVE_UP_S {
        let first = out.note.clone();
        let hard_stats = out.stats;
        let log = std::mem::take(&mut out.log);
        out = rounds(world, env, false, vmax, host, chart, start, end, dep_h, par);
        out.stats.labels += hard_stats.labels;
        out.stats.popped += hard_stats.popped;
        out.log.splice(0..0, log);
        hard = false;
        if out.route.is_some() { out.note = format!("no route under the limit ({first})"); }
    }
    if par.polish && let Some(route) = out.route.clone() {
        let t = std::time::Instant::now();
        let before = referee(&route, &out.waits, dep_h, &env);
        out.unpolished_h = before.arrival_h;
        out.polished_h = before.arrival_h;
        let mut banned = HashSet::new();
        for _ in 0..6 {
            let Some((pts, waits)) = crate::polish::polish(&env, hard, vmax, host, chart, &out.trust, &route, &out.waits, dep_h, &banned) else { break };
            let after = referee(&pts, &waits, dep_h, &env);
            // never anything worse than what came in
            let better = if hard { after.arrival_h < before.arrival_h && after.over_h <= before.over_h + 1e-6 } else { after.arrival_h + 5.0 * after.over_h < before.arrival_h + 5.0 * before.over_h };
            if !better { break; }
            let segs: Vec<p::ChartSegment> = pts.windows(2).map(|w| p::ChartSegment { from: ll(w[0]), to: ll(w[1]) }).collect();
            let Some(res) = host.check(&segs) else { break };
            for r in &res {
                if matches!(r.class, p::SegmentClass::Land | p::SegmentClass::Shallow) && let Some(a) = r.first_fail { chart.ask_around(host, LatLon { lat_deg: a.lat_deg, lon_deg: a.lon_deg }); }
            }
            let bad: Vec<_> = res.iter().zip(pts.windows(2)).filter(|(r, _)| matches!(r.class, p::SegmentClass::Land | p::SegmentClass::Shallow)).map(|(_, w)| crate::polish::leg_key(w[0], w[1])).collect();
            if bad.is_empty() {
                out.polished_h = after.arrival_h;
                out.arrival_h = after.arrival_h;
                out.route = Some(pts);
                out.waits = waits;
                break;
            }
            out.log.push(format!("polish: proof failed on {} legs, again without them", bad.len()));
            banned.extend(bad);
        }
        out.polish_s = t.elapsed().as_secs_f64();
    }
    if par.tack && let Some(route) = out.route.clone() {
        let t = std::time::Instant::now();
        let done = crate::tack::pass(&env, host, chart, &out.trust, &route, &out.waits, dep_h);
        out.tacks = done.tacks;
        out.cut = done.cut;
        out.untacked = done.untacked;
        out.arrival_h = referee(&done.route, &done.waits, dep_h, &env).arrival_h;
        out.route = Some(done.route);
        out.waits = done.waits;
        out.tack_s = t.elapsed().as_secs_f64();
    }
    out
}

#[allow(clippy::too_many_arguments)]
fn rounds(world: &World, env: Env, hard: bool, vmax: f64, host: &Host, chart: &mut ChartMap, start: LatLon, end: LatLon, dep_h: f64, par: Params) -> Result_ {
    let wind = env.wind;
    let passage = gc_distance_nm(start, end);
    let mut out = Result_::empty();
    let mut grow = 1.0;
    let mut grid = Grid::new(world, start, end, grow);
    let mut lmax_s = passage / par.sketch_div;
    let lmax_r = passage / par.refine_div;
    let mut dirty = true;
    let mut width = 0.0;
    let mut sketch: Option<Found> = None;
    let mut best: Option<Found> = None;
    let mut exact_near = 0.0;
    let mut coast = par.coast_lmin.max(par.lmin);
    // hint cells the gate shut (their centres: the grid can be rebuilt)
    let mut gated: Vec<LatLon> = Vec::new();
    let mut gate_on = par.gate;
    let mut trust = Trust::default();
    while out.rounds < 8 {
        out.rounds += 1;
        if host.t0.get().elapsed().as_secs_f64() > GIVE_UP_S { out.note = "gave up after 15 min".into(); break; }
        if dirty {
            // sketch, on a bigger box if the hint has no way, until the gate lets it by
            loop {
                grid.update(start, end, (2.5 * lmax_s).max(30.0));
                for &c in &gated { if let Some(i) = grid.cell(c) && grid.land[i] == 0 { grid.land[i] = 2; } }
                if !gated.is_empty() { grid.update(start, end, (2.5 * lmax_s).max(30.0)); }
                trust = grid.trust(par.trust_nm);
                let lmin = lmax_s.min(grid.cell_nm() * 0.5).max(par.lmin);
                let cx = Ctx { grid: &grid, env, wind, hard, start, end, dep_h, vmax, par, lmax: lmax_s.max(lmin), lmin, coast: lmin, head_step: 10.0, trust: &trust, other: grid.bytes() + chart.bytes() };
                let cut = out.stats.cut;
                match search(&cx, &mut Mode::Sketch, &mut out.stats, &mut vec![]) {
                    Out::Found(f) => {
                        if gate_on && out.gate_s < 120.0 {
                            let t = std::time::Instant::now();
                            let shut = crate::gate::gate(&grid, chart, host, &f.route, 0, start, end, &mut out.log);
                            out.gate_s += t.elapsed().as_secs_f64();
                            if !shut.is_empty() { gated.extend(shut.iter().map(|&i| grid.centre(i))); continue; }
                        }
                        sketch = Some(f);
                        break;
                    }
                    _ if out.stats.mem_full => { sketch = None; break; }
                    // no bigger box helps a forecast that is too short
                    _ if out.stats.cut > cut => { sketch = None; break; }
                    _ if !gated.is_empty() => {
                        out.log.push(format!("gate: no sketch with {} cells shut; opening them again", gated.len()));
                        for &c in &gated { if let Some(i) = grid.cell(c) { grid.land[i] = 0; } }
                        gated.clear();
                        gate_on = false;
                    }
                    _ if grow < if hard && env.limited() { 2.0 } else { 4.0 } => { grow *= 2.0; grid = Grid::new(world, start, end, grow); }
                    _ if lmax_s > passage / if hard && env.limited() { 80.0 } else { 320.0 } => { lmax_s /= 4.0; }
                    _ => { sketch = None; break; }
                }
            }
            dirty = false;
        }
        let Some(sk) = &sketch else { out.note = if out.stats.mem_full { "memory limit (160 MiB) in the sketch".into() } else if out.stats.cut > 0 { format!("forecast ended {:.0} nm short", out.stats.short_nm) } else { format!("no sketch; nearest {:.1} nm", out.stats.short_nm) }; break };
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
        let mut reached = Vec::new();
        let found = {
            let cx = Ctx { grid: &grid, env, wind, hard, start, end, dep_h, vmax, par, lmax: lmax_r.max(par.lmin), lmin: par.lmin, coast, head_step: 5.0, trust: &trust, other: grid.bytes() + corridor.len() * 4 };
            let mut mode = Mode::Refine { corridor: &corridor, chart, host, exact_near, rejected: &mut rejected, accepted: &mut accepted };
            search(&cx, &mut mode, &mut out.stats, &mut reached)
        };
        let mut none = false;
        let widen;
        match found {
            Out::GaveUp => { out.note = if out.stats.mem_full { "memory limit (160 MiB) in refine".into() } else { "gave up after 15 min".into() }; break; }
            Out::None => { none = true; widen = true; out.log.push(format!("r{}: none, nearest {:.1} nm, W {:.1}", out.rounds, out.stats.short_nm, width)); }
            Out::Found(f) => {
                // PROVE
                let segs: Vec<p::ChartSegment> = f.route.windows(2).map(|w| p::ChartSegment { from: ll(w[0]), to: ll(w[1]) }).collect();
                let Some(res) = host.check(&segs) else { out.note = "gave up proving".into(); break };
                let bad: Vec<_> = res.iter().zip(&segs).filter(|(r, _)| matches!(r.class, p::SegmentClass::Land | p::SegmentClass::Shallow)).collect();
                if !bad.is_empty() {
                    out.prove_failures += bad.len() as u32;
                    let mut asked = 0;
                    for (r, s) in &bad {
                        let at = r.first_fail.unwrap_or(s.from);
                        let at = LatLon { lat_deg: at.lat_deg, lon_deg: at.lon_deg };
                        // far from land the charts were not asked: ask now, same sketch
                        let n = chart.ask_around(host, at);
                        asked += n;
                        if n > 0 { continue; }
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
                    out.log.push(format!("r{}: prove failed on {} legs, {asked} unasked blocks asked", out.rounds, bad.len()));
                    // a new sketch only where the charts had already been asked
                    if asked == 0 { dirty = true; }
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
        let mut widen = widen;
        if none && gate_on && out.gate_s < 120.0 && !reached.is_empty() {
            let pts = crate::gate::samples(&sk.route, 0.2);
            let near = |p: LatLon| grid.cell(p).is_some_and(|i| {
                let (r, c) = ((i / grid.cols) as i64, (i % grid.cols) as i64);
                (-3..=3).any(|dr| (-3..=3).any(|dc| { let (y, x) = (r + dr, c + dc); y >= 0 && x >= 0 && (y as usize) < grid.rows && (x as usize) < grid.cols && reached[y as usize * grid.cols + x as usize] }))
            });
            let k = pts.iter().rposition(|&p| near(p)).unwrap_or(0);
            if k + 1 < pts.len() {
                let t = std::time::Instant::now();
                let shut = crate::gate::gate(&grid, chart, host, &sk.route, k, start, end, &mut out.log);
                out.gate_s += t.elapsed().as_secs_f64();
                out.log.push(format!("r{}: reached sketch point {k} of {}; gate shut {}", out.rounds, pts.len(), shut.len()));
                if !shut.is_empty() { gated.extend(shut.iter().map(|&i| grid.centre(i))); dirty = true; widen = false; }
            }
        }
        // no way found: let the steps near closed water get shorter again
        if none { coast = (coast / 2.0).max(par.lmin); }
        if widen { width *= 2.0; }
    }
    out.trust = trust;
    if let Some(b) = best {
        out.arrival_h = b.real_h;
        out.waits = b.waits;
        out.route = Some(b.route);
    } else if out.note.is_empty() {
        out.note = if out.stats.cut > 0 { format!("forecast ended {:.0} nm short", out.stats.short_nm) } else { format!("no route, nearest {:.1} nm", out.stats.short_nm) };
    }
    out
}
