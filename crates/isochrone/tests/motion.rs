// SPDX-License-Identifier: GPL-3.0-or-later
//! One leg at a time: `motion` asks the same boat model `propagate` uses.

use isochrone::config::{BoatModel, Config};
use isochrone::geo::{LatLon, gc_destination, gc_inverse};
use isochrone::motion::{Helm, LegEnd, Limits, Motion, Refusal, Sailed};
use isochrone::position::Position;
use isochrone::propagate::propagate;
use isochrone::weather::GridWeather;
use isochrone::wgrid::{Grid, Quantity};
use polar::{Boat, Polar, PowerProfile};
use std::path::PathBuf;

const T0: i64 = 1_798_761_600_000;
const HOUR_MS: i64 = 3_600_000;
const NO_HELM: Helm = Helm {
    twa_deg: None,
    polar: None,
};
const MIDDLE: LatLon = LatLon {
    lat_deg: 50.0,
    lon_deg: -5.0,
};

fn uniform(quantity: Quantity, steps: &[(i64, f64, f64)]) -> Grid {
    // (time, direction *to* which the vector points, knots)
    let mut values = Vec::new();
    for &(_, to_deg, kn) in steps {
        let ms = kn * 1.852 / 3.6;
        let (s, c) = to_deg.to_radians().sin_cos();
        values.extend(std::iter::repeat_n((ms * s) as f32, 4));
        values.extend(std::iter::repeat_n((ms * c) as f32, 4));
    }
    let times = steps.iter().map(|s| s.0).collect();
    Grid::new(quantity, [45.0, -10.0, 55.0, 0.0], 2, 2, times, values).expect("grid")
}

/// Wind from `from_deg` over the ground, the same everywhere, for each time.
fn wind_steps(steps: &[(i64, f64, f64)]) -> GridWeather {
    let to: Vec<_> = steps
        .iter()
        .map(|&(t, from, kn)| (t, from + 180.0, kn))
        .collect();
    GridWeather::new(uniform(Quantity::Wind, &to)).expect("weather")
}

fn wind(from_deg: f64, kn: f64) -> GridWeather {
    wind_steps(&[(T0, from_deg, kn), (T0 + 100 * HOUR_MS, from_deg, kn)])
}

fn with_current(w: GridWeather, to_deg: f64, kn: f64) -> GridWeather {
    let grid = uniform(
        Quantity::Current,
        &[(T0, to_deg, kn), (T0 + 100 * HOUR_MS, to_deg, kn)],
    );
    w.with_current(grid).expect("current")
}

fn polar_file(name: &str) -> Polar {
    let path = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../testdata/polars")
        .join(name);
    Polar::open_bytes(name, &std::fs::read(path).expect("polar file")).expect("polar")
}

fn sail(name: &str) -> Config {
    Config::new_route_defaults(BoatModel::Sail(Boat {
        polars: vec![polar_file(name)],
    }))
}

fn flat() -> Config {
    sail("flat-6kn.pol")
}

fn done(end: LegEnd) -> Sailed {
    match end {
        LegEnd::Done(s) => s,
        other => panic!("not done: {other:?}"),
    }
}

fn apart_deg(a: f64, b: f64) -> f64 {
    let d = (a - b).rem_euclid(360.0);
    d.min(360.0 - d)
}

#[test]
fn same_speed_as_propagate() {
    for current in [false, true] {
        let mut cfg = sail("cruiser-35ft.pol");
        cfg.set_route(MIDDLE, gc_destination(MIDDLE, 90.0, 200.0));
        cfg.max_diverted_course_deg = 180.0;
        cfg.currents = current;
        cfg.upwind_efficiency = 0.9;
        cfg.night_efficiency = 0.8;
        let mut w = wind(250.0, 14.0);
        if current {
            w = with_current(w, 30.0, 2.0);
        }
        let out = propagate(&Position::start(MIDDLE), 0, 3600.0, T0, &cfg, &w);
        assert_eq!(out.candidates.len(), 26);
        let motion = Motion::new(&cfg, &w, Limits::Walls);
        let sea = motion.look(MIDDLE, T0).expect("sea");
        assert_eq!(sea.current_kn > 1.9, current);
        for child in &out.candidates {
            let heading = child.parent_bearing_deg;
            let made = motion.head(&sea, heading, NO_HELM).expect("made");
            let there = gc_destination(MIDDLE, made.cog_deg, made.sog_kn);
            let off_nm = gc_inverse(there, child.at).1;
            assert!(off_nm < 1e-6, "heading {heading}: {off_nm} nm");
            // + is wind on starboard: the other sign to the classic's
            assert!((made.twa_deg + child.parent_heading_deg).abs() < 1e-6);
        }
    }
}

