// SPDX-License-Identifier: GPL-3.0-or-later
//! Drawn charts: the land map's coast, rocks, shoals, walls and a channel.
//! The geometry here is its own, so that it can judge the crate under test.

// each test file uses its own part
#![allow(dead_code)]

use isochrone::geo::LatLon;
use isochrone::hazards::{
    Cell, CheckOptions, Hazards, MaskRequest, Segment, SegmentCheck, SegmentClass,
};
use isochrone::mask::Mask;
use passage::{Land, Res};
use std::cell::{Cell as Count, RefCell};

const NM_PER_DEG: f64 = 60.04;
const M_PER_NM: f64 = 1852.0;

pub fn ll(lat_deg: f64, lon_deg: f64) -> LatLon {
    LatLon { lat_deg, lon_deg }
}

fn wrap(d: f64) -> f64 {
    (d + 180.0).rem_euclid(360.0) - 180.0
}

/// Flat distance, good for the short ones asked here.
pub fn near_nm(a: LatLon, b: LatLon) -> f64 {
    let k = ((a.lat_deg + b.lat_deg) / 2.0).to_radians().cos();
    (a.lat_deg - b.lat_deg).hypot(wrap(a.lon_deg - b.lon_deg) * k) * NM_PER_DEG
}

fn vector(p: LatLon) -> [f64; 3] {
    let (la, lo) = (p.lat_deg.to_radians(), p.lon_deg.to_radians());
    [la.cos() * lo.cos(), la.cos() * lo.sin(), la.sin()]
}

/// Places along the great circle from `a` to `b`, at most `step_m` apart.
pub fn arc(a: LatLon, b: LatLon, step_m: f64) -> Vec<LatLon> {
    let (u, v) = (vector(a), vector(b));
    let dot: f64 = (0..3).map(|i| u[i] * v[i]).sum();
    let angle = dot.clamp(-1.0, 1.0).acos();
    let n = (angle.to_degrees() * NM_PER_DEG * M_PER_NM / step_m)
        .ceil()
        .max(1.0) as usize;
    let mut out = vec![a];
    for k in 1..n {
        let t = k as f64 / n as f64;
        let (s, e) = (((1.0 - t) * angle).sin(), (t * angle).sin());
        let p: [f64; 3] = std::array::from_fn(|i| u[i] * s + v[i] * e);
        out.push(ll(
            p[2].atan2(p[0].hypot(p[1])).to_degrees(),
            p[1].atan2(p[0]).to_degrees(),
        ));
    }
    out.push(b);
    out
}

/// South, west, north, east.
#[derive(Clone, Copy)]
pub struct Box4(pub f64, pub f64, pub f64, pub f64);

impl Box4 {
    fn holds(&self, p: LatLon, by_nm: f64) -> bool {
        let dlat = by_nm / NM_PER_DEG;
        let dlon = dlat / p.lat_deg.to_radians().cos();
        p.lat_deg >= self.0 - dlat
            && p.lat_deg <= self.2 + dlat
            && (p.lon_deg - self.1 + dlon).rem_euclid(360.0) <= self.3 - self.1 + 2.0 * dlon
    }
}

/// Land everywhere in `area` but within half of `width_nm` of the line.
pub struct Channel {
    pub area: Box4,
    pub line: Vec<LatLon>,
    pub width_nm: f64,
}

impl Channel {
    fn off_nm(&self, p: LatLon) -> f64 {
        let k = p.lat_deg.to_radians().cos();
        let flat = |q: LatLon| {
            (
                wrap(q.lon_deg - p.lon_deg) * k * NM_PER_DEG,
                (q.lat_deg - p.lat_deg) * NM_PER_DEG,
            )
        };
        self.line
            .windows(2)
            .map(|w| {
                let ((ax, ay), (bx, by)) = (flat(w[0]), flat(w[1]));
                let (dx, dy) = (bx - ax, by - ay);
                let t = (-(ax * dx + ay * dy) / (dx * dx + dy * dy)).clamp(0.0, 1.0);
                (ax + t * dx).hypot(ay + t * dy)
            })
            .fold(f64::INFINITY, f64::min)
    }
}

#[derive(Clone, Copy, PartialEq)]
pub enum Answer {
    Full,
    /// One answer too few; no mask.
    Short,
    /// Nothing, as a busy service that was given up on.
    /// No mask, but every check.
    NoMask,
    Never,
}

/// Nearer than `nm`? Latitude alone settles most, quickly.
fn within(a: LatLon, b: LatLon, nm: f64) -> bool {
    (a.lat_deg - b.lat_deg).abs() * NM_PER_DEG <= nm * 1.01 && near_nm(a, b) <= nm
}

