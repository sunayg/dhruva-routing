// SPDX-License-Identifier: GPL-3.0-or-later
//! Lines of equal time, from the arrival times a search has (design
//! `2026-12-31-routing-method-design.md` §7).
//!
//! The first arrival is kept for each cell of a grid about two thirds of a
//! sketch step wide, only where the search has been. A line is drawn only
//! between four cells that all have a time, so nothing runs along the edge of
//! what was searched.

use isochrone::geo::LatLon;
use isochrone::result::{Isochrone, Ring};
use libm::{cos, hypot};
use std::collections::BTreeMap;

const SIDE: i32 = 16;
const BLOCK_CELLS: usize = (SIDE * SIDE) as usize;
/// Blocks kept at most (4 MiB).
const MOST_BLOCKS: usize = 4096;
const NONE: u32 = u32::MAX;
/// A gap is filled from arrivals up to this many cells away on both sides.
const GAP: i32 = 3;
/// Points of one line: there and back it makes a ring of 199.
const MOST_LINE: usize = 100;
/// Points of all the rings of one time.
const MOST_POINTS: usize = 450;
const MOST_LINES: i64 = 40;
/// A line shorter than this many cells is a speck.
const LEAST_CELLS: f64 = 2.0;

/// The first arrival in each cell, seconds since leaving.
pub struct Arrivals {
    origin: LatLon,
    depart_ms: i64,
    /// The height and width of a cell, degrees.
    dlat: f64,
    dlon: f64,
    blocks: BTreeMap<(i32, i32), Box<[u32; BLOCK_CELLS]>>,
}

fn east_of(from: f64, lon: f64) -> f64 {
    (lon - from + 180.0).rem_euclid(360.0) - 180.0
}

fn wrap(lon: f64) -> f64 {
    if (-180.0..=180.0).contains(&lon) {
        lon
    } else {
        (lon + 180.0).rem_euclid(360.0) - 180.0
    }
}

impl Arrivals {
    /// A grid of cells about `cell_nm` wide round `origin`.
    pub fn new(origin: LatLon, depart_ms: i64, cell_nm: f64) -> Arrivals {
        let cell = if cell_nm.is_finite() {
            cell_nm.clamp(0.05, 600.0)
        } else {
            1.0
        };
        let wide = cos(origin.lat_deg.to_radians()).max(0.1);
        Arrivals {
            origin,
            depart_ms,
            dlat: cell / 60.0,
            dlon: cell / 60.0 / wide,
            blocks: BTreeMap::new(),
        }
    }

    /// A place in cells from the origin.
    fn at(&self, p: LatLon) -> Option<(f64, f64)> {
        let x = east_of(self.origin.lon_deg, p.lon_deg) / self.dlon;
        let y = (p.lat_deg - self.origin.lat_deg) / self.dlat;
        (x.abs() < 1e7 && y.abs() < 1e7).then_some((x, y))
    }

    fn place(&self, x: f64, y: f64) -> LatLon {
        LatLon {
            lat_deg: self.origin.lat_deg + y * self.dlat,
            lon_deg: self.origin.lon_deg + x * self.dlon,
        }
    }

    fn set(&mut self, cx: i32, cy: i32, s: u32) {
        let key = (cy.div_euclid(SIDE), cx.div_euclid(SIDE));
        if self.blocks.len() >= MOST_BLOCKS && !self.blocks.contains_key(&key) {
            return;
        }
        let block = self
            .blocks
            .entry(key)
            .or_insert_with(|| Box::new([NONE; BLOCK_CELLS]));
        let i = (cy.rem_euclid(SIDE) * SIDE + cx.rem_euclid(SIDE)) as usize;
        block[i] = block[i].min(s);
    }

    fn seconds(&self, t_ms: i64) -> u32 {
        // (`as` holds a negative or huge time to the range)
        ((t_ms.saturating_sub(self.depart_ms)) / 1000).clamp(0, i64::from(NONE - 1)) as u32
    }

