// SPDX-License-Identifier: GPL-3.0-or-later
// Written for Dhruva (design routing-plugin §3.3, §6.2, gap G17); no
// upstream code.

//! The safety mask and the distance-to-hazard grid.
//!
//! The host answers `land-mask` with a coarse grid over the run's area,
//! two bits a cell: open (all water, all charted, deep enough), land,
//! check (anything else), or open-uncharted (water with no chart depths,
//! far from base-map land). A [`Mask`] is a **filter**: a leg that touches
//! only open cells needs no `check-segments` call, and nothing else. A leg
//! in an open-uncharted cell is **never** cleared: only `Open` cells
//! clear. It never says that a leg hit anything (design §6.3).
//!
//! [`DistanceGrid`] turns the same mask into the distance from each cell
//! to the nearest land or check cell, which the step that follows the
//! water needs (design §3.3). Open and open-uncharted cells are no hazard
//! there.
//!
//! Everything here is bounded: a mask holds at most [`MAX_MASK_CELLS`]
//! cells, a leg is walked in at most a few thousand pieces, and nothing
//! panics on a number that is not a number.

use crate::geo::{LatLon, gc_destination, gc_inverse};
use crate::hazards::Cell;
use libm::{cos, floor, hypot, sqrt};

/// The most cells a mask may have (G17 (e)).
pub const MAX_MASK_CELLS: u64 = 4_000_000;

/// Why a mask was refused.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum MaskError {
    /// A corner or the cell size is not a number, or the cell is not above
    /// 0.
    NotFinite,
    /// No columns or no rows.
    NoCells,
    /// More than [`MAX_MASK_CELLS`] cells.
    TooManyCells { cells: u64 },
    /// The packed bytes are not 2 bits a cell.
    WrongByteLength { expected: usize, got: usize },
}

impl core::fmt::Display for MaskError {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        match self {
            MaskError::NotFinite => write!(f, "the mask's corner or cell size is not a number"),
            MaskError::NoCells => write!(f, "the mask has no cells"),
            MaskError::TooManyCells { cells } => {
                write!(f, "the mask has {cells} cells, over {MAX_MASK_CELLS}")
            }
            MaskError::WrongByteLength { expected, got } => {
                write!(
                    f,
                    "the mask has {got} bytes, 2 bits a cell needs {expected}"
                )
            }
        }
    }
}

impl std::error::Error for MaskError {}

const OPEN: u8 = 0;
const LAND: u8 = 1;
const CHECK: u8 = 2;
const OPEN_UNCHARTED: u8 = 3;

/// A coarse grid over the run's area, row 0 the south row, column 0 the
/// west column, two bits a cell (0 open, 1 land, 2 check, 3 open-uncharted).
/// Built only through [`Mask::new`] and [`Mask::from_packed`], so one that
/// exists is within the cap.
#[derive(Clone, Debug, PartialEq)]
pub struct Mask {
    south_deg: f64,
    west_deg: f64,
    cell_deg: f64,
    columns: u32,
    rows: u32,
    bits: Vec<u8>,
}

fn checked_cells(
    south_deg: f64,
    west_deg: f64,
    cell_deg: f64,
    columns: u32,
    rows: u32,
) -> Result<u64, MaskError> {
    if !south_deg.is_finite() || !west_deg.is_finite() || !cell_deg.is_finite() || cell_deg <= 0.0 {
        return Err(MaskError::NotFinite);
    }
    if columns == 0 || rows == 0 {
        return Err(MaskError::NoCells);
    }
    // u64 cannot overflow from two u32
    let cells = u64::from(columns) * u64::from(rows);
    if cells > MAX_MASK_CELLS {
        return Err(MaskError::TooManyCells { cells });
    }
    Ok(cells)
}

impl Mask {
    /// A mask of `columns × rows` cells of `cell_deg`, its south-west
    /// corner at (`south_deg`, `west_deg`). Every cell starts as `Check`:
    /// the answer that is always safe. Longitudes may run past 180 east
    /// for an area across the antimeridian.
    pub fn new(
        south_deg: f64,
        west_deg: f64,
        cell_deg: f64,
        columns: u32,
        rows: u32,
    ) -> Result<Mask, MaskError> {
        let cells = checked_cells(south_deg, west_deg, cell_deg, columns, rows)?;
        let bytes = cells.div_ceil(4) as usize;
        Ok(Mask {
            south_deg,
            west_deg,
            cell_deg,
            columns,
            rows,
            bits: vec![0b10_10_10_10; bytes],
        })
    }

