// SPDX-License-Identifier: GPL-3.0-or-later
// Written for Dhruva (design routing-plugin §8.5); no upstream code.

//! Gates: a line the route must cross in one direction.
//!
//! All the geometry is done on a flat plane round one point (east and north
//! in nautical miles, longitude scaled by the cosine of the latitude there),
//! which is exact enough over the 20 nm of a gate (under 0.3%).

use core::f64::consts::PI;
use isochrone::geo::LatLon;
use libm::{atan2, cos, floor, hypot, sin};

const DEG: f64 = PI / 180.0;
/// Nautical miles in a degree of latitude on the 6378137 m sphere the
/// engine measures distances on.
pub const NM_PER_DEG: f64 = 6_378_137.0 * DEG / 1852.0;
/// How near a line counts as on it, nm (about 3 m).
pub const ON_LINE_NM: f64 = 2e-3;

/// A flat plane round a point.
#[derive(Clone, Copy, Debug)]
pub struct Frame {
    origin: LatLon,
    kx: f64,
}

impl Frame {
    pub fn new(origin: LatLon) -> Frame {
        Frame {
            origin,
            kx: cos(origin.lat_deg.clamp(-89.0, 89.0) * DEG) * NM_PER_DEG,
        }
    }

    /// East, north (nm) of a position from the origin.
    pub fn xy(&self, p: LatLon) -> (f64, f64) {
        let mut dlon = p.lon_deg - self.origin.lon_deg;
        if dlon > 180.0 || dlon < -180.0 {
            dlon -= 360.0 * floor((dlon + 180.0) / 360.0);
        }
        (
            dlon * self.kx,
            (p.lat_deg - self.origin.lat_deg) * NM_PER_DEG,
        )
    }

    /// The position at east, north (nm) from the origin.
    pub fn at(&self, x: f64, y: f64) -> LatLon {
        LatLon {
            lat_deg: self.origin.lat_deg + y / NM_PER_DEG,
            lon_deg: wrap_lon(self.origin.lon_deg + x / self.kx),
        }
    }
}

/// A longitude brought into -180…180.
pub fn wrap_lon(lon_deg: f64) -> f64 {
    if (-180.0..=180.0).contains(&lon_deg) {
        lon_deg
    } else {
        lon_deg - 360.0 * floor((lon_deg + 180.0) / 360.0)
    }
}

/// The position a fraction `t` of the way from `a` to `b` by the short way
/// round (a straight line in latitude and longitude, across the
/// antimeridian if that is shorter).
pub fn lerp(a: LatLon, b: LatLon, t: f64) -> LatLon {
    let dlon = wrap_lon(b.lon_deg - a.lon_deg);
    LatLon {
        lat_deg: a.lat_deg + t * (b.lat_deg - a.lat_deg),
        lon_deg: wrap_lon(a.lon_deg + t * dlon),
    }
}

/// The middle of the short way from `a` to `b`.
pub fn mid_point(a: LatLon, b: LatLon) -> LatLon {
    lerp(a, b, 0.5)
}

/// The angle the route sweeps about `mark`, degrees, counter-clockwise
/// positive (seen on a chart with north up).
pub fn sweep_deg(pts: &[LatLon], mark: LatLon) -> f64 {
    let f = Frame::new(mark);
    let mut total = 0.0;
    let mut last: Option<f64> = None;
    for p in pts {
        let (x, y) = f.xy(*p);
        let a = atan2(y, x) / DEG;
        if let Some(l) = last {
            let mut d = a - l;
            if d > 180.0 {
                d -= 360.0;
            } else if d < -180.0 {
                d += 360.0;
            }
            total += d;
        }
        last = Some(a);
    }
    total
}

/// The direction (x east, y north) of a bearing, degrees true.
pub fn dir(bearing_deg: f64) -> (f64, f64) {
    (sin(bearing_deg * DEG), cos(bearing_deg * DEG))
}

/// The bearing of a direction (x east, y north), degrees 0…360.
pub fn bearing_of(x: f64, y: f64) -> f64 {
    let b = atan2(x, y) / DEG;
    if b < 0.0 { b + 360.0 } else { b }
}

/// Length of (x, y).
pub fn norm(x: f64, y: f64) -> f64 {
    hypot(x, y)
}

/// What a route does at a gate.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Crossing {
    /// The first crossing, in the right direction. It is on segment
    /// `segment` (points `segment` and `segment + 1`) a fraction `frac`
    /// along it, with the position and the time worked out linearly.
    Right {
        segment: usize,
        frac: f64,
        at: LatLon,
        time_ms: i64,
    },
    /// The route came to the line from the far side first.
    WrongWay { segment: usize },
    /// The route never reached the line.
    None,
}

/// A line from `a` to `b` to be crossed in the direction `forward_deg`
/// (the way the boat is going on, square to the line).
#[derive(Clone, Debug, PartialEq)]
pub struct Gate {
    pub a: LatLon,
    pub b: LatLon,
    /// The direction of a right crossing, degrees true.
    pub forward_deg: f64,
    /// The point a leg is routed to today (on the line; see
    /// `docs/DECISIONS.md`).
    pub target: LatLon,
}

/// A side of a point on the line, and where along it.
struct Place {
    /// Nm ahead of the line (negative: behind it).
    s: f64,
    /// Nm along the line from `a`.
    l: f64,
}

impl Gate {
    pub fn new(a: LatLon, b: LatLon, forward_deg: f64, target: LatLon) -> Gate {
        Gate {
            a,
            b,
            forward_deg,
            target,
        }
    }

