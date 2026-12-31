// SPDX-License-Identifier: GPL-3.0-or-later
//! What `safety_mask` has said so far, asked block by block.
use crate::host::Host;
use dhruva_plugin_protocol::MaskArea;
use isochrone::geo::{LatLon, gc_destination, gc_inverse};
use crate::fast::FastMap;
use std::collections::HashSet;

pub const CHECK: u8 = 0;
pub const LAND: u8 = 1;
pub const OPEN: u8 = 2;
pub const UNCH: u8 = 3;

#[derive(Default)]
pub struct ChartMap {
    /// 0.01 degree cells in 0.25 degree blocks (25 x 25), row 0 south.
    pub coarse: FastMap<(i32, i32), Box<[u8]>>,
    /// 0.001 degree cells in 0.05 degree blocks (50 x 50).
    pub fine: FastMap<(i32, i32), Box<[u8]>>,
    pub trusted: u64,
    /// coarse blocks taken as open without asking
    pub unasked: HashSet<(i32, i32)>,
}

#[derive(Clone, Copy, PartialEq)]
pub enum Leg { Open, Closed { at: LatLon, land: bool }, GaveUp }

/// The cells a straight piece crosses, in cell units, with the part of it in each.
fn dda(x0: f64, y0: f64, x1: f64, y1: f64, mut f: impl FnMut(i32, i32, f64, f64) -> bool) -> bool {
    let (mut ix, mut iy) = (x0.floor() as i32, y0.floor() as i32);
    let (dx, dy) = (x1 - x0, y1 - y0);
    let sx = if dx > 0.0 { 1 } else { -1 };
    let sy = if dy > 0.0 { 1 } else { -1 };
    let tdx = if dx == 0.0 { f64::INFINITY } else { (1.0 / dx).abs() };
    let tdy = if dy == 0.0 { f64::INFINITY } else { (1.0 / dy).abs() };
    let mut tx = if dx > 0.0 { (f64::from(ix + 1) - x0) * tdx } else if dx < 0.0 { (x0 - f64::from(ix)) * tdx } else { f64::INFINITY };
    let mut ty = if dy > 0.0 { (f64::from(iy + 1) - y0) * tdy } else if dy < 0.0 { (y0 - f64::from(iy)) * tdy } else { f64::INFINITY };
    let mut t = 0.0;
    loop {
        let next = tx.min(ty).min(1.0);
        if !f(ix, iy, t, next) { return false; }
        if next >= 1.0 { return true; }
        t = next;
        if tx < ty { ix += sx; tx += tdx } else { iy += sy; ty += tdy }
    }
}

/// The great circle as points at most 3 nm apart.
pub fn arc(a: LatLon, b: LatLon) -> Vec<LatLon> {
    let (brg, d) = gc_inverse(a, b);
    let n = (d / 3.0).ceil().max(1.0) as usize;
    let mut v = vec![a];
    for k in 1..n { v.push(gc_destination(a, brg, d * k as f64 / n as f64)); }
    v.push(b);
    v
}

impl ChartMap {
    pub fn bytes(&self) -> usize { self.coarse.len() * (625 + 40) + self.fine.len() * (2500 + 40) }

    fn block(host: &Host, bx: i32, by: i32, n: usize, cell: f64) -> Option<Box<[u8]>> {
        let side = n as f64 * cell;
        let a = MaskArea {
            south_deg: f64::from(by) * side - cell / 4.0,
            west_deg: f64::from(bx) * side,
            north_deg: f64::from(by + 1) * side,
            east_deg: f64::from(bx + 1) * side + cell / 4.0,
        };
        let g = host.mask(&a, cell)?;
        let mut out = vec![CHECK; n * n].into_boxed_slice();
        for r in 0..n.min(g.rows as usize) {
            for c in 0..n.min(g.columns as usize) {
                let i = r * g.columns as usize + c;
                out[(n - 1 - r) * n + c] = (g.cells[i / 4] >> ((i % 4) * 2)) & 3;
            }
        }
        Some(out)
    }