    /// A mask from the host's bytes: cell `row · columns + column` is in
    /// byte `i / 4`, bits `2·(i mod 4)` upward.
    pub fn from_packed(
        south_deg: f64,
        west_deg: f64,
        cell_deg: f64,
        columns: u32,
        rows: u32,
        bits: Vec<u8>,
    ) -> Result<Mask, MaskError> {
        let cells = checked_cells(south_deg, west_deg, cell_deg, columns, rows)?;
        let expected = cells.div_ceil(4) as usize;
        if bits.len() != expected {
            return Err(MaskError::WrongByteLength {
                expected,
                got: bits.len(),
            });
        }
        Ok(Mask {
            south_deg,
            west_deg,
            cell_deg,
            columns,
            rows,
            bits,
        })
    }

    pub fn columns(&self) -> u32 {
        self.columns
    }
    pub fn rows(&self) -> u32 {
        self.rows
    }
    pub fn cell_deg(&self) -> f64 {
        self.cell_deg
    }
    pub fn south_deg(&self) -> f64 {
        self.south_deg
    }
    pub fn west_deg(&self) -> f64 {
        self.west_deg
    }
    /// The packed cells, as [`Mask::from_packed`] takes them.
    pub fn packed(&self) -> &[u8] {
        &self.bits
    }

    /// What the mask holds, bytes (by capacity).
    pub fn bytes(&self) -> u64 {
        self.bits.capacity() as u64
    }

    fn index(&self, column: u32, row: u32) -> Option<usize> {
        if column >= self.columns || row >= self.rows {
            return None;
        }
        Some(row as usize * self.columns as usize + column as usize)
    }

    fn code(&self, i: usize) -> u8 {
        (self.bits.get(i / 4).copied().unwrap_or(0b10_10_10_10) >> ((i % 4) * 2)) & 3
    }

    /// The cell at (`column`, `row`), `None` outside the mask.
    pub fn get(&self, column: u32, row: u32) -> Option<Cell> {
        let i = self.index(column, row)?;
        Some(match self.code(i) {
            OPEN => Cell::Open,
            LAND => Cell::Land,
            OPEN_UNCHARTED => Cell::OpenUncharted,
            _ => Cell::Check,
        })
    }

    /// Sets a cell; outside the mask nothing happens.
    pub fn set(&mut self, column: u32, row: u32, cell: Cell) {
        let Some(i) = self.index(column, row) else {
            return;
        };
        let code = match cell {
            Cell::Open => OPEN,
            Cell::Land => LAND,
            Cell::Check => CHECK,
            Cell::OpenUncharted => OPEN_UNCHARTED,
        };
        let shift = (i % 4) * 2;
        if let Some(b) = self.bits.get_mut(i / 4) {
            *b = (*b & !(3 << shift)) | (code << shift);
        }
    }

    /// The column and row holding a place, `None` outside the mask (or for
    /// a number that is not one).
    pub fn cell_at(&self, at: LatLon) -> Option<(u32, u32)> {
        let (x, y) = self.cell_coords(at.lat_deg, at.lon_deg)?;
        if x < 0.0 || y < 0.0 {
            return None;
        }
        let (c, r) = (floor(x), floor(y));
        if c >= f64::from(self.columns) || r >= f64::from(self.rows) {
            return None;
        }
        Some((c as u32, r as u32))
    }

    /// Cell units from the south-west corner; the longitude is taken round
    /// to the first lap east of the west edge.
    fn cell_coords(&self, lat_deg: f64, lon_deg: f64) -> Option<(f64, f64)> {
        if !lat_deg.is_finite() || !lon_deg.is_finite() {
            return None;
        }
        let dlon = lap(lon_deg - self.west_deg);
        Some((
            dlon / self.cell_deg,
            (lat_deg - self.south_deg) / self.cell_deg,
        ))
    }

