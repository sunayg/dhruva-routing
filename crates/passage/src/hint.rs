// SPDX-License-Identifier: GPL-3.0-or-later
//! The grid over a trip: land, cells the charts closed, and distances over
//! the water that is left.

use crate::land::{Land, Res};
use isochrone::geo::{LatLon, gc_destination, gc_distance_nm, gc_inverse};
use std::cmp::Reverse;
use std::collections::{BTreeSet, BinaryHeap};

/// What the grid says of a cell.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Hint {
    Water,
    Land,
    /// Closed with [`HintGrid::close`].
    Closed,
}

const LAND: u8 = 1;
const CLOSED: u8 = 2;
/// [`HintGrid::over`] takes fine cells when no more than this many.
const MOST_FINE_CELLS: u64 = 4_000_000;
/// Cells are never made nearer the poles than this.
const MOST_LAT_DEG: f64 = 85.0;
/// A route leg is sampled at no more than this many places.
const MOST_SAMPLES: f64 = 100_000.0;

/// Steps to the eight cells around, then the eight knight's moves: (rows, cols).
const NEAR: [(i32, i32); 16] = [
    (1, 0),
    (-1, 0),
    (0, 1),
    (0, -1),
    (1, 1),
    (1, -1),
    (-1, 1),
    (-1, -1),
    (2, 1),
    (2, -1),
    (-2, 1),
    (-2, -1),
    (1, 2),
    (1, -2),
    (-1, 2),
    (-1, -2),
];

/// Where the cells lie. Row 0 is the south, column 0 the west; longitudes run
/// on past ±180.
#[derive(Clone, Copy)]
struct Frame {
    res: Res,
    /// South and west edges, tenths of a degree.
    south: i32,
    west: i32,
    rows: u32,
    cols: u32,
    /// The columns go all the way round.
    round: bool,
}

impl Frame {
    const EMPTY: Frame = Frame {
        res: Res::Coarse,
        south: 0,
        west: 0,
        rows: 0,
        cols: 0,
        round: false,
    };

    fn len(&self) -> usize {
        self.rows as usize * self.cols as usize
    }

    fn cell_nm(&self) -> f64 {
        60.0 / f64::from(self.res.per_deg())
    }

    /// A place in cells from the south-west corner.
    fn at(&self, p: LatLon) -> Option<(f64, f64)> {
        let per = f64::from(self.res.per_deg());
        let y = (p.lat_deg - f64::from(self.south) / 10.0) * per;
        let x = (p.lon_deg - f64::from(self.west) / 10.0).rem_euclid(360.0) * per;
        (y.is_finite() && x.is_finite()).then_some((y, x))
    }

    /// The cell at row `r`, column `c`, if there is one.
    fn index(&self, r: i64, c: i64) -> Option<usize> {
        let cols = i64::from(self.cols);
        let c = if self.round && cols > 0 {
            c.rem_euclid(cols)
        } else {
            c
        };
        (r >= 0 && c >= 0 && r < i64::from(self.rows) && c < cols).then(|| (r * cols + c) as usize)
    }

    fn cell(&self, p: LatLon) -> Option<usize> {
        let (y, x) = self.at(p)?;
        self.index(y.floor() as i64, x.floor() as i64)
    }

    fn row_col(&self, i: usize) -> (i64, i64) {
        let cols = (self.cols as usize).max(1);
        ((i / cols) as i64, (i % cols) as i64)
    }

    fn centre(&self, i: usize) -> LatLon {
        let per = f64::from(self.res.per_deg());
        let (r, c) = self.row_col(i.min(self.len().saturating_sub(1)));
        let lon = f64::from(self.west) / 10.0 + (c as f64 + 0.5) / per;
        LatLon {
            lat_deg: f64::from(self.south) / 10.0 + (r as f64 + 0.5) / per,
            lon_deg: (lon + 180.0).rem_euclid(360.0) - 180.0,
        }
    }

