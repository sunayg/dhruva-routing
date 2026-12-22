// SPDX-License-Identifier: GPL-3.0-or-later
//
// Cases ported from weather_routing_pi test/Polar_tests.cpp (tag v1.15.45.7):
// Copyright (C) 2024 by OpenCPN development team (GPL-2.0-or-later).
// The expected numbers for the pure wind functions are theirs. The upstream
// polar file is not used (it has no licence note); the polar-dependent
// numbers were worked out for our own polars with an independent script
// that follows the C++ line by line.

mod common;
use common::*;
use polar::{Polar, SpeedStatus, Table, TableKind};

fn cruiser() -> Polar {
    Polar::parse("cruiser-35ft.pol", &read_text("cruiser-35ft.pol")).unwrap()
}
fn racer() -> Polar {
    Polar::parse("racer-light.pol", &read_text("racer-light.pol")).unwrap()
}
fn flat() -> Polar {
    Polar::parse("flat-6kn.pol", &read_text("flat-6kn.pol")).unwrap()
}

#[test]
fn open_failed() {
    assert!(Polar::parse("invalid.xml", "<?xml version=\"1.0\"?><x/>").is_err());
    assert!(Polar::parse("empty.pol", "").is_err());
}

#[test]
fn closest_vwi_basic() {
    // cruiser wind speeds: 4 6 8 10 12 14 16 20 25
    assert_eq!(cruiser().closest_tws_index(10.0), (3, 4));
    assert_eq!(cruiser().closest_tws_index(12.0), (4, 5));
    assert_eq!(cruiser().closest_tws_index(2.0), (0, 1));
    assert_eq!(cruiser().closest_tws_index(99.0), (7, 8));
}

#[test]
fn speed_basic_flat() {
    // upstream: Speed(10, 10, &status, false) on a polar with a 0 row
    let p = flat();
    assert_eq!(p.speed(10.0, 10.0, false, false), Ok(6.0));
    assert_eq!(p.speed_kn(170.0, 3.0), Some(6.0));
    // symmetric: starboard and port give the same speed
    assert_eq!(p.speed_kn(350.0, 10.0), Some(6.0));
}

#[test]
fn speed_interpolates_like_classic() {
    let p = cruiser();
    // Expected numbers are what the classic `Polar::Speed` gives (run on
    // this polar, g++ -O2 -ffp-contract=off): cells are `float`, so they
    // are not the round decimals of the file.
    let near = |a: Option<f64>, b: f64| assert!((a.unwrap() - b).abs() < 1e-12, "{a:?} vs {b}");
    near(p.speed_kn(50.0, 11.0), 6.4642856802259177);
    near(p.speed_kn(90.0, 10.0), 6.5);
    near(p.speed_kn(100.0, 9.0), 6.2749999761581421);
    near(p.speed_kn(170.0, 22.0), 7.5933333714803064);
    near(p.speed_kn(33.0, 5.0), 2.9625000357627869);
    near(p.speed_kn(45.0, 12.0), 6.4000000953674316);
    // port side mirrors starboard
    near(p.speed_kn(310.0, 11.0), 6.4642856802259177);
}

#[test]
fn speed_status_codes() {
    let p = cruiser();
    assert_eq!(
        p.speed(10.0, 10.0, true, false),
        Err(SpeedStatus::AngleTooLow)
    );
    assert_eq!(
        p.speed(10.0, 10.0, false, false),
        Err(SpeedStatus::AngleTooLow)
    );
    assert_eq!(
        p.speed(90.0, 2.0, true, false),
        Err(SpeedStatus::WindTooLight)
    );
    assert_eq!(
        p.speed(90.0, 30.0, true, false),
        Err(SpeedStatus::WindTooStrong)
    );
    assert_eq!(
        p.speed(90.0, -1.0, true, false),
        Err(SpeedStatus::NegativeWindSpeed)
    );
    // unbound: extrapolates past the table edge like classic
    // from the 20 and 25 kn columns: 7.2 falling 0.04 a knot
    let v = p.speed(90.0, 30.0, false, false).unwrap();
    assert!((v - 6.8000001907348633).abs() < 1e-12, "{v}");
    assert_eq!(p.speed_kn(90.0, 30.0), None);
}

