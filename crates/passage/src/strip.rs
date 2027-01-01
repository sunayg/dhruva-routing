// SPDX-License-Identifier: GPL-3.0-or-later
//! The chart's safety mask, read a block at a time where a leg goes.
//!
//! This is a guide for the search. It never has the last word: every route
//! is checked leg by leg with [`Chart::exact`].
//!
//! Blocks lie on fixed lines of the globe: 0.25° of 0.01° cells, and where
//! such a cell says `check`, 0.05° of 0.001° cells. Each is one request, and
//! so one `safety-mask` call of the plugin, which the app keeps and gives
//! back to anyone who asks for the same again.

use crate::{HintGrid, Stop};
use isochrone::geo::{LatLon, gc_distance_nm};
use isochrone::hazards::{
    Cell, CheckOptions, Hazards, MaskRequest, Segment, SegmentCheck, SegmentClass,
};
use isochrone::mask::Mask;
use libm::{atan2, ceil, cos, floor, hypot, sin, sqrt, tan};
use std::cell::RefCell;
use std::collections::{BTreeMap, BTreeSet, HashMap, VecDeque};

/// Nautical miles in a degree of latitude.
const NM_PER_DEG: f64 = 60.0;
/// The most [`BlockCache`] holds.
const CACHE_BYTES: u64 = 32 << 20;
/// What a kept block takes beside its cells.
const ENTRY_BYTES: u64 = 200;
/// The most blocks one [`Chart`] holds itself; past it they are dropped.
const CHART_BYTES: u64 = 16 << 20;
/// A block is dropped by `forget_near` when the place is this near it.
const FORGET_DEG: f64 = 0.25;
/// Near the start or the end the exact check may open a cell that the mask
/// leaves in doubt.
pub(crate) const END_NM: f64 = 1.0;
/// Farther than this from hint land, and a block more, nothing is read.
const FAR_NM: f64 = 12.0;
/// A leg is widened by this much when its cells are counted (about 2 m), so
/// that a cell it cuts at a corner is not missed.
const WIDEN_DEG: f64 = 2e-5;
/// Fewer thin cells in doubt than this in a block are a rock, not an edge.
const LEAST_EDGE: usize = 8;
/// The most exact answers one [`Chart`] keeps; past it they are dropped.
const MOST_ASKED: usize = 50_000;
/// What a kept answer takes: the leg, the answer and the table round them.
const ASKED_BYTES: u64 = (size_of::<[u64; 4]>() + size_of::<SegmentCheck>() + 16) as u64;
/// No leg is followed nearer the poles than this.
const MOST_LAT_DEG: f64 = 85.0;
/// A leg is cut into no more pieces than this.
const MOST_PIECES: f64 = 20_000.0;

// ------------------------------------------------------------ the cache ----

/// Blocks the charts have answered, kept across leaving times and routes of
/// one job. Bounded; the oldest go out first.
pub struct BlockCache(RefCell<Kept>);

type Key = [u64; 7];

struct Kept {
    map: BTreeMap<Key, Mask>,
    order: VecDeque<Key>,
    bytes: u64,
    limit: u64,
}

/// Everything in a request that changes the answer: the box, the cell size
/// and the options. The passage only says what to answer first.
fn key(q: &MaskRequest) -> Key {
    [
        q.south_deg,
        q.west_deg,
        q.north_deg,
        q.east_deg,
        q.cell_deg,
        q.options.min_depth_m,
        q.options.clearance_m,
    ]
    .map(f64::to_bits)
}

impl Default for BlockCache {
    fn default() -> Self {
        Self::new()
    }
}

impl BlockCache {
    pub fn new() -> BlockCache {
        Self::with_limit(CACHE_BYTES)
    }

    pub fn with_limit(bytes: u64) -> BlockCache {
        BlockCache(RefCell::new(Kept {
            map: BTreeMap::new(),
            order: VecDeque::new(),
            bytes: 0,
            limit: bytes,
        }))
    }

    /// Drop the blocks at and round a place: the charts there are to be read
    /// again. Call [`Chart::forget_near`] too.
    pub fn forget_near(&self, at: LatLon) {
        let mut k = self.0.borrow_mut();
        let Kept {
            map, order, bytes, ..
        } = &mut *k;
        map.retain(|key, mask| {
            let [south, west, north, east] = [0, 1, 2, 3].map(|i| f64::from_bits(key[i]));
            let width = (east - west).rem_euclid(360.0) + 2.0 * FORGET_DEG;
            let near = at.lat_deg >= south - FORGET_DEG
                && at.lat_deg <= north + FORGET_DEG
                && (at.lon_deg - west + FORGET_DEG).rem_euclid(360.0) <= width;
            if near {
                *bytes -= mask.bytes() + ENTRY_BYTES;
            }
            !near
        });
        order.retain(|key| map.contains_key(key));
    }

