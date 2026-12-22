// SPDX-License-Identifier: GPL-3.0-or-later
//
// Task A11 tests (design §5.2, §9.4): a power boat routed end to end, with
// answers worked out by hand. The boat is a 12 m motor cruiser: 20 kn, 60 l/h
// (a 300 l tank), on passages of 60 to 120 nm.

use isochrone::config::{BoatModel, Config};
use isochrone::geo::{LatLon, gc_destination, gc_distance_nm};
use isochrone::hazards::NoHazards;
use isochrone::position::DataMask;
use isochrone::result::{Finish, NoControl, Outcome, Warning};
use isochrone::run::{Request, route};
use isochrone::weather::GridWeather;
use isochrone::wgrid::{Grid, Quantity};
use polar::{PowerProfile, Table, WaveClass, angle_off_bow_deg};

const T0: i64 = 1_798_761_600_000; // 2027-01-01T00:00:00Z
const HOUR_MS: i64 = 3_600_000;

fn ll(lat_deg: f64, lon_deg: f64) -> LatLon {
    LatLon { lat_deg, lon_deg }
}

fn hours(ms: i64) -> f64 {
    ms as f64 / HOUR_MS as f64
}

/// 20 kn, 60 l/h, 300 l tank with 60 l kept; no tables, no limits.
fn cruiser() -> PowerProfile {
    PowerProfile {
        cruise_kn: 20.0,
        burn_l_h: 60.0,
        wave_table: None,
        wind_table: None,
        max_hs_m: None,
        max_hs_head_m: None,
        max_hs_beam_m: None,
        max_tws_kn: None,
        tank_l: 300.0,
        reserve_l: 60.0,
    }
}

/// The speed halves above 2 m, at every angle.
fn halving_above_2m() -> Table {
    let text = "Hs\\ANGLE;0;45;90;135;180\n\
                0.0;1.0;1.0;1.0;1.0;1.0\n\
                2.0;1.0;1.0;1.0;1.0;1.0\n\
                2.1;0.5;0.5;0.5;0.5;0.5\n\
                8.0;0.5;0.5;0.5;0.5;0.5\n";
    Table::parse("halving.txt", text).expect("table")
}

fn power_table_12m() -> Table {
    let path = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../testdata/polars/power-12m.txt");
    let text = std::fs::read_to_string(path).expect("table file");
    Table::parse("power-12m.txt", &text).expect("table")
}

fn wind_grid(hours: usize) -> Grid {
    let (cols, rows) = (41u32, 41u32);
    let steps = hours + 1;
    let mut values = Vec::new();
    for _ in 0..steps {
        values.extend(std::iter::repeat_n(0.0f32, (cols * rows) as usize));
        values.extend(std::iter::repeat_n(-2.5f32, (cols * rows) as usize));
    }
    let times = (0..steps as i64).map(|h| T0 + h * HOUR_MS).collect();
    Grid::new(
        Quantity::Wind,
        [47.0, -9.0, 53.0, 0.0],
        cols,
        rows,
        times,
        values,
    )
    .expect("wind grid")
}

/// Wind only: no wave forecast.
fn no_waves(hours: usize) -> GridWeather {
    GridWeather::new(wind_grid(hours)).expect("weather")
}

/// A sea state that does not change in time: `hs(lat, lon)` metres, all
/// from `from_deg`. Cells of 0.02° over 48–52.5°N, 8–2°W.
fn sea(hours: usize, from_deg: f32, hs: impl Fn(f64, f64) -> f64) -> GridWeather {
    let (cols, rows) = (301u32, 226u32);
    let bounds = [48.0, -8.0, 52.5, -2.0];
    let mut h = Vec::new();
    for r in 0..rows {
        for c in 0..cols {
            let lat = 48.0 + 0.02 * f64::from(r);
            let lon = -8.0 + 0.02 * f64::from(c);
            h.push(hs(lat, lon) as f32);
        }
    }
    let n = (cols * rows) as usize;
    let times = vec![T0, T0 + hours as i64 * HOUR_MS];
    let mut hs_values = h.clone();
    hs_values.extend(h);
    let dir_values = vec![from_deg; 2 * n];
    let hs_grid = Grid::new(
        Quantity::WaveHeight,
        bounds,
        cols,
        rows,
        times.clone(),
        hs_values,
    )
    .expect("hs grid");
    let dir_grid = Grid::new(
        Quantity::WaveDirection,
        bounds,
        cols,
        rows,
        times,
        dir_values,
    )
    .expect("dir grid");
    GridWeather::new(wind_grid(hours))
        .expect("weather")
        .with_waves(hs_grid, dir_grid)
        .expect("waves")
}