    /// The boat got to `at` at `t_ms`.
    pub fn note(&mut self, at: LatLon, t_ms: i64) {
        if let Some((x, y)) = self.at(at) {
            let s = self.seconds(t_ms);
            self.set(x.round() as i32, y.round() as i32, s);
        }
    }

    /// The boat sailed a leg: every cell on it is reached.
    pub(crate) fn leg(&mut self, from: LatLon, from_ms: i64, to: LatLon, to_ms: i64) {
        let (Some(a), Some(b)) = (self.at(from), self.at(to)) else {
            return;
        };
        let n = (2.0 * hypot(b.0 - a.0, b.1 - a.1))
            .ceil()
            .clamp(1.0, 2000.0);
        let (sa, sb) = (
            f64::from(self.seconds(from_ms)),
            f64::from(self.seconds(to_ms)),
        );
        for k in 0..=n as u32 {
            let f = f64::from(k) / n;
            let (x, y) = (a.0 + (b.0 - a.0) * f, a.1 + (b.1 - a.1) * f);
            let s = (sa + (sb - sa) * f) as u32;
            self.set(x.round() as i32, y.round() as i32, s);
        }
    }

    /// The latest first arrival of any cell, seconds.
    pub(crate) fn latest_s(&self) -> u32 {
        let all = self.blocks.values().flat_map(|b| b.iter());
        all.filter(|&&s| s != NONE).max().map_or(0, |&s| s)
    }

    /// The memory held.
    pub fn bytes(&self) -> u64 {
        self.blocks.len() as u64 * (BLOCK_CELLS as u64 * 4 + 32)
    }

    /// The cells with a time, by (row, column).
    fn cells(&self) -> BTreeMap<(i32, i32), f32> {
        let mut out = BTreeMap::new();
        for (&(by, bx), block) in &self.blocks {
            for (i, &s) in block.iter().enumerate() {
                if s != NONE {
                    let i = i as i32;
                    out.insert((by * SIDE + i / SIDE, bx * SIDE + i % SIDE), s as f32);
                }
            }
        }
        out
    }

    /// The times to draw from: on water only, gaps filled, evened out.
    fn field(&self, water: &dyn Fn(LatLon) -> bool) -> BTreeMap<(i32, i32), f32> {
        let wet = |c: (i32, i32)| water(self.place(f64::from(c.1), f64::from(c.0)));
        let mut known = self.cells();
        known.retain(|&c, _| wet(c));
        // cells with none, between cells that have one
        let mut gaps: BTreeMap<(i32, i32), (f32, f32)> = BTreeMap::new();
        for (&(y, x), &s) in &known {
            for (dy, dx) in [(0, 1), (1, 0), (1, 1), (1, -1)] {
                for d in 2..=GAP + 1 {
                    let Some(&far) = known.get(&(y + dy * d, x + dx * d)) else {
                        continue;
                    };
                    for k in 1..d {
                        let c = (y + dy * k, x + dx * k);
                        if !known.contains_key(&c) {
                            let v = s + (far - s) * k as f32 / d as f32;
                            let sum = gaps.entry(c).or_default();
                            *sum = (sum.0 + v, sum.1 + 1.0);
                        }
                    }
                    break;
                }
            }
        }
        for (c, (sum, n)) in gaps {
            if wet(c) {
                known.insert(c, sum / n);
            }
        }
        // two passes of evening out, over the cells that have times
        for _ in 0..2 {
            known = known
                .iter()
                .map(|(&(y, x), &s)| {
                    let (mut sum, mut n) = (2.0 * s, 2.0);
                    // in opposite pairs, so that an edge does not lean inward
                    for (dy, dx) in [(0, 1), (1, 0), (1, 1), (1, -1)] {
                        if let (Some(a), Some(b)) =
                            (known.get(&(y + dy, x + dx)), known.get(&(y - dy, x - dx)))
                        {
                            sum += a + b;
                            n += 2.0;
                        }
                    }
                    ((y, x), sum / n)
                })
                .collect();
        }
        known
    }
}

/// The edge of the grid a crossing lies on: (row, column, runs north).
type Edge = (i32, i32, bool);