pub struct TestCharts {
    pub coast: bool,
    /// Middle and radius, nm. Rocks are land, shoals shallow.
    pub rocks: Vec<(LatLon, f64)>,
    pub shoals: Vec<(LatLon, f64)>,
    /// Middle, radius, nm, and depth, m: shallow only where more is asked.
    pub banks: Vec<(LatLon, f64, f64)>,
    pub walls: Vec<Box4>,
    pub channel: Option<Channel>,
    pub uncharted: Vec<Box4>,
    /// A chart with no mask at all for these.
    pub answer: Count<Answer>,
    pub masks: RefCell<Vec<MaskRequest>>,
    pub checks: RefCell<Vec<Vec<Segment>>>,
}

impl TestCharts {
    pub fn open() -> TestCharts {
        TestCharts {
            coast: false,
            rocks: Vec::new(),
            shoals: Vec::new(),
            banks: Vec::new(),
            walls: Vec::new(),
            channel: None,
            uncharted: Vec::new(),
            answer: Count::new(Answer::Full),
            masks: RefCell::default(),
            checks: RefCell::default(),
        }
    }

    /// Rocks of 0.05–0.3 nm and shoals of 0.3–2 nm strewn over `area`.
    pub fn strewn(seed: u64, area: Box4, rocks: usize, shoals: usize) -> TestCharts {
        let mut r = Rng(seed);
        let mut c = TestCharts::open();
        for i in 0..rocks + shoals {
            let at = ll(r.between(area.0, area.2), r.between(area.1, area.3));
            if i < rocks {
                c.rocks.push((at, r.between(0.05, 0.3)));
            } else {
                c.shoals.push((at, r.between(0.3, 2.0)));
            }
        }
        c
    }

    pub fn calls(&self) -> usize {
        self.masks.borrow().len() + self.checks.borrow().len()
    }

    fn coast_land(p: LatLon) -> bool {
        let row = ((p.lat_deg + 90.0) * 50.0).floor() as u32;
        let col = ((p.lon_deg + 180.0).rem_euclid(360.0) * 50.0).floor() as u32;
        Land::world().is_land(Res::Fine, row, col)
    }

    /// What is at `p`, keeping `by_nm` off everything, for `depth_m`.
    fn at(&self, p: LatLon, by_nm: f64, depth_m: f64) -> SegmentClass {
        let circle = |&(m, r): &(LatLon, f64)| within(m, p, r + by_nm);
        let coast = self.coast && {
            let d = by_nm / NM_PER_DEG;
            [(0.0, 0.0), (d, 0.0), (-d, 0.0), (0.0, d), (0.0, -d)]
                .iter()
                .any(|&(y, x)| Self::coast_land(ll(p.lat_deg + y, p.lon_deg + x)))
        };
        let channel = self
            .channel
            .as_ref()
            .is_some_and(|c| c.area.holds(p, 0.0) && c.off_nm(p) > c.width_nm / 2.0 - by_nm);
        if coast
            || channel
            || self.rocks.iter().any(circle)
            || self.walls.iter().any(|w| w.holds(p, by_nm))
        {
            SegmentClass::Land
        } else if self.shoals.iter().any(circle)
            || self
                .banks
                .iter()
                .any(|&(m, r, d)| d < depth_m && within(m, p, r + by_nm))
        {
            SegmentClass::Shallow
        } else if self.uncharted.iter().any(|u| u.holds(p, 0.0)) {
            SegmentClass::Unknown
        } else {
            SegmentClass::Clear
        }
    }

    /// The first place where the route touches land, a rock or a shoal,
    /// looked at every 20 m of each great circle.
    pub fn touches(&self, route: &[LatLon]) -> Option<LatLon> {
        route.windows(2).find_map(|w| {
            arc(w[0], w[1], 20.0).into_iter().find(|&p| {
                matches!(
                    self.at(p, 0.0, 0.0),
                    SegmentClass::Land | SegmentClass::Shallow
                )
            })
        })
    }

