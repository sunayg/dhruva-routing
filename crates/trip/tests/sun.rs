// SPDX-License-Identifier: GPL-3.0-or-later
//
// Sun times against NOAA's published table (design §8.5, §9.4).
//
// Source: NOAA Global Monitoring Laboratory, Solar Calculator, "Sunrise /
// Sunset table" for 2027:
//   https://gml.noaa.gov/grad/solcalc/table.php?lat=40.0150&lon=-105.2705&year=2027
//   https://gml.noaa.gov/grad/solcalc/table.php?lat=38.5300&lon=-28.6300&year=2027
//   https://gml.noaa.gov/grad/solcalc/table.php?lat=-36.8500&lon=174.7600&year=2027
// The table prints local clock times. The offsets below are the ones in
// force on the date (checked against the table's own solar-noon row, which
// falls near 12:00 − lon/15 h UTC): Denver −7 (Jan) and −6 (Jun, summer
// time); Azores −1 (Jan) and 0 (Jun, summer time); Auckland +13 (Jan, summer
// time) and +12 (Jun). The table rounds to the minute.

use isochrone::geo::LatLon;
use trip::sun::{SunTimes, days_from_civil, is_dark, sun_times};

fn ll(lat_deg: f64, lon_deg: f64) -> LatLon {
    LatLon { lat_deg, lon_deg }
}

/// (place, date, local sunrise, local sunset, UTC offset hours)
type Row = (&'static str, (i32, u32, u32), (i64, i64), (i64, i64), i64);
const TABLE: &[Row] = &[
    ("Boulder", (2027, 1, 1), (7, 23), (16, 46), -7),
    ("Boulder", (2027, 6, 21), (5, 32), (20, 33), -6),
    ("Azores", (2027, 1, 1), (8, 12), (17, 44), -1),
    ("Azores", (2027, 6, 21), (6, 30), (21, 22), 0),
    ("Auckland", (2027, 1, 1), (6, 5), (20, 43), 13),
    ("Auckland", (2027, 6, 21), (7, 34), (17, 12), 12),
];

fn place(name: &str) -> LatLon {
    match name {
        "Boulder" => ll(40.015, -105.2705),
        "Azores" => ll(38.53, -28.63),
        _ => ll(-36.85, 174.76),
    }
}

#[test]
fn sun_times_match_noaa_table() {
    for (name, (y, m, d), rise, set, off) in TABLE {
        let day0 = days_from_civil(*y, *m, *d) * 86_400_000;
        let want_rise = day0 + ((rise.0 - off) * 60 + rise.1) * 60_000;
        let mut want_set = day0 + ((set.0 - off) * 60 + set.1) * 60_000;
        if want_set < want_rise {
            want_set += 86_400_000;
        }
        let want_rise = if want_rise > want_set {
            want_rise - 86_400_000
        } else {
            want_rise
        };
        match sun_times(place(name), *y, *m, *d) {
            SunTimes::Normal {
                sunrise_ms,
                sunset_ms,
            } => {
                let dr = (sunrise_ms - want_rise).abs() as f64 / 60_000.0;
                let ds = (sunset_ms - want_set).abs() as f64 / 60_000.0;
                assert!(dr <= 1.5, "{name} {y}-{m}-{d} sunrise off by {dr} min");
                assert!(ds <= 1.5, "{name} {y}-{m}-{d} sunset off by {ds} min");
                // dark just before sunrise and after sunset, light between
                assert!(is_dark(place(name), sunrise_ms - 10 * 60_000));
                assert!(!is_dark(place(name), sunrise_ms + 10 * 60_000));
                assert!(!is_dark(place(name), sunset_ms - 10 * 60_000));
                assert!(is_dark(place(name), sunset_ms + 10 * 60_000));
            }
            other => panic!("{name}: {other:?}"),
        }
    }
}

#[test]
fn polar_day_and_night_do_not_panic() {
    // 80°N: sun up all day at midsummer, down all day at midwinter
    assert_eq!(sun_times(ll(80.0, 0.0), 2027, 6, 21), SunTimes::MidnightSun);
    assert_eq!(sun_times(ll(80.0, 0.0), 2027, 12, 21), SunTimes::PolarNight);
    assert!(!is_dark(
        ll(80.0, 0.0),
        days_from_civil(2027, 6, 21) * 86_400_000
    ));
    assert!(is_dark(
        ll(80.0, 0.0),
        days_from_civil(2027, 12, 21) * 86_400_000 + 43_200_000
    ));
    // nonsense in, an answer out
    let _ = sun_times(ll(f64::NAN, 0.0), 2027, 13, 40);
    let _ = is_dark(ll(f64::NAN, f64::NAN), i64::MIN);
    let _ = is_dark(ll(0.0, 0.0), i64::MAX);
}

#[test]
fn civil_days_are_right() {
    assert_eq!(days_from_civil(1970, 1, 1), 0);
    assert_eq!(days_from_civil(2027, 1, 1) * 86_400_000, 1_798_761_600_000);
}
