// SPDX-License-Identifier: GPL-3.0-or-later
//
// Task A11 tests (design §5.2, §8.5): fuel over the legs of a power boat's
// trip. A 12 m motor cruiser, 20 kn, 60 l/h, a 300 l tank with 60 l kept;
// legs of 40 to 50 nm.

mod support;

use isochrone::config::{BoatModel, Config};
use isochrone::geo::{gc_destination, gc_distance_nm};
use isochrone::hazards::NoHazards;
use isochrone::result::NoControl;
use polar::{PowerProfile, Table};
use support::*;
use trip::{Leave, Settings, Trip, TripOutcome, TripStatus, TripWarning, Waypoint, plan};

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

fn power_settings(p: PowerProfile) -> Settings {
    Settings::new(Config::new_route_defaults(BoatModel::Power(p)))
}

/// 50 nm, a 3 h stay, 40 nm, a 6 h stay, 50 nm: 140 nm in all.
fn three_legs() -> Trip {
    let start = ll(50.0, -5.0);
    let a = gc_destination(start, 0.0, 50.0);
    let b = gc_destination(a, 0.0, 40.0);
    let end = gc_destination(b, 0.0, 50.0);
    Trip::new(
        start,
        T0,
        vec![
            Waypoint::Stop {
                at: a,
                leave: Leave::After { stay_s: 3 * 3600 },
            },
            Waypoint::Stop {
                at: b,
                leave: Leave::After { stay_s: 6 * 3600 },
            },
        ],
        end,
    )
}

fn run(p: PowerProfile) -> TripOutcome {
    plan(
        &three_legs(),
        &power_settings(p),
        &uniform_wind(2.5, 90.0, 60),
        &NoHazards,
        &mut NoControl,
    )
}

#[test]
fn fuel_per_leg_sums_to_trip_total() {
    let out = run(cruiser());
    assert_eq!(out.status, TripStatus::Complete);
    assert_eq!(out.legs.len(), 3);
    let want_nm = [50.0, 40.0, 50.0];
    let mut sum = 0.0;
    for (leg, nm) in out.legs.iter().zip(want_nm) {
        let f = leg.fuel_l.expect("fuel on every leg");
        // hours under way (not the stay) at 60 l/h; and 20 kn over `nm`
        let h = (leg.arrival_ms.expect("arrival") - leg.departure_ms) as f64 / 3_600_000.0;
        assert!(
            (f - 60.0 * h).abs() < 0.5,
            "leg {} fuel {f} for {h} h",
            leg.index
        );
        assert!(
            (f - 3.0 * nm).abs() < 2.0,
            "leg {} fuel {f}, {nm} nm",
            leg.index
        );
        // the route's own count ends at the leg's total
        let last = leg
            .route
            .last()
            .and_then(|p| p.fuel_used_l)
            .expect("route fuel");
        assert!((last - f).abs() < 1e-9);
        sum += f;
    }
    let total = out.fuel_total_l.expect("a total");
    assert!((total - sum).abs() < 1e-9, "{total} vs {sum}");
    // 140 nm is 7 h and 420 l; the 9 h of stays burn nothing
    assert!((total - 420.0).abs() < 4.0, "total {total}");
    let d: f64 = out
        .legs
        .iter()
        .map(|l| gc_distance_nm(l.route[0].at, l.route[l.route.len() - 1].at))
        .sum();
    assert!((d - 140.0).abs() < 0.5);
}

#[test]
fn fuel_reserve_warning_counts_every_leg() {
    // 420 l needed, 240 l usable (300 less 60): the reserve is reached after
    // 4 h under way, 80 nm out: 30 nm into the second leg (50..90 nm). No
    // leg alone is over 240 l, so a per-leg warning would miss it.
    let out = run(cruiser());
    let w: Vec<_> = out
        .warnings
        .iter()
        .filter_map(|w| match w {
            TripWarning::FuelBelowReserve {
                leg,
                needed_l,
                usable_l,
                at,
                time_ms,
            } => Some((*leg, *needed_l, *usable_l, *at, *time_ms)),
            _ => None,
        })
        .collect();
    assert_eq!(w.len(), 1, "{:?}", out.warnings);
    let (leg, needed, usable, at, time_ms) = w[0];
    assert_eq!(leg, 1);
    assert!((needed - 420.0).abs() < 4.0, "needed {needed}");
    assert_eq!(usable, 240.0);
    let d = gc_distance_nm(ll(50.0, -5.0), at);
    assert!((d - 80.0).abs() < 0.5, "{d} nm out");
    // 50 nm (2.5 h), a 3 h stay, then 30 nm (1.5 h)
    let h = (time_ms - T0) as f64 / 3_600_000.0;
    assert!((h - 7.0).abs() < 0.05, "at {h} h");
    // no leg's own run warned on its own
    for l in &out.legs {
        assert!(
            !l.warnings
                .iter()
                .any(|w| matches!(w, isochrone::result::Warning::FuelBelowReserve { .. }))
        );
    }
    // the amounts are in the draft's note
    assert!(
        out.draft.note.contains("420 L") && out.draft.note.contains("240 L"),
        "{}",
        out.draft.note
    );
    assert!(out.draft.note.chars().count() <= 300);

    // with a bigger tank there is no warning
    let mut p = cruiser();
    p.tank_l = 500.0;
    let out = run(p);
    assert!(
        !out.warnings
            .iter()
            .any(|w| matches!(w, TripWarning::FuelBelowReserve { .. }))
    );
}

