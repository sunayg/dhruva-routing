// SPDX-License-Identifier: GPL-3.0-or-later
//! ChartQuery behind what the app enforces.
use dhruva_engine::plugins::chart_query::{ChartData, ChartQuery, Limits};
use dhruva_plugin_protocol as p;
use dhruva_plugin_sdk::dhruva::plugin::{chart_query as w, types as t};
use routing_plugin::{chart::ChartCalls, job};
use std::cell::Cell;
use std::sync::Arc;
use std::time::{Duration, Instant};

pub const GIVE_UP_S: f64 = 900.0;

#[derive(Clone, Copy, Default)]
pub struct Counts {
    pub check_calls: u64,
    pub segments: u64,
    pub mask_calls: u64,
    pub mask_cells: u64,
    pub busy: u64,
    pub refused: u64,
    pub chart_s: f64,
    pub wait_s: f64,
    pub tiles: u64,
}
impl Counts {
    pub fn since(self, a: Counts) -> Counts {
        Counts {
            check_calls: self.check_calls - a.check_calls, segments: self.segments - a.segments,
            mask_calls: self.mask_calls - a.mask_calls, mask_cells: self.mask_cells - a.mask_cells,
            busy: self.busy - a.busy, refused: self.refused - a.refused,
            chart_s: self.chart_s - a.chart_s, wait_s: self.wait_s - a.wait_s, tiles: self.tiles - a.tiles,
        }
    }
}

pub struct Host {
    q: ChartQuery,
    pub t0: Cell<Instant>,
    win: Cell<(Instant, u32)>,
    c: Cell<Counts>,
}

pub const OPTS: p::ChartOptions = p::ChartOptions { min_depth_m: 5.0, clearance_m: 185.2 };

impl Host {
    pub fn new(data: Arc<dyn ChartData>) -> Host {
        Host { q: ChartQuery::with_limits(data, Limits::default()), t0: Cell::new(Instant::now()), win: Cell::new((Instant::now(), 0)), c: Cell::new(Counts::default()) }
    }
    pub fn counts(&self) -> Counts {
        let mut c = self.c.get();
        c.tiles = self.q.tiles_built();
        c
    }
    fn upd(&self, f: impl FnOnce(&mut Counts)) { let mut c = self.c.get(); f(&mut c); self.c.set(c) }
    pub fn sleep(&self, d: Duration) {
        let t = Instant::now();
        std::thread::sleep(d);
        self.upd(|c| c.wait_s += t.elapsed().as_secs_f64());
    }
    /// 100 calls a second in total; a refused call waits 20 ms.
    fn rate(&self) {
        loop {
            let (s, n) = self.win.get();
            if s.elapsed() >= Duration::from_secs(1) { self.win.set((Instant::now(), 1)); return; }
            if n < 100 { self.win.set((s, n + 1)); return; }
            self.upd(|c| c.refused += 1);
            self.sleep(Duration::from_millis(20));
        }
    }
    fn timed<T>(&self, f: impl FnOnce() -> Result<T, p::HostError>) -> Result<T, p::HostError> {
        self.rate();
        let t = Instant::now();
        let r = f();
        let busy = matches!(r, Err(p::HostError::Busy));
        self.upd(|c| { c.chart_s += t.elapsed().as_secs_f64(); if busy { c.busy += 1 } });
        r
    }
    pub fn check_once(&self, s: &[p::ChartSegment]) -> Result<Vec<p::SegmentResult>, p::HostError> {
        self.upd(|c| { c.check_calls += 1; c.segments += s.len() as u64 });
        self.timed(|| self.q.check_segments(s, &OPTS))
    }
    pub fn mask_once(&self, a: &p::MaskArea, cell: f64) -> Result<p::SafetyGrid, p::HostError> {
        self.upd(|c| c.mask_calls += 1);
        let r = self.timed(|| self.q.safety_mask(a, cell, &OPTS));
        if let Ok(g) = &r { self.upd(|c| c.mask_cells += u64::from(g.columns) * u64::from(g.rows)) }
        r
    }
    /// Busy: wait with a growing pause and ask again (smaller batches).
    pub fn check(&self, s: &[p::ChartSegment]) -> Option<Vec<p::SegmentResult>> {
        let mut out = Vec::new();
        let (mut i, mut batch, mut pause) = (0, s.len().min(10_000).max(1), 10u64);
        while i < s.len() {
            if self.t0.get().elapsed().as_secs_f64() > GIVE_UP_S { return None; }
            let end = (i + batch).min(s.len());
            match self.check_once(&s[i..end]) {
                Ok(r) => { out.extend(r); i = end; pause = 10; }
                Err(p::HostError::Busy) => { self.sleep(Duration::from_millis(pause)); pause = (pause * 2).min(500); batch = (batch / 2).max(1); }
                Err(e) => panic!("check_segments: {e:?}"),
            }
        }
        Some(out)
    }
    pub fn mask(&self, a: &p::MaskArea, cell: f64) -> Option<p::SafetyGrid> {
        let mut pause = 10u64;
        loop {
            if self.t0.get().elapsed().as_secs_f64() > GIVE_UP_S { return None; }
            match self.mask_once(a, cell) {
                Ok(g) => return Some(g),
                Err(p::HostError::Busy) => { self.sleep(Duration::from_millis(pause)); pause = (pause * 2).min(500); }
                Err(e) => panic!("safety_mask: {e:?}"),
            }
        }
    }
}