    /// The memory the kept blocks hold.
    pub fn bytes(&self) -> u64 {
        self.0.borrow().bytes
    }

    fn get(&self, key: &Key) -> Option<Mask> {
        self.0.borrow().map.get(key).cloned()
    }

    fn keep(&self, key: Key, mask: &Mask) {
        let mut k = self.0.borrow_mut();
        let size = mask.bytes() + ENTRY_BYTES;
        if size > k.limit || k.map.contains_key(&key) {
            return;
        }
        while k.bytes + size > k.limit {
            let Some(old) = k.order.pop_front() else {
                break;
            };
            if let Some(m) = k.map.remove(&old) {
                k.bytes -= m.bytes() + ENTRY_BYTES;
            }
        }
        k.bytes += size;
        k.order.push_back(key);
        k.map.insert(key, mask.clone());
    }
}

/// The charts with their masks kept. Put it **under** wrappers such as a
/// mark's circles, so that what they close is not kept.
pub struct KeptBlocks<'a> {
    pub inner: &'a dyn Hazards,
    pub kept: &'a BlockCache,
}

impl Hazards for KeptBlocks<'_> {
    fn active(&self) -> bool {
        self.inner.active()
    }

    fn check_segments(&self, segments: &[Segment], options: &CheckOptions) -> Vec<SegmentCheck> {
        self.inner.check_segments(segments, options)
    }

    fn keeps_out(&self, segment: &Segment) -> bool {
        self.inner.keeps_out(segment)
    }

    fn mask(&self, request: &MaskRequest) -> Option<Mask> {
        let key = key(request);
        if let Some(m) = self.kept.get(&key) {
            return Some(m);
        }
        let mask = self.inner.mask(request)?;
        self.kept.keep(key, &mask);
        Some(mask)
    }

    fn safety_depth_m(&self) -> Option<f64> {
        self.inner.safety_depth_m()
    }
}

// ------------------------------------------------------------ the blocks ----

pub(crate) const OPEN: u8 = 0;
pub(crate) const LAND: u8 = 1;
pub(crate) const CHECK: u8 = 2;
pub(crate) const UNCHARTED: u8 = 3;
/// The charts did not answer for the block: the search may pass, and the
/// exact check decides.
pub(crate) const NOT_KNOWN: u8 = 4;

/// The two sizes of cell.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) struct Level {
    /// Cells in a degree.
    pub per: i64,
    /// Cells along a side of a block.
    pub side: i64,
}

pub(crate) const COARSE: Level = Level { per: 100, side: 25 };
pub(crate) const FINE: Level = Level {
    per: 1000,
    side: 50,
};
/// Fine cells along the side of a coarse one.
pub(crate) const SPLIT: i64 = FINE.per / COARSE.per;

/// A block: cells in a degree, then its column and row counted from 0° 0°.
type Id = (i64, i64, i64);

/// The block of a cell, and the cell's place in it. Columns go round.
fn place(level: Level, ix: i64, iy: i64) -> (Id, usize) {
    let half = 180 * level.per;
    let ix = (ix + half).rem_euclid(2 * half) - half;
    let id = (
        level.per,
        ix.div_euclid(level.side),
        iy.div_euclid(level.side),
    );
    let at = iy.rem_euclid(level.side) * level.side + ix.rem_euclid(level.side);
    (id, at as usize)
}

fn code(cells: &[u8], i: usize) -> u8 {
    (cells[i / 4] >> ((i % 4) * 2)) & 3
}

