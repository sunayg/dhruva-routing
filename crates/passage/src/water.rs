// SPDX-License-Identifier: GPL-3.0-or-later
//! Water only, no wind: can the sketch be followed? Where the charts say it
//! cannot, which cells of the hint grid to close.
//!
//! This only steers the next sketch. It judges no leg.

use crate::strip::{CHECK, COARSE, Chart, FINE, LAND, NOT_KNOWN, OPEN, SPLIT, UNCHARTED};
use crate::{Hint, HintGrid, Stop};
use isochrone::geo::{LatLon, gc_destination, gc_distance_nm, gc_inverse};
use libm::{ceil, floor};
use std::cmp::Reverse;
use std::collections::{BTreeMap, BTreeSet, BinaryHeap, HashMap, HashSet};

/// The sketch is looked at this often, nm.
const SAMPLE_NM: f64 = 0.2;
/// A flood gives up past this many cells, and then closes nothing.
const MOST_NODES: usize = 300_000;
/// The box round a stretch reaches this far from its middle, degrees.
const LEAST_HALF_DEG: f64 = 0.15;
const MOST_HALF_DEG: f64 = 1.0;
/// No more samples than this.
const MOST_SAMPLES: f64 = 100_000.0;

const FROM_A: u8 = 1;
const FROM_B: u8 = 2;
const FROM_EDGE: u8 = 4;

/// A coarse cell, or a fine one inside a coarse cell in doubt. Columns run
/// on past ±180.
#[derive(Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Debug)]
struct Node {
    fine: bool,
    x: i64,
    y: i64,
}

impl Node {
    fn middle(self) -> LatLon {
        let per = (if self.fine { FINE } else { COARSE }).per as f64;
        LatLon {
            lat_deg: (self.y as f64 + 0.5) / per,
            lon_deg: ((self.x as f64 + 0.5) / per + 180.0).rem_euclid(360.0) - 180.0,
        }
    }

    /// In fine cells, to order a flood by.
    fn at(self) -> (i64, i64) {
        if self.fine {
            (self.x, self.y)
        } else {
            (self.x * SPLIT + SPLIT / 2, self.y * SPLIT + SPLIT / 2)
        }
    }
}

/// The box a flood keeps to, in coarse cells.
#[derive(Clone, Copy)]
struct Bounds {
    x: (i64, i64),
    y: (i64, i64),
}

impl Bounds {
    fn holds(&self, x: i64, y: i64) -> bool {
        x >= self.x.0 && x <= self.x.1 && y >= self.y.0 && y <= self.y.1
    }
}

/// Not known counts as water here: nothing is closed for want of an answer.
fn open(chart: &Chart, v: u8) -> bool {
    v == OPEN || v == NOT_KNOWN || (v == UNCHARTED && !chart.avoid_unknown())
}

fn coarse(chart: &mut Chart, x: i64, y: i64) -> u8 {
    chart.cell(COARSE, x, y, true).unwrap_or(CHECK)
}

/// May water be taken to lie in this fine cell? In doubt near an end it may:
/// the exact check decides there.
fn fine(chart: &mut Chart, x: i64, y: i64) -> bool {
    let v = chart.cell(FINE, x, y, true).unwrap_or(CHECK);
    open(chart, v) || (v == CHECK && chart.near_end(FINE, x, y))
}

/// The node a place is in.
fn node(chart: &mut Chart, lat: f64, lon: f64) -> Node {
    let cell = |v: f64, per: i64| floor(v * per as f64) as i64;
    let (x, y) = (cell(lon, COARSE.per), cell(lat, COARSE.per));
    if coarse(chart, x, y) == CHECK {
        Node {
            fine: true,
            x: cell(lon, FINE.per),
            y: cell(lat, FINE.per),
        }
    } else {
        Node { fine: false, x, y }
    }
}

/// What a flood takes for water.
#[derive(Clone, Copy)]
enum Rule<'a> {
    /// As [`open`], and in doubt near an end.
    Usual,
    /// All the charts do not call land, for fine cells.
    Loose,
    /// Only what the charts show to be water: see [`way_out`].
    Shown(&'a HintGrid),
}