    fn cell(&self, s: f64, w: f64, c: f64, clear_nm: f64, depth_m: f64) -> Cell {
        let mid = ll(s + c / 2.0, w + c / 2.0);
        let corner = near_nm(mid, ll(s, w)).max(near_nm(mid, ll(s + c, w)));
        let reach = corner + clear_nm;
        let points = [mid, ll(s, w), ll(s, w + c), ll(s + c, w), ll(s + c, w + c)];
        let circle = |&(m, r): &(LatLon, f64)| within(m, mid, r + reach);
        let mut touched = self.rocks.iter().any(circle) || self.shoals.iter().any(circle);
        touched |= self
            .banks
            .iter()
            .any(|&(m, r, d)| d < depth_m && within(m, mid, r + reach));
        let mut land = self.rocks.iter().any(|&(m, r)| within(m, mid, r - corner));
        for wall in &self.walls {
            let by = clear_nm / NM_PER_DEG;
            touched |= s < wall.2 + by
                && s + c > wall.0 - by
                && w < wall.3 + by * 2.0
                && w + c > wall.1 - by * 2.0;
            land |= points.iter().all(|&p| wall.holds(p, 0.0));
        }
        if let Some(ch) = &self.channel
            && points.iter().any(|&p| ch.area.holds(p, 0.0))
        {
            let half = ch.width_nm / 2.0;
            touched |= points.iter().any(|&p| ch.off_nm(p) > half - clear_nm);
            land |= ch.off_nm(mid) - corner > half && ch.area.holds(mid, 0.0);
        }
        if self.coast {
            // the fine land cells the cell lies over, with and without reach
            let over = |by: f64| {
                let line = |x: f64| (x * 50.0).floor() as i64;
                let (r0, r1) = (line(s - by + 1e-9), line(s + c + by - 1e-9));
                let (c0, c1) = (line(w - by * 2.0 + 1e-9), line(w + c + by * 2.0 - 1e-9));
                let (mut any, mut all) = (false, true);
                for y in r0..=r1 {
                    for x in c0..=c1 {
                        let p = ll((y as f64 + 0.5) / 50.0, (x as f64 + 0.5) / 50.0);
                        let is = Self::coast_land(p);
                        any |= is;
                        all &= is;
                    }
                }
                (any, all)
            };
            touched |= over(clear_nm / NM_PER_DEG).0;
            land |= over(0.0).1;
        }
        let uncharted = self
            .uncharted
            .iter()
            .any(|u| s < u.2 && s + c > u.0 && w < u.3 && w + c > u.1);
        let whole = self
            .uncharted
            .iter()
            .any(|u| points.iter().all(|&p| u.holds(p, 0.0)));
        if land {
            Cell::Land
        } else if touched || (uncharted && !whole) {
            Cell::Check
        } else if whole {
            Cell::OpenUncharted
        } else {
            Cell::Open
        }
    }
}

impl Hazards for TestCharts {
    fn check_segments(&self, segments: &[Segment], options: &CheckOptions) -> Vec<SegmentCheck> {
        self.checks.borrow_mut().push(segments.to_vec());
        if self.answer.get() == Answer::Never {
            return Vec::new();
        }
        let by = options.clearance_m / M_PER_NM;
        let mut out: Vec<SegmentCheck> = segments
            .iter()
            .map(|s| {
                let mut worst = SegmentCheck::CLEAR;
                for p in arc(s.from, s.to, 10.0) {
                    let class = self.at(p, by, options.min_depth_m);
                    if class.rank() > worst.class.rank() {
                        worst = SegmentCheck {
                            class,
                            first_failure: Some(p),
                        };
                    }
                }
                worst
            })
            .collect();
        if self.answer.get() == Answer::Short {
            out.pop();
        }
        out
    }

    fn mask(&self, q: &MaskRequest) -> Option<Mask> {
        self.masks.borrow_mut().push(*q);
        if self.answer.get() != Answer::Full {
            return None;
        }
        let columns = ((q.east_deg - q.west_deg) / q.cell_deg).round() as u32;
        let rows = ((q.north_deg - q.south_deg) / q.cell_deg).round() as u32;
        let mut m = Mask::new(q.south_deg, q.west_deg, q.cell_deg, columns, rows).ok()?;
        let by = q.options.clearance_m / M_PER_NM;
        for r in 0..rows {
            for c in 0..columns {
                let s = q.south_deg + f64::from(r) * q.cell_deg;
                let w = q.west_deg + f64::from(c) * q.cell_deg;
                m.set(c, r, self.cell(s, w, q.cell_deg, by, q.options.min_depth_m));
            }
        }
        Some(m)
    }
}

/// SplitMix64.
pub struct Rng(pub u64);

impl Rng {
    pub fn between(&mut self, a: f64, b: f64) -> f64 {
        self.0 = self.0.wrapping_add(0x9e37_79b9_7f4a_7c15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
        a + (b - a) * ((z ^ (z >> 31)) as f64 / u64::MAX as f64)
    }
}