#[test]
fn dead_upwind_is_outside_range() {
    let cfg = flat();
    let w = wind(270.0, 12.0);
    let motion = Motion::new(&cfg, &w, Limits::Walls);
    let sea = motion.look(MIDDLE, T0).expect("sea");
    assert_eq!(
        motion.head(&sea, sea.twd_deg, NO_HELM).unwrap_err(),
        Refusal::OutsideRange
    );
    assert_eq!(
        motion.hold(&sea, sea.twd_deg, NO_HELM).unwrap_err(),
        Refusal::OutsideRange
    );
}

#[test]
fn forty_degrees_is_inside() {
    let cfg = flat();
    let w = wind(270.0, 12.0);
    let motion = Motion::new(&cfg, &w, Limits::Walls);
    let sea = motion.look(MIDDLE, T0).expect("sea");
    let starboard = motion
        .head(&sea, sea.twd_deg - 40.0, NO_HELM)
        .expect("stbd");
    let port = motion
        .head(&sea, sea.twd_deg + 40.0, NO_HELM)
        .expect("port");
    assert!((starboard.twa_deg - 40.0).abs() < 1e-6);
    assert!((port.twa_deg + 40.0).abs() < 1e-6);
    assert!(!port.motor);
    assert!((port.sog_kn - 6.0).abs() < 1e-9);
}

#[test]
fn a_motor_goes_straight_upwind_in_light_wind() {
    let mut cfg = flat();
    cfg.use_motor = true;
    cfg.motor_speed_kn = 5.0;
    // a good wind: it sails, and has to tack
    let w = wind(270.0, 12.0);
    let motion = Motion::new(&cfg, &w, Limits::Walls);
    let sea = motion.look(MIDDLE, T0).expect("sea");
    assert_eq!(
        motion.head(&sea, 270.0, NO_HELM).unwrap_err(),
        Refusal::OutsideRange
    );
    assert!(!motion.head(&sea, 180.0, NO_HELM).unwrap().motor);
    assert!(!motion.best_vmg(&sea, 270.0, true).unwrap().motor);
    // it never makes the 7 kn asked for: that is light to this boat
    cfg.motor_speed_threshold_kn = 7.0;
    let w = wind(270.0, 12.0);
    let motion = Motion::new(&cfg, &w, Limits::Walls);
    let sea = motion.look(MIDDLE, T0).expect("sea");
    let made = motion.head(&sea, 270.0, NO_HELM).expect("motor");
    assert!(made.motor);
    assert!((made.sog_kn - 5.0).abs() < 1e-9);
    let to = gc_destination(MIDDLE, 270.0, 5.0);
    let port = Helm {
        twa_deg: Some(-90.0),
        polar: Some(0),
    };
    let s = done(motion.leg(MIDDLE, to, T0, 300.0, port));
    assert_eq!(s.turns, 0);
    assert!((s.motor_s - 3600.0).abs() < 5.0, "{}", s.motor_s);
    assert_eq!(s.end.twa_deg, Some(-90.0));
}

#[test]
fn hold_keeps_the_course_in_a_cross_current() {
    let mut cfg = sail("cruiser-35ft.pol");
    cfg.currents = true;
    let w = with_current(wind(200.0, 14.0), 0.0, 2.0);
    let motion = Motion::new(&cfg, &w, Limits::Walls);
    let sea = motion.look(MIDDLE, T0).expect("sea");
    for course in [80.0, 100.0, 270.0, 330.0, 45.0] {
        let made = motion.hold(&sea, course, NO_HELM).expect("made");
        assert!(
            apart_deg(made.cog_deg, course) < 0.1,
            "course {course}: {}",
            made.cog_deg
        );
        assert!(apart_deg(made.heading_deg, course) > 1.0);
    }
}

