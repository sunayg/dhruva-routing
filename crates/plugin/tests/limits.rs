// SPDX-License-Identifier: GPL-3.0-or-later
//! R5: the limits, kept by the plugin and changed in its panel.

mod common;

use common::*;
use routing_plugin::job::{RunSpec, run_compute};
use routing_plugin::keep::{Files, MemFiles};
use routing_plugin::limits::Limits;

const OLD: &str = r#"{"currents":true,"waves":true,"min_depth_m":3.5,
    "clearance_nm":0.5,"avoid_unknown":true}"#;

#[test]
fn the_usual_limits() {
    let l = Limits::load(&MemFiles::new(), None);
    assert_eq!(l, Limits::default());
    assert_eq!(
        (l.off_land_nm, l.min_depth_m, l.avoid_unknown),
        (0.1, None, false)
    );
    assert!(!l.currents && !l.waves && !l.unreadable);
}

#[test]
fn old_settings_are_taken_over_once() {
    let files = MemFiles::new();
    let l = Limits::load(&files, Some(OLD));
    assert_eq!(l.off_land_nm, 0.5);
    assert_eq!(l.min_depth_m, Some(3.5));
    assert!(l.avoid_unknown && l.currents && l.waves);
    // kept: what the old page says later is not looked at
    let again = Limits::load(&files, Some(r#"{"clearance_nm":2.0}"#));
    assert_eq!(again, l);
}

#[test]
fn an_unreadable_file_gives_the_defaults_and_says_so() {
    let files = MemFiles::new();
    files.write("limits.json", b"{nope").unwrap();
    let l = Limits::load(&files, Some(OLD));
    assert!(l.unreadable);
    assert_eq!(l.off_land_nm, 0.1, "not the old page's either");
    // saving them again puts it right
    l.save(&files).unwrap();
    assert!(!Limits::load(&files, None).unreadable);
}

#[test]
fn off_land_stays_between_0_and_5_nm() {
    let files = MemFiles::new();
    for (set, kept) in [(-1.0, 0.0), (9.0, 5.0), (f64::NAN, 0.1), (2.0, 2.0)] {
        let l = Limits {
            off_land_nm: set,
            ..Limits::default()
        };
        l.save(&files).unwrap();
        assert_eq!(Limits::load(&files, None).off_land_nm, kept, "{set}");
    }
}

#[test]
fn least_depth_never_goes_under_the_charts() {
    for (set, used) in [(Some(3.0), 5.0), (Some(8.0), 8.0), (None, 5.0)] {
        let mut h = FakeHost::uniform_w();
        h.charts = Some(h.charts.take().unwrap().with_safety_depth_m(5.0));
        let mut spec: RunSpec = serde_json::from_str(&uniform_w_spec("")).unwrap();
        Limits {
            min_depth_m: set,
            ..Limits::default()
        }
        .apply(&mut spec);
        run_compute(&h, &serde_json::to_string(&spec).unwrap()).unwrap();
        assert_eq!(h.asked_depth_m.get(), used, "set {set:?}");
    }
}
