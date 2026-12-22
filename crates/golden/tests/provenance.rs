// SPDX-License-Identifier: GPL-3.0-or-later
//! Every golden file says what made it: the pinned upstream commit, and the
//! full set of flags the runner was built with.

use golden::compare::Reference;
use golden::repo_root;

/// Flags that change the numbers or the build; each must be in
/// `reference/CMakeLists.txt` (so a build change shows up here) and in every
/// golden file's provenance.
const FLAGS: &[&str] = &[
    "-O2",
    "-ffp-contract=off",
    "-std=gnu++17",
    "-include cstdint",
    "-ffunction-sections",
    "-fdata-sections",
    "--gc-sections",
];

fn pin() -> String {
    let s = std::fs::read_to_string(repo_root().join("reference/fetch-upstream.sh")).unwrap();
    let l = s
        .lines()
        .find(|l| l.starts_with("UP_COMMIT="))
        .expect("UP_COMMIT in fetch-upstream.sh");
    l["UP_COMMIT=".len()..]
        .split_whitespace()
        .next()
        .unwrap()
        .to_string()
}

fn ids() -> Vec<String> {
    let mut v: Vec<String> = std::fs::read_dir(repo_root().join("golden"))
        .unwrap()
        .filter_map(|e| {
            let n = e.ok()?.file_name().into_string().ok()?;
            n.strip_suffix(".json.gz")
                .or_else(|| n.strip_suffix(".json"))
                .map(str::to_string)
        })
        .filter(|n| n != "work") // work.json is ours, not a reference
        .collect();
    v.sort();
    v
}

#[test]
fn the_pin_is_a_full_commit_hash() {
    let p = pin();
    assert_eq!(p.len(), 40, "{p}");
    assert!(p.chars().all(|c| c.is_ascii_hexdigit()));
}

#[test]
fn every_golden_file_is_from_the_pinned_upstream() {
    let pin = pin();
    let ids = ids();
    assert!(ids.len() >= 25);
    for id in ids {
        let r = Reference::load(&repo_root().join("golden"), &id).unwrap();
        assert!(
            r.provenance.starts_with(&format!("upstream {pin},")),
            "{id}: {}",
            r.provenance
        );
    }
}

#[test]
fn every_build_flag_is_recorded_in_every_golden_file() {
    let cmake = std::fs::read_to_string(repo_root().join("reference/CMakeLists.txt")).unwrap();
    for f in FLAGS {
        // "-include cstdint" is written over two tokens in CMake
        // and "-std=gnu++17" comes from CMAKE_CXX_STANDARD 17
        let first = match *f {
            "-std=gnu++17" => "CMAKE_CXX_STANDARD 17",
            f => f.split(' ').next().unwrap(),
        };
        assert!(
            cmake.contains(first),
            "{f} is not in reference/CMakeLists.txt"
        );
    }
    for id in ids() {
        let r = Reference::load(&repo_root().join("golden"), &id).unwrap();
        for f in FLAGS {
            assert!(
                r.provenance.contains(f),
                "{id}: flag {f} not recorded: {}",
                r.provenance
            );
        }
    }
}