/// A block of the mask, 2 bits a cell, from whatever grid the charts
/// answered on: a cell they only partly call one thing is `check`.
fn pack(mask: &Mask, level: Level, id: Id) -> Box<[u8]> {
    let n = level.side;
    let mut out = vec![0u8; (n * n) as usize / 4 + 1];
    let cell = 1.0 / level.per as f64;
    let m = mask.cell_deg();
    let mut west = (id.1 * n) as f64 * cell - mask.west_deg();
    west = west.rem_euclid(360.0);
    if west > 360.0 - cell / 2.0 {
        west -= 360.0;
    }
    let south = (id.2 * n) as f64 * cell - mask.south_deg();
    // the mask's cells under one of ours, a hair inside its edges
    let under = |from: f64| {
        let first = floor(from / m + 1e-6);
        let last = floor((from + cell) / m - 1e-6);
        (first >= 0.0 && last >= first && last < 1e9).then_some((first as u32, last as u32))
    };
    for r in 0..n {
        let rows = under(south + r as f64 * cell);
        for c in 0..n {
            let mut seen = None;
            if let (Some((r0, r1)), Some((c0, c1))) = (rows, under(west + c as f64 * cell)) {
                'all: for y in r0..=r1 {
                    for x in c0..=c1 {
                        let v = match mask.get(x, y) {
                            Some(Cell::Open) => OPEN,
                            Some(Cell::Land) => LAND,
                            Some(Cell::OpenUncharted) => UNCHARTED,
                            Some(Cell::Check) | None => CHECK,
                        };
                        seen = match seen {
                            None => Some(v),
                            Some(s) if s == v => Some(v),
                            Some(OPEN | UNCHARTED) if v == OPEN || v == UNCHARTED => {
                                Some(UNCHARTED)
                            }
                            Some(_) => Some(CHECK),
                        };
                        if seen == Some(CHECK) {
                            break 'all;
                        }
                    }
                }
            }
            let i = (r * n + c) as usize;
            out[i / 4] |= seen.unwrap_or(CHECK) << ((i % 4) * 2);
        }
    }
    out.into_boxed_slice()
}

// ------------------------------------------------------------- the chart ----

/// What the blocks say of a leg.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum LegSays {
    Open,
    Shut {
        at: LatLon,
        land: bool,
    },
    /// Nothing known shuts it, but a block or the exact check would be
    /// needed, and asking was not allowed, or the charts did not answer.
    NotAsked,
}

/// The charts as one leg of one route sees them.
pub struct Chart<'a> {
    pub(crate) hazards: &'a dyn Hazards,
    pub(crate) options: CheckOptions,
    avoid_unknown: bool,
    ends: Option<(LatLon, LatLon)>,
    /// Some leg was refused, by the charts or a shape.
    refused: bool,
    index: HashMap<Id, u32>,
    blocks: Vec<Box<[u8]>>,
    /// The block last looked in.
    last: Option<(Id, u32)>,
    held_bytes: u64,
    /// Near an end, some water only the exact check could open.
    doubted: bool,
    /// Blocks asked for so far.
    reads: u64,
    /// Coarse blocks to read however far from land: something failed there.
    must_read: BTreeSet<(i64, i64)>,
    /// Exact answers for single legs, by [`leg_key`].
    asked: HashMap<[u64; 4], SegmentCheck>,
    /// The same charts asked for the anchoring depth.
    pub(crate) deep: Option<Box<Chart<'a>>>,
}

/// What a walk along a leg has found so far.
#[derive(Default)]
struct Walk {
    shut: Option<(LatLon, bool)>,
    /// A cell in doubt near an end: the exact check decides.
    doubt: Option<LatLon>,
    unread: bool,
    /// A cell of a block the charts did not answer.
    unknown: bool,
}

/// What the walk along a leg comes to: an answer, or a cell in doubt that the
/// exact check decides.
enum Walked {
    Says(LegSays),
    InDoubt(LatLon),
}

/// A leg to the bit.
fn leg_key(from: LatLon, to: LatLon) -> [u64; 4] {
    [from.lat_deg, from.lon_deg, to.lat_deg, to.lon_deg].map(f64::to_bits)
}

