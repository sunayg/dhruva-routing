// SPDX-License-Identifier: GPL-3.0-or-later
//
// Ported from weather_routing_pi v1.15.45.7 (commit
// ed07e567c22e5c65d1711f7a4ded654101912043):
//   src/GribRecord.cpp (getInterpolatedValue, getInterpolatedValues,
//     interp_angle, InterpolatedRecord):
//     Copyright (C) 2008 - Jacques Zaninetti - http://www.zygrib.org
//     (GPL-3.0-or-later);
//   src/WeatherDataProvider.cpp (GetGribWind, GribCurrent, GetSwell,
//     GetWaveDirection, GetWeatherParameter):
//     Copyright (C) 2016 by Sean D'Epagnier (GPL-3.0-or-later).
//
//! Weather sampling for the routing engine.
//!
//! [`GridWeather`] samples [`Grid`]s the way the classic plugin samples
//! GRIB records, so the engine and the C++ reference route on the same
//! numbers. That is *not* plain bilinear interpolation:
//!
//! * space: a "pseudo Hermite" weight, `(3 − 2d)·d²`, instead of `d`;
//! * wind and current: speed and angle are interpolated separately
//!   (speed linearly, angle with wrap-around), and all four corners of
//!   both `u` and `v` must have data;
//! * wave height and direction: scalar interpolation; three corners are
//!   enough (a triangle scheme), fewer give no value;
//! * time: linear between the two surrounding steps at each grid point,
//!   and no value if either of the two points has none. Wave direction
//!   is interpolated as an angle in time.
//!
//! See `PORTING.md` for the upstream functions and line numbers.

use crate::geo::LatLon;
use crate::wgrid::{Grid, Quantity};
use libm::{atan2, cos, hypot, sin};

use core::f64::consts::PI;
const DEGREE: f64 = PI / 180.0;
const RADIAN: f64 = 180.0 / PI;

/// Sea state at a point.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Waves {
    /// Significant wave height, m.
    pub hs_m: f64,
    /// Direction the waves come from, degrees true.
    pub dir_from_deg: f64,
}

/// Whether a forecast reaches a time (see [`Weather::covers`]).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Coverage {
    Covered,
    /// The time is before the first step.
    Before,
    /// The time is after the last step.
    After,
}

/// Where the engine gets its weather. Time is UTC milliseconds. `None`
/// means no data there and then.
pub trait Weather {
    /// Wind over ground, m/s: (u east, v north).
    fn wind(&self, at: LatLon, t_ms: i64) -> Option<(f64, f64)>;
    /// Current over ground, m/s: (u east, v north).
    fn current(&self, at: LatLon, t_ms: i64) -> Option<(f64, f64)>;
    /// Significant wave height and direction.
    fn waves(&self, at: LatLon, t_ms: i64) -> Option<Waves>;

    /// Wind as (speed m/s, direction it blows *from*, degrees true 0…360).
    /// [`GridWeather`] returns the classic code's own numbers, which are
    /// in this form already; the default converts `wind`.
    fn wind_polar(&self, at: LatLon, t_ms: i64) -> Option<(f64, f64)> {
        self.wind(at, t_ms).map(|(u, v)| polar_from_uv(u, v))
    }

    /// Does the forecast reach this time? [`Coverage::After`] ends a run
    /// with "the forecast ended" (the classic code stops when its GRIB has
    /// no record for the time); [`Coverage::Before`] is a departure before
    /// the forecast starts. `with_current` says the run uses the current:
    /// then its grid must cover the time too. There is no default: a source
    /// with no known end says [`Coverage::Covered`] itself.
    fn covers(&self, t_ms: i64, with_current: bool) -> Coverage;

    /// Current as (speed m/s, direction it flows *from*, degrees true).
    /// The classic code adds 180° to get the direction it flows towards.
    fn current_polar(&self, at: LatLon, t_ms: i64) -> Option<(f64, f64)> {
        self.current(at, t_ms).map(|(u, v)| polar_from_uv(u, v))
    }
}

