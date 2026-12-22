// SPDX-License-Identifier: GPL-3.0-or-later
mod common;
use common::*;
use polar::{PowerProfile, Table};

fn profile() -> PowerProfile {
    PowerProfile {
        cruise_kn: 10.0,
        burn_l_h: 30.0,
        wave_table: Some(Table::parse("power-12m.txt", &read_text("power-12m.txt")).unwrap()),
        wind_table: None,
        max_hs_m: None,
        max_hs_head_m: None,
        max_hs_beam_m: None,
        max_tws_kn: None,
        tank_l: 400.0,
        reserve_l: 80.0,
    }
}

fn near(a: Option<f64>, b: f64) {
    assert!((a.unwrap() - b).abs() < 1e-9, "{a:?} vs {b}");
}

#[test]
fn power_no_table_no_loss() {
    let mut p = profile();
    p.wave_table = None;
    assert!(!p.wave_loss_modelled());
    near(p.speed_kn(0.0, None, None), 10.0);
    // big seas on the bow, but there is no model: no loss
    near(p.speed_kn(0.0, None, Some((3.0, 0.0))), 10.0);
    assert!(profile().wave_loss_modelled());
}

#[test]
fn power_wave_table_interpolates() {
    let p = profile();
    // no waves given: no loss
    near(p.speed_kn(90.0, None, None), 10.0);
    // on a table point: head seas Hs 1.0 -> 0.90
    near(p.speed_kn(0.0, None, Some((1.0, 0.0))), 9.0);
    // waves from dead astern (heading north, waves from south): 180 deg
    near(p.speed_kn(0.0, None, Some((3.0, 180.0))), 9.0);
    // halfway in Hs (1.0..1.5) at 0 deg: (0.90+0.80)/2
    near(p.speed_kn(0.0, None, Some((1.25, 0.0))), 8.5);
    // halfway in angle (0..45) at Hs 1.0: (0.90+0.94)/2
    near(p.speed_kn(0.0, None, Some((1.0, 22.5))), 9.2);
    // both: Hs 1.25, angle 22.5: mean of 0.90,0.94,0.80,0.87
    near(
        p.speed_kn(0.0, None, Some((1.25, 22.5))),
        10.0 * (0.90 + 0.94 + 0.80 + 0.87) / 4.0,
    );
    // the angle is to the bow, folded: waves from 45 to port or starboard match
    near(p.speed_kn(0.0, None, Some((2.0, 45.0))), 7.8);
    near(p.speed_kn(0.0, None, Some((2.0, 315.0))), 7.8);
    // heading and from-direction both turn: same relative angle
    near(p.speed_kn(100.0, None, Some((2.0, 145.0))), 7.8);
    near(p.speed_kn(350.0, None, Some((2.0, 35.0))), 7.8);
    // below the first row: the first row
    near(p.speed_kn(0.0, None, Some((0.0, 0.0))), 10.0);
}

#[test]
fn power_head_sea_limit() {
    let mut p = profile();
    p.max_hs_head_m = Some(1.5);
    p.max_hs_beam_m = Some(2.5);
    p.max_hs_m = Some(2.8);
    // head seas (within 45 deg of the bow), at the limit: ok; above: none
    assert!(p.speed_kn(0.0, None, Some((1.5, 0.0))).is_some());
    assert!(p.speed_kn(0.0, None, Some((1.6, 0.0))).is_none());
    assert!(p.speed_kn(0.0, None, Some((1.6, 45.0))).is_none());
    assert!(p.speed_kn(0.0, None, Some((1.6, 315.0))).is_none());
    // beam seas (45..135): the beam limit
    assert!(p.speed_kn(0.0, None, Some((2.5, 90.0))).is_some());
    assert!(p.speed_kn(0.0, None, Some((2.6, 90.0))).is_none());
    assert!(p.speed_kn(0.0, None, Some((2.6, 270.0))).is_none());
    assert!(p.speed_kn(0.0, None, Some((2.0, 46.0))).is_some());
    // following seas: only the overall limit
    assert!(p.speed_kn(0.0, None, Some((2.7, 180.0))).is_some());
    assert!(p.speed_kn(0.0, None, Some((2.9, 180.0))).is_none());
    // wind limit
    p.max_tws_kn = Some(30.0);
    assert!(p.speed_kn(0.0, Some((30.0, 90.0)), None).is_some());
    assert!(p.speed_kn(0.0, Some((30.5, 90.0)), None).is_none());
}

#[test]
fn power_beyond_last_row_is_none() {
    let p = profile();
    assert!(p.speed_kn(0.0, None, Some((3.0, 0.0))).is_some());
    assert!(p.speed_kn(0.0, None, Some((3.01, 0.0))).is_none());
    assert!(p.speed_kn(0.0, None, Some((3.01, 180.0))).is_none());
}