    /// Is the leg (its arc) over open cells? With no host, unasked blocks pass.
    /// `trust` answers for a coarse block that need not be asked.
    pub fn leg(&mut self, pts: &[LatLon], host: Option<&Host>, trust: &dyn Fn(f64, f64) -> bool) -> Leg {
        let mut out = Leg::Open;
        for s in pts.windows(2) {
            let (a, b) = (s[0], s[1]);
            let at = |t: f64| LatLon { lat_deg: a.lat_deg + (b.lat_deg - a.lat_deg) * t, lon_deg: a.lon_deg + (b.lon_deg - a.lon_deg) * t };
            let ok = dda(a.lon_deg * 100.0, a.lat_deg * 100.0, b.lon_deg * 100.0, b.lat_deg * 100.0, |ix, iy, t0, t1| {
                let key = (ix.div_euclid(25), iy.div_euclid(25));
                if !self.coarse.contains_key(&key) {
                    let Some(h) = host else { return true };
                    let block = if trust((f64::from(key.1) + 0.5) * 0.25, (f64::from(key.0) + 0.5) * 0.25) {
                        self.trusted += 1;
                        self.unasked.insert(key);
                        vec![OPEN; 625].into_boxed_slice()
                    } else {
                        match Self::block(h, key.0, key.1, 25, 0.01) { Some(b) => b, None => { out = Leg::GaveUp; return false } }
                    };
                    self.coarse.insert(key, block);
                }
                match self.coarse[&key][(iy.rem_euclid(25) * 25 + ix.rem_euclid(25)) as usize] {
                    OPEN | UNCH => true,
                    LAND => { out = Leg::Closed { at: at((t0 + t1) / 2.0), land: true }; false }
                    _ => {
                        let (p, q) = (at(t0), at(t1));
                        dda(p.lon_deg * 1000.0, p.lat_deg * 1000.0, q.lon_deg * 1000.0, q.lat_deg * 1000.0, |fx, fy, u0, u1| {
                            // only the cells inside this coarse cell (rounding at its edge)
                            let k = (fx.div_euclid(50), fy.div_euclid(50));
                            if !self.fine.contains_key(&k) {
                                let Some(h) = host else { return true };
                                match Self::block(h, k.0, k.1, 50, 0.001) { Some(b) => { self.fine.insert(k, b); } None => { out = Leg::GaveUp; return false } }
                            }
                            match self.fine[&k][(fy.rem_euclid(50) * 50 + fx.rem_euclid(50)) as usize] {
                                OPEN | UNCH => true,
                                v => { out = Leg::Closed { at: at(t0 + (t1 - t0) * (u0 + u1) / 2.0), land: v == LAND }; false }
                            }
                        })
                    }
                }
            });
            if !ok { break; }
        }
        out
    }

    /// The 0.01 cell, asking its block if need be. None: gave up.
    pub fn coarse_at(&mut self, host: &Host, trust: &dyn Fn(f64, f64) -> bool, ix: i32, iy: i32) -> Option<u8> {
        let key = (ix.div_euclid(25), iy.div_euclid(25));
        if !self.coarse.contains_key(&key) {
            let block = if trust((f64::from(key.1) + 0.5) * 0.25, (f64::from(key.0) + 0.5) * 0.25) {
                self.trusted += 1;
                self.unasked.insert(key);
                vec![OPEN; 625].into_boxed_slice()
            } else {
                Self::block(host, key.0, key.1, 25, 0.01)?
            };
            self.coarse.insert(key, block);
        }
        Some(self.coarse[&key][(iy.rem_euclid(25) * 25 + ix.rem_euclid(25)) as usize])
    }
    /// The 0.001 cell.
    pub fn fine_at(&mut self, host: &Host, fx: i32, fy: i32) -> Option<u8> {
        let k = (fx.div_euclid(50), fy.div_euclid(50));
        if !self.fine.contains_key(&k) { let b = Self::block(host, k.0, k.1, 50, 0.001)?; self.fine.insert(k, b); }
        Some(self.fine[&k][(fy.rem_euclid(50) * 50 + fx.rem_euclid(50)) as usize])
    }
    /// Ask for real the blocks round a place that were only taken as open.
    /// How many there were.
    pub fn ask_around(&mut self, host: &Host, at: LatLon) -> usize {
        let (bx, by) = ((at.lon_deg * 4.0).floor() as i32, (at.lat_deg * 4.0).floor() as i32);
        let mut n = 0;
        for x in bx - 1..=bx + 1 {
            for y in by - 1..=by + 1 {
                n += usize::from(self.ask_if_unasked(host, (x, y)));
            }
        }
        n
    }

    pub fn ask_if_unasked(&mut self, host: &Host, k: (i32, i32)) -> bool {
        if self.unasked.contains(&k) && let Some(b) = Self::block(host, k.0, k.1, 25, 0.01) {
            self.coarse.insert(k, b);
            self.unasked.remove(&k);
            return true;
        }
        false
    }
    /// 0.01 cell known to hold no open water at all.
    pub fn shut(&self, ix: i32, iy: i32) -> bool {
        let Some(b) = self.coarse.get(&(ix.div_euclid(25), iy.div_euclid(25))) else { return false };
        match b[(iy.rem_euclid(25) * 25 + ix.rem_euclid(25)) as usize] {
            LAND => true,
            CHECK => {
                // the 100 fine cells of it
                let Some(f) = self.fine.get(&(ix.div_euclid(5), iy.div_euclid(5))) else { return false };
                let (ox, oy) = (ix.rem_euclid(5) * 10, iy.rem_euclid(5) * 10);
                (0..100).all(|k| { let v = f[((oy + k / 10) * 50 + ox + k % 10) as usize]; v != OPEN && v != UNCH })
            }
            _ => false,
        }
    }
}
