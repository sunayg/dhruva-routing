// SPDX-License-Identifier: GPL-3.0-or-later
// Written for Dhruva (design routing-plugin §8.5); no upstream code.

//! Via marks: the no-go circle, and the gate of a mark to round or a gap
//! to pass between.
//!
//! The circle is supplied to a leg's routing by wrapping the caller's
//! [`Hazards`] ([`WithCircles`]): a segment that touches it is land.

use crate::Side;
use crate::gate::{Frame, Gate, NM_PER_DEG, bearing_of, dir, lerp, mid_point, norm};
use isochrone::geo::{LatLon, gc_bearing_deg, gc_destination, gc_distance_nm, gc_inverse};
use isochrone::hazards::{
    Cell, CheckOptions, Hazards, Mask, MaskRequest, Segment, SegmentCheck, SegmentClass,
};
use libm::sqrt;

/// The length of a gate round a mark, nm (design §8.5).
pub const GATE_LENGTH_NM: f64 = 20.0;
/// The circle is tested wider than the clearance by 1%, and by at least
/// [`MIN_MARGIN_NM`]: the test is on a flat plane, a route must come out at
/// *no less than* the clearance, and a crossing found within the gate's
/// `ON_LINE_NM` slack must still be outside the clearance.
pub const CIRCLE_SLACK: f64 = 0.01;
/// The least margin of the circle over the clearance, nm (over twice
/// `gate::ON_LINE_NM`).
pub const MIN_MARGIN_NM: f64 = 0.005;
/// Samples along a segment at most (a bound on the work).
const MAX_SAMPLES: usize = 5_000;
/// A leg is routed to the gate this far outside the circle's edge, nm.
pub const TARGET_OFFSET_NM: f64 = 0.1;
/// The routing target is this far past the gate line, nm: the engine's last
/// point can fall a little short of the end, and the route must cross the
/// line, not stop on it.
pub const TARGET_PAST_NM: f64 = 0.1;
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
    /// The circle of a mark with its clearance (with the margin).
    pub fn of_mark(center: LatLon, clearance_nm: f64) -> Circle {
        Circle {
            center,
            radius_nm: clearance_nm + (clearance_nm * CIRCLE_SLACK).max(MIN_MARGIN_NM),
        }
    }

    /// Where, as a fraction along `p → q`, the segment first enters the
    /// circle (0 when it starts inside); `None` if it never does. The
    /// segment is the great circle, as the engine draws it.
    pub fn first_hit(&self, p: LatLon, q: LatLon) -> Option<f64> {
        self.first_hit_at(p, q).map(|(t, _)| t)
    }

    /// [`Circle::first_hit`] with the position of the hit.
    ///
    /// The great circle is sampled every `radius / 2` nm (at most 1 nm), and
    /// each short piece tested exactly on a flat plane round the centre.
    pub fn first_hit_at(&self, p: LatLon, q: LatLon) -> Option<(f64, LatLon)> {
        let r = self.radius_nm;
        let f = Frame::new(self.center);
        let d_pc = gc_distance_nm(p, self.center);
        // inside by the same flat measure as the pieces below: a leg that
        // ends a hair outside must be one the next leg can start from
        let (px, py) = f.xy(p);
        if norm(px, py) < r {
            return Some((0.0, p));
        }
        let (brg, len) = gc_inverse(p, q);
        if !len.is_finite() || !d_pc.is_finite() || len <= 0.0 {
            return None;
        }
        // every point of the segment is within `len` of p
        if d_pc > len + r {
            return None;
        }
        let step = (r / 2.0).min(1.0).max(len / MAX_SAMPLES as f64);
        let n = ((len / step).ceil() as usize).clamp(1, MAX_SAMPLES);
        let at = |i: usize| -> LatLon {
            if i == 0 {
                p
            } else if i == n {
                q
            } else {
                gc_destination(p, brg, len * i as f64 / n as f64)
            }
        };
        let mut a = at(0);
        for i in 1..=n {
            let b = at(i);
            let (px, py) = f.xy(a);
            let (dx, dy) = {
                let (qx, qy) = f.xy(b);
                (qx - px, qy - py)
            };
            let aa = dx * dx + dy * dy;
            let bb = px * dx + py * dy;
            let c = px * px + py * py - r * r;
            if c < 0.0 {
                let t = (i - 1) as f64 / n as f64;
                return Some((t, a));
            }
            if aa > 0.0 {
                let disc = bb * bb - aa * c;
                if disc >= 0.0 {
                    let t1 = (-bb - sqrt(disc)) / aa;
                    if (0.0..=1.0).contains(&t1) {
                        let t = ((i - 1) as f64 + t1) / n as f64;
                        return Some((t, gc_destination(p, brg, len * t)));
                    }
                }
            }
            a = b;
        }
        None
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
                .filter_map(|ci| ci.first_hit_at(s.from, s.to))
                .fold(None, |m: Option<(f64, LatLon)>, h| match m {
                    Some(m) if m.0 <= h.0 => Some(m),
                    _ => Some(h),
                });
            let Some((_, at)) = hit else { continue };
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
        let mut m = base_mask(self.inner, request)?;
        if self.circles.is_empty() {
            return Some(m);
        }
        let cell = m.cell_deg();
        // a cell's reach from its centre, nm: half its diagonal
        let half_nm = 0.71 * cell * NM_PER_DEG;
        for ci in &self.circles {
            let reach_nm = ci.radius_nm + half_nm;
            let reach_deg = reach_nm / NM_PER_DEG + cell;
            let cos_lat = libm::cos(ci.center.lat_deg.clamp(-89.0, 89.0).to_radians()).max(0.01);
            let lon_reach = reach_deg / cos_lat;
            let row_lo = (((ci.center.lat_deg - reach_deg - m.south_deg()) / cell).floor())
                .clamp(0.0, f64::from(m.rows()));
            let row_hi = (((ci.center.lat_deg + reach_deg - m.south_deg()) / cell).floor() + 1.0)
                .clamp(0.0, f64::from(m.rows()));
            // the columns within the reach, the longitude taken the near
            // way round (a mask may span the antimeridian)
            let cols: Vec<u32> = (0..m.columns())
                .filter(|&c| {
                    let lon = m.west_deg() + (f64::from(c) + 0.5) * cell;
                    wrap180(lon - ci.center.lon_deg).abs() <= lon_reach + cell
                })
                .collect();
            for r in (row_lo as u32)..(row_hi as u32) {
                for &c in &cols {
                    let centre = LatLon {
                        lat_deg: m.south_deg() + (f64::from(r) + 0.5) * cell,
                        lon_deg: m.west_deg() + (f64::from(c) + 0.5) * cell,
                    };
                    if gc_distance_nm(centre, ci.center) <= reach_nm * 1.05 {
                        close_cell(&mut m, c, r);
                    }
                }
            }
        }
        Some(m)
    }

    fn safety_depth_m(&self) -> Option<f64> {
        self.inner.safety_depth_m()
    }
}