#[test]
fn vmg_true_wind_basic() {
    let c = cruiser();
    let v = c.vmg_true_wind(10.0);
    let want = [
        36.748046875,
        323.251953125,
        153.7481689453125,
        206.2518310546875,
    ];
    for i in 0..4 {
        assert!(
            (v[i] as f64 - want[i]).abs() < 1e-3,
            "{i}: {} vs {}",
            v[i],
            want[i]
        );
    }
    let v = c.vmg_true_wind(11.0);
    assert!((v[0] as f64 - 36.623046875).abs() < 1e-3);
    assert!((v[2] as f64 - 157.5).abs() < 1e-3);
    assert!(c.vmg_true_wind(30.0)[0].is_nan());
    let r = racer();
    let (up, down) = r.best_vmg_angles(10.0);
    assert!((up - 38.751220703125).abs() < 1e-3, "{up}");
    assert!((down - 153.7481689453125).abs() < 1e-3, "{down}");
    let (up, down) = r.best_vmg_angles(100.0);
    assert!(up.is_nan() && down.is_nan());
}

#[test]
fn velocity_apparent_wind_basic() {
    assert!((Polar::velocity_apparent_wind(10.0, 10.0, 10.0) - 19.923).abs() < 1e-3);
}

#[test]
fn velocity_true_wind_basic() {
    let f = Polar::velocity_true_wind;
    assert!((f(5.0, 10.0, 0.0) - -5.0).abs() < 1e-3);
    assert!((f(8.0, 5.0, 45.0) - 3.640).abs() < 1e-3);
    assert!((f(6.0, 5.0, 90.0) - 3.316).abs() < 1e-3);
    assert!((f(5.0, 5.0, 120.0) - 5.0).abs() < 1e-3);
    assert!((f(-5.0, 10.0, 180.0) - 15.0).abs() < 1e-3);
}

#[test]
fn direction_apparent_wind_basic() {
    let f = Polar::direction_apparent_wind;
    assert!((f(0.0, 10.0, 10.0, 10.0) - 0.0).abs() < 1e-3);
    assert!((f(10.0, 0.0, 10.0, 10.0) - 10.0).abs() < 1e-3);
    assert!((f(10.0, 5.0, 90.0, 10.0) - 75.522).abs() < 1e-3);
}

#[test]
fn direction_apparent_wind_from_stw_basic() {
    assert!((Polar::direction_apparent_wind_from_stw(5.0, 90.0, 10.0) - 63.434).abs() < 1e-3);
}

#[test]
fn blank_cells_are_estimated_and_marked() {
    let t = "TWA/TWS;5;10;15\n40;3;5;\n90;4;;8\n150;;4;6\n";
    let p = Polar::parse("est.pol", t).unwrap();
    // wind-speed neighbours on the same row: 4 at 5 kn and 8 at 15 kn
    assert!((p.speed_kn(90.0, 10.0).unwrap() - 6.0).abs() < 1e-9);
    assert!(p.is_estimated(1, 1));
    assert!(!p.is_estimated(1, 0));
    // edge cells have no neighbours on both sides: they stay empty
    assert!(p.is_estimated(0, 2));
    assert_eq!(p.speed_kn(40.0, 15.0), None);
    assert!(p.is_estimated(2, 0));
    assert_eq!(p.speed_kn(150.0, 5.0), None);
    assert_eq!(p.estimated_cells(), vec![(0, 2), (1, 1), (2, 0)]);
}

