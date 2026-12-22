// SPDX-License-Identifier: GPL-3.0-or-later
//
// Ported from weather_routing_pi v1.15.45.7 (commit
// ed07e567c22e5c65d1711f7a4ded654101912043), src/georef.cpp:
//   Copyright (C) 2010 by David S. Register (OpenCPN georef utility,
//   GPL-2.0-or-later).
//   Parts adapted from John F. Waers' public-domain MacGPS45.
//   The geodesic forward and reverse functions are adapted from PROJ-4.5.0
//   by David S. Register; the original source carries this notice:
//     Copyright (c) 2000, Frank Warmerdam
//     Permission is hereby granted, free of charge, to any person obtaining
//     a copy of this software and associated documentation files (the
//     "Software"), to deal in the Software without restriction, including
//     without limitation the rights to use, copy, modify, merge, publish,
//     distribute, sublicense, and/or sell copies of the Software, and to
//     permit persons to whom the Software is furnished to do so, subject to
//     the following conditions: The above copyright notice and this
//     permission notice shall be included in all copies or substantial
//     portions of the Software. THE SOFTWARE IS PROVIDED "AS IS", WITHOUT
//     WARRANTY OF ANY KIND, EXPRESS OR IMPLIED, INCLUDING BUT NOT LIMITED
//     TO THE WARRANTIES OF MERCHANTABILITY, FITNESS FOR A PARTICULAR
//     PURPOSE AND NONINFRINGEMENT. IN NO EVENT SHALL THE AUTHORS OR
//     COPYRIGHT HOLDERS BE LIABLE FOR ANY CLAIM, DAMAGES OR OTHER
//     LIABILITY, WHETHER IN AN ACTION OF CONTRACT, TORT OR OTHERWISE,
//     ARISING FROM, OUT OF OR IN CONNECTION WITH THE SOFTWARE OR THE USE
//     OR OTHER DEALINGS IN THE SOFTWARE.
//
//! Geodesy, as the classic routing code does it.
//!
//! Every function follows the classic one line for line, so results match
//! the C++ reference. That includes its habits:
//!
//! * `gc_destination` (`ll_gc_ll`) and `gc_inverse` (`ll_gc_ll_reverse`)
//!   use the WGS84 ellipsoid, whatever their comments say;
//! * `gc_distance_nm` (`DistGreatCircle`) uses a sphere of the WGS84
//!   semi-major axis (3444.05 nm) and, under 10 nm, a flat-earth
//!   approximation (`DistLoxodrome`);
//! * `gc_inverse` switches to a Mercator approximation when the points are
//!   less than 0.1° apart in both latitude and longitude.
//!
//! All trigonometry comes from `libm`, so host and wasm agree bit for bit.

use libm::{acos, atan, atan2, cos, floor, log, pow, sin, tan};

/// A position, degrees true. Longitude east positive.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct LatLon {
    pub lat_deg: f64,
    pub lon_deg: f64,
}

/// 1 nm = 1852 m.
pub const M_PER_NM: f64 = 1852.0;
/// A mean earth radius in nm. The classic routing code does not use it:
/// it uses the WGS84 figures below. For code that has no classic twin.
pub const EARTH_RADIUS_NM: f64 = 3440.065;
/// WGS84 semi-major axis, metres (`WGS84_semimajor_axis_meters`).
pub const WGS84_A_M: f64 = 6378137.0;
/// WGS84 inverse flattening (`WGSinvf`).
pub const WGS84_INV_F: f64 = 298.257223563;

use core::f64::consts::{FRAC_PI_2, PI, TAU};
const DEGREE: f64 = PI / 180.0;
const RADIAN: f64 = 180.0 / PI;
const DTOL: f64 = 1e-12;
const HALFPI: f64 = FRAC_PI_2;
/// Classic `SPI`: a rounded pi, used only as the "already in range" test.
#[allow(clippy::approx_constant)]
const SPI: f64 = 3.14159265359;
const TWOPI: f64 = TAU;
const ONEPI: f64 = PI;
const MERI_TOL: f64 = 1e-9;