fn run(start: LatLon, end: LatLon, profile: PowerProfile, w: &GridWeather) -> Outcome {
    run_step(start, end, profile, w, 3600.0)
}

/// A run with isochrones `step_s` seconds apart. The boat's speed on a leg
/// is the speed where the leg starts, so a patch of rough sea only counts
/// if a step starts in it: wave tests use 20 min (6.7 nm) steps.
fn run_step(
    start: LatLon,
    end: LatLon,
    profile: PowerProfile,
    w: &GridWeather,
    step_s: f64,
) -> Outcome {
    let mut cfg = Config::new_route_defaults(BoatModel::Power(profile));
    cfg.step = isochrone::config::Step::Fixed(step_s);
    cfg.set_route(start, end);
    let req = Request::new(start, end, T0, cfg);
    route(&req, w, &NoHazards, &mut NoControl).expect("a run")
}

/// Flat distance in nm round 50.5°N (good to a few percent over 20 nm).
fn flat_nm(a: LatLon, b: LatLon) -> f64 {
    let dy = (a.lat_deg - b.lat_deg) * 60.0;
    let dx = (a.lon_deg - b.lon_deg) * 60.0 * (50.5f64).to_radians().cos();
    (dx * dx + dy * dy).sqrt()
}

fn arrival_h(out: &Outcome) -> f64 {
    hours(out.arrival_ms.expect("arrival") - T0)
}

// ------------------------------------------------------------ wave table --

fn waves_profile() -> PowerProfile {
    PowerProfile {
        wave_table: Some(halving_above_2m()),
        ..cruiser()
    }
}

#[test]
fn wave_table_halving_above_2m_skirts_3m_band_when_shorter() {
    let start = ll(50.0, -5.0);
    let end = gc_destination(start, 0.0, 60.0);
    let mid = gc_destination(start, 0.0, 30.0);

    // Case 1: a patch of 3 m sea 12 nm in radius on the direct line. Going
    // through is 24 nm at half speed: 36/20 + 24/10 = 4.2 h. Going round is
    // about 64 nm: about 3.3 h. The boat goes round.
    let w = sea(10, 90.0, |lat, lon| {
        if flat_nm(ll(lat, lon), mid) <= 12.0 {
            3.0
        } else {
            0.0
        }
    });
    let out = run_step(start, end, waves_profile(), &w, 1200.0);
    assert_eq!(out.finish, Finish::Reached);
    let h = arrival_h(&out);
    assert!(h < 3.9, "arrival {h} h: through the patch is 4.2 h");
    assert!(h > 3.0, "arrival {h} h: faster than the speed allows");
    let worst = out
        .route
        .iter()
        .map(|p| flat_nm(p.at, mid))
        .fold(f64::MAX, f64::min);
    let off_line = out
        .route
        .iter()
        .map(|p| (p.at.lon_deg + 5.0).abs() * 60.0 * (50.5f64).to_radians().cos())
        .fold(0.0, f64::max);
    assert!(off_line > 6.0, "the route stays on the line: {off_line} nm");
    // no leg of the route ends in the patch; the speed on every leg that
    // starts outside it is the cruise speed
    assert!(worst > 5.0, "route point {worst} nm from the patch centre");
    for p in &out.route {
        if let Some(l) = &p.leg
            && l.hs_m.is_some_and(|hs| hs < 1.9)
        {
            assert!((l.stw_kn - 20.0).abs() < 0.2, "stw {}", l.stw_kn);
        }
    }

    // Case 2: a band of 3 m sea 18 nm thick across the line and 116 nm long
    // (the detour is over 130 nm). Going straight through costs 18 nm at
    // half speed: 42/20 + 18/10 = 3.9 h. The boat goes straight through.
    let w = sea(10, 90.0, |lat, lon| {
        if (50.35..=50.65).contains(&lat) && (-6.5..=-3.5).contains(&lon) {
            3.0
        } else {
            0.0
        }
    });
    let out = run_step(start, end, waves_profile(), &w, 1200.0);
    assert_eq!(out.finish, Finish::Reached);
    let h = arrival_h(&out);
    assert!((h - 3.9).abs() < 0.35, "arrival {h} h, worked out 3.9 h");
    for p in &out.route {
        assert!(
            (p.at.lon_deg + 5.0).abs() < 0.1,
            "left the line: {:?}",
            p.at
        );
    }
    // the speed in the band is half
    let slow = out
        .route
        .iter()
        .filter_map(|p| p.leg.as_ref())
        .any(|l| l.stw_kn < 12.0);
    assert!(slow, "no leg was slowed in the band");
}