    /// Does the leg touch only open cells? `false` for anything the mask
    /// cannot vouch for: a cell that is not plain `Open` (an open-uncharted
    /// cell is **not**: such a leg is always checked), any part outside the
    /// mask, a number that is not one. A leg is walked cell by cell,
    /// every cell it touches (a corner counts), along the great circle in
    /// pieces of at most 8 cells **and** along the straight chord on the
    /// map: until G17 says which the host follows, both must be open.
    pub fn segment_is_open(&self, from: LatLon, to: LatLon) -> bool {
        const PIECE_CELLS: f64 = 8.0;
        const MAX_PIECES: usize = 4096;
        let (Some((x0, y0)), Some((_, ye))) = (
            self.cell_coords(from.lat_deg, from.lon_deg),
            self.cell_coords(to.lat_deg, to.lon_deg),
        ) else {
            return false;
        };
        // the end is the near way round from the start
        let (w, h) = (f64::from(self.columns), f64::from(self.rows));
        let span = self.cell_deg;
        let xe = x0 + wrap180(to.lon_deg - from.lon_deg) / span;
        let inside = |x: f64, y: f64| x >= 0.0 && y >= 0.0 && x <= w && y <= h;
        if !inside(x0, y0) || !inside(xe, ye) {
            return false;
        }
        let len_cells = hypot(xe - x0, ye - y0);
        if len_cells <= PIECE_CELLS {
            return self.piece_is_open(x0, y0, xe, ye);
        }
        // The host may follow the chord or the great circle (G17 does not
        // say): both must be open. The chord first, one straight piece.
        if !self.piece_is_open(x0, y0, xe, ye) {
            return false;
        }
        // along the great circle, in short pieces
        let (brg, dist_nm) = gc_inverse(from, to);
        let n = (len_cells / PIECE_CELLS).ceil();
        if !brg.is_finite() || !dist_nm.is_finite() || !(1.0..=MAX_PIECES as f64).contains(&n) {
            return false;
        }
        let n = n as usize;
        let (mut px, mut py, mut plon) = (x0, y0, from.lon_deg);
        for i in 1..=n {
            let (qx, qy, qlon) = if i == n {
                (xe, ye, to.lon_deg)
            } else {
                let p = gc_destination(from, brg, dist_nm * (i as f64) / (n as f64));
                let x = px + wrap180(p.lon_deg - plon) / span;
                (x, (p.lat_deg - self.south_deg) / span, p.lon_deg)
            };
            if !qx.is_finite() || !qy.is_finite() || !inside(qx, qy) {
                return false;
            }
            if !self.piece_is_open(px, py, qx, qy) {
                return false;
            }
            (px, py, plon) = (qx, qy, qlon);
        }
        true
    }

    /// Every cell a straight piece (in cell units) touches is open. A cell
    /// the piece only grazes at a corner or along an edge counts.
    fn piece_is_open(&self, xa: f64, ya: f64, xb: f64, yb: f64) -> bool {
        const EPS: f64 = 1e-9;
        let (xa, ya, xb, yb) = if xa <= xb {
            (xa, ya, xb, yb)
        } else {
            (xb, yb, xa, ya)
        };
        let max_c = f64::from(self.columns) - 1.0;
        let max_r = f64::from(self.rows) - 1.0;
        let c_lo = floor(xa - EPS).max(0.0);
        let c_hi = floor(xb + EPS).min(max_c);
        if c_lo > c_hi {
            return false;
        }
        let mut c = c_lo as u32;
        let last = c_hi as u32;
        loop {
            let cf = f64::from(c);
            let (y_lo, y_hi) = if xb - xa < 1e-12 {
                (ya.min(yb), ya.max(yb))
            } else {
                let l = xa.max(cf - EPS);
                let r = xb.min(cf + 1.0 + EPS);
                let at = |x: f64| ya + (yb - ya) * (x - xa) / (xb - xa);
                let (p, q) = (at(l), at(r));
                (p.min(q), p.max(q))
            };
            let r_lo = floor(y_lo - EPS).max(0.0);
            let r_hi = floor(y_hi + EPS).min(max_r);
            if r_lo > r_hi {
                return false;
            }
            for r in (r_lo as u32)..=(r_hi as u32) {
                if self.get(c, r) != Some(Cell::Open) {
                    return false;
                }
            }
            if c == last {
                return true;
            }
            c += 1;
        }
    }
}

/// `d` taken into 0…360.
fn lap(d: f64) -> f64 {
    let mut x = d;
    if x.abs() >= 1.0e6 {
        x = libm::fmod(x, 360.0);
    }
    while x < 0.0 {
        x += 360.0;
    }
    while x >= 360.0 {
        x -= 360.0;
    }
    x
}

