// SPDX-License-Identifier: GPL-3.0-or-later
// Written for Dhruva (design routing-plugin §8.5): the algorithm is NOAA's
// published solar calculator (Meeus, "Astronomical Algorithms"), as in
// NOAA's spreadsheet and `solcalc.js`; no upstream plugin code. The classic
// plugin's own `SunCalculator` is ported separately in `isochrone::sun` for
// night efficiency; this file is for night warnings and shares nothing.

//! Sun times and "is it dark", from the NOAA algorithm.
//!
//! "Dark" is the sun's centre more than 0.833° below the horizon (NOAA's
//! sunrise and sunset: the sun's radius and refraction). All trigonometry
//! is `libm`, so host and wasm agree.

use core::f64::consts::PI;
use isochrone::geo::LatLon;
use libm::{acos, asin, cos, round, sin, tan};

const DEG: f64 = PI / 180.0;
const MS_DAY: i64 = 86_400_000;
/// Zenith of sunrise and sunset, degrees.
const ZENITH_DEG: f64 = 90.833;
const JD_UNIX_EPOCH: f64 = 2_440_587.5;

/// What the sun does on one day at one place.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum SunTimes {
    /// Rises and sets, UTC milliseconds. For a place far from Greenwich the
    /// times can fall on the day before or after the UTC date of `date`
    /// (the date is the local date: NOAA's table).
    Normal { sunrise_ms: i64, sunset_ms: i64 },
    /// The sun stays up all day.
    MidnightSun,
    /// The sun stays down all day.
    PolarNight,
    /// The position or the date is not a number.
    Unknown,
}

/// Days from 1970-01-01 to a civil date (proleptic Gregorian). A month or
/// day out of range is held to 1…12 and 1…31.
pub fn days_from_civil(year: i32, month: u32, day: u32) -> i64 {
    let m = i64::from(month.clamp(1, 12));
    let d = i64::from(day.clamp(1, 31));
    let y = i64::from(year) - i64::from(m <= 2);
    let era = y.div_euclid(400);
    let yoe = y - era * 400;
    let mp = (m + 9) % 12;
    let doy = (153 * mp + 2) / 5 + d - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146_097 + doe - 719_468
}

/// The civil date of a day number (days from 1970-01-01).
pub fn civil_from_days(days: i64) -> (i64, u32, u32) {
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = (doy - (153 * mp + 2) / 5 + 1) as u32;
    let m = if mp < 10 { mp + 3 } else { mp - 9 } as u32;
    (if m <= 2 { y + 1 } else { y }, m, d)
}

/// Equation of time (minutes) and the sun's declination (radians) at a
/// Julian day.
fn solar(jd: f64) -> (f64, f64) {
    let t = (jd - 2451545.0) / 36525.0;
    let l0 = (280.46646 + t * (36000.76983 + t * 0.0003032)).rem_euclid(360.0) * DEG;
    let m = (357.52911 + t * (35999.05029 - 0.0001537 * t)) * DEG;
    let e = 0.016708634 - t * (0.000042037 + 0.0000001267 * t);
    let c = sin(m) * (1.914602 - t * (0.004817 + 0.000014 * t))
        + sin(2.0 * m) * (0.019993 - 0.000101 * t)
        + sin(3.0 * m) * 0.000289;
    let true_long = l0 / DEG + c;
    let omega = (125.04 - 1934.136 * t) * DEG;
    let app = (true_long - 0.00569 - 0.00478 * sin(omega)) * DEG;
    let seconds = 21.448 - t * (46.815 + t * (0.00059 - t * 0.001813));
    let obliq0 = 23.0 + (26.0 + seconds / 60.0) / 60.0;
    let obliq = (obliq0 + 0.00256 * cos(omega)) * DEG;
    let decl = asin((sin(obliq) * sin(app)).clamp(-1.0, 1.0));
    let y = tan(obliq / 2.0) * tan(obliq / 2.0);
    let eq = y * sin(2.0 * l0) - 2.0 * e * sin(m) + 4.0 * e * y * sin(m) * cos(2.0 * l0)
        - 0.5 * y * y * sin(4.0 * l0)
        - 1.25 * e * e * sin(2.0 * m);
    (4.0 * eq / DEG, decl)
}