#[test]
fn blank_cell_between_angles_uses_the_sailboat_transform() {
    let t = "TWA/TWS;6;10\n40;4;6\n90;;7\n150;5;8\n";
    let p = Polar::parse("est.pol", t).unwrap();
    // 5.8961248397827148 is what the classic gives (the estimate is stored
    // as a `float`; in f64 it would be 5.896124752742352, from a separate
    // script that follows InterpolateSpeeds line by line). The transform
    // can leave the two neighbours' range, as classic does.
    let v = p.speed_kn(90.0, 6.0).unwrap();
    assert!((v - 5.8961248397827148).abs() < 1e-12, "{v}");
    assert!(p.is_estimated(1, 0));

    // the cruiser with its 90 deg / 4 kn cell (3.9) left out
    let t = read_text("cruiser-35ft.pol").replace("90;3.9;5.1", "90;;5.1");
    let p = Polar::parse("c.pol", &t).unwrap();
    let v = p.speed_kn(90.0, 4.0).unwrap();
    assert!((v - 4.0113835334777832).abs() < 1e-12, "{v}");
    assert_eq!(p.estimated_cells(), vec![(7, 0)]);
}

#[test]
fn first_zero_cell_is_a_blank_like_classic() {
    // Polar.cpp quirk: the first "0" cell is read as blank (estimated) and
    // warns; later "0" cells are real zeros.
    let t = "TWA/TWS;5;10\n40;0;5\n90;0;6\n150;3;7\n";
    let tab = Table::parse("z.pol", t).unwrap();
    assert!(tab.cell(0, 0).is_nan());
    assert_eq!(tab.cell(1, 0), 0.0);
    assert!(
        tab.warnings.iter().any(|w| w.contains("0 values")),
        "{:?}",
        tab.warnings
    );
}

#[test]
fn small_speeds_become_zero() {
    let tab = Table::parse("z.pol", "TWA/TWS;5\n40;0.04\n90;3\n").unwrap();
    assert_eq!(tab.cell(0, 0), 0.0);
    assert_eq!(tab.kind, TableKind::Sail);
}

#[test]
fn rows_out_of_range_or_order_are_skipped_with_a_warning() {
    let t = "TWA/TWS;5\n40;3\n30;9\n200;9\n90;4\n";
    let tab = Table::parse("w.pol", t).unwrap();
    assert_eq!(tab.rows, vec![40.0, 90.0]);
    assert_eq!(tab.warnings.len(), 2);
    assert!(
        tab.warnings[0].starts_with("w.pol line 3"),
        "{:?}",
        tab.warnings
    );
}

#[test]
fn inside_cross_over_prechecks() {
    let p = cruiser();
    assert_eq!(
        p.inside_cross_over(10.0, 10.0, false),
        Err(SpeedStatus::AngleTooLow)
    );
    assert_eq!(
        p.inside_cross_over(90.0, 2.0, false),
        Err(SpeedStatus::WindTooLight)
    );
    assert_eq!(
        p.inside_cross_over(90.0, 99.0, false),
        Err(SpeedStatus::WindTooStrong)
    );
    // no contour known: the polar alone cannot say
    assert_eq!(
        p.inside_cross_over(90.0, 10.0, false),
        Err(SpeedStatus::InvalidSailConfiguration)
    );
}

#[test]
fn speeds_are_kept_as_f32_like_the_classic_float() {
    // The classic keeps cell speeds and wind speeds as `float`: 6.1 and 4.7
    // are stored as the nearest f32, so the speed at a table node is that
    // f32 widened to f64, not the f64 6.1.
    let p = Polar::parse(
        "f32.pol",
        "TWA/TWS\t4.7\t10\n0\t0.3\t0.6\n90\t6.1\t7.3\n180\t5.9\t6.7\n",
    )
    .unwrap();
    assert_eq!(p.table_speed_kn(1, 0), f64::from(6.1f32));
    assert_ne!(p.table_speed_kn(1, 0), 6.1f64);
    assert_eq!(p.tws_steps()[0], f64::from(4.7f32));
    // an estimated cell is stored as f32 as well
    let q = Polar::parse(
        "f32b.pol",
        "TWA/TWS\t4\t8\t12\n90\t3.3\t\t6.9\n180\t2.1\t2.9\t3.7\n",
    )
    .unwrap();
    let est = q.table_speed_kn(0, 1);
    assert_eq!(est, f64::from(est as f32), "estimate not stored as f32");
}