    /// The length of the gate, nm.
    pub fn length_nm(&self) -> f64 {
        let f = Frame::new(self.a);
        let (x, y) = f.xy(self.b);
        norm(x, y)
    }

    fn places(&self, pts: &[(LatLon, i64)]) -> Option<(Vec<Place>, f64)> {
        let f = Frame::new(self.a);
        let (bx, by) = f.xy(self.b);
        let len = norm(bx, by);
        if len < 1e-9 || !len.is_finite() {
            return None;
        }
        let (ux, uy) = (bx / len, by / len);
        let (mut nx, mut ny) = (-uy, ux);
        let (fx, fy) = dir(self.forward_deg);
        if nx * fx + ny * fy < 0.0 {
            nx = -nx;
            ny = -ny;
        }
        let places = pts
            .iter()
            .map(|(p, _)| {
                let (x, y) = f.xy(*p);
                Place {
                    s: x * nx + y * ny,
                    l: x * ux + y * uy,
                }
            })
            .collect();
        Some((places, len))
    }

    fn on_gate(l: f64, len: f64) -> bool {
        l >= -ON_LINE_NM && l <= len + ON_LINE_NM
    }

    /// The first thing the route does at the gate: cross it the right way
    /// (a point on the line, reached from behind, counts), come at it from
    /// the far side, or neither. Crossings of the line's extension past the
    /// ends do not count.
    pub fn first_crossing(&self, pts: &[(LatLon, i64)]) -> Crossing {
        let Some((pl, len)) = self.places(pts) else {
            return Crossing::None;
        };
        for i in 0..pl.len().saturating_sub(1) {
            let (p0, p1) = (&pl[i], &pl[i + 1]);
            let ds = p1.s - p0.s;
            if p0.s < -ON_LINE_NM && p1.s >= -ON_LINE_NM {
                let frac = if ds > 0.0 {
                    (-p0.s / ds).clamp(0.0, 1.0)
                } else {
                    1.0
                };
                if Self::on_gate(p0.l + frac * (p1.l - p0.l), len) {
                    let (a, b) = (&pts[i], &pts[i + 1]);
                    let at = lerp(a.0, b.0, frac);
                    let time_ms = a.1 + floor(frac * (b.1 - a.1) as f64) as i64;
                    return Crossing::Right {
                        segment: i,
                        frac,
                        at,
                        time_ms,
                    };
                }
            } else if p0.s > ON_LINE_NM && p1.s <= ON_LINE_NM {
                let frac = if ds < 0.0 {
                    (p0.s / -ds).clamp(0.0, 1.0)
                } else {
                    1.0
                };
                if Self::on_gate(p0.l + frac * (p1.l - p0.l), len) {
                    return Crossing::WrongWay { segment: i };
                }
            }
        }
        Crossing::None
    }

    /// Where the segment `from → to` goes back across the gate (from on or
    /// ahead of the line to behind it, over the gate's length), if it does.
    pub fn back_crossing(&self, from: LatLon, to: LatLon) -> Option<LatLon> {
        let (pl, len) = self.places(&[(from, 0), (to, 0)])?;
        let (p0, p1) = (&pl[0], &pl[1]);
        if p0.s >= -ON_LINE_NM && p1.s < -ON_LINE_NM {
            let ds = p0.s - p1.s;
            let frac = if ds > 0.0 {
                (p0.s / ds).clamp(0.0, 1.0)
            } else {
                1.0
            };
            if Self::on_gate(p0.l + frac * (p1.l - p0.l), len) {
                return Some(lerp(from, to, frac));
            }
        }
        None
    }

    /// Where the segment `from → to` crosses the gate **the wrong way** as
    /// [`Gate::first_crossing`] counts it (from ahead of the line, by more
    /// than the slack, to on it or behind it, over the gate's length), if
    /// it does. A leg routed to this gate must never do so.
    pub fn wrong_way_crossing(&self, from: LatLon, to: LatLon) -> Option<LatLon> {
        let (pl, len) = self.places(&[(from, 0), (to, 0)])?;
        let (p0, p1) = (&pl[0], &pl[1]);
        if p0.s > ON_LINE_NM && p1.s <= ON_LINE_NM {
            let ds = p0.s - p1.s;
            let frac = if ds > 0.0 {
                (p0.s / ds).clamp(0.0, 1.0)
            } else {
                1.0
            };
            if Self::on_gate(p0.l + frac * (p1.l - p0.l), len) {
                return Some(lerp(from, to, frac));
            }
        }
        None
    }

    /// How many times the route goes back across the gate (from on or ahead
    /// of the line to behind it, over the gate's length). A route that
    /// starts on the line and turns straight back counts.
    pub fn wrong_way_count(&self, pts: &[(LatLon, i64)]) -> usize {
        let Some((pl, len)) = self.places(pts) else {
            return 0;
        };
        let mut n = 0;
        for w in pl.windows(2) {
            let (p0, p1) = (&w[0], &w[1]);
            if p0.s >= -ON_LINE_NM && p1.s < -ON_LINE_NM {
                let ds = p0.s - p1.s;
                let frac = if ds > 0.0 {
                    (p0.s / ds).clamp(0.0, 1.0)
                } else {
                    1.0
                };
                if Self::on_gate(p0.l + frac * (p1.l - p0.l), len) {
                    n += 1;
                }
            }
        }
        n
    }
}