/// Do the charts show this node to be water? Not where they did not answer,
/// and not where nothing is charted on the map's land: many charts call all
/// the country behind a coast open and uncharted.
fn shown(chart: &Chart, hint: &HintGrid, n: Node, v: u8) -> bool {
    v == OPEN
        || (v == UNCHARTED
            && !chart.avoid_unknown()
            && hint
                .cell(n.middle())
                .is_some_and(|c| hint.hint(c) == Hint::Water))
}

/// The cells next to `n` that hold water.
fn neighbours(chart: &mut Chart, bounds: Bounds, n: Node, rule: Rule, out: &mut Vec<Node>) {
    let fine = |chart: &mut Chart, x, y| match rule {
        Rule::Usual => fine(chart, x, y),
        Rule::Loose => chart.cell(FINE, x, y, true).unwrap_or(CHECK) != LAND,
        Rule::Shown(hint) => {
            let v = chart.cell(FINE, x, y, true).unwrap_or(CHECK);
            shown(chart, hint, Node { fine: true, x, y }, v)
                || (v == CHECK && chart.near_end(FINE, x, y))
        }
    };
    out.clear();
    for dx in -1..=1 {
        for dy in -1..=1 {
            if dx == 0 && dy == 0 {
                continue;
            }
            let (x, y) = (n.x + dx, n.y + dy);
            let (px, py) = if n.fine {
                (x.div_euclid(SPLIT), y.div_euclid(SPLIT))
            } else {
                (x, y)
            };
            if !bounds.holds(px, py) {
                continue;
            }
            let v = coarse(chart, px, py);
            let whole = Node {
                fine: false,
                x: px,
                y: py,
            };
            let water = match rule {
                Rule::Shown(hint) => shown(chart, hint, whole, v),
                _ => open(chart, v),
            };
            if water {
                out.push(whole);
            } else if v != CHECK {
                continue;
            } else if n.fine {
                if fine(chart, x, y) {
                    out.push(Node { fine: true, x, y });
                }
            } else {
                // its fine cells along the side or corner shared with `n`
                let along = |d: i64, cell: i64| match d {
                    -1 => cell * SPLIT + SPLIT - 1..=cell * SPLIT + SPLIT - 1,
                    1 => cell * SPLIT..=cell * SPLIT,
                    _ => cell * SPLIT..=cell * SPLIT + SPLIT - 1,
                };
                for fx in along(dx, x) {
                    for fy in along(dy, y) {
                        if fine(chart, fx, fy) {
                            out.push(Node {
                                fine: true,
                                x: fx,
                                y: fy,
                            });
                        }
                    }
                }
            }
        }
    }
}

struct Flood {
    reached: Vec<Node>,
    /// The goal was met, or the flood grew too big to tell.
    met: bool,
}

/// All the water reachable from the seeds, the part nearest the goal first.
fn flood(chart: &mut Chart, bounds: Bounds, seeds: &[Node], goal: Option<Node>) -> Flood {
    let far = |n: Node| {
        goal.map_or(0, |g| {
            let (a, b) = (n.at(), g.at());
            (a.0 - b.0).unsigned_abs().max((a.1 - b.1).unsigned_abs())
        })
    };
    let mut seen: HashSet<Node> = HashSet::new();
    let mut queue = BinaryHeap::new();
    let mut reached = Vec::new();
    for &s in seeds {
        if seen.insert(s) {
            queue.push(Reverse((far(s), s)));
            reached.push(s);
        }
    }
    let mut near = Vec::new();
    let mut met = goal.is_some_and(|g| seen.contains(&g));
    while !met && let Some(Reverse((_, n))) = queue.pop() {
        neighbours(chart, bounds, n, Rule::Usual, &mut near);
        for &m in &near {
            if seen.insert(m) {
                queue.push(Reverse((far(m), m)));
                reached.push(m);
                met |= goal == Some(m);
            }
        }
        met |= reached.len() > MOST_NODES;
    }
    Flood { reached, met }
}

