// SPDX-License-Identifier: GPL-3.0-or-later
// Written for Dhruva (design routing-plugin §8.5); no upstream code.

//! Via marks: the no-go circle, and the gate of a mark to round or a gap
//! to pass between.
//!
//! The circle is supplied to a leg's routing by wrapping the caller's
//! [`Hazards`] ([`WithCircles`]): a segment that touches it is land.

use crate::Side;
use crate::gate::{Frame, Gate, NM_PER_DEG, bearing_of, dir, norm};
use isochrone::geo::{LatLon, gc_bearing_deg, gc_distance_nm};
use isochrone::hazards::{
    Cell, CheckOptions, Hazards, Mask, MaskRequest, Segment, SegmentCheck, SegmentClass,
};
use libm::sqrt;

/// The length of a gate round a mark, nm (design §8.5).
pub const GATE_LENGTH_NM: f64 = 20.0;
/// The circle is tested 1% wider than the clearance: the test is on a flat
/// plane, and a route must come out at *no less than* the clearance.
pub const CIRCLE_SLACK: f64 = 1.01;
/// A leg is routed to the gate this far outside the circle's edge, nm.
pub const TARGET_OFFSET_NM: f64 = 0.1;
/// A gate shorter than this is no gate, nm.
pub const MIN_GATE_NM: f64 = 0.1;
/// Iterations of the search for land along a gate when the host gives no
/// failure point.
const CUT_ITERATIONS: u32 = 24;

/// A no-go circle.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Circle {
    pub center: LatLon,
    pub radius_nm: f64,
}

impl Circle {
    /// The circle of a mark with its clearance (with the slack).
    pub fn of_mark(center: LatLon, clearance_nm: f64) -> Circle {
        Circle {
            center,
            radius_nm: clearance_nm * CIRCLE_SLACK,
        }
    }

    /// Where, as a fraction along `p → q`, the segment first enters the
    /// circle (0 when it starts inside); `None` if it never does.
    pub fn first_hit(&self, p: LatLon, q: LatLon) -> Option<f64> {
        let f = Frame::new(self.center);
        let (px, py) = f.xy(p);
        let (qx, qy) = f.xy(q);
        let (dx, dy) = (qx - px, qy - py);
        let a = dx * dx + dy * dy;
        let c = px * px + py * py - self.radius_nm * self.radius_nm;
        if c < 0.0 {
            return Some(0.0);
        }
        if a <= 0.0 || !a.is_finite() {
            return None;
        }
        let b = px * dx + py * dy;
        let disc = b * b - a * c;
        if disc < 0.0 {
            return None;
        }
        let t1 = (-b - sqrt(disc)) / a;
        (0.0..=1.0).contains(&t1).then_some(t1)
    }
}

/// The caller's hazards plus no-go circles, which count as land.
pub struct WithCircles<'a> {
    pub inner: &'a dyn Hazards,
    pub circles: Vec<Circle>,
}