/// A straight piece in cells of one size, and the cells it touches, in the
/// order it goes: every one within `w` of it, corners counted. Stops when
/// `f` says so.
fn cells_touched(
    (x0, y0): (f64, f64),
    (x1, y1): (f64, f64),
    w: f64,
    f: &mut dyn FnMut(i64, i64) -> bool,
) -> bool {
    let (xlo, xhi) = (x0.min(x1), x0.max(x1));
    let (ylo, yhi) = (y0.min(y1), y0.max(y1));
    let (first, last) = (floor(xlo - w) as i64, floor(xhi + w) as i64);
    let mut col = if x1 >= x0 { first } else { last };
    loop {
        let (mut a, mut b) = (ylo, yhi);
        if first != last && xhi - xlo > 1e-12 {
            let y_at = |x: f64| y0 + (y1 - y0) * ((x.clamp(xlo, xhi) - x0) / (x1 - x0));
            let (p, q) = (y_at(col as f64 - w), y_at(col as f64 + 1.0 + w));
            (a, b) = (p.min(q), p.max(q));
        }
        let (low, high) = (floor(a - w) as i64, floor(b + w) as i64);
        let mut row = if y1 >= y0 { low } else { high };
        loop {
            if !f(col, row) {
                return false;
            }
            if row == if y1 >= y0 { high } else { low } {
                break;
            }
            row += if y1 >= y0 { 1 } else { -1 };
        }
        if col == if x1 >= x0 { last } else { first } {
            return true;
        }
        col += if x1 >= x0 { 1 } else { -1 };
    }
}

/// The place on the piece `a`→`b` (lon, lat) nearest the middle of a cell.
fn on_piece(a: (f64, f64), b: (f64, f64), level: Level, ix: i64, iy: i64) -> LatLon {
    let per = level.per as f64;
    let (cx, cy) = ((ix as f64 + 0.5) / per, (iy as f64 + 0.5) / per);
    let (dx, dy) = (b.0 - a.0, b.1 - a.1);
    let len2 = dx * dx + dy * dy;
    let t = if len2 > 0.0 {
        (((cx - a.0) * dx + (cy - a.1) * dy) / len2).clamp(0.0, 1.0)
    } else {
        0.0
    };
    LatLon {
        lat_deg: a.1 + t * dy,
        lon_deg: wrap(a.0 + t * dx),
    }
}

/// Into −180…180.
fn wrap(lon: f64) -> f64 {
    if (-180.0..=180.0).contains(&lon) {
        lon
    } else {
        (lon + 180.0).rem_euclid(360.0) - 180.0
    }
}

/// The great circle from `a` to `b` as straight pieces `(lon, lat)`, short
/// enough to lie within a metre of it. Longitudes run on past ±180. `None`:
/// the leg cannot be followed (not a number, too near a pole).
fn pieces(a: LatLon, b: LatLon, f: &mut dyn FnMut((f64, f64), (f64, f64)) -> bool) -> Option<()> {
    let good = |p: LatLon| p.lat_deg.abs() <= MOST_LAT_DEG && p.lon_deg.abs() <= 540.0;
    if !good(a) || !good(b) {
        return None;
    }
    let from = (wrap(a.lon_deg), a.lat_deg);
    let east = (b.lon_deg - a.lon_deg + 180.0).rem_euclid(360.0) - 180.0;
    let to = (from.0 + east, b.lat_deg);
    let mid = cos(((a.lat_deg + b.lat_deg) / 2.0).to_radians());
    let length = NM_PER_DEG * hypot(b.lat_deg - a.lat_deg, east * mid);
    // a piece of L nm lies L² tan(lat) / 8R from the great circle
    let high = (a.lat_deg.abs().max(b.lat_deg.abs()) + length / 120.0).min(MOST_LAT_DEG);
    let longest = sqrt(14.86 / tan(high.to_radians()).max(1e-3));
    let n = ceil(length / longest);
    if n.is_nan() || n > MOST_PIECES {
        return None;
    }
    if n <= 1.0 {
        f(from, to);
        return Some(());
    }
    let vector = |p: LatLon| {
        let (lat, lon) = (p.lat_deg.to_radians(), p.lon_deg.to_radians());
        [cos(lat) * cos(lon), cos(lat) * sin(lon), sin(lat)]
    };
    let (u, v) = (vector(a), vector(b));
    let n = n as u32;
    let mut before = from;
    for k in 1..=n {
        let next = if k == n {
            to
        } else {
            let t = f64::from(k) / f64::from(n);
            let p: [f64; 3] = core::array::from_fn(|i| u[i] + (v[i] - u[i]) * t);
            let flat = hypot(p[0], p[1]);
            let lat = atan2(p[2], flat).to_degrees();
            let lon = atan2(p[1], p[0]).to_degrees();
            if flat < 1e-9 || lat.abs() > MOST_LAT_DEG {
                return None;
            }
            let on = (lon - before.0 + 180.0).rem_euclid(360.0) - 180.0;
            (before.0 + on, lat)
        };
        if !f(before, next) {
            break;
        }
        before = next;
    }
    Some(())
}