/// The water on the edge of the box: a way out of it.
fn edge(chart: &mut Chart, b: Bounds) -> Vec<Node> {
    let mut out = Vec::new();
    let sides = (b.x.0..=b.x.1)
        .flat_map(|x| [(x, b.y.0), (x, b.y.1)])
        .chain((b.y.0..=b.y.1).flat_map(|y| [(b.x.0, y), (b.x.1, y)]));
    for (x, y) in sides {
        let v = coarse(chart, x, y);
        if open(chart, v) {
            out.push(Node { fine: false, x, y });
        } else if v == CHECK {
            // the fine cells along the outer side
            for k in 0..SPLIT {
                let mut add = |fx, fy| {
                    if fine(chart, fx, fy) {
                        out.push(Node {
                            fine: true,
                            x: fx,
                            y: fy,
                        });
                    }
                };
                let (x0, y0) = (x * SPLIT, y * SPLIT);
                if x == b.x.0 {
                    add(x0, y0 + k);
                }
                if x == b.x.1 {
                    add(x0 + SPLIT - 1, y0 + k);
                }
                if y == b.y.0 {
                    add(x0 + k, y0);
                }
                if y == b.y.1 {
                    add(x0 + k, y0 + SPLIT - 1);
                }
            }
        }
    }
    out
}

/// How far round an end the water is followed, degrees of latitude.
const ROUND_END_DEG: f64 = 0.1;

/// Is `at` shut in by land within a few miles, with `other` outside? Only
/// cells the charts call land shut: what is in doubt, not charted or not
/// answered counts as water. So an end in a land cell is shut in, and so is
/// a basin with no mouth.
pub(crate) fn enclosed(chart: &mut Chart, at: LatLon, other: LatLon) -> bool {
    if !chart.active() || !(at.lat_deg.abs() <= 80.0 && other.lat_deg.abs() <= 90.0) {
        return false;
    }
    let (lat, lon) = (at.lat_deg, at.lon_deg);
    let wide = ROUND_END_DEG / libm::cos(lat.to_radians()).max(0.2);
    let cell = |v: f64| floor(v * COARSE.per as f64) as i64;
    let bounds = Bounds {
        x: (cell(lon - wide), cell(lon + wide)),
        y: (cell(lat - ROUND_END_DEG), cell(lat + ROUND_END_DEG)),
    };
    let first = node(chart, lat, lon);
    let own = chart
        .cell(
            if first.fine { FINE } else { COARSE },
            first.x,
            first.y,
            true,
        )
        .unwrap_or(CHECK);
    if own == LAND {
        return true;
    }
    // the other end, in the same run of longitudes
    let east = (other.lon_deg - lon + 180.0).rem_euclid(360.0) - 180.0;
    let goal = node(chart, other.lat_deg, lon + east);
    let mut seen: HashSet<Node> = HashSet::new();
    seen.insert(first);
    let (mut todo, mut near) = (vec![first], Vec::new());
    while let Some(n) = todo.pop() {
        let (x, y) = if n.fine {
            (n.x.div_euclid(SPLIT), n.y.div_euclid(SPLIT))
        } else {
            (n.x, n.y)
        };
        let out = x == bounds.x.0 || x == bounds.x.1 || y == bounds.y.0 || y == bounds.y.1;
        if out || n == goal || seen.len() > MOST_NODES {
            return false;
        }
        neighbours(chart, bounds, n, Rule::Loose, &mut near);
        for &m in &near {
            if seen.insert(m) {
                todo.push(m);
            }
        }
    }
    true
}

/// A water of this many cells of the hint grid is the sea.
const SEA_CELLS: usize = 200;
/// How far round an end the way out is looked for, degrees of latitude.
const WAY_HALF_DEG: f64 = 0.75;
/// The most blocks of the charts read to find one way out.
const MOST_WAY_READS: u64 = 300;
/// What one cell of that flood takes, bytes.
const BYTES_A_WAY_NODE: u64 = 100;

/// Do the charts agree with the map that the water here is open: no land of
/// theirs at the middle of the hint cell at `p` or of those round it? A
/// river's mouth can reach past where the map's sea begins.
fn clear_round(hint: &HintGrid, chart: &mut Chart, p: LatLon) -> bool {
    let Some(c) = hint.cell(p) else { return false };
    let here = hint.centre(c);
    let apart = hint.cell_nm() / 60.0;
    let per = COARSE.per as f64;
    (-1..=1).all(|r| {
        (-1..=1).all(|k| {
            let v = coarse(
                chart,
                floor((here.lon_deg + f64::from(k) * apart) * per) as i64,
                floor((here.lat_deg + f64::from(r) * apart) * per) as i64,
            );
            v != LAND && v != NOT_KNOWN
        })
    })
}