/// Hour angle of sunrise (degrees, positive), or which polar case.
fn hour_angle(lat_rad: f64, decl: f64) -> Result<f64, SunTimes> {
    let arg = cos(ZENITH_DEG * DEG) / (cos(lat_rad) * cos(decl)) - tan(lat_rad) * tan(decl);
    if arg.is_nan() {
        Err(SunTimes::Unknown)
    } else if arg > 1.0 {
        Err(SunTimes::PolarNight)
    } else if arg < -1.0 {
        Err(SunTimes::MidnightSun)
    } else {
        Ok(acos(arg) / DEG)
    }
}

/// Minutes after 00:00 UTC of the day at `jd0` (it can be negative or over
/// 1,440) of the sunrise or the sunset, by NOAA's two passes.
fn event_minutes(jd0: f64, lat_rad: f64, lon_deg: f64, rise: bool) -> Result<f64, SunTimes> {
    let pass = |jd: f64| -> Result<f64, SunTimes> {
        let (eq, decl) = solar(jd);
        let ha = hour_angle(lat_rad, decl)?;
        let delta = if rise { lon_deg + ha } else { lon_deg - ha };
        Ok(720.0 - 4.0 * delta - eq)
    };
    let first = pass(jd0)?;
    pass(jd0 + first / 1440.0)
}

/// Sunrise and sunset on the local date `year-month-day` at `at`.
pub fn sun_times(at: LatLon, year: i32, month: u32, day: u32) -> SunTimes {
    if !at.lat_deg.is_finite() || !at.lon_deg.is_finite() {
        return SunTimes::Unknown;
    }
    let lat = at.lat_deg.clamp(-90.0, 90.0);
    let lon = at.lon_deg.clamp(-180.0, 180.0);
    let day0 = days_from_civil(year, month, day);
    let jd0 = day0 as f64 + JD_UNIX_EPOCH;
    let lat_rad = lat * DEG;
    let rise = event_minutes(jd0, lat_rad, lon, true);
    let set = event_minutes(jd0, lat_rad, lon, false);
    match (rise, set) {
        (Ok(r), Ok(s)) => SunTimes::Normal {
            sunrise_ms: day0 * MS_DAY + round(r * 60_000.0) as i64,
            sunset_ms: day0 * MS_DAY + round(s * 60_000.0) as i64,
        },
        (Err(e), _) | (_, Err(e)) => e,
    }
}

/// The sun's height above the horizon at a place and time, degrees. `NaN`
/// for a position that is not a number.
pub fn solar_elevation_deg(at: LatLon, t_ms: i64) -> f64 {
    if !at.lat_deg.is_finite() || !at.lon_deg.is_finite() {
        return f64::NAN;
    }
    let jd = t_ms as f64 / MS_DAY as f64 + JD_UNIX_EPOCH;
    let (eq, decl) = solar(jd);
    let minutes = t_ms.rem_euclid(MS_DAY) as f64 / 60_000.0;
    let solar_time = (minutes + eq + 4.0 * at.lon_deg).rem_euclid(1440.0);
    let ha = (solar_time / 4.0 - 180.0) * DEG;
    let lat = at.lat_deg.clamp(-90.0, 90.0) * DEG;
    let cos_zenith = sin(lat) * sin(decl) + cos(lat) * cos(decl) * cos(ha);
    90.0 - acos(cos_zenith.clamp(-1.0, 1.0)) / DEG
}

/// Is the sun below the horizon (by NOAA's sunrise and sunset rule)? A
/// position that is not a number is never dark: no warning on no data.
pub fn is_dark(at: LatLon, t_ms: i64) -> bool {
    let e = solar_elevation_deg(at, t_ms);
    e.is_finite() && e < 90.0 - ZENITH_DEG
}

/// Whole days of `t_ms` since 1970-01-01 (for dates).
pub fn day_of(t_ms: i64) -> i64 {
    t_ms.div_euclid(MS_DAY)
}