/// A mask over this is asked for a fine cell's worth of water: what it
/// leaves `Check` is not asked about again in smaller cells, degrees.
const COARSE_OVER_DEG: f64 = 0.002;

/// The caller's mask. With no checks of its own to make (`inactive`) it has
/// none, and everything is open until a circle or a gate closes it: with no
/// mask at all the search would take every cell for closed.
fn base_mask(inner: &dyn Hazards, request: &MaskRequest) -> Option<Mask> {
    if inner.active() {
        return inner.mask(request);
    }
    let cell = request.cell_deg;
    let east = (request.east_deg - request.west_deg).rem_euclid(360.0);
    let cells = |span: f64| (span / cell - 1e-6).ceil().max(1.0) as u32;
    let columns = cells(east);
    let rows = cells(request.north_deg - request.south_deg);
    let mut m = Mask::new(request.south_deg, request.west_deg, cell, columns, rows).ok()?;
    for row in 0..rows {
        for column in 0..columns {
            m.set(column, row, Cell::Open);
        }
    }
    Some(m)
}

/// Close a band two cells deep on one side of a gate: ahead of it when
/// `side` is 1, behind it when it is minus one. A coarse cell that only
/// touches the line is closed too, to be asked for again in fine cells; a
/// fine one only if all of it is on that side, so that a leg can end on the
/// line or start from it.
fn close_side(m: &mut Mask, g: &Gate, side: f64) {
    let cell = m.cell_deg();
    let cell_nm = cell * NM_PER_DEG;
    let half_nm = 0.71 * cell_nm;
    let from_nm = if cell > COARSE_OVER_DEG {
        -half_nm
    } else {
        half_nm
    };
    let frame = Frame::new(g.a);
    let (bx, by) = frame.xy(g.b);
    let len = norm(bx, by);
    if !(len > 1e-9 && len.is_finite()) {
        return;
    }
    let (ux, uy) = (bx / len, by / len);
    let (fx, fy) = dir(g.forward_deg);
    let sign = if uy * -fx + ux * fy < 0.0 {
        -side
    } else {
        side
    };
    let (nx, ny) = (-uy * sign, ux * sign);
    for row in 0..m.rows() {
        for column in 0..m.columns() {
            let (x, y) = frame.xy(LatLon {
                lat_deg: m.south_deg() + (f64::from(row) + 0.5) * cell,
                lon_deg: m.west_deg() + (f64::from(column) + 0.5) * cell,
            });
            let (off, along) = (x * nx + y * ny, x * ux + y * uy);
            if off > from_nm
                && off <= from_nm + 2.0 * cell_nm + half_nm
                && along >= -cell_nm
                && along <= len + cell_nm
            {
                close_cell(m, column, row);
            }
        }
    }
}