    /// Shortest distances in nm outwards from the cells in `from` (their
    /// distance already in `d`), over cells `pass` allows, no farther than
    /// `most`. The first `moves` of [`NEAR`] are used. Equal distances are
    /// taken in cell order.
    ///
    /// A diagonal step needs one of the two cells beside it, and a knight's
    /// move both cells it passes between, so neither jumps a coast.
    fn spread(
        &self,
        d: &mut [f32],
        from: impl IntoIterator<Item = usize>,
        most: f32,
        moves: usize,
        pass: impl Fn(usize) -> bool,
    ) {
        let nm = self.cell_nm();
        let per = f64::from(self.res.per_deg());
        let south = f64::from(self.south) / 10.0;
        let costs: Vec<[f32; 16]> = (0..self.rows)
            .map(|r| {
                let lat = south + (f64::from(r) + 0.5) / per;
                let k = libm::cos(lat.to_radians());
                NEAR.map(|(dr, dc)| (libm::hypot(f64::from(dr), f64::from(dc) * k) * nm) as f32)
            })
            .collect();
        // non-negative floats order as their bits do
        let mut q: BinaryHeap<Reverse<(u32, u32)>> = from
            .into_iter()
            .map(|i| Reverse((d[i].to_bits(), i as u32)))
            .collect();
        let open = |r, c| self.index(r, c).is_some_and(&pass);
        while let Some(Reverse((bits, i))) = q.pop() {
            let (i, here) = (i as usize, f32::from_bits(bits));
            if here > d[i] {
                continue;
            }
            let (r, c) = self.row_col(i);
            for (k, &(dr, dc)) in NEAR.iter().take(moves).enumerate() {
                let (dr, dc) = (i64::from(dr), i64::from(dc));
                let Some(j) = self.index(r + dr, c + dc) else {
                    continue;
                };
                let there = here + costs[r as usize][k];
                if there >= d[j] || there > most || !pass(j) {
                    continue;
                }
                let clear = match (dr.abs(), dc.abs()) {
                    (1, 1) => open(r, c + dc) || open(r + dr, c),
                    (2, _) => open(r + dr / 2, c) && open(r + dr / 2, c + dc),
                    (_, 2) => open(r, c + dc / 2) && open(r + dr, c + dc / 2),
                    _ => true,
                };
                if !clear {
                    continue;
                }
                d[j] = there;
                q.push(Reverse((there.to_bits(), j as u32)));
            }
        }
    }
}

/// The grid over one trip. Call [`HintGrid::measure`] before asking for
/// distances, and again after closing or opening cells.
pub struct HintGrid {
    frame: Frame,
    /// [`LAND`] and [`CLOSED`] bits; none is water.
    cells: Vec<u8>,
    /// Distance over water to the end, nm.
    to_end: Vec<f32>,
    /// Distance to the nearest land or closed cell, nm.
    to_closed: Vec<f32>,
    /// Cells the charts have shown a way through: never closed.
    way: BTreeSet<u32>,
    /// The ways out from the ends have been looked for.
    pub(crate) sought: bool,
}

/// `lon` as a number of degrees east of `from`, −180…180.
fn east_of(from: f64, lon: f64) -> f64 {
    (lon - from + 180.0).rem_euclid(360.0) - 180.0
}

impl HintGrid {
    /// The grid round a trip: a margin of `grow` times the longer side of the
    /// trip (at least 2°) all round. Fine cells when it fits 4,000,000 of
    /// them. Positions that are not numbers give a grid with no cells.
    pub fn over(start: LatLon, end: LatLon, grow: f64) -> HintGrid {
        let frame = Self::frame(start, end, grow);
        let mut cells = vec![0u8; frame.len()];
        if !cells.is_empty() {
            let land = Land::world();
            let per = i64::from(frame.res.per_deg());
            let around = 360 * per;
            // the world cell of the grid's south-west one
            let row0 = (i64::from(frame.south) + 900) * per / 10;
            let col0 = ((i64::from(frame.west) + 1800) * per / 10).rem_euclid(around);
            for (r, line) in cells.chunks_exact_mut(frame.cols as usize).enumerate() {
                let runs = land.runs(frame.res, (row0 + r as i64).max(0) as usize);
                for run in runs.as_chunks::<2>().0 {
                    // the run, and the run one world to the east
                    for turn in [0, around] {
                        let from = (i64::from(run[0]) + turn - col0).max(0) as usize;
                        let to = (i64::from(run[1]) + turn - col0).max(0) as usize;
                        let to = to.min(line.len());
                        if from < to {
                            line[from..to].fill(LAND);
                        }
                    }
                }
            }
        }
        HintGrid {
            frame,
            cells,
            to_end: Vec::new(),
            to_closed: Vec::new(),
            way: BTreeSet::new(),
            sought: false,
        }
    }

