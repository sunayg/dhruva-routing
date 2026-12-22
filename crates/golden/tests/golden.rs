// SPDX-License-Identifier: GPL-3.0-or-later
//! Task A8: every scenario in `scenarios/` against the classic's output in
//! `golden/` (design §9). One test each, so a failure names the scenario.
//! `GOLDEN_REPORT` is not needed: each test prints how close it was
//! (`--nocapture`).

use golden::compare::{Known, Reference, compare, write_diff};
use golden::scenario::Scenario;
use golden::{diff_dir, repo_root};

/// Scenarios whose isochrones are not point-for-point equal to the classic
/// (see `crates/isochrone/PORTING.md`, "Golden deviations"). Each is held
/// to what was recorded: it must not get worse. The recorded numbers are
/// what the run printed, with a little room above the Hausdorff figure.
const KNOWN: &[Known] = &[
    Known {
        id: "hole",
        point_diff_from: Some(31),
        structure_diff_from: Some(39),
        max_hausdorff_nm: 0.15,
    },
    Known {
        id: "hole-rk4",
        point_diff_from: Some(30),
        structure_diff_from: None,
        max_hausdorff_nm: 1e-6,
    },
    Known {
        id: "motor",
        point_diff_from: Some(7),
        structure_diff_from: Some(15),
        max_hausdorff_nm: 0.25,
    },
    Known {
        id: "uniform-sw",
        point_diff_from: Some(25),
        structure_diff_from: Some(26),
        max_hausdorff_nm: 2e-3,
    },
    Known {
        id: "power-7kn",
        point_diff_from: None,
        structure_diff_from: Some(26),
        max_hausdorff_nm: 3e-2,
    },
];

fn check(id: &str) {
    let sc = Scenario::load(&repo_root().join("scenarios").join(format!("{id}.json")))
        .unwrap_or_else(|e| panic!("{e}"));
    let r = Reference::load(&repo_root().join("golden"), id).unwrap_or_else(|e| panic!("{e}"));
    let out = sc
        .run()
        .unwrap_or_else(|e| panic!("{id}: the Rust run failed: {e}"));
    let rep = compare(&sc, &out, &r);
    eprintln!("{}", rep.summary());
    let design = rep.design_failures();
    let tight = rep.tight_failures(KNOWN.iter().find(|k| k.id == id));
    if !design.is_empty() || !tight.is_empty() {
        let at = write_diff(&diff_dir(), &rep, &out, &r);
        panic!(
            "{id}: {}\n  outside design §9.3: {design:#?}\n  outside the tight bounds: {tight:#?}\n  rings written to {at:?}\n  reference: {}",
            sc.name, r.provenance
        );
    }
}

macro_rules! scenarios {
    ($($name:ident => $id:literal),* $(,)?) => {
        $( #[test] fn $name() { check($id); } )*
        const ALL: &[&str] = &[$($id),*];
    };
}

scenarios! {
    uniform_n => "uniform-n",
    uniform_ne => "uniform-ne",
    uniform_e => "uniform-e",
    uniform_se => "uniform-se",
    uniform_s => "uniform-s",
    uniform_sw => "uniform-sw",
    uniform_w => "uniform-w",
    uniform_nw => "uniform-nw",
    uniform_w_rk4 => "uniform-w-rk4",
    veering => "veering",
    veering_rk4 => "veering-rk4",
    gradient => "gradient",
    gradient_rk4 => "gradient-rk4",
    hole => "hole",
    hole_rk4 => "hole-rk4",
    current => "current",
    current_rk4 => "current-rk4",
    penalties_tack => "penalties-tack",
    penalties_jibe => "penalties-jibe",
    motor => "motor",
    inverted => "inverted",
    max_wind => "max-wind",
    two_polars => "two-polars",
    power_7kn => "power-7kn",
    arrival_quirk => "arrival-quirk",
}

#[test]
fn every_scenario_file_has_a_test() {
    let mut files: Vec<String> = std::fs::read_dir(repo_root().join("scenarios"))
        .unwrap()
        .filter_map(|e| {
            let n = e.ok()?.file_name().into_string().ok()?;
            n.strip_suffix(".json").map(str::to_string)
        })
        .collect();
    files.sort();
    let mut tests: Vec<String> = ALL.iter().map(|s| s.to_string()).collect();
    tests.sort();
    assert_eq!(files, tests);
}