/// An end the map cuts off from the sea, up a river or a long inlet: flood
/// the water the charts show from it to the sea, or to `other`, and open
/// the hint cells the shortest such way goes through. Where the charts show
/// none, the hint is left as it is. `go_on` is told the bytes held.
pub(crate) fn way_out(
    hint: &mut HintGrid,
    chart: &mut Chart,
    at: LatLon,
    other: LatLon,
    go_on: &mut dyn FnMut(u64) -> Result<(), Stop>,
) -> Result<(), Stop> {
    if !chart.active() || !(at.lat_deg.abs() <= 80.0 && other.lat_deg.abs() <= 80.0) {
        return Ok(());
    }
    let mut small = BTreeSet::new();
    let sea = |hint: &HintGrid, p, small: &mut BTreeSet<u32>| {
        hint.cell(p)
            .is_some_and(|c| hint.open_sea(c, SEA_CELLS, small))
    };
    if sea(hint, at, &mut small) {
        return Ok(());
    }
    let (lat, lon) = (at.lat_deg, at.lon_deg);
    let wide = WAY_HALF_DEG / libm::cos(lat.to_radians()).max(0.2);
    let cell = |v: f64| floor(v * COARSE.per as f64) as i64;
    let bounds = Bounds {
        x: (cell(lon - wide), cell(lon + wide)),
        y: (cell(lat - WAY_HALF_DEG), cell(lat + WAY_HALF_DEG)),
    };
    let first = node(chart, lat, lon);
    let east = (other.lon_deg - lon + 180.0).rem_euclid(360.0) - 180.0;
    let goal = node(chart, other.lat_deg, lon + east);
    // each node with the one it was reached from, and how far it is
    let mut nodes: Vec<(Node, usize, i64)> = vec![(first, 0, 0)];
    let mut index = HashMap::from([(first, 0usize)]);
    let mut queue = BinaryHeap::from([Reverse((0i64, 0usize))]);
    let reads = chart.reads();
    let mut near = Vec::new();
    let mut taken = 0u64;
    let mut found = None;
    while let Some(Reverse((far, i))) = queue.pop() {
        let (n, _, best) = nodes[i];
        if far > best {
            continue;
        }
        if n == goal || (sea(hint, n.middle(), &mut small) && clear_round(hint, chart, n.middle()))
        {
            found = Some(i);
            break;
        }
        taken += 1;
        if taken.is_multiple_of(256) {
            go_on(BYTES_A_WAY_NODE * nodes.len() as u64)?;
        }
        if nodes.len() > MOST_NODES || chart.reads() - reads > MOST_WAY_READS {
            break;
        }
        neighbours(chart, bounds, n, Rule::Shown(hint), &mut near);
        for &m in &near {
            let (a, b) = (n.at(), m.at());
            let (dx, dy) = ((a.0 - b.0).abs(), (a.1 - b.1).abs());
            // near enough the length, in whole numbers
            let there = far + 2 * dx.max(dy) + dx.min(dy);
            match index.get(&m) {
                Some(&j) if nodes[j].2 <= there => {}
                Some(&j) => {
                    nodes[j] = (m, i, there);
                    queue.push(Reverse((there, j)));
                }
                None => {
                    index.insert(m, nodes.len());
                    queue.push(Reverse((there, nodes.len())));
                    nodes.push((m, i, there));
                }
            }
        }
    }
    go_on(BYTES_A_WAY_NODE * nodes.len() as u64)?;
    let Some(mut i) = found else { return Ok(()) };
    // every cell the way crosses, looked at each eighth of a cell
    let step_nm = hint.cell_nm() / 8.0;
    let mut to = nodes[i].0.middle();
    loop {
        let from = if i == 0 {
            at
        } else {
            nodes[nodes[i].1].0.middle()
        };
        let dlon = (to.lon_deg - from.lon_deg + 180.0).rem_euclid(360.0) - 180.0;
        let parts = ceil(gc_distance_nm(from, to) / step_nm).clamp(1.0, 1000.0) as u32;
        for k in 0..=parts {
            let f = f64::from(k) / f64::from(parts);
            let p = LatLon {
                lat_deg: from.lat_deg + (to.lat_deg - from.lat_deg) * f,
                lon_deg: (from.lon_deg + dlon * f + 180.0).rem_euclid(360.0) - 180.0,
            };
            if let Some(c) = hint.cell(p) {
                hint.open_way(c);
            }
        }
        if i == 0 {
            return Ok(());
        }
        i = nodes[i].1;
        to = from;
    }
}