#[test]
fn a_current_too_strong_to_cross_is_no_speed() {
    let mut cfg = flat();
    cfg.currents = true;
    let w = with_current(wind(200.0, 14.0), 0.0, 8.0);
    let motion = Motion::new(&cfg, &w, Limits::Walls);
    let sea = motion.look(MIDDLE, T0).expect("sea");
    assert_eq!(
        motion.hold(&sea, 90.0, NO_HELM).unwrap_err(),
        Refusal::NoSpeed
    );
}

#[test]
fn a_leg_takes_distance_over_speed() {
    let cfg = flat();
    let w = wind(0.0, 12.0);
    let motion = Motion::new(&cfg, &w, Limits::Walls);
    let to = gc_destination(MIDDLE, 90.0, 13.0);
    let s = done(motion.leg(MIDDLE, to, T0, 300.0, NO_HELM));
    let s_taken = (s.arrival_ms - T0) as f64 / 1000.0;
    assert!((s_taken - 13.0 / 6.0 * 3600.0).abs() < 5.0, "{s_taken}");
    assert_eq!(s.turns, 0);
    assert!((s.max_tws_kn - 12.0).abs() < 1e-3);
    assert_eq!(s.max_hs_m, None);
    assert_eq!(s.over_s, 0.0);
    assert!(s.end.twa_deg.expect("side") < 0.0);
    assert_eq!(s.end.polar, Some(0));
}

#[test]
fn a_leg_ends_where_the_wind_turns() {
    let cfg = flat();
    let w = wind_steps(&[
        (T0, 270.0, 12.0),
        (T0 + HOUR_MS - 1, 270.0, 12.0),
        (T0 + HOUR_MS, 330.0, 12.0),
        (T0 + 100 * HOUR_MS, 330.0, 12.0),
    ]);
    let motion = Motion::new(&cfg, &w, Limits::Walls);
    let to = gc_destination(MIDDLE, 320.0, 20.0);
    match motion.leg(MIDDLE, to, T0, 300.0, NO_HELM) {
        LegEnd::Turned {
            at,
            time_ms,
            so_far,
        } => {
            assert!((time_ms - T0 - HOUR_MS).abs() <= 300_000, "{time_ms}");
            assert_eq!(so_far.arrival_ms, time_ms);
            assert!((gc_inverse(MIDDLE, at).1 - 6.0).abs() < 0.6);
        }
        other => panic!("not turned: {other:?}"),
    }
}

#[test]
fn a_leg_has_two_degrees_of_grace() {
    let cfg = flat();
    let w = wind(0.0, 12.0);
    let motion = Motion::new(&cfg, &w, Limits::Walls);
    let near = gc_destination(MIDDLE, 38.5, 3.0);
    done(motion.leg(MIDDLE, near, T0, 300.0, NO_HELM));
    let too_near = gc_destination(MIDDLE, 37.0, 3.0);
    assert_eq!(
        motion.leg(MIDDLE, too_near, T0, 300.0, NO_HELM),
        LegEnd::Refused(Refusal::OutsideRange)
    );
}

#[test]
fn a_tack_costs_a_minute() {
    let cfg = flat();
    let w = wind(0.0, 12.0);
    let motion = Motion::new(&cfg, &w, Limits::Walls);
    assert_eq!(motion.turn_s(40.0), 60.0);
    let to = gc_destination(MIDDLE, 270.0, 3.0);
    let helm = |twa| Helm {
        twa_deg: Some(twa),
        polar: Some(0),
    };
    let port = done(motion.leg(MIDDLE, to, T0, 300.0, helm(-90.0)));
    let starboard = done(motion.leg(MIDDLE, to, T0, 300.0, helm(90.0)));
    assert_eq!(port.arrival_ms - starboard.arrival_ms, 60_000);
    assert_eq!((port.turns, starboard.turns), (1, 0));
}

