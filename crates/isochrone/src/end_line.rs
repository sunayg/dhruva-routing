// SPDX-License-Identifier: GPL-3.0-or-later
// Written for Dhruva (design routing-plugin §8.5); no upstream code.

//! Where a run ends: a point (the classic), or a line to be crossed.
//!
//! A line is the segment `a`–`b` and the direction `forward_deg` of a right
//! crossing. The geometry is on a flat plane round `a` (east and north in
//! nm, longitude scaled by the cosine of the latitude there): exact enough
//! over a gate, and the same plane `trip`'s `Gate::first_crossing` uses, so
//! the two always agree about a crossing.

use crate::geo::LatLon;
use core::f64::consts::PI;
use libm::{cos, floor, hypot, sin};

const DEG: f64 = PI / 180.0;
/// Nautical miles in a degree of latitude on the 6378137 m sphere the
/// engine measures distances on.
const NM_PER_DEG: f64 = 6_378_137.0 * DEG / 1852.0;
/// How near a line counts as on it, nm (about 3 m): the same slack as
/// `trip::gate::ON_LINE_NM`.
pub const ON_LINE_NM: f64 = 2e-3;

/// What a run is going to.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum End {
    /// A point: the classic. The run is done when the front holds it.
    Point(LatLon),
    /// A line to cross. The run is done when a leg of the front crosses the
    /// segment `a`–`b` moving in the half-plane `forward_deg` points into;
    /// the arrival is the earliest such crossing.
    ///
    /// **The caller must check where the route ends.** A run to a line is
    /// `Reached` when a leg crosses it, but if every candidate crossing
    /// fails the final hazard check (`check_segments`), the run still ends
    /// `Reached` with `Warning::ArrivalEstimated` at the *closest node*,
    /// which is not on the line. `trip` checks the route against the gate
    /// after the run (`Gate::first_crossing`); a direct caller must do the
    /// same (or at least read the warning).
    Line {
        a: LatLon,
        b: LatLon,
        /// The direction of a right crossing, degrees true.
        forward_deg: f64,
    },
}

impl From<LatLon> for End {
    fn from(p: LatLon) -> End {
        End::Point(p)
    }
}

/// The flat-plane view of an end line.
#[derive(Clone, Copy, Debug)]
pub(crate) struct LineGeom {
    origin: LatLon,
    kx: f64,
    /// The unit vector along the line, and the unit normal pointing
    /// forward.
    ux: f64,
    uy: f64,
    nx: f64,
    ny: f64,
    len_nm: f64,
}

/// A place seen from the line: nm ahead of it, and nm along it from `a`.
struct Place {
    s: f64,
    l: f64,
}

/// Where a leg crosses the line.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Crossing {
    /// A fraction along the leg, 0…1.
    pub frac: f64,
    pub at: LatLon,
}

impl LineGeom {
    /// `None` if the line is not usable: a number that is not one, or no
    /// length.
    pub fn new(a: LatLon, b: LatLon, forward_deg: f64) -> Option<LineGeom> {
        if !a.lat_deg.is_finite()
            || !a.lon_deg.is_finite()
            || !b.lat_deg.is_finite()
            || !b.lon_deg.is_finite()
            || !forward_deg.is_finite()
            || a.lat_deg.abs() > 90.0
            || b.lat_deg.abs() > 90.0
        {
            return None;
        }
        let mut g = LineGeom {
            origin: a,
            kx: cos(a.lat_deg.clamp(-89.0, 89.0) * DEG) * NM_PER_DEG,
            ux: 0.0,
            uy: 0.0,
            nx: 0.0,
            ny: 0.0,
            len_nm: 0.0,
        };
        let (bx, by) = g.xy(b);
        let len = hypot(bx, by);
        if len <= 1e-9 || !len.is_finite() {
            return None;
        }
        let (ux, uy) = (bx / len, by / len);
        let (mut nx, mut ny) = (-uy, ux);
        let (fx, fy) = (sin(forward_deg * DEG), cos(forward_deg * DEG));
        if nx * fx + ny * fy < 0.0 {
            nx = -nx;
            ny = -ny;
        }
        g.ux = ux;
        g.uy = uy;
        g.nx = nx;
        g.ny = ny;
        g.len_nm = len;
        Some(g)
    }

    fn xy(&self, p: LatLon) -> (f64, f64) {
        let mut dlon = p.lon_deg - self.origin.lon_deg;
        if !(-180.0..=180.0).contains(&dlon) {
            dlon -= 360.0 * floor((dlon + 180.0) / 360.0);
        }
        (
            dlon * self.kx,
            (p.lat_deg - self.origin.lat_deg) * NM_PER_DEG,
        )
    }

    fn place(&self, p: LatLon) -> Place {
        let (x, y) = self.xy(p);
        Place {
            s: x * self.nx + y * self.ny,
            l: x * self.ux + y * self.uy,
        }
    }