    fn frame(start: LatLon, end: LatLon, grow: f64) -> Frame {
        let all = [start.lat_deg, start.lon_deg, end.lat_deg, end.lon_deg];
        if !all.iter().all(|v| v.is_finite()) {
            return Frame::EMPTY;
        }
        let grow = if grow.is_finite() && grow > 0.0 {
            grow.min(100.0)
        } else {
            1.0
        };
        let lat = |p: LatLon| p.lat_deg.clamp(-90.0, 90.0);
        let (a, b) = (lat(start), lat(end));
        let from = east_of(0.0, start.lon_deg);
        let to = from + east_of(from, end.lon_deg);
        let margin = (a - b).abs().max((from - to).abs()).max(2.0) * grow;
        let tenths = |v: f64| (v * 10.0).floor() as i32;
        let up = |v: f64| (v * 10.0).ceil() as i32;
        let most = MOST_LAT_DEG;
        let south = tenths((a.min(b) - margin).clamp(-most, most - 0.1));
        let north = up((a.max(b) + margin).clamp(-most, most)).max(south + 1);
        let mut west = tenths(from.min(to) - margin);
        let mut east = up(from.max(to) + margin);
        let round = east - west >= 3600;
        if round {
            west = tenths((from + to) / 2.0) - 1800;
            east = west + 3600;
        }
        let (high, wide) = ((north - south) as u64, (east - west) as u64);
        let res = if high * wide * 25 <= MOST_FINE_CELLS {
            Res::Fine
        } else {
            Res::Coarse
        };
        let per = (res.per_deg() / 10) as u64;
        Frame {
            res,
            south,
            west,
            rows: (high * per) as u32,
            cols: (wide * per) as u32,
            round,
        }
    }

    /// The size of the cells.
    pub fn res(&self) -> Res {
        self.frame.res
    }

    /// The height of a cell, nm.
    pub fn cell_nm(&self) -> f64 {
        self.frame.cell_nm()
    }

    /// The number of cells; they are numbered from 0.
    pub fn cells(&self) -> u32 {
        self.cells.len() as u32
    }

    /// The cell a place is in.
    pub fn cell(&self, p: LatLon) -> Option<u32> {
        self.frame.cell(p).map(|i| i as u32)
    }

    /// The middle of a cell, longitude −180…180.
    pub fn centre(&self, c: u32) -> LatLon {
        self.frame.centre(c as usize)
    }

    pub fn hint(&self, c: u32) -> Hint {
        match self.cells.get(c as usize) {
            Some(&v) if v & CLOSED != 0 => Hint::Closed,
            Some(&v) if v & LAND != 0 => Hint::Land,
            _ => Hint::Water,
        }
    }

    /// Close a cell. One on a way the charts have shown stays open.
    pub fn close(&mut self, c: u32) {
        if self.is_way(c) {
            return;
        }
        if let Some(v) = self.cells.get_mut(c as usize) {
            *v |= CLOSED;
        }
    }

    /// The charts show water through this cell, whatever the map says.
    pub(crate) fn open_way(&mut self, c: u32) {
        if let Some(v) = self.cells.get_mut(c as usize) {
            *v = 0;
            self.way.insert(c);
        }
    }

    pub(crate) fn is_way(&self, c: u32) -> bool {
        self.way.contains(&c)
    }

    /// Is `c` water joined to at least `most` cells of water: the sea, and
    /// not a pond or a creek the map has cut off? The cells of a smaller
    /// water are added to `small`, and not looked at again.
    pub(crate) fn open_sea(&self, c: u32, most: usize, small: &mut BTreeSet<u32>) -> bool {
        let water = |i: usize| self.cells.get(i) == Some(&0);
        if !water(c as usize) || small.contains(&c) {
            return false;
        }
        let mut seen = BTreeSet::from([c]);
        let mut todo = vec![c as usize];
        while let Some(i) = todo.pop() {
            let (r, col) = self.frame.row_col(i);
            for &(dr, dc) in NEAR.iter().take(4) {
                let Some(j) = self.frame.index(r + i64::from(dr), col + i64::from(dc)) else {
                    continue;
                };
                if water(j) && seen.insert(j as u32) {
                    if seen.len() >= most {
                        return true;
                    }
                    todo.push(j);
                }
            }
        }
        small.append(&mut seen);
        false
    }

