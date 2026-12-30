// SPDX-License-Identifier: GPL-3.0-or-later
//! R4: the typical boats, for a person with no polar file.

use polar::Polar;
use routing_plugin::typical::{TYPICAL, Typical};

fn open(t: &Typical) -> Polar {
    Polar::open_bytes(&format!("{}.pol", t.id), t.pol.as_bytes()).expect(t.id)
}

const ANGLES: [f64; 9] = [45.0, 52.0, 60.0, 75.0, 90.0, 110.0, 135.0, 150.0, 180.0];
const WINDS: [f64; 6] = [6.0, 10.0, 14.0, 20.0, 25.0, 30.0];

#[test]
fn there_are_four_with_their_names() {
    let names: Vec<_> = TYPICAL.iter().map(|t| (t.id, t.name)).collect();
    assert_eq!(
        names,
        [
            ("sail-30", "Sailing boat 30 ft"),
            ("sail-35", "Sailing boat 35 ft"),
            ("sail-40", "Sailing boat 40 ft"),
            ("cat-40", "Catamaran 40 ft"),
        ]
    );
}

#[test]
fn every_typical_boat_opens_and_covers_6_to_30_kn() {
    for t in &TYPICAL {
        let p = open(t);
        for tws in WINDS {
            for twa in [52.0, 90.0, 150.0] {
                let v = p.speed_kn(twa, tws);
                assert!(
                    v.is_some_and(|v| v > 1.0 && v < 20.0),
                    "{} {twa}° {tws} kn: {v:?}",
                    t.id
                );
            }
        }
    }
}

#[test]
fn a_longer_boat_is_faster_at_every_angle() {
    let [a, b, c] = [open(&TYPICAL[0]), open(&TYPICAL[1]), open(&TYPICAL[2])];
    for tws in WINDS {
        for twa in ANGLES {
            let v = |p: &Polar| p.speed_kn(twa, tws).unwrap();
            assert!(v(&a) < v(&b) && v(&b) < v(&c), "{twa}° {tws} kn");
        }
    }
}

#[test]
fn the_catamaran_does_not_point_higher_than_the_cruisers() {
    let cat = open(&TYPICAL[3]);
    for tws in [6.0, 10.0, 16.0, 20.0] {
        let (cat_up, _) = cat.best_vmg_angles(tws);
        for t in &TYPICAL[..3] {
            let (up, _) = open(t).best_vmg_angles(tws);
            // angles are off the wind, on either tack
            let off = |a: f64| a.rem_euclid(360.0).min(360.0 - a.rem_euclid(360.0));
            assert!(
                off(cat_up) >= off(up),
                "{tws} kn: {cat_up} vs {} {up}",
                t.id
            );
        }
    }
    // slower close to the wind, faster on a reach, never by more than 1.25
    let mono = open(&TYPICAL[1]);
    for tws in [6.0, 12.0, 20.0] {
        for twa in [45.0, 52.0] {
            assert!(cat.speed_kn(twa, tws) < mono.speed_kn(twa, tws));
        }
        let (c, m) = (
            cat.speed_kn(110.0, tws).unwrap(),
            mono.speed_kn(110.0, tws).unwrap(),
        );
        assert!(c > m && c <= 1.25 * m + 0.01, "{tws}: {c} vs {m}");
    }
}