fn polar_from_uv(u: f64, v: f64) -> (f64, f64) {
    let mut a = atan2(-u, -v) * RADIAN;
    if a < 0.0 {
        a += 360.0;
    }
    (hypot(u, v), a)
}

fn uv_from_polar(speed: f64, dir_from_deg: f64) -> (f64, f64) {
    let a = dir_from_deg * DEGREE;
    (-speed * sin(a), -speed * cos(a))
}

/// Why a [`GridWeather`] could not be built.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct WeatherError(pub String);

impl core::fmt::Display for WeatherError {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        write!(f, "weather: {}", self.0)
    }
}

impl std::error::Error for WeatherError {}

fn want(g: &Grid, q: Quantity, what: &str) -> Result<(), WeatherError> {
    if g.quantity == q {
        Ok(())
    } else {
        Err(WeatherError(format!(
            "the {what} grid holds {:?}, not {q:?}",
            g.quantity
        )))
    }
}

/// Weather from [`Grid`]s: wind is required; current and waves are
/// optional. Each grid keeps its own area and time steps.
#[derive(Clone, Debug)]
pub struct GridWeather {
    wind: Grid,
    current: Option<Grid>,
    waves: Option<(Grid, Grid)>,
}

impl GridWeather {
    pub fn new(wind: Grid) -> Result<GridWeather, WeatherError> {
        want(&wind, Quantity::Wind, "wind")?;
        Ok(GridWeather {
            wind,
            current: None,
            waves: None,
        })
    }

    pub fn with_current(mut self, current: Grid) -> Result<GridWeather, WeatherError> {
        want(&current, Quantity::Current, "current")?;
        self.current = Some(current);
        Ok(self)
    }

    /// Wave height and wave direction come as a pair: the classic code
    /// needs both.
    pub fn with_waves(mut self, hs: Grid, dir: Grid) -> Result<GridWeather, WeatherError> {
        want(&hs, Quantity::WaveHeight, "wave height")?;
        want(&dir, Quantity::WaveDirection, "wave direction")?;
        self.waves = Some((hs, dir));
        Ok(self)
    }
}

impl Weather for GridWeather {
    fn wind(&self, at: LatLon, t_ms: i64) -> Option<(f64, f64)> {
        self.wind_polar(at, t_ms).map(|(m, a)| uv_from_polar(m, a))
    }

    fn current(&self, at: LatLon, t_ms: i64) -> Option<(f64, f64)> {
        self.current_polar(at, t_ms)
            .map(|(m, a)| uv_from_polar(m, a))
    }

    fn waves(&self, at: LatLon, t_ms: i64) -> Option<Waves> {
        let (hs, dir) = self.waves.as_ref()?;
        let h = scalar_sample(hs, at, t_ms, false)?;
        let d = scalar_sample(dir, at, t_ms, true)?;
        // GetSwell and GetWaveDirection: below 0 is 0.
        Some(Waves {
            hs_m: h.max(0.0),
            dir_from_deg: d.max(0.0),
        })
    }

    fn wind_polar(&self, at: LatLon, t_ms: i64) -> Option<(f64, f64)> {
        vector_sample(&self.wind, at, t_ms)
    }

    /// The wind grid's first and last step, both included (the classic
    /// runner builds no record outside them); and, when the run uses the
    /// current, the current grid's too. A time before the first step of
    /// either is `Before`.
    fn covers(&self, t_ms: i64, with_current: bool) -> Coverage {
        let check = |g: &Grid| match (g.step_times_ms.first(), g.step_times_ms.last()) {
            (Some(&a), _) if t_ms < a => Coverage::Before,
            (_, Some(&b)) if t_ms > b => Coverage::After,
            (Some(_), Some(_)) => Coverage::Covered,
            _ => Coverage::After,
        };
        let wind = check(&self.wind);
        match (&self.current, with_current) {
            (Some(c), true) if wind == Coverage::Covered => check(c),
            _ => wind,
        }
    }

