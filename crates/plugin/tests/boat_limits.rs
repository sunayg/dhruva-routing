// SPDX-License-Identifier: GPL-3.0-or-later
//! Wind and wave limits, kept with each boat.

mod common;

use common::*;
use isochrone::config::{BoatModel, Config};
use polar::PowerProfile;
use routing_plugin::boat_limits::{BoatLimits, Kept, load, save, set_walls};
use routing_plugin::job::{BoatSpec, RunSpec, config_for};
use routing_plugin::keep::{Files, MemFiles};

fn typical(id: &str) -> BoatSpec {
    BoatSpec::Typical(id.into())
}

fn motor(cruise_kn: f64) -> BoatSpec {
    BoatSpec::Motor { cruise_kn }
}

fn limits(most_wind_kn: f64, highest_waves_m: f64) -> BoatLimits {
    BoatLimits {
        most_wind_kn,
        highest_waves_m,
        ..BoatLimits::default()
    }
}

fn turning(tack_min: f64, gybe_min: f64) -> BoatLimits {
    BoatLimits {
        tack_min,
        gybe_min,
        ..BoatLimits::default()
    }
}

fn model() -> BoatModel {
    BoatModel::Power(PowerProfile {
        cruise_kn: 6.0,
        burn_l_h: 0.0,
        wave_table: None,
        wind_table: None,
        max_hs_m: None,
        max_hs_head_m: None,
        max_hs_beam_m: None,
        max_tws_kn: None,
        tank_l: 0.0,
        reserve_l: 0.0,
    })
}

fn spec(extra: &str) -> RunSpec {
    serde_json::from_str(&uniform_w_spec(extra)).unwrap()
}

#[test]
fn the_usual_limits() {
    let files = MemFiles::new();
    assert_eq!(load(&files, &typical("sail-30")), limits(30.0, 4.0));
    assert!(!Kept::load(&files).unreadable);
}

#[test]
fn each_boat_keeps_its_own() {
    let files = MemFiles::new();
    let boats = [
        typical("sail-30"),
        typical("sail-35"),
        BoatSpec::File("polars/a.pol".into()),
        BoatSpec::File("polars/sail-30".into()),
        motor(8.0),
    ];
    for (i, b) in boats.iter().enumerate() {
        save(&files, b, limits(20.0 + i as f64, 1.0 + i as f64)).unwrap();
    }
    for (i, b) in boats.iter().enumerate() {
        assert_eq!(load(&files, b), limits(20.0 + i as f64, 1.0 + i as f64));
    }
    assert_eq!(load(&files, &typical("cat-40")), BoatLimits::default());
    // a motor boat is one boat, whatever speed it is set to
    assert_eq!(load(&files, &motor(12.0)), load(&files, &motor(8.0)));
    assert!(files.names().contains(&"boat-limits.json".to_string()));
}

#[test]
fn unreadable_file_gives_the_usual_and_says_so() {
    for bad in [&b"{nope"[..], br#"{"motor":{"most_wind_kn":"lots"}}"#] {
        let files = MemFiles::new();
        files.write("boat-limits.json", bad).unwrap();
        assert!(Kept::load(&files).unreadable);
        assert_eq!(load(&files, &motor(8.0)), BoatLimits::default());
        // saving puts it right
        save(&files, &motor(8.0), limits(20.0, 2.0)).unwrap();
        assert!(!Kept::load(&files).unreadable);
        assert_eq!(load(&files, &motor(8.0)), limits(20.0, 2.0));
    }
}

#[test]
fn out_of_range_is_held() {
    let b = typical("sail-30");
    for (set, kept) in [
        ((5.0, 0.1), (10.0, 0.5)),
        ((-1.0, -1.0), (10.0, 0.5)),
        ((99.0, 99.0), (60.0, 15.0)),
        ((f64::NAN, f64::NAN), (30.0, 4.0)),
        ((f64::INFINITY, f64::NEG_INFINITY), (30.0, 4.0)),
        ((25.0, 2.5), (25.0, 2.5)),
    ] {
        let files = MemFiles::new();
        save(&files, &b, limits(set.0, set.1)).unwrap();
        assert_eq!(load(&files, &b), limits(kept.0, kept.1), "{set:?}");
    }
    // and what someone else wrote in the file
    let files = MemFiles::new();
    files
        .write(
            "boat-limits.json",
            br#"{"motor":{"most_wind_kn":900,"highest_waves_m":0}}"#,
        )
        .unwrap();
    assert_eq!(load(&files, &motor(8.0)), limits(60.0, 0.5));
}

#[test]
fn old_plan_still_loads() {
    let old = spec("");
    assert_eq!((old.max_wind_kn, old.max_waves_m), (None, None));
    let mut new = old.clone();
    new.max_wind_kn = Some(25.0);
    new.max_waves_m = Some(2.5);
    let json = serde_json::to_string(&new).unwrap();
    assert_eq!(serde_json::from_str::<RunSpec>(&json).unwrap(), new);
}