impl<'a> Chart<'a> {
    pub fn new(hazards: &'a dyn Hazards, options: CheckOptions, avoid_unknown: bool) -> Chart<'a> {
        Chart {
            hazards,
            options,
            avoid_unknown,
            ends: None,
            refused: false,
            index: HashMap::new(),
            blocks: Vec::new(),
            last: None,
            held_bytes: 0,
            doubted: false,
            reads: 0,
            must_read: BTreeSet::new(),
            asked: HashMap::new(),
            deep: None,
        }
    }

    /// The trip's start and end: within 1 nm of them the exact check may
    /// open a cell the mask leaves in doubt.
    pub fn ends(&mut self, start: LatLon, end: LatLon) {
        self.ends = Some((start, end));
    }

    /// Does a shape known by geometry forbid the leg? No chart is called.
    pub(crate) fn keeps_out(&self, from: LatLon, to: LatLon) -> bool {
        self.hazards.keeps_out(&Segment { from, to })
    }

    /// May a leg be sailed, as far as the shapes and the mask say? With `ask` false the
    /// charts are not called: the answer is from the blocks held, else
    /// [`LegSays::NotAsked`].
    pub fn leg(&mut self, from: LatLon, to: LatLon, ask: bool) -> LegSays {
        let says = self.try_leg(from, to, ask).unwrap_or(LegSays::Shut {
            at: from,
            land: false,
        });
        self.refused |= matches!(says, LegSays::Shut { .. });
        says
    }

    /// Was there water in doubt near an end, where short steps may help?
    pub(crate) fn doubted(&self) -> bool {
        self.doubted
    }

    /// Has any leg been refused?
    pub(crate) fn refused(&self) -> bool {
        self.refused
    }

    /// What is said of refused legs goes back to what it was.
    pub(crate) fn set_refused(&mut self, refused: bool) {
        self.refused = refused;
    }

    /// Does the leg's answer hang on an exact check not yet made? With `ask`
    /// false no block is read.
    pub(crate) fn asks(&mut self, from: LatLon, to: LatLon, ask: bool) -> bool {
        matches!(self.walk_leg(from, to, ask), Walked::InDoubt(_))
            && !self.asked.contains_key(&leg_key(from, to))
    }

    /// Make the exact check of many legs in one call, and keep the answers
    /// for [`Chart::leg`]. Nothing is kept of a short answer: each leg is
    /// then asked alone.
    pub(crate) fn ask_all(&mut self, legs: &[Segment]) {
        if let Ok(answers) = self.exact(legs) {
            for (s, check) in legs.iter().zip(answers) {
                self.keep_answer(leg_key(s.from, s.to), check);
            }
        }
    }

    fn keep_answer(&mut self, key: [u64; 4], check: SegmentCheck) {
        if self.asked.len() >= MOST_ASKED {
            self.asked.clear();
        }
        self.asked.insert(key, check);
    }

    fn try_leg(&mut self, from: LatLon, to: LatLon, ask: bool) -> Result<LegSays, Stop> {
        let doubt = match self.walk_leg(from, to, ask) {
            Walked::Says(says) => return Ok(says),
            // the exact check would decide, and may not be asked
            Walked::InDoubt(_) if !ask => return Ok(LegSays::NotAsked),
            Walked::InDoubt(doubt) => doubt,
        };
        let key = leg_key(from, to);
        let check = match self.asked.get(&key) {
            Some(&check) => check,
            None => {
                let check = self.exact(&[Segment { from, to }])?[0];
                self.keep_answer(key, check);
                check
            }
        };
        crate::trace::count(|| format!("exact {:?}", check.class));
        Ok(match check.class {
            SegmentClass::Clear => LegSays::Open,
            SegmentClass::Unknown if !self.avoid_unknown => LegSays::Open,
            class => LegSays::Shut {
                at: check.first_failure.unwrap_or(doubt),
                land: class == SegmentClass::Land,
            },
        })
    }

    /// The shapes and the mask along a leg.
    fn walk_leg(&mut self, from: LatLon, to: LatLon, ask: bool) -> Walked {
        let shut_here = Walked::Says(LegSays::Shut {
            at: from,
            land: false,
        });
        if self.keeps_out(from, to) {
            return shut_here;
        }
        let mut walk = Walk::default();
        let active = self.hazards.active();
        let followed = pieces(from, to, &mut |a, b| {
            if !active {
                return true;
            }
            let scale = |p: (f64, f64), per: i64| (p.0 * per as f64, p.1 * per as f64);
            cells_touched(
                scale(a, COARSE.per),
                scale(b, COARSE.per),
                WIDEN_DEG * COARSE.per as f64,
                &mut |ix, iy| self.coarse_cell(&mut walk, a, b, ix, iy, ask),
            )
        });
        if followed.is_none() {
            return shut_here;
        }
        if let Some((at, land)) = walk.shut {
            return Walked::Says(LegSays::Shut { at, land });
        }
        if walk.unread {
            return Walked::Says(LegSays::NotAsked);
        }
        match walk.doubt {
            Some(doubt) => Walked::InDoubt(doubt),
            None if walk.unknown => Walked::Says(LegSays::NotAsked),
            None => Walked::Says(LegSays::Open),
        }
    }

    /// One coarse cell of a leg. False: the leg is shut, look no farther.
    fn coarse_cell(
        &mut self,
        walk: &mut Walk,
        a: (f64, f64),
        b: (f64, f64),
        ix: i64,
        iy: i64,
        ask: bool,
    ) -> bool {
        let shut = |walk: &mut Walk, level, x, y, land| {
            walk.shut = Some((on_piece(a, b, level, x, y), land));
            false
        };
        match self.cell(COARSE, ix, iy, ask) {
            None => {
                walk.unread = true;
                true
            }
            Some(OPEN) => true,
            Some(UNCHARTED) if !self.avoid_unknown => true,
            Some(NOT_KNOWN) => {
                walk.unknown = true;
                true
            }
            Some(CHECK) => {
                // the piece in fine cells, those of this coarse one only
                let per = FINE.per as f64;
                let (p, q) = ((a.0 * per, a.1 * per), (b.0 * per, b.1 * per));
                let w = WIDEN_DEG * per;
                let (x0, y0) = (ix * SPLIT, iy * SPLIT);
                let Some((p, q)) = clip(p, q, x0 as f64 - w, y0 as f64 - w, SPLIT as f64 + 2.0 * w)
                else {
                    return true;
                };
                cells_touched(p, q, w, &mut |x, y| {
                    if !(x0..x0 + SPLIT).contains(&x) || !(y0..y0 + SPLIT).contains(&y) {
                        return true;
                    }
                    match self.cell(FINE, x, y, ask) {
                        None => {
                            walk.unread = true;
                            true
                        }
                        Some(OPEN) => true,
                        Some(UNCHARTED) if !self.avoid_unknown => true,
                        Some(NOT_KNOWN) => {
                            walk.unknown = true;
                            true
                        }
                        Some(CHECK) if self.near_end(FINE, x, y) => {
                            self.doubted = true;
                            walk.doubt.get_or_insert(on_piece(a, b, FINE, x, y));
                            true
                        }
                        Some(v) => shut(walk, FINE, x, y, v == LAND),
                    }
                })
            }
            Some(v) => shut(walk, COARSE, ix, iy, v == LAND),
        }
    }

    /// Is the middle of a cell within 1 nm of the start or the end?
    pub(crate) fn near_end(&self, level: Level, ix: i64, iy: i64) -> bool {
        let Some((start, end)) = self.ends else {
            return false;
        };
        let per = level.per as f64;
        let (lat, lon) = ((iy as f64 + 0.5) / per, (ix as f64 + 0.5) / per);
        [start, end].iter().any(|p| {
            let east = (lon - p.lon_deg + 180.0).rem_euclid(360.0) - 180.0;
            NM_PER_DEG * hypot(lat - p.lat_deg, east * cos(lat.to_radians())) <= END_NM
        })
    }

    /// Does only the exact check open the water here, as far as is known
    /// without reading?
    pub(crate) fn tight(&mut self, at: LatLon) -> bool {
        let cell = |v: f64| floor(v * FINE.per as f64) as i64;
        let (x, y) = (cell(at.lon_deg), cell(at.lat_deg));
        self.hazards.active()
            && self.near_end(FINE, x, y)
            && self.cell(COARSE, x.div_euclid(SPLIT), y.div_euclid(SPLIT), false) == Some(CHECK)
            && self.cell(FINE, x, y, false) == Some(CHECK)
    }

    /// What the mask says of a cell; `None` if its block is not held and may
    /// not be asked for. A block the charts do not answer is all not known.
    pub(crate) fn cell(&mut self, level: Level, ix: i64, iy: i64, ask: bool) -> Option<u8> {
        let (id, at) = place(level, ix, iy);
        let n = match self.last {
            Some((last, n)) if last == id => n,
            _ => {
                let n = match self.index.get(&id) {
                    Some(&n) => n,
                    None if ask => self.read(level, id),
                    None => return None,
                };
                self.last = Some((id, n));
                n
            }
        };
        let cells = &self.blocks[n as usize];
        Some(if cells.is_empty() {
            NOT_KNOWN
        } else {
            code(cells, at)
        })
    }

    /// A thin line of cells in doubt with water on both sides is most often
    /// the edge of a chart, which a cell lies across and a boat may cross.
    /// Ask the exact check about those once, all in one call, and open the
    /// ones it passes: else the edge would be a wall. (A guide still: the
    /// proof looks at every leg.)
    fn settle(&self, cells: &mut [u8], id: Id) {
        let n = FINE.side;
        let passes = |c: u8| c == OPEN || (c == UNCHARTED && !self.avoid_unknown);
        // (past the block's own edge there may be water)
        let water = |x: i64, y: i64| {
            !(0..n).contains(&x)
                || !(0..n).contains(&y)
                || passes(code(cells, (y * n + x) as usize))
        };
        let near = |x, y, dx, dy| water(x + dx, y + dy) || water(x + 2 * dx, y + 2 * dy);
        let thin: Vec<(i64, i64)> = (0..n * n)
            .map(|i| (i % n, i / n))
            .filter(|&(x, y)| {
                code(cells, (y * n + x) as usize) == CHECK
                    && [(1, 0), (0, 1), (1, 1), (1, -1)]
                        .iter()
                        .any(|&(dx, dy)| near(x, y, dx, dy) && near(x, y, -dx, -dy))
            })
            .collect();
        if thin.len() < LEAST_EDGE {
            return;
        }
        let per = FINE.per as f64;
        let corner = |x: i64, y: i64| LatLon {
            lat_deg: (id.2 * n + y) as f64 / per,
            lon_deg: (id.1 * n + x) as f64 / per,
        };
        let legs: Vec<Segment> = thin
            .iter()
            .flat_map(|&(x, y)| {
                [
                    Segment {
                        from: corner(x, y),
                        to: corner(x + 1, y + 1),
                    },
                    Segment {
                        from: corner(x + 1, y),
                        to: corner(x, y + 1),
                    },
                ]
            })
            .collect();
        let answers = self.hazards.check_segments(&legs, &self.options);
        if answers.len() != legs.len() {
            return;
        }
        for (&(x, y), two) in thin.iter().zip(answers.chunks(2)) {
            let as_now = if two.iter().all(|a| a.class == SegmentClass::Clear) {
                OPEN
            } else if two
                .iter()
                .all(|a| matches!(a.class, SegmentClass::Clear | SegmentClass::Unknown))
            {
                UNCHARTED
            } else {
                continue;
            };
            let i = (y * n + x) as usize;
            let shift = (i % 4) * 2;
            cells[i / 4] = cells[i / 4] & !(3 << shift) | as_now << shift;
        }
    }

    fn read(&mut self, level: Level, id: Id) -> u32 {
        self.reads += 1;
        // a line is the same number every time: whole cells over cells a degree
        let line = |k: i64| (k * level.side) as f64 / level.per as f64;
        let (south, west) = (line(id.2), line(id.1));
        let (north, east) = (line(id.2 + 1), line(id.1 + 1));
        let mask = if south >= -90.0 && north <= 90.0 {
            self.hazards.mask(&MaskRequest {
                south_deg: south,
                west_deg: west,
                north_deg: north,
                east_deg: east,
                cell_deg: 1.0 / level.per as f64,
                options: self.options,
                passage: (
                    LatLon {
                        lat_deg: south,
                        lon_deg: west,
                    },
                    LatLon {
                        lat_deg: north,
                        lon_deg: east,
                    },
                ),
            })
        } else {
            None
        };
        // (an empty block: not answered)
        let mut cells = mask.map_or_else(Box::default, |m| pack(&m, level, id));
        if level == FINE && !cells.is_empty() {
            self.settle(&mut cells, id);
        }
        let size = cells.len() as u64 + 48;
        if self.held_bytes + size > CHART_BYTES {
            self.index.clear();
            self.blocks.clear();
            self.last = None;
            self.held_bytes = 0;
        }
        self.held_bytes += size;
        let n = self.blocks.len() as u32;
        self.blocks.push(cells);
        self.index.insert(id, n);
        n
    }

    /// The word that counts: the charts' own check of the legs as given.
    /// An answer for any other number of legs is no answer.
    pub fn exact(&mut self, legs: &[Segment]) -> Result<Vec<SegmentCheck>, Stop> {
        if legs.is_empty() {
            return Ok(Vec::new());
        }
        let answers = self.hazards.check_segments(legs, &self.options);
        if answers.len() == legs.len() {
            Ok(answers)
        } else {
            Err(Stop::NoAnswer)
        }
    }

    /// Should the blocks along a leg be read? Not when it is far from all
    /// land on the hint map, unless something failed there. Pass the answer
    /// as `ask` to [`Chart::leg`].
    pub fn wants(&self, hint: &HintGrid, from: LatLon, to: LatLon) -> bool {
        let far = FAR_NM + COARSE.side as f64 / COARSE.per as f64 * NM_PER_DEG;
        let length = gc_distance_nm(from, to);
        // places at most 6 nm apart, both ends included
        let n = ceil(length / 6.0).clamp(1.0, 2000.0);
        if n.is_nan() {
            return true;
        }
        let east = (to.lon_deg - from.lon_deg + 180.0).rem_euclid(360.0) - 180.0;
        (0..=n as u32).any(|k| {
            let t = f64::from(k) / n;
            let p = LatLon {
                lat_deg: from.lat_deg + (to.lat_deg - from.lat_deg) * t,
                lon_deg: wrap(from.lon_deg + east * t),
            };
            let (ix, iy) = (
                floor(p.lon_deg * COARSE.per as f64) as i64,
                floor(p.lat_deg * COARSE.per as f64) as i64,
            );
            let (id, _) = place(COARSE, ix, iy);
            hint.to_closed_nm(p) <= far || self.must_read.contains(&(id.1, id.2))
        })
    }

    /// Something failed at a place: drop the blocks there and round it, and
    /// have [`Chart::wants`] read them from now on. Call
    /// [`BlockCache::forget_near`] too.
    pub fn forget_near(&mut self, at: LatLon) {
        if !at.lat_deg.is_finite() || !at.lon_deg.is_finite() {
            return;
        }
        if let Some(deep) = &mut self.deep {
            deep.forget_near(at);
        }
        for level in [COARSE, FINE] {
            let side = level.side as f64 / level.per as f64;
            let reach = ceil(FORGET_DEG / side) as i64;
            let ix = floor(wrap(at.lon_deg) * level.per as f64) as i64;
            let iy = floor(at.lat_deg * level.per as f64) as i64;
            for dy in -reach..=reach {
                for dx in -reach..=reach {
                    let (id, _) = place(level, ix + dx * level.side, iy + dy * level.side);
                    // the slot is left empty: it goes with the chart
                    self.index.remove(&id);
                    if level == COARSE {
                        self.must_read.insert((id.1, id.2));
                    }
                }
            }
        }
        self.last = None;
    }

    pub(crate) fn reads(&self) -> u64 {
        self.reads
    }

    pub(crate) fn avoid_unknown(&self) -> bool {
        self.avoid_unknown
    }

    pub(crate) fn active(&self) -> bool {
        self.hazards.active()
    }

    /// The memory the blocks and the kept answers hold.
    pub fn bytes(&self) -> u64 {
        self.held_bytes
            + self.asked.len() as u64 * ASKED_BYTES
            + self.deep.as_ref().map_or(0, |d| d.held_bytes)
    }
}

/// The part of a piece inside a square of side `side` from (`x`, `y`).
fn clip(
    p: (f64, f64),
    q: (f64, f64),
    x: f64,
    y: f64,
    side: f64,
) -> Option<((f64, f64), (f64, f64))> {
    let (dx, dy) = (q.0 - p.0, q.1 - p.1);
    let (mut t0, mut t1) = (0.0f64, 1.0f64);
    for (d, from) in [(dx, p.0 - x), (dy, p.1 - y)] {
        if d.abs() < 1e-12 {
            if !(0.0..=side).contains(&from) {
                return None;
            }
        } else {
            let (a, b) = (-from / d, (side - from) / d);
            t0 = t0.max(a.min(b));
            t1 = t1.min(a.max(b));
        }
    }
    let at = |t: f64| (p.0 + dx * t, p.1 + dy * t);
    (t0 <= t1).then(|| (at(t0), at(t1)))
}