fn pt(a: t::LatLon) -> p::LatLon { p::LatLon { lat_deg: a.lat_deg, lon_deg: a.lon_deg } }
fn err(e: p::HostError) -> t::HostError {
    match e { p::HostError::Busy => t::HostError::Busy, p::HostError::TooLarge => t::HostError::TooLarge, e => t::HostError::Failed(format!("{e:?}")) }
}

impl ChartCalls for Host {
    fn check_segments(&self, s: &[w::Segment], _: &w::CheckOptions) -> Result<Vec<w::SegmentResult>, t::HostError> {
        let s: Vec<_> = s.iter().map(|s| p::ChartSegment { from: pt(s.from), to: pt(s.to) }).collect();
        let r = self.check_once(&s).map_err(err)?;
        Ok(r.into_iter().map(|r| w::SegmentResult {
            class: match r.class { p::SegmentClass::Land => w::SegmentClass::Land, p::SegmentClass::Shallow => w::SegmentClass::Shallow,
                p::SegmentClass::Unknown => w::SegmentClass::Unknown, p::SegmentClass::Clear => w::SegmentClass::Clear },
            first_fail: r.first_fail.map(|a| t::LatLon { lat_deg: a.lat_deg, lon_deg: a.lon_deg }), base_map_only: r.base_map_only }).collect())
    }
    fn safety_mask(&self, a: w::MaskArea, cell_deg: f64, _: &w::CheckOptions) -> Result<w::SafetyGrid, t::HostError> {
        let b = p::MaskArea { south_deg: a.south_deg, west_deg: a.west_deg, north_deg: a.north_deg, east_deg: a.east_deg };
        let g = self.mask_once(&b, cell_deg).map_err(err)?;
        Ok(w::SafetyGrid { area: a, cell_deg: g.cell_deg, columns: g.columns, rows: g.rows, cells: g.cells })
    }
    fn safety_depth_m(&self) -> Result<f64, t::HostError> { Ok(5.0) }
}
impl job::JobIo for Host {
    fn cancelled(&self) -> bool { self.t0.get().elapsed().as_secs_f64() > GIVE_UP_S }
    fn report(&self, _: Option<f32>, _: &str) {}
    fn elapsed_s(&self) -> f64 { self.t0.get().elapsed().as_secs_f64() }
    fn sleep_ms(&self, ms: u64) { self.sleep(Duration::from_millis(ms)) }
}
