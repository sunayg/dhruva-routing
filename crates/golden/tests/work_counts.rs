// SPDX-License-Identifier: GPL-3.0-or-later
//! Task A12 (design §7.4): the Work counts of every golden scenario are
//! kept in `golden/work.json`. They are the same on every machine (they
//! count headings and points, not seconds), so a rise is a real slowdown
//! and a fall means the file is stale.
//!
//! These runs are the classic search (`isochrone::run::route`). The plugin
//! ships `passage` instead; the classic search stays as the yardstick for
//! it, so this guards the yardstick and says nothing of the plugin's speed.
//!
//! - a count more than 10% over the file fails;
//! - a count more than 30% under the file fails ("update work.json"), so
//!   the file stays honest;
//! - two runs must give the same counts.
//!
//! To rewrite the file after a deliberate change, run
//! `WORK_UPDATE=1 cargo test --release -p golden --test work_counts`
//! and commit the new `golden/work.json` with the change.

use golden::json::{J, parse};
use golden::repo_root;
use golden::scenario::Scenario;
use isochrone::result::Work;

const RISE: f64 = 0.10;
const FALL: f64 = 0.30;

/// The counts that are kept, by name.
fn counts(w: &Work) -> Vec<(&'static str, u64)> {
    vec![
        ("isochrones", w.isochrones as u64),
        ("candidates", w.candidates),
        ("points_merged", w.points_merged),
        ("peak_bytes", w.peak_bytes),
        ("segments_asked", w.segments_asked),
        ("segments_masked_open", w.segments_masked_open),
    ]
}

fn ids() -> Vec<String> {
    let mut v: Vec<String> = std::fs::read_dir(repo_root().join("scenarios"))
        .unwrap()
        .filter_map(|e| {
            e.ok()?
                .file_name()
                .into_string()
                .ok()?
                .strip_suffix(".json")
                .map(str::to_string)
        })
        .collect();
    v.sort();
    v
}

fn run_counts(id: &str) -> Vec<(&'static str, u64)> {
    let sc = Scenario::load(&repo_root().join("scenarios").join(format!("{id}.json")))
        .unwrap_or_else(|e| panic!("{e}"));
    let out = sc
        .run()
        .unwrap_or_else(|e| panic!("{id}: the Rust run failed: {e}"));
    counts(&out.work)
}

/// Why `now` is not acceptable against `kept`, or `None`.
pub fn judge(kept: u64, now: u64) -> Option<&'static str> {
    let (k, n) = (kept as f64, now as f64);
    if n > k * (1.0 + RISE) {
        Some("rose over 10%")
    } else if n < k * (1.0 - FALL) {
        Some("fell over 30%: update work.json")
    } else {
        None
    }
}

fn render(all: &[(String, Vec<(&'static str, u64)>)]) -> String {
    let mut s = String::from("{\n");
    for (i, (id, c)) in all.iter().enumerate() {
        s.push_str(&format!("  {id:?}: {{"));
        for (j, (k, v)) in c.iter().enumerate() {
            s.push_str(&format!("{}{k:?}: {v}", if j == 0 { "" } else { ", " }));
        }
        s.push_str(if i + 1 == all.len() { "}\n" } else { "},\n" });
    }
    s.push_str("}\n");
    s
}

#[test]
fn work_counts_match_work_json() {
    let path = repo_root().join("golden/work.json");
    let mut all = Vec::new();
    let mut problems = Vec::new();
    for id in ids() {
        let a = run_counts(&id);
        let b = run_counts(&id);
        if a != b {
            problems.push(format!(
                "{id}: two runs gave different counts: {a:?} / {b:?}"
            ));
        }
        all.push((id, a));
    }
    if std::env::var_os("WORK_UPDATE").is_some() {
        std::fs::write(&path, render(&all)).unwrap();
        assert!(problems.is_empty(), "{problems:#?}");
        return;
    }
    let text = std::fs::read_to_string(&path)
        .unwrap_or_else(|e| panic!("{}: {e} (WORK_UPDATE=1 writes it)", path.display()));
    let kept = parse(&text);
    for (id, c) in &all {
        let k = kept.get(id);
        if matches!(k, J::Null) {
            problems.push(format!("{id}: not in work.json; update work.json"));
            continue;
        }
        for (name, now) in c {
            let Some(was) = k.get(name).num() else {
                problems.push(format!(
                    "{id}: {name} is not in work.json; update work.json"
                ));
                continue;
            };
            if let Some(why) = judge(was as u64, *now) {
                problems.push(format!("{id}: {name} {why}: work.json {was}, now {now}"));
            }
        }
    }
    for (id, _) in match &kept {
        J::Obj(v) => v.as_slice(),
        _ => &[],
    } {
        if !all.iter().any(|(i, _)| i == id) {
            problems.push(format!(
                "{id}: in work.json but no scenario; update work.json"
            ));
        }
    }
    assert!(problems.is_empty(), "{}", problems.join("\n"));
}

#[test]
fn judge_limits() {
    assert_eq!(judge(100, 110), None);
    assert!(judge(100, 111).is_some());
    assert_eq!(judge(100, 70), None);
    assert!(judge(100, 69).is_some());
    assert!(judge(0, 1).is_some());
    assert_eq!(judge(0, 0), None);
}