impl Hazards for WithCircles<'_> {
    /// True whenever there is a circle: the engine skips all checks of an
    /// inactive source, which would drop the circle.
    fn active(&self) -> bool {
        !self.circles.is_empty() || self.inner.active()
    }

    fn check_segments(&self, segments: &[Segment], options: &CheckOptions) -> Vec<SegmentCheck> {
        let mut out = if self.inner.active() {
            self.inner.check_segments(segments, options)
        } else {
            vec![SegmentCheck::CLEAR; segments.len()]
        };
        // a wrong-length answer is the engine's to refuse: leave it
        if out.len() != segments.len() {
            return out;
        }
        for (s, c) in segments.iter().zip(out.iter_mut()) {
            let hit = self
                .circles
                .iter()
                .filter_map(|ci| ci.first_hit(s.from, s.to))
                .fold(None, |m: Option<f64>, t| Some(m.map_or(t, |m| m.min(t))));
            let Some(t) = hit else { continue };
            let at = LatLon {
                lat_deg: s.from.lat_deg + t * (s.to.lat_deg - s.from.lat_deg),
                lon_deg: s.from.lon_deg + t * (s.to.lon_deg - s.from.lon_deg),
            };
            // keep the host's answer if it fails earlier along the segment
            let host_first = (c.class == SegmentClass::Land)
                .then_some(c.first_failure)
                .flatten()
                .map(|f| gc_distance_nm(s.from, f));
            if host_first.is_some_and(|d| d <= gc_distance_nm(s.from, at)) {
                continue;
            }
            *c = SegmentCheck {
                class: SegmentClass::Land,
                first_failure: Some(at),
            };
        }
        out
    }

    /// The caller's mask with every cell a circle touches turned to
    /// `Check`, so a segment through a circle is never waved through as
    /// open water. (`None` stays `None`: then every segment is checked.)
    fn mask(&self, request: &MaskRequest) -> Option<Mask> {
        let mut m = self.inner.mask(request)?;
        if self.circles.is_empty() || m.cell_deg <= 0.0 || m.columns == 0 {
            return Some(m);
        }
        // a cell's reach from its centre, nm: half its diagonal
        let half_nm = 0.71 * m.cell_deg * NM_PER_DEG;
        for ci in &self.circles {
            let reach_nm = ci.radius_nm + half_nm;
            let reach_deg = reach_nm / NM_PER_DEG + m.cell_deg;
            let (lat_lo, lat_hi) = (ci.center.lat_deg - reach_deg, ci.center.lat_deg + reach_deg);
            let cos_lat = libm::cos(ci.center.lat_deg.clamp(-89.0, 89.0).to_radians()).max(0.01);
            let lon_reach = reach_deg / cos_lat;
            let (lon_lo, lon_hi) = (ci.center.lon_deg - lon_reach, ci.center.lon_deg + lon_reach);
            let row_lo = (((lat_lo - m.south_deg) / m.cell_deg).floor().max(0.0)) as u32;
            let row_hi = (((lat_hi - m.south_deg) / m.cell_deg).floor().max(-1.0) + 1.0)
                .clamp(0.0, f64::from(m.rows)) as u32;
            let col_lo = (((lon_lo - m.west_deg) / m.cell_deg).floor().max(0.0)) as u32;
            let col_hi = (((lon_hi - m.west_deg) / m.cell_deg).floor().max(-1.0) + 1.0)
                .clamp(0.0, f64::from(m.columns)) as u32;
            for r in row_lo..row_hi.min(m.rows) {
                for c in col_lo..col_hi.min(m.columns) {
                    let idx = r as usize * m.columns as usize + c as usize;
                    let centre = LatLon {
                        lat_deg: m.south_deg + (f64::from(r) + 0.5) * m.cell_deg,
                        lon_deg: m.west_deg + (f64::from(c) + 0.5) * m.cell_deg,
                    };
                    if gc_distance_nm(centre, ci.center) <= reach_nm * 1.05
                        && let Some(cell) = m.cells.get_mut(idx)
                        && *cell == Cell::Open
                    {
                        *cell = Cell::Check;
                    }
                }
            }
        }
        Some(m)
    }
}

/// The circular mean of two bearings, degrees; the first if they are
/// opposite.
pub fn mean_bearing(a_deg: f64, b_deg: f64) -> f64 {
    let (ax, ay) = dir(a_deg);
    let (bx, by) = dir(b_deg);
    let (sx, sy) = (ax + bx, ay + by);
    if norm(sx, sy) < 1e-6 {
        a_deg
    } else {
        bearing_of(sx, sy)
    }
}

/// Where along a gate line `a → b` the first land is, nm from `a`, or
/// `None` if there is none: from the host's failure point, or by halving.
fn first_land_nm(a: LatLon, b: LatLon, hazards: &dyn Hazards) -> Option<f64> {
    if !hazards.active() {
        return None;
    }
    let options = CheckOptions {
        min_depth_m: 0.0,
        clearance_m: 0.0,
    };
    let ask = |from: LatLon, to: LatLon| -> Option<SegmentCheck> {
        let r = hazards.check_segments(&[Segment { from, to }], &options);
        (r.len() == 1).then(|| r[0])
    };
    let whole = ask(a, b)?;
    if whole.class != SegmentClass::Land {
        return None;
    }
    if let Some(f) = whole.first_failure {
        return Some(gc_distance_nm(a, f).min(gc_distance_nm(a, b)));
    }
    // no failure point: halve, keeping the half that holds land
    let (mut lo, mut hi) = (0.0f64, 1.0f64);
    let at = |t: f64| LatLon {
        lat_deg: a.lat_deg + t * (b.lat_deg - a.lat_deg),
        lon_deg: a.lon_deg + t * (b.lon_deg - a.lon_deg),
    };
    for _ in 0..CUT_ITERATIONS {
        let mid = (lo + hi) / 2.0;
        match ask(at(lo), at(mid)) {
            Some(r) if r.class == SegmentClass::Land => hi = mid,
            _ => lo = mid,
        }
    }
    Some(hi * gc_distance_nm(a, b))
}