/// `d` taken into −180…180.
fn wrap180(d: f64) -> f64 {
    let x = lap(d);
    if x > 180.0 { x - 360.0 } else { x }
}

// ------------------------------------------------------ distance grid ----

/// Nautical miles in a degree of latitude, for the grid's own scale. A
/// little under the real 60.04, so a distance is never overstated.
const NM_PER_DEG: f64 = 60.0;

/// For each cell of a [`Mask`], the distance from its centre to the
/// centre of the nearest land or check cell (open-uncharted cells are not
/// one), nm. Computed by an exact
/// Euclidean distance transform, one pass along the rows and one along the
/// columns (Felzenszwalb and Huttenlocher), so it takes time and memory in
/// proportion to the cells: 4 bytes a cell, 16 MB at the cap.
///
/// A cell is `x_nm` wide and `y_nm` high. The width in the centre-to-centre
/// distance is the one at the highest latitude of the grid (a cell's
/// width there, plus one cell of latitude for a great circle that bulges
/// poleward), where the cells are narrowest; the diagonal taken off in
/// [`DistanceGrid::distance_nm`] uses the width at the *lowest* |latitude|,
/// where they are widest. So the distance is never overstated.
///
/// A degree of latitude is 60 nm in the centre-to-centre distance: under
/// the engine's sphere (60.04 nm, radius 3440.065 nm, the one every other
/// distance in the engine uses), so that distance is short, never long.
/// The diagonal taken off is made 0.5% long (60.3 nm a degree).
#[derive(Clone, Debug)]
pub struct DistanceGrid {
    south_deg: f64,
    west_deg: f64,
    cell_deg: f64,
    columns: u32,
    rows: u32,
    x_nm: f64,
    y_nm: f64,
    /// A cell's diagonal at its widest (lowest |latitude|), nm.
    diag_nm: f64,
    dist_nm: Vec<f32>,
}

impl DistanceGrid {
    pub fn from_mask(mask: &Mask) -> DistanceGrid {
        let (cols, rows) = (mask.columns as usize, mask.rows as usize);
        let north = mask.south_deg + f64::from(mask.rows) * mask.cell_deg;
        let top = (mask.south_deg.abs().max(north.abs()) + mask.cell_deg).min(89.0);
        let bottom = if mask.south_deg <= 0.0 && north >= 0.0 {
            0.0
        } else {
            mask.south_deg.abs().min(north.abs())
        };
        let y_nm = mask.cell_deg * NM_PER_DEG;
        let x_nm = y_nm * cos(top.to_radians());
        // 60.3 nm a degree is the most any latitude has on the real earth
        let diag_nm = hypot(y_nm * cos(bottom.min(89.0).to_radians()), y_nm) * (60.3 / NM_PER_DEG);
        let (sx2, sy2) = (x_nm * x_nm, y_nm * y_nm);
        // squared distances: along the rows first
        let mut g = vec![f32::INFINITY; cols * rows];
        let mut f = vec![0.0f64; cols.max(rows)];
        let mut out = vec![0.0f64; cols.max(rows)];
        let (mut v, mut z) = (Vec::new(), Vec::new());
        for r in 0..rows {
            for (c, x) in f.iter_mut().enumerate().take(cols) {
                // open water, charted or not, is no hazard here
                *x = if matches!(mask.code(r * cols + c), OPEN | OPEN_UNCHARTED) {
                    f64::INFINITY
                } else {
                    0.0
                };
            }
            lower_envelope(&f[..cols], sx2, &mut out[..cols], &mut v, &mut z);
            for (c, &o) in out.iter().enumerate().take(cols) {
                g[r * cols + c] = o as f32;
            }
        }
        // then along the columns, and the root
        for c in 0..cols {
            for (r, x) in f.iter_mut().enumerate().take(rows) {
                *x = f64::from(g[r * cols + c]);
            }
            lower_envelope(&f[..rows], sy2, &mut out[..rows], &mut v, &mut z);
            for (r, &o) in out.iter().enumerate().take(rows) {
                g[r * cols + c] = sqrt(o) as f32;
            }
        }
        DistanceGrid {
            south_deg: mask.south_deg,
            west_deg: mask.west_deg,
            cell_deg: mask.cell_deg,
            columns: mask.columns,
            rows: mask.rows,
            x_nm,
            y_nm,
            diag_nm,
            dist_nm: g,
        }
    }