/// The chains of crossing points where the field passes `level`, in cells.
fn contour(field: &BTreeMap<(i32, i32), f32>, level: f32) -> Vec<Vec<(f64, f64)>> {
    let mut at: BTreeMap<Edge, (f64, f64)> = BTreeMap::new();
    let mut next: BTreeMap<Edge, Vec<Edge>> = BTreeMap::new();
    for (&(y, x), &a) in field {
        let (Some(&b), Some(&c), Some(&d)) = (
            field.get(&(y, x + 1)),
            field.get(&(y + 1, x + 1)),
            field.get(&(y + 1, x)),
        ) else {
            continue;
        };
        let inside = [a, b, c, d].map(|v| v < level);
        // bottom, right, top, left
        let edges: [(Edge, [usize; 2]); 4] = [
            ((y, x, false), [0, 1]),
            ((y, x + 1, true), [1, 2]),
            ((y + 1, x, false), [3, 2]),
            ((y, x, true), [0, 3]),
        ];
        let mut cut: Vec<Edge> = Vec::with_capacity(4);
        for (edge, [i, j]) in edges {
            if inside[i] != inside[j] {
                let v = [a, b, c, d];
                let t = f64::from((level - v[i]) / (v[j] - v[i]));
                let (ey, ex, north) = edge;
                let p = if north {
                    (f64::from(ex), f64::from(ey) + t)
                } else {
                    (f64::from(ex) + t, f64::from(ey))
                };
                at.insert(edge, p);
                cut.push(edge);
            }
        }
        // a saddle: the middle says which corners are joined
        if cut.len() == 4 && ((a + b + c + d) / 4.0 < level) != inside[0] {
            cut.rotate_right(1);
        }
        for pair in cut.as_chunks::<2>().0 {
            next.entry(pair[0]).or_default().push(pair[1]);
            next.entry(pair[1]).or_default().push(pair[0]);
        }
    }
    let mut chains = Vec::new();
    // open lines from their ends first, then the loops
    for ends in [1, 2] {
        let starts: Vec<Edge> = next
            .iter()
            .filter(|(_, n)| n.len() == ends)
            .map(|(&e, _)| e)
            .collect();
        for start in starts {
            let mut chain = Vec::new();
            let mut here = start;
            while let Some(other) = next.get_mut(&here).and_then(|n| n.pop()) {
                if chain.is_empty() {
                    chain.push(at[&here]);
                }
                if let Some(n) = next.get_mut(&other)
                    && let Some(i) = n.iter().position(|&e| e == here)
                {
                    n.swap_remove(i);
                }
                chain.push(at[&other]);
                here = other;
            }
            if chain.len() >= 2 {
                chains.push(chain);
            }
        }
    }
    chains
}

fn length(line: &[(f64, f64)]) -> f64 {
    line.windows(2)
        .map(|w| hypot(w[1].0 - w[0].0, w[1].1 - w[0].1))
        .sum()
}

/// Corners cut, the ends kept.
fn smoothed(line: &[(f64, f64)]) -> Vec<(f64, f64)> {
    let mut out = vec![line[0]];
    for w in line.windows(2) {
        let (a, b) = (w[0], w[1]);
        out.push((0.75 * a.0 + 0.25 * b.0, 0.75 * a.1 + 0.25 * b.1));
        out.push((0.25 * a.0 + 0.75 * b.0, 0.25 * a.1 + 0.75 * b.1));
    }
    out.push(line[line.len() - 1]);
    out
}

/// At most `most` points, evenly along the line, the ends kept.
fn thinned(line: Vec<(f64, f64)>, most: usize) -> Vec<(f64, f64)> {
    let n = line.len();
    if n <= most {
        return line;
    }
    (0..most).map(|j| line[j * (n - 1) / (most - 1)]).collect()
}