#[test]
fn over_the_limit_is_refused_or_counted() {
    let mut cfg = flat();
    cfg.max_true_wind_kn = 30.0;
    let w = wind(0.0, 35.0);
    let to = gc_destination(MIDDLE, 90.0, 6.0);

    let walls = Motion::new(&cfg, &w, Limits::Walls);
    assert_eq!(walls.look(MIDDLE, T0).unwrap_err(), Refusal::OverLimit);
    assert_eq!(
        walls.leg(MIDDLE, to, T0, 300.0, NO_HELM),
        LegEnd::Refused(Refusal::OverLimit)
    );

    let counted = Motion::new(&cfg, &w, Limits::Counted);
    assert!(counted.look(MIDDLE, T0).expect("sea").over);
    let s = done(counted.leg(MIDDLE, to, T0, 300.0, NO_HELM));
    let leg_s = (s.arrival_ms - T0) as f64 / 1000.0;
    assert!((s.over_s - leg_s).abs() < 0.01, "{} {leg_s}", s.over_s);
    assert_eq!(s.over_at, Some((MIDDLE, T0)));
    assert!((s.max_tws_kn - 35.0).abs() < 1e-3);
}

#[test]
fn waves_over_the_limit_are_counted_too() {
    let mut cfg = flat();
    cfg.max_swell_m = 2.0;
    let scalar = |q, v: f32| {
        let times = vec![T0, T0 + 100 * HOUR_MS];
        Grid::new(q, [45.0, -10.0, 55.0, 0.0], 2, 2, times, vec![v; 8]).expect("grid")
    };
    let w = wind(0.0, 12.0)
        .with_waves(
            scalar(Quantity::WaveHeight, 3.0),
            scalar(Quantity::WaveDirection, 0.0),
        )
        .expect("waves");
    let walls = Motion::new(&cfg, &w, Limits::Walls);
    assert_eq!(walls.look(MIDDLE, T0).unwrap_err(), Refusal::OverLimit);
    let sea = Motion::new(&cfg, &w, Limits::Counted)
        .look(MIDDLE, T0)
        .expect("sea");
    assert!(sea.over);
    assert_eq!(sea.hs_m, Some(3.0));
}

#[test]
fn no_wind_and_nan_are_refused() {
    let cfg = flat();
    let w = wind(0.0, 12.0);
    for limits in [Limits::Walls, Limits::Counted] {
        let motion = Motion::new(&cfg, &w, limits);
        let outside = LatLon {
            lat_deg: 10.0,
            lon_deg: 50.0,
        };
        let nan = LatLon {
            lat_deg: f64::NAN,
            lon_deg: f64::NAN,
        };
        assert_eq!(motion.look(outside, T0).unwrap_err(), Refusal::NoWind);
        assert_eq!(motion.look(MIDDLE, T0 - 1).unwrap_err(), Refusal::NoWind);
        assert!(motion.look(nan, T0).is_err());
        let sea = motion.look(MIDDLE, T0).expect("sea");
        for h in [f64::NAN, f64::INFINITY] {
            assert_eq!(motion.head(&sea, h, NO_HELM).unwrap_err(), Refusal::NoSpeed);
            assert_eq!(motion.hold(&sea, h, NO_HELM).unwrap_err(), Refusal::NoSpeed);
            assert!(motion.best_vmg(&sea, h, true).is_none());
        }
        for (a, b) in [(nan, MIDDLE), (MIDDLE, nan)] {
            assert!(matches!(
                motion.leg(a, b, T0, 300.0, NO_HELM),
                LegEnd::Refused(_)
            ));
        }
        // a slice length that is not one still ends
        let to = gc_destination(MIDDLE, 90.0, 3.0);
        done(motion.leg(MIDDLE, to, T0, f64::NAN, NO_HELM));
        let s = done(motion.leg(MIDDLE, MIDDLE, T0, 300.0, NO_HELM));
        assert_eq!(s.arrival_ms, T0);
    }
}

#[test]
fn latitude_is_refused() {
    let mut cfg = flat();
    cfg.max_latitude_deg = 49.0;
    let w = wind(0.0, 12.0);
    let motion = Motion::new(&cfg, &w, Limits::Counted);
    assert_eq!(motion.look(MIDDLE, T0).unwrap_err(), Refusal::Latitude);
}