/// `Open` and `OpenUncharted` become `Check`; anything else stays.
fn close_cell(m: &mut Mask, column: u32, row: u32) {
    if matches!(m.get(column, row), Some(Cell::Open | Cell::OpenUncharted)) {
        m.set(column, row, Cell::Check);
    }
}

/// `d` taken into −180…180.
fn wrap180(d: f64) -> f64 {
    let x = libm::fmod(d, 360.0);
    if x > 180.0 {
        x - 360.0
    } else if x < -180.0 {
        x + 360.0
    } else {
        x
    }
}

/// The hazards plus one-way gates: a segment that goes back across one
/// (see [`Gate::back_crossing`]) counts as land. Used so that the leg after
/// the half-way gate of a U-turn mark cannot turn back the way it came,
/// whatever the wind (it is then routed the right way round, or blocked).
pub struct WithBarriers<'a> {
    pub inner: &'a dyn Hazards,
    pub gates: Vec<Gate>,
    /// The gate lines of the leg being routed: a segment that crosses one
    /// the wrong way, as [`Gate::first_crossing`] counts it, is land too,
    /// so the engine only ever finds routes that cross them the right way.
    pub own: Vec<Gate>,
}

impl Hazards for WithBarriers<'_> {
    fn active(&self) -> bool {
        !self.gates.is_empty() || !self.own.is_empty() || self.inner.active()
    }

    fn check_segments(&self, segments: &[Segment], options: &CheckOptions) -> Vec<SegmentCheck> {
        let mut out = if self.inner.active() {
            self.inner.check_segments(segments, options)
        } else {
            vec![SegmentCheck::CLEAR; segments.len()]
        };
        if out.len() != segments.len() {
            return out;
        }
        for (s, c) in segments.iter().zip(out.iter_mut()) {
            let Some(at) = self
                .gates
                .iter()
                .filter_map(|g| g.back_crossing(s.from, s.to))
                .chain(
                    self.own
                        .iter()
                        .filter_map(|g| g.wrong_way_crossing(s.from, s.to)),
                )
                .min_by(|x, y| gc_distance_nm(s.from, *x).total_cmp(&gc_distance_nm(s.from, *y)))
            else {
                continue;
            };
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

    /// The cells on the side of a gate no leg may go to are turned from
    /// `Open` to `Check`: behind it for [`WithBarriers::gates`], ahead of it
    /// for the leg's own, which is searched to and must stay reachable.
    fn mask(&self, request: &MaskRequest) -> Option<Mask> {
        let mut m = base_mask(self.inner, request)?;
        for g in &self.gates {
            close_side(&mut m, g, -1.0);
        }
        for g in &self.own {
            close_side(&mut m, g, 1.0);
        }
        Some(m)
    }

    fn safety_depth_m(&self) -> Option<f64> {
        self.inner.safety_depth_m()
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
    let at = |t: f64| lerp(a, b, t);
    for _ in 0..CUT_ITERATIONS {
        let mid = (lo + hi) / 2.0;
        match ask(at(lo), at(mid)) {
            Some(r) if r.class == SegmentClass::Land => hi = mid,
            _ => lo = mid,
        }
    }
    Some(hi * gc_distance_nm(a, b))
}

/// How far up the far-side ray of a U-turn the leg is routed to, nm.
pub const U_TURN_TARGET_NM: f64 = 1.0;
/// A turn at a mark of at least this many degrees is a U-turn: the mark is
/// rounded in two steps (see [`RoundGates`]).
pub const U_TURN_DEG: f64 = 150.0;

/// The gates of a mark to round.
#[derive(Clone, Debug, PartialEq)]
pub struct RoundGates {
    /// For a U-turn only: the gate abeam the mark on the passing side,
    /// crossed first, going the way the course in goes.
    pub pre: Option<Gate>,
    /// The gate that ends the leg. For a U-turn it is on the far side of
    /// the circle, half way round, crossed going round.
    pub gate: Gate,
}

/// A gate along the ray from `mark` towards `ray_deg`, from the circle's
/// edge, [`GATE_LENGTH_NM`] long, cut at the first land the caller's
/// `hazards` find.
fn ray_gate(
    mark: LatLon,
    clearance_nm: f64,
    ray_deg: f64,
    forward_deg: f64,
    target_along_nm: f64,
    hazards: &dyn Hazards,
) -> Result<Gate, String> {
    let f = Frame::new(mark);
    let (dx, dy) = dir(ray_deg);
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
    let along = if len >= 2.0 * target_along_nm {
        target_along_nm
    } else {
        len / 2.0
    };
    let (fx, fy) = dir(forward_deg);
    let target = f.at(
        dx * (radius + along) + fx * TARGET_PAST_NM,
        dy * (radius + along) + fy * TARGET_PAST_NM,
    );
    Ok(Gate::new(a, b, forward_deg, target))
}

/// The gates for leaving `mark` to `side` at `clearance_nm`, going on from
/// `prev` (where the course in comes from) to `next` (where it goes on).
///
/// A turn of under [`U_TURN_DEG`]: one gate, starting at the circle's edge
/// on the passing side, square to the mean of the course in and the course
/// out. A U-turn (150° or more, `prev` and `next` may be the same place):
/// the boat must go round the mark, counter-clockwise for `Port` and
/// clockwise for `Starboard`, so there are two gates: abeam on the passing
/// side (course in), then half way round the circle (crossed going round).
/// Both are [`GATE_LENGTH_NM`] long, cut at the first land the caller's
/// `hazards` find. Err says why there is none.
pub fn round_gates(
    prev: LatLon,
    mark: LatLon,
    side: Side,
    clearance_nm: f64,
    next: LatLon,
    hazards: &dyn Hazards,
) -> Result<RoundGates, String> {
    if gc_distance_nm(prev, mark) < 1e-3 || gc_distance_nm(mark, next) < 1e-3 {
        return Err("a mark to round is at the place before or after it".to_string());
    }
    let course_in = gc_bearing_deg(prev, mark);
    let course_out = gc_bearing_deg(mark, next);
    let turn = ((course_out - course_in + 540.0).rem_euclid(360.0) - 180.0).abs();
    // the mark on the port side: the boat passes on the mark's starboard
    // side, to the right of the course
    let sign = match side {
        Side::Port => 1.0,
        Side::Starboard => -1.0,
    };
    if turn < U_TURN_DEG - 1e-6 {
        let mean = mean_bearing(course_in, course_out);
        let gate = ray_gate(
            mark,
            clearance_nm,
            mean + sign * 90.0,
            mean,
            TARGET_OFFSET_NM,
            hazards,
        )?;
        return Ok(RoundGates { pre: None, gate });
    }
    // abeam on the passing side, then round to the far side. Port goes
    // counter-clockwise (bearings from the mark fall), starboard clockwise.
    let abeam = course_in + sign * 90.0;
    let swept = match side {
        Side::Port => -(course_in - course_out).rem_euclid(360.0),
        Side::Starboard => (course_out - course_in).rem_euclid(360.0),
    };
    let half_way = abeam + swept / 2.0;
    let pre = ray_gate(
        mark,
        clearance_nm,
        abeam,
        course_in,
        TARGET_OFFSET_NM,
        hazards,
    )?;
    // the target is well up the ray, so the leg round is a chord that
    // clears the circle, not a hop along its edge
    let gate = ray_gate(
        mark,
        clearance_nm,
        half_way,
        half_way - sign * 90.0,
        U_TURN_TARGET_NM,
        hazards,
    )?;
    Ok(RoundGates {
        pre: Some(pre),
        gate,
    })
}

/// The gate that ends the leg of [`round_gates`].
pub fn round_gate(
    prev: LatLon,
    mark: LatLon,
    side: Side,
    clearance_nm: f64,
    next: LatLon,
    hazards: &dyn Hazards,
) -> Result<Gate, String> {
    round_gates(prev, mark, side, clearance_nm, next, hazards).map(|r| r.gate)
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
    let mid = mid_point(a, b);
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
    let target = f.at(nx * TARGET_PAST_NM, ny * TARGET_PAST_NM);
    Ok(Gate::new(pa, pb, bearing_of(nx, ny), target))
}