/// `adjlon`: reduce a longitude in radians to −π…π.
fn adjlon(mut lon: f64) -> f64 {
    if lon.abs() <= SPI {
        return lon;
    }
    lon += ONEPI;
    lon -= TWOPI * floor(lon / TWOPI);
    lon -= ONEPI;
    lon
}

/// `ll_gc_ll`: the point `dist_nm` from `from` along `bearing_deg`
/// (degrees true), on the WGS84 ellipsoid. Longitude is −180…180.
pub fn gc_destination(from: LatLon, bearing_deg: f64, dist_nm: f64) -> LatLon {
    let mut brg = bearing_deg;
    if brg == 90. || brg == 180. {
        brg += 1e-9;
    }

    let phi1 = from.lat_deg * DEGREE;
    let lam1 = from.lon_deg * DEGREE;
    let mut al12 = brg * DEGREE;
    let geod_s = dist_nm * 1852.0;

    // geod_pre. The classic code always takes the ellipsoid branch here.
    let f = 1.0 / WGS84_INV_F;
    let geod_a = WGS84_A_M;
    let es = 2.0 * f - f * f;
    let onef = (1. - es).sqrt();
    let geod_f = 1.0 - onef;
    let f4 = geod_f / 4.0;

    al12 = adjlon(al12);
    let sign_s = al12.abs() > HALFPI;
    let th1 = atan(onef * tan(phi1));
    let costh1 = cos(th1);
    let sinth1 = sin(th1);
    let mut sina12 = sin(al12);
    let merid = sina12.abs() < MERI_TOL;
    let cosa12;
    let m;
    if merid {
        sina12 = 0.;
        cosa12 = if al12.abs() < HALFPI { 1. } else { -1. };
        m = 0.;
    } else {
        cosa12 = cos(al12);
        m = costh1 * sina12;
    }
    let n = costh1 * cosa12;
    let (c1, c2, d, p);
    if merid {
        c1 = 0.;
        c2 = f4;
        let t = 1. - c2;
        d = t * t;
        p = c2 / d;
    } else {
        c1 = geod_f * m;
        c2 = f4 * (1. - m * m);
        d = (1. - c2) * (1. - c2 - c1 * m);
        p = (1. + 0.5 * c1 * m) * c2 / d;
    }
    let s1 = if merid {
        HALFPI - th1
    } else {
        let mut s = if m.abs() >= 1. { 0. } else { acos(m) };
        s = sinth1 / sin(s);
        if s.abs() >= 1. { 0. } else { acos(s) }
    };

    // geod_for
    let mut dd = geod_s / (d * geod_a);
    if sign_s {
        dd = -dd;
    }
    let u = 2. * (s1 - dd);
    let v = cos(u + dd);
    let sind = sin(dd);
    let x = c2 * c2 * sind * cos(dd) * (2. * v * v - 1.);
    let ds = dd + x - 2. * p * v * (1. - 2. * p * cos(u)) * sind;
    let ss = s1 + s1 - ds;

    let cosds = cos(ds);
    let mut sinds = sin(ds);
    if sign_s {
        sinds = -sinds;
    }
    let mut al21 = n * cosds - sinth1 * sinds;
    let phi2;
    let de;
    if merid {
        let mut ph = atan(tan(HALFPI + s1 - ds) / onef);
        if al21 > 0. {
            if sign_s {
                de = PI;
            } else {
                ph = -ph;
                de = 0.;
            }
        } else if sign_s {
            ph = -ph;
            de = 0.;
        } else {
            de = PI;
        }
        phi2 = ph;
    } else {
        al21 = atan(m / al21);
        if al21 > 0. {
            al21 += PI;
        }
        if al12 < 0. {
            al21 -= PI;
        }
        al21 = adjlon(al21);
        phi2 = atan(-(sinth1 * cosds + n * sinds) * sin(al21) / (onef * m));
        let mut de_ = atan2(sinds * sina12, costh1 * cosds - sinth1 * sinds * cosa12);
        if sign_s {
            de_ += c1 * ((1. - c2) * ds + c2 * sinds * cos(ss));
        } else {
            de_ -= c1 * ((1. - c2) * ds - c2 * sinds * cos(ss));
        }
        de = de_;
    }
    let lam2 = adjlon(lam1 + de);

    LatLon {
        lat_deg: phi2 / DEGREE,
        lon_deg: lam2 / DEGREE,
    }
}