#[test]
fn best_vmg_beats_to_windward() {
    let cfg = flat();
    let w = wind(0.0, 12.0);
    let motion = Motion::new(&cfg, &w, Limits::Walls);
    let sea = motion.look(MIDDLE, T0).expect("sea");
    let s = motion.best_vmg(&sea, 0.0, true).expect("starboard");
    let p = motion.best_vmg(&sea, 0.0, false).expect("port");
    assert!((s.twa_deg - 40.0).abs() < 1e-6, "{}", s.twa_deg);
    assert!((p.twa_deg + 40.0).abs() < 1e-6, "{}", p.twa_deg);
    // the flat polar at a run goes best at the widest angle allowed
    let run = motion.best_vmg(&sea, 180.0, true).expect("run");
    assert!((run.twa_deg - 160.0).abs() < 1e-6);
}

#[test]
fn a_power_boat_has_no_range() {
    let mut profile = PowerProfile {
        cruise_kn: 7.0,
        burn_l_h: 5.0,
        tank_l: 0.0,
        reserve_l: 0.0,
        wave_table: None,
        wind_table: None,
        max_hs_m: None,
        max_hs_head_m: None,
        max_hs_beam_m: None,
        max_tws_kn: None,
    };
    let w = wind(0.0, 12.0);
    let cfg = Config::new_route_defaults(BoatModel::Power(profile.clone()));
    let motion = Motion::new(&cfg, &w, Limits::Walls);
    assert_eq!(motion.top_speed_kn(), 7.0);
    let sea = motion.look(MIDDLE, T0).expect("sea");
    let made = motion.head(&sea, 0.0, NO_HELM).expect("upwind");
    assert!((made.sog_kn - 7.0).abs() < 1e-9);
    assert_eq!(made.polar, None);
    profile.max_tws_kn = Some(10.0);
    let cfg = Config::new_route_defaults(BoatModel::Power(profile));
    let motion = Motion::new(&cfg, &w, Limits::Walls);
    assert_eq!(
        motion.head(&sea, 0.0, NO_HELM).unwrap_err(),
        Refusal::PowerLimit
    );
}

#[test]
fn top_speed_and_turn_time() {
    let mut cfg = flat();
    let w = wind(0.0, 12.0);
    assert_eq!(Motion::new(&cfg, &w, Limits::Walls).top_speed_kn(), 6.0);
    cfg.use_motor = true;
    cfg.motor_speed_kn = 8.0;
    cfg.tacking_time_s = 90.0;
    let motion = Motion::new(&cfg, &w, Limits::Walls);
    assert_eq!(motion.top_speed_kn(), 8.0);
    assert_eq!(motion.turn_s(40.0), 90.0);
}

#[test]
fn a_tack_and_a_gybe_each_take_their_own_time() {
    let mut cfg = flat();
    cfg.tacking_time_s = 90.0;
    cfg.jibing_time_s = 240.0;
    let w = wind(0.0, 12.0);
    let motion = Motion::new(&cfg, &w, Limits::Walls);
    // by the angle to the wind after the turn, on either side
    assert_eq!(
        [40.0, -89.0, 90.0, -150.0].map(|a| motion.turn_s(a)),
        [90.0, 90.0, 240.0, 240.0]
    );
    // and a leg charges the same: on to a beat, on to a run
    let helm = |twa| Helm {
        twa_deg: Some(twa),
        polar: Some(0),
    };
    let cost_s = |course_deg: f64, before: f64, after: f64| {
        let to = gc_destination(MIDDLE, course_deg, 2.0);
        let time = |h| match motion.leg(MIDDLE, to, T0, 300.0, h) {
            LegEnd::Done(s) => (s.arrival_ms - T0) as f64 / 1000.0,
            other => panic!("{other:?}"),
        };
        time(helm(before)) - time(helm(after))
    };
    // steering 300 the wind is on starboard, 60° off; 210 is 150° off, starboard
    assert_eq!(cost_s(300.0, -60.0, 60.0), 90.0);
    assert_eq!(cost_s(210.0, -150.0, 150.0), 240.0);
    for bad in [0.0, -1.0, f64::NAN, f64::INFINITY] {
        let mut cfg = flat();
        cfg.tacking_time_s = bad;
        cfg.jibing_time_s = bad;
        let motion = Motion::new(&cfg, &w, Limits::Walls);
        assert_eq!([motion.turn_s(40.0), motion.turn_s(150.0)], [60.0, 60.0]);
    }
}