/// The parts of a line on each side of 180°, longitudes −180…180.
fn split(points: &[LatLon]) -> Vec<Vec<LatLon>> {
    let mut parts = vec![Vec::new()];
    let mut before: Option<LatLon> = None;
    for &p in points {
        let q = LatLon {
            lat_deg: p.lat_deg,
            lon_deg: wrap(p.lon_deg),
        };
        if let Some(a) = before
            && (q.lon_deg - a.lon_deg).abs() > 180.0
        {
            let edge = 180f64.copysign(a.lon_deg);
            let on = east_of(a.lon_deg, q.lon_deg);
            let f = if on == 0.0 {
                0.0
            } else {
                (edge - a.lon_deg) / on
            };
            let lat_deg = a.lat_deg + (q.lat_deg - a.lat_deg) * f.clamp(0.0, 1.0);
            if let Some(part) = parts.last_mut() {
                part.push(LatLon {
                    lat_deg,
                    lon_deg: edge,
                });
            }
            parts.push(vec![LatLon {
                lat_deg,
                lon_deg: -edge,
            }]);
        }
        if let Some(part) = parts.last_mut() {
            part.push(q);
        }
        before = Some(q);
    }
    parts.retain(|p| p.len() >= 2);
    parts
}

/// A line walked there and back: a closed loop of no area, so that whoever
/// closes a ring draws nothing more.
fn ring(mut points: Vec<LatLon>) -> Ring {
    for i in (0..points.len() - 1).rev() {
        points.push(points[i]);
    }
    let nodes = vec![0; points.len()];
    Ring {
        inverted: false,
        parent: None,
        points,
        nodes,
    }
}

/// The time between lines for a search that took `span_s`: whole hours,
/// but for a trip too short to have a dozen.
pub(crate) fn every_s(span_s: u32) -> u32 {
    const STEPS: [u32; 12] = [
        300, 600, 900, 1800, 3600, 7200, 10_800, 14_400, 21_600, 43_200, 86_400, 172_800,
    ];
    STEPS
        .into_iter()
        .find(|&s| span_s / s <= 30 && (s >= 3600 || span_s < 12 * 3600))
        .unwrap_or(172_800)
}

/// [`fronts`], on the places `water` allows and no later than `most_s` after
/// leaving.
pub(crate) fn lines(
    arrivals: &Arrivals,
    every_s: u32,
    most_s: u32,
    water: &dyn Fn(LatLon) -> bool,
) -> Vec<Isochrone> {
    let field = arrivals.field(water);
    let every_ms = i64::from(every_s.max(1)) * 1000;
    let latest = field
        .values()
        .fold(0.0f32, |m, &v| m.max(v))
        .min(most_s as f32);
    let end_ms = arrivals
        .depart_ms
        .saturating_add((f64::from(latest) * 1000.0) as i64);
    let mut time_ms = (arrivals.depart_ms.div_euclid(every_ms) + 1).saturating_mul(every_ms);
    let mut out = Vec::new();
    while time_ms <= end_ms && (out.len() as i64) < MOST_LINES {
        let level = (time_ms - arrivals.depart_ms) as f32 / 1000.0;
        let mut chains = contour(&field, level);
        chains.retain(|c| length(c) >= LEAST_CELLS);
        // each line takes its share of the points of this time
        let total: usize = chains.iter().map(|c| 4 * c.len()).sum();
        let mut rings = Vec::new();
        let mut left = MOST_POINTS;
        for chain in chains {
            let line = smoothed(&smoothed(&chain));
            let share = (MOST_POINTS / 2 * line.len() / total.max(1)).clamp(3, MOST_LINE);
            let places: Vec<LatLon> = thinned(line, share)
                .into_iter()
                .map(|(x, y)| arrivals.place(x, y))
                .collect();
            for part in split(&places) {
                // one more for whoever closes the ring
                let size = 2 * part.len();
                if size <= left {
                    left -= size;
                    rings.push(ring(part));
                }
            }
        }
        if !rings.is_empty() {
            out.push(Isochrone {
                time_ms,
                delta_s: f64::from(every_s),
                rings,
            });
        }
        time_ms = time_ms.saturating_add(every_ms);
    }
    out
}

/// The lines of equal time, `every_s` apart on round times, in order.
///
/// Each ring is a line walked there and back.
pub fn fronts(arrivals: &Arrivals, every_s: u32) -> Vec<Isochrone> {
    lines(arrivals, every_s, u32::MAX, &|_| true)
}
