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