#[test]
fn trip_notes_a_missing_wave_forecast_on_every_leg() {
    let table = Table::parse(
        "t.txt",
        "Hs\\ANGLE;0;90;180\n0.0;1.0;1.0;1.0\n3.0;0.5;0.6;0.7\n",
    )
    .expect("table");
    let mut p = cruiser();
    p.wave_table = Some(table);
    let out = run(p);
    assert_eq!(out.status, TripStatus::Complete);
    let legs: Vec<usize> = out
        .warnings
        .iter()
        .filter_map(|w| match w {
            TripWarning::NoWaveForecast { leg } => Some(*leg),
            _ => None,
        })
        .collect();
    assert_eq!(legs, vec![0, 1, 2]);
}

#[test]
fn fuel_runs_on_through_the_stages_of_a_via_mark() {
    // a mark rounded to starboard 30 nm out: the leg is two runs; the fuel
    // count must not start again at the mark
    let start = ll(50.0, -5.0);
    let mark = gc_destination(start, 0.0, 30.0);
    let end = gc_destination(start, 0.0, 60.0);
    let t = Trip::new(
        start,
        T0,
        vec![Waypoint::Round {
            mark,
            side: trip::Side::Starboard,
            clearance_nm: 1.0,
        }],
        end,
    );
    let out = plan(
        &t,
        &power_settings(cruiser()),
        &uniform_wind(2.5, 90.0, 60),
        &NoHazards,
        &mut NoControl,
    );
    assert_eq!(out.status, TripStatus::Complete);
    for l in &out.legs {
        let mut prev = -1.0;
        for p in &l.route {
            let f = p.fuel_used_l.expect("fuel");
            assert!(f >= prev, "fuel went down: {prev} then {f}");
            prev = f;
        }
        let h = (l.arrival_ms.expect("arrival") - l.departure_ms) as f64 / 3_600_000.0;
        assert!((prev - 60.0 * h).abs() < 0.5, "{prev} l in {h} h");
    }
    let total = out.fuel_total_l.expect("total");
    let h: f64 = out
        .legs
        .iter()
        .map(|l| (l.arrival_ms.unwrap_or(0) - l.departure_ms) as f64 / 3_600_000.0)
        .sum();
    assert!((total - 60.0 * h).abs() < 1.0);
}

#[test]
#[ignore = "passage: a fast motor boat needs too much memory on a 14 nm leg"]
fn reserve_warning_is_in_the_note_even_when_many_stops_fill_it() {
    // 11 legs of 14 nm with a stay at each of 10 stops: the stops alone
    // take the whole 300 characters of the note. 154 nm needs 462 l; the
    // tank of 100 l less 20 l is far short.
    let start = ll(50.0, -5.0);
    let mut at = start;
    let mut waypoints = Vec::new();
    for _ in 0..10 {
        at = gc_destination(at, 0.0, 14.0);
        waypoints.push(Waypoint::Stop {
            at,
            leave: Leave::After { stay_s: 3600 },
        });
    }
    let end = gc_destination(at, 0.0, 14.0);
    let trip = Trip::new(start, T0, waypoints, end);
    let p = PowerProfile {
        tank_l: 100.0,
        reserve_l: 20.0,
        ..cruiser()
    };
    let out = plan(
        &trip,
        &power_settings(p),
        &uniform_wind(2.5, 90.0, 60),
        &NoHazards,
        &mut NoControl,
    );
    assert_eq!(out.status, TripStatus::Complete);
    assert!(
        out.warnings
            .iter()
            .any(|w| matches!(w, TripWarning::FuelBelowReserve { .. })),
        "{:?}",
        out.warnings
    );
    let note = &out.draft.note;
    assert!(
        note.chars().count() <= 300,
        "{} chars",
        note.chars().count()
    );
    assert!(
        note.contains("above your reserve"),
        "the reserve warning was dropped: {note}"
    );
    // the stops are trimmed, whole entries: no entry is cut in the middle
    assert!(note.ends_with('.'), "{note}");
    assert!(note.starts_with("Leaves "), "{note}");
}
