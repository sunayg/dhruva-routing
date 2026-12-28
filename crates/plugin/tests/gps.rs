// SPDX-License-Identifier: GPL-3.0-or-later
//! Review item 5: a lost GPS must not give an old start or an old "now".
//! The wall clock is passed in, so none of this depends on today's date.

use routing_plugin::gps::{FIX_MAX_AGE_MS, Fix, boat_and_now};
use routing_plugin::job::Pos;

const WALL: i64 = 1_798_761_600_000;

fn here() -> Pos {
    Pos {
        lat_deg: 50.0,
        lon_deg: -5.0,
    }
}

fn fix(age_ms: i64, simulated: bool) -> Fix {
    Fix {
        at: here(),
        utc_ms: WALL - age_ms,
        simulated,
    }
}

#[test]
fn a_fresh_real_fix_is_the_boat_and_now_is_the_wall_clock() {
    let b = boat_and_now(Some(fix(10_000, false)), WALL);
    assert_eq!(b.at, Some(here()));
    assert_eq!(b.now_ms, WALL, "now is the wall clock, not the fix time");
    assert!(!b.old);
}

#[test]
fn a_fix_exactly_30_s_old_is_still_fresh_and_older_is_not() {
    assert!(
        boat_and_now(Some(fix(FIX_MAX_AGE_MS, false)), WALL)
            .at
            .is_some()
    );
    let b = boat_and_now(Some(fix(FIX_MAX_AGE_MS + 1, false)), WALL);
    assert_eq!(b.at, None, "an old fix is not the boat's position");
    assert!(b.old, "and it is said");
}

#[test]
fn a_lost_gps_keeps_neither_the_old_place_nor_the_old_time() {
    // the last fix was a day ago
    let b = boat_and_now(Some(fix(86_400_000, false)), WALL);
    assert_eq!(b.at, None);
    assert_eq!(b.now_ms, WALL, "the plan does not leave at an old time");
    assert!(b.old);
}

#[test]
fn a_simulated_fix_brings_the_simulators_time_and_is_always_fresh() {
    // the simulator runs a year behind the wall clock
    let sim = Fix {
        at: here(),
        utc_ms: WALL - 365 * 86_400_000,
        simulated: true,
    };
    let b = boat_and_now(Some(sim), WALL);
    assert_eq!(b.at, Some(here()));
    assert_eq!(b.now_ms, sim.utc_ms);
    assert!(!b.old);
}

#[test]
fn no_fix_is_no_boat_and_the_wall_clock_and_not_old() {
    let b = boat_and_now(None, WALL);
    assert_eq!((b.at, b.now_ms, b.old), (None, WALL, false));
}

#[test]
fn a_fix_a_little_ahead_of_the_wall_clock_is_fresh() {
    assert!(boat_and_now(Some(fix(-5_000, false)), WALL).at.is_some());
}