// ---------------------------------------------------------------- limits --

#[test]
fn head_sea_limit_never_broken() {
    let start = ll(50.0, -5.0);
    let end = gc_destination(start, 0.0, 60.0);
    // 2 m sea from the north everywhere, a boat that may not meet more than
    // 1.5 m within 45° of the bow: it cannot head north.
    let w = sea(12, 0.0, |_, _| 2.0);
    let profile = PowerProfile {
        max_hs_head_m: Some(1.5),
        ..cruiser()
    };
    let out = run(start, end, profile, &w);
    assert_eq!(out.finish, Finish::Reached);
    let mut legs = 0;
    for p in &out.route {
        let Some(l) = &p.leg else { continue };
        legs += 1;
        let hs = l.hs_m.expect("the sea is in the result");
        assert!((hs - 2.0).abs() < 1e-3, "hs {hs}");
        let off = angle_off_bow_deg(l.ctw_deg, 0.0);
        assert!(
            off > 45.0,
            "leg heading {} is {off}° off the sea",
            l.ctw_deg
        );
        assert_eq!(l.wave_class, Some(WaveClass::Beam));
    }
    assert!(legs >= 3);
    // it zigzags at 50° and 310°: about 1.56 times as far
    let h = arrival_h(&out);
    assert!(h > 4.2 && h < 5.5, "arrival {h} h");

    // the same sea and a limit above it: straight, 3 h
    let profile = PowerProfile {
        max_hs_head_m: Some(2.5),
        ..cruiser()
    };
    let out = run(start, end, profile, &w);
    assert!((arrival_h(&out) - 3.0).abs() < 0.02);
    for p in &out.route {
        if let Some(l) = &p.leg {
            assert_eq!(l.wave_class, Some(WaveClass::Head));
        }
    }
}

// ------------------------------------------------------------------ fuel --

#[test]
fn fuel_equals_hours_times_burn() {
    let start = ll(50.0, -5.0);
    let end = gc_destination(start, 0.0, 60.0);

    // flat water: 3 h at 60 l/h
    let out = run(start, end, cruiser(), &no_waves(10));
    assert_eq!(out.finish, Finish::Reached);
    let last = out.route.last().expect("route");
    assert!((arrival_h(&out) - 3.0).abs() < 0.02);
    assert!((last.fuel_used_l.expect("fuel") - 180.0).abs() < 1.5);
    let mut sum = 0.0;
    for p in &out.route {
        let used = p.fuel_used_l.expect("fuel at every point");
        // (the isochrone times are whole milliseconds and the legs are not)
        assert!((used - 60.0 * hours(p.time_ms - T0)).abs() < 0.2, "{used}");
        if let Some(l) = &p.leg {
            let f = l.fuel_l.expect("fuel on every leg");
            assert!((f - 60.0 * l.dt_s / 3600.0).abs() < 1e-9);
            sum += f;
        }
    }
    assert!((sum - last.fuel_used_l.expect("fuel")).abs() < 1e-9);

    // 1.5 m head seas slow the boat to 0.80 of 20 kn: 60 nm takes 3.75 h
    // and burns 225 l: the burn per hour is fixed
    let w = sea(10, 0.0, |_, _| 1.5);
    let profile = PowerProfile {
        wave_table: Some(power_table_12m()),
        ..cruiser()
    };
    let out = run(start, end, profile, &w);
    let h = arrival_h(&out);
    assert!((h - 3.75).abs() < 0.03, "arrival {h} h");
    let used = out.route.last().and_then(|p| p.fuel_used_l).expect("fuel");
    assert!((used - 225.0).abs() < 2.0, "fuel {used} l");
    assert!((used - 60.0 * h).abs() < 0.2);
}