    fn on_line(&self, l: f64) -> bool {
        l >= -ON_LINE_NM && l <= self.len_nm + ON_LINE_NM
    }

    /// Where the leg `p → q` first crosses the line the right way: from
    /// behind it to on or ahead of it, over the segment's length (a leg that
    /// ends on the line counts, as `Gate::first_crossing` has it). The
    /// position is on the straight line in latitude and longitude between
    /// the ends, with the longitude continuous with `p`'s. A leg that comes
    /// at the line from ahead, or never reaches it, is not a crossing.
    pub fn crossing(&self, p: LatLon, q: LatLon) -> Option<Crossing> {
        if !q.lat_deg.is_finite() || !q.lon_deg.is_finite() {
            return None;
        }
        let (p0, p1) = (self.place(p), self.place(q));
        if !(p0.s < -ON_LINE_NM && p1.s >= -ON_LINE_NM) {
            return None;
        }
        let ds = p1.s - p0.s;
        let frac = if ds > 0.0 {
            (-p0.s / ds).clamp(0.0, 1.0)
        } else {
            1.0
        };
        if !self.on_line(p0.l + frac * (p1.l - p0.l)) {
            return None;
        }
        // longitude continuous with p's
        let mut dlon = q.lon_deg - p.lon_deg;
        if !(-180.0..=180.0).contains(&dlon) {
            dlon -= 360.0 * floor((dlon + 180.0) / 360.0);
        }
        Some(Crossing {
            frac,
            at: LatLon {
                lat_deg: p.lat_deg + frac * (q.lat_deg - p.lat_deg),
                lon_deg: p.lon_deg + frac * dlon,
            },
        })
    }

    /// The distance from a place to the segment, nm. Far from the line the
    /// flat plane is no use, so a place over 150 nm off gets the great
    /// circle distance to the middle less half the length (a lower bound).
    pub fn distance_nm(&self, p: LatLon) -> f64 {
        let (x, y) = self.xy(p);
        let (_, d) = self.nearest(x, y);
        if d <= 150.0 {
            return d;
        }
        let mid = self.at(self.len_nm / 2.0);
        (crate::geo::gc_distance_nm(p, mid) - self.len_nm / 2.0).max(0.0)
    }

    /// The nearest point on the segment to a place, and its distance (flat
    /// plane): `(nm along, nm away)`.
    fn nearest(&self, x: f64, y: f64) -> (f64, f64) {
        let l = (x * self.ux + y * self.uy).clamp(0.0, self.len_nm);
        let (cx, cy) = (l * self.ux, l * self.uy);
        (l, hypot(x - cx, y - cy))
    }

    /// The position `l` nm along the line from `a`.
    fn at(&self, l: f64) -> LatLon {
        LatLon {
            lat_deg: self.origin.lat_deg + l * self.uy / NM_PER_DEG,
            lon_deg: self.origin.lon_deg + l * self.ux / self.kx,
        }
    }

    /// The point of the segment nearest to a place.
    pub fn nearest_point(&self, p: LatLon) -> LatLon {
        let (x, y) = self.xy(p);
        let (l, _) = self.nearest(x, y);
        self.at(l)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ll(lat_deg: f64, lon_deg: f64) -> LatLon {
        LatLon { lat_deg, lon_deg }
    }

    #[test]
    fn a_leg_that_goes_forward_across_the_line_crosses_it() {
        // a line along a parallel, crossed northwards
        let g = LineGeom::new(ll(50.0, -5.1), ll(50.0, -4.9), 0.0).expect("line");
        let c = g
            .crossing(ll(49.9, -5.0), ll(50.1, -5.0))
            .expect("crossing");
        assert!((c.frac - 0.5).abs() < 1e-3, "{c:?}");
        assert!((c.at.lat_deg - 50.0).abs() < 1e-3);
    }

    #[test]
    fn the_other_way_and_off_the_ends_do_not_cross() {
        let g = LineGeom::new(ll(50.0, -5.1), ll(50.0, -4.9), 0.0).expect("line");
        assert!(g.crossing(ll(50.1, -5.0), ll(49.9, -5.0)).is_none());
        assert!(g.crossing(ll(49.9, -4.0), ll(50.1, -4.0)).is_none());
        assert!(g.crossing(ll(49.9, -5.0), ll(49.95, -5.0)).is_none());
    }

    #[test]
    fn distance_is_to_the_segment() {
        let g = LineGeom::new(ll(50.0, -5.1), ll(50.0, -4.9), 0.0).expect("line");
        assert!((g.distance_nm(ll(50.1, -5.0)) - 6.0).abs() < 0.1);
        // past the end: to the end, not to the extension
        let d = g.distance_nm(ll(50.0, -4.5));
        assert!(d > 0.4 * 38.6 * 0.9, "{d}");
    }
}
