// SPDX-License-Identifier: GPL-3.0-or-later
//! Upstream bugs the port keeps by default (so the golden comparison stays
//! point for point) and fixes behind a setting. For each: the classic's own
//! answer is in `golden/`, the port with the classic behaviour agrees with
//! it, and the port with the fix agrees with a value worked out by hand.
//! Also in `crates/isochrone/PORTING.md`.

use golden::compare::Reference;
use golden::repo_root;
use golden::scenario::Scenario;
use isochrone::geo::{LatLon, gc_inverse};
use isochrone::result::Warning;

/// `PropagateToPoint` (`RoutePoint.cpp:512`): its local `cog` is the
/// wind-from direction and never changes in the loop, so an end clockwise of
/// that direction is never solved; the arrival is then the end of the step,
/// up to a step too late. `Config::exact_arrival` solves it.
///
/// The scenario: 60 nm due north in a west wind (270°, clockwise of it), flat
/// 6 kn polar at every angle, so the last leg is the distance over 6 kn.
/// (The whole passage is not distance over speed: the classic advances an
/// isochrone's time by whole seconds but moves its points by the full step,
/// about 12 s early over 31 steps; kept for parity.)
#[test]
fn fixed_upstream_bug_exact_arrival() {
    let sc = Scenario::load(&repo_root().join("scenarios/arrival-quirk.json")).unwrap();
    let r = Reference::load(&repo_root().join("golden"), "arrival-quirk").unwrap();
    let dep = r.departure_ms;
    let ll = |k: &str| LatLon {
        lat_deg: sc.json.get(k).f("lat"),
        lon_deg: sc.json.get(k).f("lon"),
    };
    // the classic: the end of a step, later than the true time; the port with
    // the classic behaviour says the same to the millisecond
    let classic_s = (r.arrival_ms.unwrap() - dep) as f64 / 1000.0;
    let same = sc.run().unwrap();
    assert!(same.warnings.contains(&Warning::ArrivalEstimated));
    assert_eq!(same.arrival_ms, r.arrival_ms);

    // the fix: from the last route point before the end, the remaining
    // distance over 6 kn (flat polar, no current), worked out here
    let fixed = sc.run_with(|c| c.exact_arrival = true).unwrap();
    assert!(!fixed.warnings.contains(&Warning::ArrivalEstimated));
    let last = &fixed.route[fixed.route.len() - 2];
    let rest_nm = gc_inverse(last.at, ll("end")).1;
    let hand_worked_s = (last.time_ms - dep) as f64 / 1000.0 + 3600.0 * rest_nm / 6.0;
    let fixed_s = (fixed.arrival_ms.unwrap() - dep) as f64 / 1000.0;
    assert!(
        (fixed_s - hand_worked_s).abs() < 1.0,
        "exact arrival {fixed_s} s, hand-worked {hand_worked_s} s"
    );
    // and the classic's is the later one: 26 s here, because the step is
    // short near the end
    assert!(
        classic_s > fixed_s + 10.0,
        "classic {classic_s} s, exact {fixed_s} s"
    );
}