    fn current_polar(&self, at: LatLon, t_ms: i64) -> Option<(f64, f64)> {
        vector_sample(self.current.as_ref()?, at, t_ms)
    }
}

// ------------------------------------------------------------ sampling

/// interp_angle: two angles in ±p (or 0…2p when p is 180), result in the
/// same range.
fn interp_angle(mut a0: f64, mut a1: f64, d: f64, p: f64) -> f64 {
    if a0 - a1 > p {
        a0 -= 2. * p;
    } else if a1 - a0 > p {
        a1 -= 2. * p;
    }
    let mut a = (1. - d) * a0 + d * a1;
    if a < (if p == 180. { 0. } else { -p }) {
        a += 2. * p;
    }
    a
}

/// The grid square around a point: indexes and the distances to its
/// first corner, in grid units (before the smoothstep).
struct Cell {
    i0: usize,
    i1: usize,
    j0: usize,
    j1: usize,
    dx: f64,
    dy: f64,
}

/// Two steps and the weight of the second; `d == 0` means the first alone.
struct TimePos {
    k0: usize,
    k1: usize,
    d: f64,
}

fn locate(g: &Grid, lon: f64, lat: f64) -> Option<Cell> {
    let lo1 = g.west_deg;
    let lo2 = g.east_deg;
    let la1 = g.south_deg;
    let la2 = g.north_deg;
    if !(lat >= la1 && lat <= la2) {
        return None;
    }
    // isPointInMap, then "tour du monde": try one lap east and one west.
    let mut px = lon;
    if !(px >= lo1 && px <= lo2) {
        px = lon + 360.0;
        if !(px >= lo1 && px <= lo2) {
            px = lon - 360.0;
            if !(px >= lo1 && px <= lo2) {
                return None;
            }
        }
    }
    let ni = g.columns as usize;
    let nj = g.rows as usize;
    let pi = (px - lo1) / g.di_deg();
    let pj = (lat - la1) / g.dj_deg();
    // Both are ≥ 0 and finite here; `as` truncates like the C++ cast.
    let i0 = (pi as usize).min(ni - 1);
    let j0 = (pj as usize).min(nj - 1);
    let mut i1 = (pi + 1.0) as usize;
    let mut j1 = (pj + 1.0) as usize;
    if i1 >= ni {
        i1 = i0;
    }
    if j1 >= nj {
        j1 = j0;
    }
    Some(Cell {
        i0,
        i1,
        j0,
        j1,
        dx: pi - i0 as f64,
        dy: pj - j0 as f64,
    })
}

fn locate_time(times: &[i64], t_ms: i64) -> Option<TimePos> {
    let idx = times.partition_point(|&x| x <= t_ms);
    if idx == 0 {
        return None;
    }
    let k0 = idx - 1;
    if times[k0] == t_ms {
        return Some(TimePos { k0, k1: k0, d: 0.0 });
    }
    if idx == times.len() {
        return None;
    }
    let k1 = idx;
    let span = i128::from(times[k1]) - i128::from(times[k0]);
    let off = i128::from(t_ms) - i128::from(times[k0]);
    Some(TimePos {
        k0,
        k1,
        d: off as f64 / span as f64,
    })
}

/// A grid point at the sampling time; `NaN` if either step lacks it.
/// `angle` interpolates in time as an angle in degrees.
fn corner(g: &Grid, comp: usize, tp: &TimePos, row: usize, col: usize, angle: bool) -> f64 {
    let a = f64::from(g.value(tp.k0, comp, row, col));
    if tp.d == 0.0 {
        return a;
    }
    let b = f64::from(g.value(tp.k1, comp, row, col));
    if a.is_nan() || b.is_nan() {
        return f64::NAN;
    }
    if angle {
        interp_angle(a, b, tp.d, 180.)
    } else {
        (1. - tp.d) * a + tp.d * b
    }
}

fn smoothstep(d: f64) -> f64 {
    (3.0 - 2.0 * d) * d * d
}

