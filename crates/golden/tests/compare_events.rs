// SPDX-License-Identifier: GPL-3.0-or-later
//! The comparison also checks, point by point on the route, where the boat
//! tacked, jibed and changed sail plan (the classic counts them along the
//! route; the Rust route has a flag per point).

use golden::compare::{Reference, compare};
use golden::repo_root;
use golden::scenario::Scenario;

fn failures(id: &str, tamper: impl FnOnce(&mut isochrone::result::RoutePoint)) -> Vec<String> {
    let sc = Scenario::load(&repo_root().join("scenarios").join(format!("{id}.json"))).unwrap();
    let r = Reference::load(&repo_root().join("golden"), id).unwrap();
    let mut out = sc.run().unwrap();
    let k = out.route.len() / 2;
    tamper(&mut out.route[k]);
    compare(&sc, &out, &r).tight_failures(None)
}

#[test]
fn a_moved_tack_is_seen() {
    let f = failures("penalties-tack", |p| p.tacked = !p.tacked);
    assert!(f.iter().any(|m| m.contains("tack")), "{f:?}");
}

#[test]
fn a_moved_jibe_is_seen() {
    let f = failures("penalties-jibe", |p| p.jibed = !p.jibed);
    assert!(f.iter().any(|m| m.contains("jibe")), "{f:?}");
}

#[test]
fn a_moved_sail_plan_change_is_seen() {
    let f = failures("two-polars", |p| p.sail_plan_changed = !p.sail_plan_changed);
    assert!(f.iter().any(|m| m.contains("sail plan")), "{f:?}");
}