/// The last slice of a leg may be a few metres long. The course from there
/// to the end is too rough to steer by, and must not end the leg.
#[test]
fn a_short_last_slice_keeps_the_course() {
    let cfg = sail("cruiser-35ft.pol");
    let w = wind(63.0, 18.0);
    let motion = Motion::new(&cfg, &w, Limits::Walls);
    for k in 0..3000 {
        let to = gc_destination(MIDDLE, 116.0, 0.3 + 0.001 * f64::from(k));
        let end = motion.leg(MIDDLE, to, T0, 300.0, NO_HELM);
        assert!(matches!(end, LegEnd::Done(_)), "{k}: {end:?}");
    }
}

/// Where the table's lightest wind is 4 kn or more, the boat sails on slower
/// below it, and starts there too.
#[test]
fn wind_under_the_polar_still_sails() {
    let cfg = sail("cruiser-35ft.pol");
    for kn in [1.5, 2.7, 3.9] {
        let w = wind(0.0, kn);
        let motion = Motion::new(&cfg, &w, Limits::Walls);
        let sea = motion.look(MIDDLE, T0).expect("sea");
        let first = motion.head(&sea, 90.0, NO_HELM).expect("a start");
        assert!(first.sog_kn > 0.1 && first.sog_kn < kn + 1.0, "{first:?}");
        assert!(motion.best_vmg(&sea, 0.0, true).is_some());
        // and the same as one already sailing
        let on = Helm {
            twa_deg: None,
            polar: first.polar,
        };
        assert_eq!(motion.head(&sea, 90.0, on).unwrap(), first);
    }
}

/// The motor starts by the speed the boat would make that way: upwind, and
/// dead downwind, that of its best tack or gybe.
#[test]
fn the_motor_starts_below_its_speed() {
    let mut cfg = sail("cruiser-35ft.pol");
    cfg.use_motor = true;
    cfg.motor_speed_kn = 5.0;
    cfg.motor_speed_threshold_kn = 3.0;
    let mut sails = sail("cruiser-35ft.pol");
    sails.use_motor = false;
    let mut seen = [0, 0];
    for step in 0..60 {
        let w = wind(0.0, f64::from(step) * 0.25 + 0.1);
        let motion = Motion::new(&cfg, &w, Limits::Walls);
        let plain = Motion::new(&sails, &w, Limits::Walls);
        let sea = motion.look(MIDDLE, T0).expect("sea");
        for course in [60.0, 90.0, 120.0] {
            let made = motion.head(&sea, course, NO_HELM).unwrap();
            let sailed = plain.head(&sea, course, NO_HELM).map_or(0.0, |m| m.stw_kn);
            if made.motor {
                assert!(sailed < 3.3, "{step} {course} {sailed}");
                assert_eq!(made.stw_kn, 5.0);
            } else {
                assert!(sailed > 2.99, "{step} {course} {sailed}");
                assert_eq!(made.stw_kn, sailed);
            }
        }
        match motion.head(&sea, 0.0, NO_HELM) {
            Ok(made) => {
                assert!(made.motor && seen[1] == 0);
                seen[0] += 1;
            }
            Err(e) => {
                assert_eq!(e, Refusal::OutsideRange);
                seen[1] += 1;
            }
        }
    }
    assert!(seen[0] > 5 && seen[1] > 20, "{seen:?}");
}

/// The motor for courses outside the boat's angles to the wind, and only
/// there.
#[test]
fn past_its_range_it_motors_if_it_may() {
    let (w, mut cfg) = (wind(0.0, 12.0), flat());
    let made = |cfg: &Config, off: f64| {
        let m = Motion::new(cfg, &w, Limits::Walls);
        m.hold(&m.look(MIDDLE, T0).unwrap(), off, NO_HELM)
    };
    assert_eq!(made(&cfg, 170.0).err(), Some(Refusal::OutsideRange));
    (cfg.motor_past_range, cfg.motor_speed_kn) = (true, 4.0);
    for off in [170.0, 190.0, 20.0] {
        let m = made(&cfg, off).expect("motors");
        assert!(m.motor && m.motor_needed && m.stw_kn == 4.0, "{off}");
    }
    let m = made(&cfg, 150.0).expect("sails");
    assert!(!m.motor && !m.motor_needed && m.stw_kn > 5.0);
}