/// GribRecord::getInterpolatedValues with numericalInterpolation: returns
/// (speed, direction the vector comes from in degrees 0…360).
fn vector_sample(g: &Grid, at: LatLon, t_ms: i64) -> Option<(f64, f64)> {
    let c = locate(g, at.lon_deg, at.lat_deg)?;
    let tp = locate_time(&g.step_times_ms, t_ms)?;
    let at = |comp: usize, i: usize, j: usize| corner(g, comp, &tp, j, i, false);
    // All four corners of u and of v are needed.
    let (x00, y00) = (at(0, c.i0, c.j0), at(1, c.i0, c.j0));
    let (x10, y10) = (at(0, c.i1, c.j0), at(1, c.i1, c.j0));
    let (x01, y01) = (at(0, c.i0, c.j1), at(1, c.i0, c.j1));
    let (x11, y11) = (at(0, c.i1, c.j1), at(1, c.i1, c.j1));
    if [x00, y00, x10, y10, x01, y01, x11, y11]
        .iter()
        .any(|v| v.is_nan())
    {
        return None;
    }
    let dx = smoothstep(c.dx);
    let dy = smoothstep(c.dy);

    let m00 = (x00 * x00 + y00 * y00).sqrt();
    let a00 = atan2(x00, y00);
    let m01 = (x01 * x01 + y01 * y01).sqrt();
    let a01 = atan2(x01, y01);
    let m10 = (x10 * x10 + y10 * y10).sqrt();
    let a10 = atan2(x10, y10);
    let m11 = (x11 * x11 + y11 * y11).sqrt();
    let a11 = atan2(x11, y11);

    let x0m = (1. - dx) * m00 + dx * m10;
    let x0a = interp_angle(a00, a10, dx, PI);
    let x1m = (1. - dx) * m01 + dx * m11;
    let x1a = interp_angle(a01, a11, dx, PI);

    let m = (1. - dy) * x0m + dy * x1m;
    let mut a = interp_angle(x0a, x1a, dy, PI);
    a *= 180. / PI;
    a += 180.;
    Some((m, a))
}

/// GribRecord::getInterpolatedValue (numericalInterpolation, not dir).
/// `angle_in_time` is only for wave direction (see PORTING.md).
fn scalar_sample(g: &Grid, at: LatLon, t_ms: i64, angle_in_time: bool) -> Option<f64> {
    let c = locate(g, at.lon_deg, at.lat_deg)?;
    let tp = locate_time(&g.step_times_ms, t_ms)?;
    let get = |i: usize, j: usize| corner(g, 0, &tp, j, i, angle_in_time);
    let (v00, v10, v01, v11) = (
        get(c.i0, c.j0),
        get(c.i1, c.j0),
        get(c.i0, c.j1),
        get(c.i1, c.j1),
    );
    let nbval = [v00, v10, v01, v11].iter().filter(|v| !v.is_nan()).count();
    if nbval < 3 {
        return None;
    }
    let dx = smoothstep(c.dx);
    let dy = smoothstep(c.dy);
    if nbval == 4 {
        let x1 = (1. - dx) * v00 + dx * v10;
        let x2 = (1. - dx) * v01 + dx * v11;
        return Some((1. - dy) * x1 + dy * x2);
    }
    // Three corners: a triangle (xa, xb, xc), kx and ky measured from xa.
    let (xa, xb, xc, kx, ky) = if v00.is_nan() {
        (v11, v01, v10, 1. - dx, 1. - dy)
    } else if v01.is_nan() {
        (v10, v11, v00, dy, 1. - dx)
    } else if v10.is_nan() {
        (v01, v00, v11, 1. - dy, dx)
    } else {
        (v00, v10, v01, dx, dy)
    };
    let k = kx + ky;
    if !(0. ..=1.).contains(&k) {
        return None;
    }
    if k == 0. {
        return Some(xa);
    }
    let vx = k * xb + (1. - k) * xa;
    let vy = k * xc + (1. - k) * xa;
    let k2 = kx / k;
    Some(k2 * vx + (1. - k2) * vy)
}