#[test]
fn reserve_warning_at_right_amount() {
    let start = ll(50.0, -5.0);
    let end = gc_destination(start, 0.0, 120.0);
    let w = no_waves(12);

    // 120 nm is 6 h and 360 l; the tank holds 300 and 60 are kept, so 240 l
    // can be used and the reserve is reached after 4 h, 80 nm out
    let out = run(start, end, cruiser(), &w);
    assert_eq!(out.finish, Finish::Reached);
    let found: Vec<_> = out
        .warnings
        .iter()
        .filter(|x| matches!(x, Warning::FuelBelowReserve { .. }))
        .collect();
    assert_eq!(found.len(), 1, "{:?}", out.warnings);
    let Warning::FuelBelowReserve {
        needed_l,
        usable_l,
        leg,
        at,
        time_ms,
    } = found[0]
    else {
        unreachable!()
    };
    assert!((needed_l - 360.0).abs() < 3.0, "needed {needed_l}");
    assert_eq!(*usable_l, 240.0);
    assert!(
        (hours(time_ms - T0) - 4.0).abs() < 0.01,
        "at {} h",
        hours(time_ms - T0)
    );
    let d = gc_distance_nm(start, *at);
    assert!((d - 80.0).abs() < 0.3, "{d} nm out");
    // the leg named is the one that holds the crossing
    let p = &out.route[*leg as usize];
    let q = &out.route[*leg as usize + 1];
    assert!(p.fuel_used_l.expect("fuel") <= 240.0 + 1e-6);
    assert!(q.fuel_used_l.expect("fuel") >= 240.0 - 1e-6);
    assert_eq!(
        out.warnings
            .iter()
            .find_map(Warning::text)
            .expect("the text"),
        "This route needs 360 L; you have 240 L above your reserve."
    );

    // a bigger tank: 360 l needs a tank of 420 l with the reserve; none at
    // 430, a warning at 410
    let mut profile = cruiser();
    profile.tank_l = 430.0;
    let out = run(start, end, profile.clone(), &w);
    assert!(
        !out.warnings
            .iter()
            .any(|x| matches!(x, Warning::FuelBelowReserve { .. }))
    );
    profile.tank_l = 410.0;
    let out = run(start, end, profile.clone(), &w);
    let n = out
        .warnings
        .iter()
        .filter(|x| matches!(x, Warning::FuelBelowReserve { .. }))
        .count();
    assert_eq!(n, 1);
    // no tank given: nothing to warn about
    profile.tank_l = 0.0;
    profile.reserve_l = 0.0;
    let out = run(start, end, profile, &w);
    assert!(
        !out.warnings
            .iter()
            .any(|x| matches!(x, Warning::FuelBelowReserve { .. }))
    );
}

// ------------------------------------------------------------ no waves ---

#[test]
fn no_wave_field_runs_and_notes_no_wave_loss() {
    let start = ll(50.0, -5.0);
    let end = gc_destination(start, 0.0, 60.0);
    // a wind-only forecast, a profile with a wave table and a limit
    let profile = PowerProfile {
        wave_table: Some(power_table_12m()),
        max_hs_head_m: Some(1.5),
        ..cruiser()
    };
    let out = run(start, end, profile, &no_waves(10));
    assert_eq!(out.finish, Finish::Reached);
    assert!((arrival_h(&out) - 3.0).abs() < 0.02, "full speed");
    assert!(out.warnings.contains(&Warning::WavesMissing));
    assert_eq!(
        Warning::WavesMissing.text().as_deref(),
        Some("No wave forecast: speed not reduced for waves, wave limits not checked")
    );
    for p in &out.route {
        if let Some(l) = &p.leg {
            assert_eq!(l.hs_m, None);
            assert_eq!(l.wave_class, None);
            // the start was not stepped to; every other point was
            if p.depth > 0 {
                assert_ne!(p.data_mask & DataMask::WAVES_MISSING.0, 0);
            }
        }
    }
    // a profile that uses no waves is not told it has none
    let out = run(start, end, cruiser(), &no_waves(10));
    assert!(!out.warnings.contains(&Warning::WavesMissing));
}