#[test]
fn power_wind_table() {
    let mut p = profile();
    p.wind_table = Some(Table::parse("w.txt", "Tws\\ANGLE;0;180\n0;1;1\n30;0.8;1.0\n").unwrap());
    near(p.speed_kn(0.0, Some((15.0, 0.0)), None), 9.0);
    near(p.speed_kn(0.0, Some((15.0, 180.0)), None), 10.0);
    near(p.speed_kn(0.0, Some((15.0, 90.0)), None), 9.5);
    assert!(p.speed_kn(0.0, Some((31.0, 0.0)), None).is_none());
    // wind table and wave table multiply
    near(
        p.speed_kn(0.0, Some((30.0, 0.0)), Some((1.0, 0.0))),
        10.0 * 0.8 * 0.9,
    );
}

#[test]
fn power_bad_input_is_none_not_a_panic() {
    let p = profile();
    for v in [f64::NAN, f64::INFINITY, -1.0] {
        assert!(p.speed_kn(0.0, None, Some((v, 0.0))).is_none(), "{v}");
        assert!(p.speed_kn(0.0, Some((v, 0.0)), None).is_none(), "{v}");
    }
    assert!(p.speed_kn(f64::NAN, None, Some((1.0, 0.0))).is_none());
    assert!(p.speed_kn(0.0, None, Some((1.0, f64::INFINITY))).is_none());
    // headings and directions beyond 0..360 are folded
    near(p.speed_kn(720.0, None, Some((1.0, -360.0))), 9.0);
}

#[test]
fn power_wave_height_without_direction_applies_the_worst_case() {
    // height known, direction missing (NaN): the limits are never dropped,
    // and the waves count as head seas for the head limit and the table
    let mut p = profile();
    p.max_hs_m = Some(2.0);
    assert!(p.speed_kn(0.0, None, Some((3.0, f64::NAN))).is_none());
    assert!(p.speed_kn(90.0, None, Some((3.0, f64::NAN))).is_none());
    assert!(p.speed_kn(180.0, None, Some((3.0, f64::NAN))).is_none());
    // under the limit, and the table at head seas (Hs 1.0, 0 deg: 0.90)
    near(p.speed_kn(90.0, None, Some((1.0, f64::NAN))), 9.0);
    near(p.speed_kn(180.0, None, Some((1.0, f64::NAN))), 9.0);
    // the head limit applies on every heading
    let mut p = profile();
    p.max_hs_head_m = Some(1.0);
    for heading in [0.0, 90.0, 180.0, 270.0] {
        assert!(p.speed_kn(heading, None, Some((1.5, f64::NAN))).is_none());
        assert!(p.speed_kn(heading, None, Some((1.0, f64::NAN))).is_some());
    }
    // only the beam limit is set: head seas are not beam seas
    let mut p = profile();
    p.max_hs_beam_m = Some(1.0);
    assert!(p.speed_kn(0.0, None, Some((1.5, f64::NAN))).is_some());
    // a height that is not a number is bad input, not "missing"
    assert!(p.speed_kn(0.0, None, Some((f64::NAN, f64::NAN))).is_none());
}

#[test]
fn power_profile_says_whether_it_uses_waves_and_wind() {
    let mut p = profile();
    p.wave_table = None;
    assert!(!p.uses_waves() && !p.uses_wind());
    p.max_hs_m = Some(2.0);
    assert!(p.uses_waves());
    p.max_hs_m = None;
    p.max_hs_head_m = Some(2.0);
    assert!(p.uses_waves());
    p.max_hs_head_m = None;
    p.max_hs_beam_m = Some(2.0);
    assert!(p.uses_waves());
    assert!(profile().uses_waves());
    let mut p = profile();
    p.max_tws_kn = Some(30.0);
    assert!(p.uses_wind());
    let mut p = profile();
    p.wind_table = Some(Table::parse("w.txt", "Tws\\ANGLE;0;180\n0;1;1\n30;0.8;1.0\n").unwrap());
    assert!(p.uses_wind());
}

#[test]
fn wave_class_follows_the_limit_bands() {
    use polar::{WaveClass, wave_class};
    assert_eq!(wave_class(0.0, 0.0), Some(WaveClass::Head));
    assert_eq!(wave_class(0.0, 45.0), Some(WaveClass::Head));
    assert_eq!(wave_class(0.0, 315.0), Some(WaveClass::Head));
    assert_eq!(wave_class(0.0, 45.5), Some(WaveClass::Beam));
    assert_eq!(wave_class(0.0, 135.0), Some(WaveClass::Beam));
    assert_eq!(wave_class(0.0, 135.5), Some(WaveClass::Following));
    assert_eq!(wave_class(0.0, 180.0), Some(WaveClass::Following));
    // heading and direction turn together
    assert_eq!(wave_class(350.0, 20.0), Some(WaveClass::Head));
    // a height with no direction counts as head seas, as the limits do
    assert_eq!(wave_class(90.0, f64::NAN), Some(WaveClass::Head));
    assert_eq!(wave_class(90.0, f64::INFINITY), None);
    assert_eq!(wave_class(f64::NAN, 10.0), None);
}