/// Places along the sketch, longitudes running on past ±180.
fn samples(route: &[LatLon]) -> Vec<(f64, f64)> {
    let mut out: Vec<(f64, f64)> = Vec::new();
    let mut push = |p: LatLon| {
        if !(p.lat_deg.abs() <= 85.0 && p.lon_deg.is_finite()) {
            return;
        }
        let lon = out.last().map_or(p.lon_deg, |&(_, l)| {
            l + (p.lon_deg - l + 180.0).rem_euclid(360.0) - 180.0
        });
        out.push((p.lat_deg, lon));
    };
    if let Some(&first) = route.first() {
        push(first);
    }
    let mut total = 0.0;
    for leg in route.windows(2) {
        let (bearing, distance) = gc_inverse(leg[0], leg[1]);
        let n = ceil(gc_distance_nm(leg[0], leg[1]) / SAMPLE_NM);
        let n = if n >= 1.0 { n } else { 1.0 };
        total += n;
        if total > MOST_SAMPLES {
            break;
        }
        for k in 1..n as u32 {
            push(gc_destination(leg[0], bearing, distance * f64::from(k) / n));
        }
        push(leg[1]);
    }
    out
}

/// The hint cells to close for one stretch from `a` to `b` that water does
/// not join: those in the box with no water the charts know of, those that
/// both sides reach, and a wall where the two sides meet.
#[allow(clippy::too_many_arguments)]
fn close(
    hint: &HintGrid,
    chart: &mut Chart,
    bounds: Bounds,
    ends: [LatLon; 2],
    na: Node,
    nb: Node,
    shut: &mut BTreeSet<u32>,
) {
    let a = flood(chart, bounds, &[na], Some(nb));
    if a.met {
        return;
    }
    let b = flood(chart, bounds, &[nb], None);
    let seeds = edge(chart, bounds);
    let out = flood(chart, bounds, &seeds, None);
    if b.met || out.met {
        return;
    }
    let mut flags: BTreeMap<u32, u8> = BTreeMap::new();
    for (set, bit) in [(&a, FROM_A), (&b, FROM_B), (&out, FROM_EDGE)] {
        for n in &set.reached {
            if let Some(c) = hint.cell(n.middle()) {
                *flags.entry(c).or_default() |= bit;
            }
        }
    }
    let cell = hint.cell_nm() / 60.0;
    let per = COARSE.per as f64;
    // whole hint cells inside the box only, and never at the ends
    let west = bounds.x.0 as f64 / per + cell / 2.0;
    let east = (bounds.x.1 + 1) as f64 / per - cell / 2.0;
    let south = bounds.y.0 as f64 / per + cell / 2.0;
    let north = (bounds.y.1 + 1) as f64 / per - cell / 2.0;
    let may = |c: u32| {
        let p = hint.centre(c);
        let wide = (east - west).max(0.0);
        hint.hint(c) == Hint::Water
            && p.lat_deg >= south - 1e-9
            && p.lat_deg <= north + 1e-9
            && (p.lon_deg - west + 1e-9).rem_euclid(360.0) <= wide + 2e-9
            && ends
                .iter()
                .all(|&e| gc_distance_nm(p, e) > 2.0 * hint.cell_nm())
    };
    // every hint cell of the box, by places half a cell apart
    let rows = ceil((north - south) / (cell / 2.0)).max(0.0) as u32;
    let columns = ceil((east - west) / (cell / 2.0)).max(0.0) as u32;
    for r in 0..=rows {
        for k in 0..=columns {
            let p = LatLon {
                lat_deg: (south + f64::from(r) * cell / 2.0).min(north),
                lon_deg: ((west + f64::from(k) * cell / 2.0).min(east) + 180.0).rem_euclid(360.0)
                    - 180.0,
            };
            if let Some(c) = hint.cell(p) {
                let v = flags.get(&c).copied().unwrap_or(0);
                if (v == 0 || v & (FROM_A | FROM_B) == FROM_A | FROM_B) && may(c) {
                    shut.insert(c);
                }
            }
        }
    }
    for (&c, &v) in &flags {
        if v & (FROM_A | FROM_B) != FROM_A {
            continue;
        }
        let here = hint.centre(c);
        for dr in -1..=1 {
            for dc in -1..=1 {
                let next = hint.cell(LatLon {
                    lat_deg: here.lat_deg + f64::from(dr) * cell,
                    lon_deg: here.lon_deg + f64::from(dc) * cell,
                });
                if let Some(m) = next
                    && flags
                        .get(&m)
                        .is_some_and(|&u| u & (FROM_A | FROM_B) == FROM_B)
                    && may(m)
                {
                    shut.insert(m);
                }
            }
        }
    }
}