    /// Width of a cell, nm (at the grid's highest latitude).
    pub fn x_nm_per_cell(&self) -> f64 {
        self.x_nm
    }

    /// Height of a cell, nm.
    pub fn y_nm_per_cell(&self) -> f64 {
        self.y_nm
    }

    /// Centre to centre: from this cell to the nearest land or check cell.
    /// Infinity when there is none; `None` outside the grid.
    pub fn centre_distance_nm(&self, column: u32, row: u32) -> Option<f64> {
        if column >= self.columns || row >= self.rows {
            return None;
        }
        self.dist_nm
            .get(row as usize * self.columns as usize + column as usize)
            .map(|&d| f64::from(d))
    }

    /// How far a place is from the nearest land or check cell, nm, as a
    /// number that is **never more than the truth**: the centre distance
    /// less a cell's diagonal. 0 in or next to such a cell, and 0 for a
    /// place outside the grid or not a number (not known: treated as
    /// close). Infinity when the grid has none at all.
    pub fn distance_nm(&self, at: LatLon) -> f64 {
        if !at.lat_deg.is_finite() || !at.lon_deg.is_finite() {
            return 0.0;
        }
        let x = lap(at.lon_deg - self.west_deg) / self.cell_deg;
        let y = (at.lat_deg - self.south_deg) / self.cell_deg;
        if x < 0.0 || y < 0.0 {
            return 0.0;
        }
        let (c, r) = (floor(x), floor(y));
        if c >= f64::from(self.columns) || r >= f64::from(self.rows) {
            return 0.0;
        }
        let Some(d) = self.centre_distance_nm(c as u32, r as u32) else {
            return 0.0;
        };
        if d.is_infinite() {
            return d;
        }
        // the f32 holds 7 digits: take a millionth off as well
        (d * (1.0 - 1e-5) - self.diag_nm).max(0.0)
    }

    /// How far a place is from the nearest edge of the grid, nm, as a
    /// number never more than the truth (the narrowest cell width, 60 nm a
    /// degree of latitude). 0 outside the grid or for a number that is not
    /// one.
    pub fn edge_distance_nm(&self, at: LatLon) -> f64 {
        if !at.lat_deg.is_finite() || !at.lon_deg.is_finite() {
            return 0.0;
        }
        let x = lap(at.lon_deg - self.west_deg);
        let width = f64::from(self.columns) * self.cell_deg;
        let north = self.south_deg + f64::from(self.rows) * self.cell_deg;
        let dlat = (at.lat_deg - self.south_deg).min(north - at.lat_deg);
        let dlon = x.min(width - x);
        if dlat < 0.0 || dlon < 0.0 {
            return 0.0;
        }
        (dlat * NM_PER_DEG).min(dlon * self.x_nm / self.cell_deg)
    }

    /// What the grid holds, bytes (by capacity).
    pub fn bytes(&self) -> u64 {
        self.dist_nm.capacity() as u64 * 4
    }
}

/// The lower envelope of the parabolas `s2·(x − q)² + f[q]`, at each
/// `x` in `0..f.len()`; `f` may hold infinity (no parabola there).
fn lower_envelope(f: &[f64], s2: f64, out: &mut [f64], v: &mut Vec<usize>, z: &mut Vec<f64>) {
    let n = f.len();
    v.clear();
    z.clear();
    let sq = |q: usize| (q as f64) * (q as f64);
    for q in 0..n {
        if !f[q].is_finite() {
            continue;
        }
        loop {
            let Some(&p) = v.last() else {
                v.push(q);
                z.push(f64::NEG_INFINITY);
                break;
            };
            let s = ((f[q] + s2 * sq(q)) - (f[p] + s2 * sq(p))) / (2.0 * s2 * ((q - p) as f64));
            let left = z.last().copied().unwrap_or(f64::NEG_INFINITY);
            if s <= left {
                v.pop();
                z.pop();
            } else {
                v.push(q);
                z.push(s);
                break;
            }
        }
    }
    if v.is_empty() {
        for o in out.iter_mut().take(n) {
            *o = f64::INFINITY;
        }
        return;
    }
    let mut k = 0usize;
    for (x, o) in out.iter_mut().enumerate().take(n) {
        while k + 1 < v.len() && z[k + 1] < x as f64 {
            k += 1;
        }
        let q = v[k];
        let d = (x as f64) - (q as f64);
        *o = s2 * d * d + f[q];
    }
}
