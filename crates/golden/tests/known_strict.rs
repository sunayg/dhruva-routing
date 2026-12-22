// SPDX-License-Identifier: GPL-3.0-or-later
//! A KNOWN entry must stay tight: if the measured difference improves by
//! more than 2x its recorded bound, the entry fails until it is tightened.

use golden::compare::{Known, Reference, compare};
use golden::repo_root;
use golden::scenario::Scenario;

fn report_for(id: &str) -> golden::compare::Report {
    let sc = Scenario::load(&repo_root().join("scenarios").join(format!("{id}.json"))).unwrap();
    let r = Reference::load(&repo_root().join("golden"), id).unwrap();
    compare(&sc, &sc.run().unwrap(), &r)
}

#[test]
fn a_known_entry_far_looser_than_measured_must_be_tightened() {
    let rep = report_for("hole");
    let loose = Known {
        id: "hole",
        point_diff_from: None,
        structure_diff_from: None,
        max_hausdorff_nm: 0.15,
    };
    let f = rep.tight_failures(Some(&loose));
    assert!(
        f.iter().any(|m| m.contains("tighten this KNOWN entry")),
        "{f:?}"
    );
}