/// Walk the sketch from its point `from` on. Where it crosses cells that are
/// not open and no water leads round nearby, give the hint cells to close,
/// in order of their numbers. Blocks far from hint land are not read, and
/// blocks the charts do not answer close nothing.
pub fn follow(
    hint: &HintGrid,
    chart: &mut Chart,
    sketch: &[LatLon],
    from: usize,
) -> Result<Vec<u32>, Stop> {
    follow_wider(hint, chart, sketch, from, 0)
}

/// [`follow`], looking twice as far round for each of `closings`: sketches
/// that keep meeting the same long shore should not learn it bit by bit.
pub(crate) fn follow_wider(
    hint: &HintGrid,
    chart: &mut Chart,
    sketch: &[LatLon],
    from: usize,
    closings: u32,
) -> Result<Vec<u32>, Stop> {
    let least_half = (LEAST_HALF_DEG * f64::from(1u32 << closings.min(8))).min(MOST_HALF_DEG);
    let route = sketch.get(from..).unwrap_or(&[]);
    let (Some(&first), Some(&last)) = (sketch.first(), sketch.last()) else {
        return Ok(Vec::new());
    };
    if !chart.active() {
        return Ok(Vec::new());
    }
    let places = samples(route);
    let blocked: Vec<bool> = places
        .iter()
        .map(|&(lat, lon)| {
            let p = LatLon {
                lat_deg: lat,
                lon_deg: (lon + 180.0).rem_euclid(360.0) - 180.0,
            };
            if !chart.wants(hint, p, p) {
                return false;
            }
            let per = COARSE.per as f64;
            let v = coarse(chart, floor(lon * per) as i64, floor(lat * per) as i64);
            !open(chart, v)
        })
        .collect();
    let mut shut = BTreeSet::new();
    let mut i = 0;
    while i < places.len() {
        if !blocked[i] {
            i += 1;
            continue;
        }
        let mut j = i;
        while j < places.len() && blocked[j] {
            j += 1;
        }
        // the open places on both sides, or the route's own ends
        let (a, b) = (i.saturating_sub(1), j.min(places.len() - 1));
        i = j;
        let mut span = [f64::MAX, f64::MAX, f64::MIN, f64::MIN];
        for &(lat, lon) in &places[a..=b] {
            span = [
                span[0].min(lon),
                span[1].min(lat),
                span[2].max(lon),
                span[3].max(lat),
            ];
        }
        let half =
            (1.5 * (span[2] - span[0]).max(span[3] - span[1])).clamp(least_half, MOST_HALF_DEG);
        let middle = ((span[0] + span[2]) / 2.0, (span[1] + span[3]) / 2.0);
        // the box holds the whole stretch, however long
        let cell = |v: f64| floor(v * COARSE.per as f64) as i64;
        let bounds = Bounds {
            x: (
                cell((middle.0 - half).min(span[0] - 0.02)),
                cell((middle.0 + half).max(span[2] + 0.02)),
            ),
            y: (
                cell((middle.1 - half).min(span[1] - 0.02)),
                cell((middle.1 + half).max(span[3] + 0.02)),
            ),
        };
        let na = node(chart, places[a].0, places[a].1);
        let nb = node(chart, places[b].0, places[b].1);
        close(hint, chart, bounds, [first, last], na, nb, &mut shut);
    }
    Ok(shut.into_iter().collect())
}
