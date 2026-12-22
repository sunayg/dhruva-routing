// SPDX-License-Identifier: GPL-3.0-or-later
//
// Ported from weather_routing_pi v1.15.45.7 (commit
// ed07e567c22e5c65d1711f7a4ded654101912043), src/SunCalculator.cpp
// (`CalculateSun`, `CalculateSunPosition`, `GetDayLightStatus`).
// The upstream file carries no copyright line of its own; the plugin is
// Copyright (C) 2016 by Sean D'Epagnier and the OpenCPN development team
// (GPL-3.0-or-later). The algorithm is the US Naval Observatory one from
// "Almanac for Computers, 1990".
//
//! Day or night at a place and time, as the classic night efficiency asks.
//!
//! The classic `GetDayLightStatus` works out sunrise and sunset in whole
//! UTC hours (the minutes are dropped) and says "day" between the two.
//! Nothing here reads a clock: the time is UTC milliseconds.

use libm::{acos, asin, atan, cos, floor, sin, tan};

use core::f64::consts::PI;
const DEGREE: f64 = PI / 180.0;
const RADIAN: f64 = 180.0 / PI;
/// `ZENITH_OFFICIAL`: 90° 50'.
const ZENITH_OFFICIAL: f64 = 90.0 + 50.0 / 60.0;

/// Steps 3–6 of the algorithm: right ascension (hours) and the sine and
/// cosine of the declination for the day-fraction `t`.
fn sun_position(t: f64) -> (f64, f64, f64) {
    let m = (0.9856 * t) - 3.289;
    let mut l = m + (1.916 * sin(DEGREE * m)) + (0.020 * sin(2.0 * DEGREE * m)) + 282.634;
    if l > 360.0 {
        l -= 360.0;
    }
    if l < 0.0 {
        l += 360.0;
    }
    let mut ra = RADIAN * atan(0.91764 * tan(DEGREE * l));
    if ra > 360.0 {
        ra -= 360.0;
    }
    if ra < 0.0 {
        ra += 360.0;
    }
    let lquadrant = (floor(l / 90.0)) * 90.0;
    let raquadrant = (floor(ra / 90.0)) * 90.0;
    ra += lquadrant - raquadrant;
    ra /= 15.0;
    let sin_dec = 0.39782 * sin(DEGREE * l);
    let cos_dec = cos(asin(sin_dec));
    (sin_dec, cos_dec, ra)
}

/// The hour (0–23) of a decimal-hour time, as `convHrmn` followed by
/// `GetHour(UTC)` gives it when the machine's zone is UTC. The classic
/// takes `(int)dhr`; NaN and 24 are wrapped to a valid hour here (the
/// classic has undefined behaviour there).
fn hour_of(dhr: f64) -> i32 {
    if !dhr.is_finite() {
        return 0;
    }
    (dhr as i64).rem_euclid(24) as i32
}

/// Sunrise and sunset: the UTC hour of each, or `None` where the sun never
/// rises (first) or never sets (second). Port of `CalculateSun`.
fn sunrise_sunset(lat_deg: f64, lon_deg: f64, day_of_year: i32) -> (Option<i32>, Option<i32>) {
    let lng_hour = lon_deg / 15.0;
    let day = day_of_year as f64;
    let mut tris = day + ((6.0 - lng_hour) / 24.0);
    let mut tset = day + ((18.0 - lng_hour) / 24.0);

    let (sin_dec_ris, cos_dec_ris, ra_ris) = sun_position(tris);
    let (sin_dec_set, cos_dec_set, ra_set) = sun_position(tset);

    let cos_zenith = cos(DEGREE * ZENITH_OFFICIAL);
    let coshris = (cos_zenith - (sin_dec_ris * sin(DEGREE * lat_deg)))
        / (cos_dec_ris * cos(DEGREE * lat_deg));
    let coshset = (cos_zenith - (sin_dec_set * sin(DEGREE * lat_deg)))
        / (cos_dec_set * cos(DEGREE * lat_deg));
    let never_rises = !(-1.0..=1.0).contains(&coshris) && !coshris.is_nan();
    let never_sets = !(-1.0..=1.0).contains(&coshset) && !coshset.is_nan();

    let mut hris = 360.0 - RADIAN * acos(coshris);
    hris /= 15.0;
    let mut hset = RADIAN * acos(coshset);
    hset /= 15.0;

    tris = hris + ra_ris - (0.06571 * tris) - 6.622;
    tset = hset + ra_set - (0.06571 * tset) - 6.622;

    let mut utris = tris - lng_hour;
    if utris > 24.0 {
        utris -= 24.0;
    }
    if utris < 0.0 {
        utris += 24.0;
    }
    let mut utset = tset - lng_hour;
    if utset > 24.0 {
        utset -= 24.0;
    }
    if utset < 0.0 {
        utset += 24.0;
    }
    (
        if never_rises {
            None
        } else {
            Some(hour_of(utris))
        },
        if never_sets {
            None
        } else {
            Some(hour_of(utset))
        },
    )
}