    /// Take the land round a place for water: a harbour the land map has
    /// filled in. The charts decide there, as everywhere.
    pub(crate) fn open_round(&mut self, p: LatLon, nm: f64) {
        for i in 0..self.cells.len() {
            if self.cells[i] & LAND != 0 && gc_distance_nm(p, self.frame.centre(i)) <= nm {
                self.cells[i] &= !LAND;
            }
        }
    }

    /// Open every closed cell again. Land stays land.
    pub fn reopen_all(&mut self) {
        for v in &mut self.cells {
            *v &= !CLOSED;
        }
    }

    /// Work out the distances. The cells at and next to the start and the end
    /// count as water on the way to the end.
    pub fn measure(&mut self, start: LatLon, end: LatLon) {
        let frame = self.frame;
        let mut open: Vec<bool> = self.cells.iter().map(|&v| v == 0).collect();
        for p in [start, end] {
            let Some(i) = frame.cell(p) else { continue };
            let (r, c) = frame.row_col(i);
            for (dr, dc) in [
                (-1, -1),
                (-1, 0),
                (-1, 1),
                (0, -1),
                (0, 0),
                (0, 1),
                (1, -1),
                (1, 0),
                (1, 1),
            ] {
                if let Some(j) = frame.index(r + dr, c + dc) {
                    open[j] = true;
                }
            }
        }

        let mut to_end = vec![f32::INFINITY; self.cells.len()];
        let goal = frame.cell(end);
        if let Some(i) = goal {
            to_end[i] = 0.0;
        }
        frame.spread(&mut to_end, goal, f32::INFINITY, 16, |j| open[j]);
        self.to_end = to_end;

        let mut to_closed: Vec<f32> = self
            .cells
            .iter()
            .map(|&v| if v == 0 { f32::INFINITY } else { 0.0 })
            .collect();
        // only the edges of the closed parts lead anywhere
        let edge = |i: usize| {
            let (r, c) = frame.row_col(i);
            self.cells[i] != 0
                && NEAR.iter().take(8).any(|&(dr, dc)| {
                    frame
                        .index(r + i64::from(dr), c + i64::from(dc))
                        .is_some_and(|j| self.cells[j] == 0)
                })
        };
        let edges = (0..self.cells.len()).filter(|&i| edge(i));
        frame.spread(&mut to_closed, edges, f32::INFINITY, 8, |_| true);
        self.to_closed = to_closed;
    }

    /// The distance over water from `p` to the end, nm; infinity if there is
    /// no way, or `p` is off the grid.
    pub fn to_end_nm(&self, p: LatLon) -> f64 {
        let (Some((y, x)), Some(own)) = (self.frame.at(p), self.frame.cell(p)) else {
            return f64::INFINITY;
        };
        let Some(&here) = self.to_end.get(own) else {
            return f64::INFINITY;
        };
        // water with no way out does not borrow one from across a coast
        if self.cells[own] == 0 && !here.is_finite() {
            return f64::INFINITY;
        }
        let (fy, fx) = (y - 0.5, x - 0.5);
        let (r0, c0) = (fy.floor() as i64, fx.floor() as i64);
        let (mut sum, mut weights) = (0.0, 0.0);
        for (dr, dc) in [(0, 0), (0, 1), (1, 0), (1, 1)] {
            let (r, c) = (r0 + dr, c0 + dc);
            let Some(j) = self.frame.index(r, c) else {
                continue;
            };
            let v = self.to_end[j];
            if !v.is_finite() {
                continue;
            }
            let w = (1.0 - (fy - r as f64).abs()).max(0.0) * (1.0 - (fx - c as f64).abs()).max(0.0)
                + 1e-6;
            sum += w * f64::from(v);
            weights += w;
        }
        if weights > 0.0 {
            sum / weights
        } else {
            f64::INFINITY
        }
    }

    /// The distance from `p` to the nearest land or closed cell, nm; 0 off
    /// the grid, infinity if the grid has none.
    pub fn to_closed_nm(&self, p: LatLon) -> f64 {
        self.frame
            .cell(p)
            .and_then(|i| self.to_closed.get(i))
            .map_or(0.0, |&d| f64::from(d))
    }