#[test]
fn the_walls_are_the_runs_limits() {
    let mut s = spec(r#","max_wind_kn":25.0,"max_waves_m":2.5"#);
    let mut cfg = Config::new_route_defaults(model());
    set_walls(&s, &mut cfg);
    assert_eq!((cfg.max_true_wind_kn, cfg.max_swell_m), (25.0, 2.5));
    // held here too: the request may come from anywhere
    s.max_wind_kn = Some(f64::NAN);
    s.max_waves_m = Some(100.0);
    set_walls(&s, &mut cfg);
    assert_eq!((cfg.max_true_wind_kn, cfg.max_swell_m), (30.0, 15.0));
    // an old plan has none: the settings stay as they are
    let mut cfg = Config::new_route_defaults(model());
    set_walls(&spec(""), &mut cfg);
    assert_eq!((cfg.max_true_wind_kn, cfg.max_swell_m), (50.0, 20.0));
}

#[test]
fn todays_search_does_not_take_them_yet() {
    let cfg = config_for(&spec(r#","max_wind_kn":25.0,"max_waves_m":2.5"#), model());
    assert_eq!((cfg.max_true_wind_kn, cfg.max_swell_m), (50.0, 20.0));
}

#[test]
fn each_boat_keeps_its_turn_times() {
    let files = MemFiles::new();
    let sail = typical("sail-30");
    assert_eq!(load(&files, &sail), turning(1.0, 1.0));
    save(&files, &sail, turning(2.5, 6.0)).unwrap();
    assert_eq!(load(&files, &sail), turning(2.5, 6.0));
    assert_eq!(load(&files, &typical("sail-35")), turning(1.0, 1.0));
    // a file from before there were turn times
    let files = MemFiles::new();
    files
        .write(
            "boat-limits.json",
            br#"{"motor":{"most_wind_kn":20,"highest_waves_m":2}}"#,
        )
        .unwrap();
    assert!(!Kept::load(&files).unreadable);
    assert_eq!(load(&files, &motor(8.0)), limits(20.0, 2.0));
}

#[test]
fn turn_times_out_of_range_are_held() {
    for (set, kept) in [
        ((0.0, -1.0), (0.5, 0.5)),
        ((99.0, 99.0), (15.0, 15.0)),
        ((f64::NAN, f64::INFINITY), (1.0, 1.0)),
        ((0.5, 15.0), (0.5, 15.0)),
    ] {
        assert_eq!(turning(set.0, set.1).held(), turning(kept.0, kept.1));
    }
}

#[test]
fn the_turn_times_are_the_runs() {
    let files = MemFiles::new();
    let sail = typical("sail-30");
    save(&files, &sail, turning(2.5, 6.0)).unwrap();
    let mut s = spec("");
    s.boat = sail;
    Kept::load(&files).apply(&mut s);
    assert_eq!((s.tack_s, s.gybe_s), (Some(150.0), Some(360.0)));
    let mut cfg = Config::new_route_defaults(model());
    set_walls(&s, &mut cfg);
    assert_eq!((cfg.tacking_time_s, cfg.jibing_time_s), (150.0, 360.0));
    // held here too
    (s.tack_s, s.gybe_s) = (Some(0.0), Some(f64::NAN));
    set_walls(&s, &mut cfg);
    assert_eq!((cfg.tacking_time_s, cfg.jibing_time_s), (30.0, 60.0));
    // an old plan has none: the settings stay, and the search takes 60 s
    let mut cfg = Config::new_route_defaults(model());
    set_walls(&spec(""), &mut cfg);
    assert_eq!((cfg.tacking_time_s, cfg.jibing_time_s), (0.0, 0.0));
}

#[test]
fn a_changed_turn_time_makes_an_old_result_differ() {
    let files = MemFiles::new();
    let sail = typical("sail-30");
    let mut s = spec("");
    s.boat = sail.clone();
    Kept::load(&files).apply(&mut s);
    assert!(!Kept::load(&files).differ(&s));
    // a plan saved before there were turn times used the usual ones
    let mut old = s.clone();
    (old.tack_s, old.gybe_s) = (None, None);
    assert!(!Kept::load(&files).differ(&old));
    for l in [turning(2.0, 1.0), turning(1.0, 2.0)] {
        save(&files, &sail, l).unwrap();
        assert!(Kept::load(&files).differ(&s), "{l:?}");
        assert!(Kept::load(&files).differ(&old), "{l:?}");
    }
    // a motor boat never turns: nothing of it differs
    let mut m = spec("");
    m.boat = motor(8.0);
    Kept::load(&files).apply(&mut m);
    assert!(!Kept::load(&files).differ(&m));
}

fn motoring(below_kn: f64, kn: f64) -> BoatLimits {
    BoatLimits {
        motor: true,
        motor_below_kn: below_kn,
        motor_kn: kn,
        ..BoatLimits::default()
    }
}

fn sail_model() -> BoatModel {
    let polar = polar::Polar::open_bytes("a.pol", &read("testdata/polars/cruiser-35ft.pol"));
    BoatModel::Sail(polar::Boat {
        polars: vec![polar.unwrap()],
    })
}

#[test]
fn the_motor_is_off_and_kept_for_each_boat() {
    let usual = BoatLimits::default();
    assert_eq!(
        (usual.motor, usual.motor_below_kn, usual.motor_kn),
        (false, 3.0, 5.0)
    );
    let files = MemFiles::new();
    save(&files, &typical("sail-30"), motoring(2.5, 6.0)).unwrap();
    assert_eq!(load(&files, &typical("sail-30")), motoring(2.5, 6.0));
    assert_eq!(load(&files, &typical("sail-35")), usual);
    // out of range is held
    save(&files, &typical("sail-30"), motoring(99.0, 0.0)).unwrap();
    assert_eq!(load(&files, &typical("sail-30")), motoring(10.0, 1.0));
    // a file from before the motor
    let files = MemFiles::new();
    files
        .write(
            "boat-limits.json",
            br#"{"typical:sail-30":{"most_wind_kn":25,"highest_waves_m":3,"tack_min":2,"gybe_min":2}}"#,
        )
        .unwrap();
    let old = load(&files, &typical("sail-30"));
    assert_eq!(
        (old.most_wind_kn, old.motor, old.motor_kn),
        (25.0, false, 5.0)
    );
}

#[test]
fn the_motor_goes_into_the_run() {
    let files = MemFiles::new();
    let boat = typical("sail-30");
    let mut plan = spec("");
    plan.boat = boat.clone();
    assert_eq!(plan.motor, None, "an old plan has no motor");
    let mut cfg = Config::new_route_defaults(sail_model());
    set_walls(&plan, &mut cfg);
    assert!(!cfg.use_motor);

    Kept::load(&files).apply(&mut plan);
    assert_eq!(plan.motor, None, "off");
    save(&files, &boat, motoring(2.5, 6.0)).unwrap();
    assert!(Kept::load(&files).differ(&plan));
    Kept::load(&files).apply(&mut plan);
    assert!(!Kept::load(&files).differ(&plan));
    let mut cfg = config_for(&plan, sail_model());
    set_walls(&plan, &mut cfg);
    assert!(cfg.use_motor);
    assert_eq!(
        (cfg.motor_speed_threshold_kn, cfg.motor_speed_kn),
        (2.5, 6.0)
    );

    // another number, and off
    save(&files, &boat, motoring(2.5, 7.0)).unwrap();
    assert!(Kept::load(&files).differ(&plan));
    save(
        &files,
        &boat,
        BoatLimits {
            motor: false,
            ..motoring(2.5, 6.0)
        },
    )
    .unwrap();
    assert!(Kept::load(&files).differ(&plan));
    // off both times, the numbers say nothing
    Kept::load(&files).apply(&mut plan);
    save(
        &files,
        &boat,
        BoatLimits {
            motor: false,
            ..motoring(9.0, 12.0)
        },
    )
    .unwrap();
    assert!(!Kept::load(&files).differ(&plan));

    // a motor boat has no second motor
    let mut power = spec("");
    power.boat = motor(8.0);
    save(&files, &motor(8.0), motoring(2.5, 6.0)).unwrap();
    Kept::load(&files).apply(&mut power);
    assert_eq!(power.motor, None);
}

#[test]
fn the_downwind_limit_is_kept_for_each_boat_and_reaches_the_search() {
    let files = MemFiles::new();
    let limits = BoatLimits {
        downwind_deg: 170.0,
        motor_kn: 6.0,
        ..BoatLimits::default()
    };
    let sail = typical("sail-30");
    // a request from before there was one used 160
    let mut s = spec("");
    s.boat = sail.clone();
    Kept::load(&files).apply(&mut s);
    (s.downwind_deg, s.needed_motor_kn) = (None, None);
    assert!(!Kept::load(&files).differ(&s));

    save(&files, &sail, limits).unwrap();
    assert!(Kept::load(&files).differ(&s));
    Kept::load(&files).apply(&mut s);
    assert!(!Kept::load(&files).differ(&s));
    let mut cfg = Config::new_route_defaults(sail_model());
    set_walls(&s, &mut cfg);
    // the speed is known with the switch for light wind off too
    assert_eq!((cfg.to_deg, cfg.motor_speed_kn), (170.0, 6.0));
    assert!(!cfg.use_motor);
}