/// Days since 1970-01-01 of a civil date (Howard Hinnant's algorithm).
fn days_from_civil(y: i64, m: i64, d: i64) -> i64 {
    let y = if m <= 2 { y - 1 } else { y };
    let era = y.div_euclid(400);
    let yoe = y.rem_euclid(400);
    let mp = (m + 9) % 12; // March = 0
    let doy = (153 * mp + 2) / 5 + d - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146_097 + doe - 719_468
}

/// The civil year of a day count since 1970-01-01.
fn year_of_days(days: i64) -> i64 {
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    yoe + era * 400 + i64::from(m <= 2)
}

/// Day of the year (1 = 1 January) and the UTC hour for UTC milliseconds.
fn day_and_hour(t_ms: i64) -> (i32, i32) {
    let secs = t_ms.div_euclid(1000);
    let days = secs.div_euclid(86_400);
    let hour = (secs.rem_euclid(86_400) / 3600) as i32;
    let year = year_of_days(days);
    let doy = days - days_from_civil(year, 1, 1) + 1;
    (doy as i32, hour)
}

/// `GetDayLightStatus`: is it night at this place and time? Longitude may
/// be −180…180 or 0…360. Port, without the classic's cache (see
/// `PORTING.md`).
pub fn is_night(lat_deg: f64, lon_deg: f64, t_ms: i64) -> bool {
    let (day_of_year, hour) = day_and_hour(t_ms);
    let (rise, set) = sunrise_sunset(lat_deg, lon_deg, day_of_year);
    match (rise, set) {
        (None, _) => true,  // polar night
        (_, None) => false, // midnight sun
        (Some(r), Some(s)) => {
            if s < r {
                // sun sets after midnight (UTC)
                !(hour >= r || hour < s)
            } else {
                !(hour >= r && hour < s)
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const DAY_MS: i64 = 86_400_000;
    /// 2027-01-01T00:00:00Z
    const JAN1_2027: i64 = 1_798_761_600_000;

    #[test]
    fn day_of_year_known_dates() {
        assert_eq!(day_and_hour(JAN1_2027), (1, 0));
        // 1 March 2027 12:00 is day 60 in a common year
        assert_eq!(
            day_and_hour(JAN1_2027 + 59 * DAY_MS + 12 * 3_600_000),
            (60, 12)
        );
        // 31 December 2027 23:59
        assert_eq!(day_and_hour(JAN1_2027 + 365 * DAY_MS - 60_000), (365, 23));
        // 2028 is a leap year: 29 February is day 60, 31 December day 366
        let jan1_2028 = JAN1_2027 + 365 * DAY_MS;
        assert_eq!(day_and_hour(jan1_2028 + 59 * DAY_MS), (60, 0));
        assert_eq!(day_and_hour(jan1_2028 + 366 * DAY_MS - 1), (366, 23));
    }

    #[test]
    fn night_and_day() {
        // 50°N 5°W on 1 January: the classic (run on this place and day)
        // says night at 00:00 UTC and day at 12:00 UTC
        assert!(is_night(50.0, -5.0, JAN1_2027));
        assert!(!is_night(50.0, -5.0, JAN1_2027 + 12 * 3_600_000));
        // polar night; and the classic's habit that midnight sun counts as
        // night too (its "never rises" flag is also set when the sun never
        // sets, and `GetDayLightStatus` tests that flag first)
        assert!(is_night(85.0, 0.0, JAN1_2027 + 12 * 3_600_000));
        let jun21 = JAN1_2027 + 171 * DAY_MS;
        assert!(is_night(85.0, 0.0, jun21));
        // nonsense in, an answer out, no panic
        let _ = is_night(f64::NAN, f64::NAN, i64::MAX);
        let _ = is_night(90.0, 180.0, i64::MIN);
    }
}