    /// The strip of the grid within `width_nm` of a route.
    pub fn within(&self, route: &[LatLon], width_nm: f64) -> Strip {
        let frame = self.frame;
        let width = if width_nm.is_finite() {
            width_nm.max(0.0)
        } else {
            0.0
        };
        let mut d = vec![f32::INFINITY; self.cells.len()];
        let mut on = Vec::new();
        let mut mark = |p: LatLon| {
            if let Some(i) = frame.cell(p)
                && d[i] != 0.0
            {
                d[i] = 0.0;
                on.push(i);
            }
        };
        for &p in route {
            mark(p);
        }
        for leg in route.windows(2) {
            let length = gc_distance_nm(leg[0], leg[1]);
            let n = (length / (frame.cell_nm() * 0.5)).ceil();
            if n.is_nan() || n <= 1.0 {
                continue;
            }
            let n = n.min(MOST_SAMPLES);
            let (bearing, distance) = gc_inverse(leg[0], leg[1]);
            for k in 1..n as u32 {
                mark(gc_destination(leg[0], bearing, distance * f64::from(k) / n));
            }
        }
        frame.spread(&mut d, on, width as f32, 8, |_| true);
        let from_middle = d
            .iter()
            .map(|&v| {
                if !v.is_finite() {
                    OUTSIDE
                } else if width > 0.0 {
                    (f64::from(v) / width * f64::from(OUTSIDE - 1))
                        .round()
                        .min(254.0) as u8
                } else {
                    0
                }
            })
            .collect();
        Strip { frame, from_middle }
    }

    /// The memory the grid holds.
    pub fn bytes(&self) -> u64 {
        (self.cells.capacity()
            + 4 * (self.to_end.capacity() + self.to_closed.capacity())
            + 16 * self.way.len()) as u64
    }
}

const OUTSIDE: u8 = u8::MAX;

/// The cells near a route.
pub struct Strip {
    frame: Frame,
    /// 0 on the route to 254 at the edge; [`OUTSIDE`] beyond.
    from_middle: Vec<u8>,
}

impl Strip {
    fn value(&self, p: LatLon) -> u8 {
        self.frame
            .cell(p)
            .and_then(|i| self.from_middle.get(i))
            .map_or(OUTSIDE, |&v| v)
    }

    pub fn holds(&self, p: LatLon) -> bool {
        self.value(p) != OUTSIDE
    }

    /// 0 at the middle, 1 at the edge and beyond.
    pub fn edge(&self, p: LatLon) -> f64 {
        match self.value(p) {
            OUTSIDE => 1.0,
            v => f64::from(v) / f64::from(OUTSIDE - 1),
        }
    }

    /// The memory the strip holds.
    pub fn bytes(&self) -> u64 {
        self.from_middle.capacity() as u64
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A grid drawn from rows of `.` water and `#` closed, south row first,
    /// and the distance from cell `from` to each cell.
    fn distances(rows: &[&str], from: usize) -> Vec<f32> {
        let frame = Frame {
            res: Res::Coarse,
            south: 0,
            west: 0,
            rows: rows.len() as u32,
            cols: rows[0].len() as u32,
            round: false,
        };
        let open: Vec<bool> = rows.concat().chars().map(|c| c == '.').collect();
        let mut d = vec![f32::INFINITY; frame.len()];
        d[from] = 0.0;
        frame.spread(&mut d, [from], f32::INFINITY, 16, |i| open[i]);
        d
    }

    #[test]
    fn no_diagonal_between_two_closed_cells_touching_at_a_corner() {
        assert!(distances(&[".#", "#."], 0)[3].is_infinite());
        // one side open is a way
        assert!(distances(&["..", "#."], 0)[3].is_finite());
    }

    #[test]
    fn a_knights_move_does_not_jump_a_coast() {
        // from the south-west to one row up, two columns east
        let d = distances(&[".#.", ".#."], 0);
        assert!(d[5].is_infinite() && d[2].is_infinite());
        let d = distances(&["..#", "##."], 0);
        // round by the open cells: a step and a diagonal, longer than a jump
        assert!(d[5] > 14.0, "{}", d[5]);
    }
}