/// The gate for leaving `mark` to `side` at `clearance_nm`, going on from
/// `prev` (where the course in comes from) to `next` (where it goes on).
///
/// It starts at the circle's edge on the passing side, square to the mean
/// of the course in and the course out, [`GATE_LENGTH_NM`] long, cut at the
/// first land the caller's `hazards` find. Err says why there is none.
pub fn round_gate(
    prev: LatLon,
    mark: LatLon,
    side: Side,
    clearance_nm: f64,
    next: LatLon,
    hazards: &dyn Hazards,
) -> Result<Gate, String> {
    if gc_distance_nm(prev, mark) < 1e-3 || gc_distance_nm(mark, next) < 1e-3 {
        return Err("a mark to round is at the place before or after it".to_string());
    }
    let course_in = gc_bearing_deg(prev, mark);
    let course_out = gc_bearing_deg(mark, next);
    let mean = mean_bearing(course_in, course_out);
    // the mark on the port side: the boat passes on the mark's starboard
    // side, to the right of the course
    let forward = mean;
    let toward = match side {
        Side::Port => mean + 90.0,
        Side::Starboard => mean - 90.0,
    };
    let f = Frame::new(mark);
    let (dx, dy) = dir(toward);
    let radius = Circle::of_mark(mark, clearance_nm).radius_nm;
    let a = f.at(dx * radius, dy * radius);
    let far = f.at(
        dx * (radius + GATE_LENGTH_NM),
        dy * (radius + GATE_LENGTH_NM),
    );
    let len = match first_land_nm(a, far, hazards) {
        Some(l) => l.min(GATE_LENGTH_NM),
        None => GATE_LENGTH_NM,
    };
    if len < MIN_GATE_NM {
        return Err(format!(
            "land reaches the clearance circle of the mark at {:.4}, {:.4}: no gate",
            mark.lat_deg, mark.lon_deg
        ));
    }
    let b = f.at(dx * (radius + len), dy * (radius + len));
    let along = if len >= 2.0 * TARGET_OFFSET_NM {
        TARGET_OFFSET_NM
    } else {
        len / 2.0
    };
    let target = f.at(dx * (radius + along), dy * (radius + along));
    Ok(Gate::new(a, b, forward, target))
}

/// The gate between `a` and `b`: the segment less the clearance at each
/// end, to be crossed the way the mean course goes. Err if the gap is
/// narrower than the two clearances, or the course runs along it.
pub fn between_gate(
    prev: LatLon,
    a: LatLon,
    b: LatLon,
    clearance_nm: f64,
    next: LatLon,
) -> Result<Gate, String> {
    let mid = LatLon {
        lat_deg: (a.lat_deg + b.lat_deg) / 2.0,
        lon_deg: (a.lon_deg + b.lon_deg) / 2.0,
    };
    let f = Frame::new(mid);
    let (ax, ay) = f.xy(a);
    let (bx, by) = f.xy(b);
    let width = norm(bx - ax, by - ay);
    let radius = Circle::of_mark(a, clearance_nm).radius_nm;
    let len = width - 2.0 * radius;
    if len < MIN_GATE_NM {
        return Err(format!(
            "the gap of {width:.2} nm is too narrow for a clearance of {clearance_nm} nm at each end"
        ));
    }
    let (ux, uy) = ((bx - ax) / width, (by - ay) / width);
    let course_in = gc_bearing_deg(prev, mid);
    let course_out = gc_bearing_deg(mid, next);
    let mean = mean_bearing(course_in, course_out);
    let (mx, my) = dir(mean);
    let (mut nx, mut ny) = (-uy, ux);
    let dot = nx * mx + ny * my;
    if dot.abs() < 0.2 {
        return Err("the course runs along the gap, not across it".to_string());
    }
    if dot < 0.0 {
        nx = -nx;
        ny = -ny;
    }
    let pa = f.at(ax + ux * radius, ay + uy * radius);
    let pb = f.at(bx - ux * radius, by - uy * radius);
    Ok(Gate::new(pa, pb, bearing_of(nx, ny), mid))
}