/// `DistanceBearingMercator`: flat-earth bearing and distance. Note the
/// classic argument order: the *end* point comes first.
/// Returns (bearing_deg, dist_nm).
fn distance_bearing_mercator(lat1: f64, lon1: f64, lat0: f64, lon0: f64) -> (f64, f64) {
    let latm = (lat0 + lat1) / 2. * DEGREE;
    let delta_lat = lat1 - lat0;
    let mut delta_lon = lon1 - lon0;
    // Take the short way, also across the date line.
    if delta_lon < -180. {
        delta_lon += 360.;
    }
    if delta_lon > 180. {
        delta_lon -= 360.;
    }

    let mut bearing = if delta_lon == 0. {
        0.
    } else if delta_lat.abs() != 0. {
        atan(delta_lon * cos(latm) / delta_lat)
    } else {
        PI / 2.
    };

    let mut distance = (pow(delta_lat, 2.) + pow(delta_lon * cos(latm), 2.)).sqrt();

    if distance > 0.01745 {
        // Over a degree: use exaggerated latitude.
        if delta_lat != 0. {
            let ex_lat0 = 10800. / PI * log(tan(PI / 4. + lat0 * DEGREE / 2.));
            let ex_lat1 = 10800. / PI * log(tan(PI / 4. + lat1 * DEGREE / 2.));
            bearing = atan(delta_lon * 60. / (ex_lat1 - ex_lat0));
            distance = (delta_lat / cos(bearing)).abs();
        } else {
            bearing = PI / 2.;
        }
    }

    bearing = bearing.abs();
    if lat1 > lat0 {
        if delta_lon < 0. {
            bearing = 2. * PI - bearing;
        }
    } else if delta_lon > 0. {
        bearing = PI - bearing;
    } else {
        bearing += PI;
    }

    (bearing * RADIAN, distance * 60.)
}

/// `ll_gc_ll_reverse`: initial bearing (degrees true, 0…360) and distance
/// (nm) from `from` to `to`, on the WGS84 ellipsoid; a flat-earth
/// approximation when both differences are under 0.1°.
pub fn gc_inverse(from: LatLon, to: LatLon) -> (f64, f64) {
    let (lat1, lon1, lat2, lon2) = (from.lat_deg, from.lon_deg, to.lat_deg, to.lon_deg);
    if (lon2 - lon1).abs() < 0.1 && (lat2 - lat1).abs() < 0.1 {
        return distance_bearing_mercator(lat2, lon2, lat1, lon1);
    }

    let phi1 = lat1 * DEGREE;
    let lam1 = lon1 * DEGREE;
    let phi2 = lat2 * DEGREE;
    let lam2 = lon2 * DEGREE;

    // geod_inv, ellipsoid branch.
    let f = 1.0 / WGS84_INV_F;
    let geod_a = WGS84_A_M;
    let es = 2. * f - f * f;
    let onef = (1. - es).sqrt();
    let geod_f = 1. - onef;
    let f2 = geod_f / 2.;
    let f4 = geod_f / 4.;
    let f64_ = geod_f * geod_f / 64.;

    let th1 = atan(onef * tan(phi1));
    let th2 = atan(onef * tan(phi2));
    let thm = 0.5 * (th1 + th2);
    let dthm = 0.5 * (th2 - th1);
    let dlam = adjlon(lam2 - lam1);
    let dlamm = 0.5 * dlam;
    if dlam.abs() < DTOL && dthm.abs() < DTOL {
        return (0., 0.);
    }
    let sindlamm = sin(dlamm);
    let costhm = cos(thm);
    let sinthm = sin(thm);
    let cosdthm = cos(dthm);
    let sindthm = sin(dthm);
    let l = sindthm * sindthm + (cosdthm * cosdthm - sinthm * sinthm) * sindlamm * sindlamm;
    let cosd = 1. - l - l;
    let d = acos(cosd);
    let e = cosd + cosd;
    let sind = sin(d);
    let mut y = sinthm * cosdthm;
    y *= (y + y) / (1. - l);
    let mut t = sindthm * costhm;
    t *= (t + t) / l;
    let x = y + t;
    y -= t;
    t = d / sind;
    let dd = 4. * t * t;
    let a = dd * e;
    let b = dd + dd;
    let geod_s = geod_a
        * sind
        * (t - f4 * (t * x - y)
            + f64_ * (x * (a + (t - 0.5 * (a - e)) * x) - y * (b + e * y) + dd * x * y));
    let tandlammp = tan(0.5
        * (dlam
            - 0.25
                * (y + y - e * (4. - x))
                * (f2 * t + f64_ * (32. * t - (20. * t - a) * x - (b + 4.) * y))
                * tan(dlam)));
    let u = atan2(sindthm, tandlammp * costhm);
    let v = atan2(cosdthm, tandlammp * sinthm);
    let mut al12 = adjlon(TWOPI + v - u);
    if al12 < 0. {
        al12 += 2. * PI;
    }
    (al12 / DEGREE, geod_s / 1852.0)
}

/// `gc_inverse(..).0`: the bearing the classic routing code uses.
pub fn gc_bearing_deg(from: LatLon, to: LatLon) -> f64 {
    gc_inverse(from, to).0
}

/// `DistLoxodrome`: flat-earth distance, nm.
fn loxodrome_distance_nm(slat: f64, slon: f64, dlat: f64, dlon: f64) -> f64 {
    let dist = 60.
        * (pow(slat - dlat, 2.) + pow((slon - dlon) * cos((slat + dlat) / 2. * DEGREE), 2.)).sqrt();
    // Crossing the date line or Greenwich?
    if slon * dlon < 0. {
        let (mut slon, mut dlon) = (slon, dlon);
        if slon < 0. {
            slon += 360.;
        } else if dlon < 0. {
            dlon += 360.;
        }
        let distrtw = 60.
            * (pow(slat - dlat, 2.) + pow((slon - dlon) * cos((slat + dlat) / 2. * DEGREE), 2.))
                .sqrt();
        return dist.min(distrtw);
    }
    dist
}

/// `DistGreatCircle`: the distance the classic routing code uses, nm.
/// A flat-earth figure under 10 nm, otherwise a great circle on a sphere
/// with the WGS84 semi-major axis as radius.
pub fn gc_distance_nm(from: LatLon, to: LatLon) -> f64 {
    let d5 = loxodrome_distance_nm(from.lat_deg, from.lon_deg, to.lat_deg, to.lon_deg);
    if d5 < 10. {
        return d5;
    }

    let phi1 = from.lat_deg * DEGREE;
    let lam1 = from.lon_deg * DEGREE;
    let phi2 = to.lat_deg * DEGREE;
    let lam2 = to.lon_deg * DEGREE;

    // geod_inv, sphere branch (the classic code sets ellipse = 0 here).
    let (th1, th2) = (phi1, phi2);
    let thm = 0.5 * (th1 + th2);
    let dthm = 0.5 * (th2 - th1);
    let dlam = adjlon(lam2 - lam1);
    let dlamm = 0.5 * dlam;
    if dlam.abs() < DTOL && dthm.abs() < DTOL {
        return 0.0;
    }
    let sindlamm = sin(dlamm);
    let sinthm = sin(thm);
    let cosdthm = cos(dthm);
    let sindthm = sin(dthm);
    let l = sindthm * sindthm + (cosdthm * cosdthm - sinthm * sinthm) * sindlamm * sindlamm;
    let d = acos(1. - l - l);
    (WGS84_A_M * d) / 1852.0
}
