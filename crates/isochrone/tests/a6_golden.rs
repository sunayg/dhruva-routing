// SPDX-License-Identifier: GPL-3.0-or-later
//! Task A6 golden tests: the ring merging port against the classic C++.
//!
//! Each `tests/golden_isoroute/NAME.in` is a script for the harness in
//! `reference/isoroute_harness.cpp`; `NAME.out` is what the classic code
//! (v1.15.45.7, `-O2 -ffp-contract=off`) printed. The Rust port runs the
//! same script and must print the same rings: same points, same order,
//! same skip lists, to the last bit.
//!
//! Regenerate with `reference/run-isoroute-golden.sh`.

use std::collections::HashMap;
use std::fmt::Write as _;
use std::fs;
use std::path::PathBuf;

use isochrone::reduce::ReduceError;
use isochrone::ring::IsoPoint;
use isochrone::ring::{Pool, RouteId, RouteList};

/// What the classic `Position` constructor does to a coordinate.
fn snap(x: f64) -> f64 {
    const EPSILON: f64 = 2e-11;
    EPSILON * libm::round(x / EPSILON)
}

/// A point with a serial, like the harness's `jibes` field: the serial is
/// given when the script makes the point and is cloned with it.
#[derive(Clone)]
struct Tagged {
    lat_deg: f64,
    lon_deg: f64,
    id: i32,
}

impl IsoPoint for Tagged {
    fn lat_deg(&self) -> f64 {
        self.lat_deg
    }
    fn lon_deg(&self) -> f64 {
        self.lon_deg
    }
}

type Pl = Pool<Tagged>;

fn dump(pool: &Pl, r: RouteId, tag: &str, out: &mut String) {
    let pts = pool.ring_points(r);
    if pts.is_empty() {
        writeln!(out, "{tag} empty dir={}", pool.direction(r)).unwrap();
        return;
    }
    let kids = pool.children(r);
    writeln!(
        out,
        "{tag} dir={} n={} skips={} children={}",
        pool.direction(r),
        pool.count(r),
        pool.skip_count(r),
        kids.len()
    )
    .unwrap();
    for p in pts {
        let id = pool.payload(p).map_or(-1, |t| t.id);
        writeln!(out, " p {:?} {:?} {id}", pool.lat_deg(p), pool.lon_deg(p)).unwrap();
    }
    for (idx, quad) in pool.skip_entries(r) {
        writeln!(out, " s {idx} {quad}").unwrap();
    }
    for c in kids {
        dump(pool, c, "child", out);
    }
}

fn dumplist(pool: &Pl, rl: &RouteList, out: &mut String) {
    writeln!(out, "list {}", rl.len()).unwrap();
    for &r in rl {
        dump(pool, r, "route", out);
    }
}

/// Run a harness script with the Rust port; the output has the harness's
/// layout.
fn run_script(script: &str) -> String {
    let mut pool: Pl = Pool::new();
    let mut serial = 0;
    let mut ids: HashMap<String, RouteId> = HashMap::new();
    let mut out = String::new();
    let mut lines = script.lines();
    while let Some(line) = lines.next() {
        let mut t = line.split_whitespace();
        let Some(cmd) = t.next() else { continue };
        if cmd.starts_with('#') {
            continue;
        }
        let mut next = || t.next().unwrap().to_string();
        match cmd {
            "ring" => {
                let id = next();
                let dir: i32 = next().parse().unwrap();
                let n: usize = next().parse().unwrap();
                let mut pts = Vec::new();
                for _ in 0..n {
                    let l = lines.next().unwrap();
                    let mut v = l.split_whitespace().map(|x| x.parse::<f64>().unwrap());
                    let (lat, lon) = (v.next().unwrap(), v.next().unwrap());
                    serial += 1;
                    pts.push(Tagged {
                        lat_deg: snap(lat),
                        lon_deg: snap(lon),
                        id: serial,
                    });
                }
                let r = pool.add_ring(pts, dir).unwrap();
                ids.insert(id, r);
                dump(&pool, r, "input", &mut out);
            }
            "child" => {
                let (a, b) = (ids[&next()], ids[&next()]);
                pool.add_child(a, b);
            }
            "merge" => {
                let (a, b) = (next(), next());
                let inv = next() != "0";
                match pool.merge(ids[&a], ids[&b], inv) {
                    isochrone::merge::MergeResult::Merged(rl) => {
                        writeln!(out, "merge 1").unwrap();
                        dumplist(&pool, &rl, &mut out);
                    }
                    isochrone::merge::MergeResult::Unmerged => {
                        writeln!(out, "merge 0").unwrap();
                        dump(&pool, ids[&a], "a", &mut out);
                        dump(&pool, ids[&b], "b", &mut out);
                    }
                }
            }
            "normalize" => {
                let a = next();
                let inv = next() != "0";
                let rl = pool.normalize_ring(ids[&a], 0, inv);
                writeln!(out, "normalize 1").unwrap();
                dumplist(&pool, &rl, &mut out);
            }
            "reduce" => {
                let inv = next() != "0";
                let list: RouteList = t.map(|id| ids[id]).collect();
                let red = pool.reduce_list(list, inv, &mut || false).unwrap();
                for &r in &red.routes {
                    pool.reduce_close_points(r);
                }
                writeln!(out, "reduce").unwrap();
                if red.truncated {
                    // the classic loop has no cap; a golden case never gets here
                    writeln!(out, "truncated").unwrap();
                }
                dumplist(&pool, &red.routes, &mut out);
            }
            "closepts" => {
                let a = ids[&next()];
                pool.reduce_close_points(a);
                dump(&pool, a, "closepts", &mut out);
            }
            "contains" => {
                let a = ids[&next()];
                let (lat, lon): (f64, f64) = (next().parse().unwrap(), next().parse().unwrap());
                let ch = next() != "0";
                writeln!(
                    out,
                    "contains {}",
                    pool.contains(a, snap(lat), snap(lon), ch)
                )
                .unwrap();
            }
            "icount" => {
                let a = ids[&next()];
                let (lat, lon): (f64, f64) = (next().parse().unwrap(), next().parse().unwrap());
                writeln!(
                    out,
                    "icount {}",
                    pool.intersection_count(a, snap(lat), snap(lon))
                )
                .unwrap();
            }
            "closest" => {
                let a = ids[&next()];
                let (lat, lon): (f64, f64) = (next().parse().unwrap(), next().parse().unwrap());
                let (p, d) = pool.closest_position(a, lat, lon).unwrap();
                writeln!(
                    out,
                    "closest {:?} {:?} {:?} {}",
                    pool.lat_deg(p),
                    pool.lon_deg(p),
                    d,
                    pool.payload(p).map_or(-1, |t| t.id)
                )
                .unwrap();
            }
            "copy" => {
                let a = ids[&next()];
                let b = next();
                let c = pool.copy_route(a, None).unwrap();
                ids.insert(b, c);
                dump(&pool, c, "copy", &mut out);
            }
            "bounds" => {
                let a = ids[&next()];
                let b = pool.find_bounds(a).unwrap();
                writeln!(out, "bounds {:?} {:?} {:?} {:?}", b[0], b[1], b[2], b[3]).unwrap();
                dump(&pool, a, "bounds", &mut out);
            }
            "dump" => {
                let a = ids[&next()];
                dump(&pool, a, "dump", &mut out);
            }
            other => panic!("unknown command {other}"),
        }
    }
    let _ = ReduceError::Aborted;
    out
}

/// Bitwise on numbers, so `-0.0` and `0.0` differ (as the C++ `%.17g`
/// prints `-0` and `0`).
fn tokens_equal(a: &str, b: &str) -> bool {
    match (a.parse::<f64>(), b.parse::<f64>()) {
        (Ok(x), Ok(y)) => x.to_bits() == y.to_bits(),
        _ => a == b,
    }
}

/// What the classic code prints on its own (debug `printf`s in
/// `IsoRoute.cpp`); the harness's stdout carries them.
const CLASSIC_NOISE: [&str; 5] = [
    "both have children",
    "grandchild detected",
    "degenerate case not handled properly",
    "sp == ss.. this is bad",
    "cannot merge two inverted routes",
];

fn compare(name: &str, got: &str, want: &str) {
    let g: Vec<&str> = got.lines().collect();
    let w: Vec<&str> = want
        .lines()
        .filter(|l| !CLASSIC_NOISE.iter().any(|n| l.starts_with(n)))
        .collect();
    for (i, (a, b)) in g.iter().zip(w.iter()).enumerate() {
        let ta: Vec<&str> = a.split_whitespace().collect();
        let tb: Vec<&str> = b.split_whitespace().collect();
        let same = ta.len() == tb.len() && ta.iter().zip(&tb).all(|(x, y)| tokens_equal(x, y));
        assert!(
            same,
            "{name}: line {} differs\n  rust: {a}\n  c++ : {b}",
            i + 1
        );
    }
    assert_eq!(g.len(), w.len(), "{name}: different number of lines");
}

fn golden_dir() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/golden_isoroute")
}

#[test]
fn every_golden_case_matches_the_classic_code() {
    let mut names: Vec<String> = fs::read_dir(golden_dir())
        .unwrap()
        .filter_map(|e| {
            let n = e.unwrap().file_name().into_string().unwrap();
            n.strip_suffix(".in").map(|s| s.to_string())
        })
        .collect();
    names.sort();
    assert!(names.len() >= 40, "golden cases missing");
    let mut failures = Vec::new();
    for n in &names {
        let script = fs::read_to_string(golden_dir().join(format!("{n}.in"))).unwrap();
        let want = fs::read_to_string(golden_dir().join(format!("{n}.out"))).unwrap();
        let got = run_script(&script);
        let r = std::panic::catch_unwind(|| compare(n, &got, &want));
        if let Err(e) = r {
            let msg = e
                .downcast_ref::<String>()
                .cloned()
                .unwrap_or_else(|| "panic".into());
            failures.push(msg);
        }
    }
    assert!(
        failures.is_empty(),
        "{} of {} cases differ:\n{}",
        failures.len(),
        names.len(),
        failures.join("\n")
    );
}

/// Wider differential run against the C++ (not part of the normal test
/// run): `DHRUVA_A6_FUZZ=<dir of NAME.in/NAME.out pairs> cargo test
/// -p isochrone --test a6_golden -- --ignored fuzz`. Cases the C++ could
/// not finish (no `.out`) are skipped.
#[test]
#[ignore]
fn fuzz_against_classic() {
    let Ok(dir) = std::env::var("DHRUVA_A6_FUZZ") else {
        return;
    };
    let mut names: Vec<String> = fs::read_dir(&dir)
        .unwrap()
        .filter_map(|e| {
            let n = e.unwrap().file_name().into_string().unwrap();
            n.strip_suffix(".in").map(|s| s.to_string())
        })
        .collect();
    names.sort();
    let (mut ok, mut skipped, mut bad) = (0, 0, Vec::new());
    for n in &names {
        let script = fs::read_to_string(format!("{dir}/{n}.in")).unwrap();
        let want = fs::read_to_string(format!("{dir}/{n}.out")).unwrap_or_default();
        if want.is_empty() {
            // the C++ hung or crashed: ours must at least finish
            let t = std::time::Instant::now();
            let r = std::panic::catch_unwind(|| run_script(&script));
            eprintln!(
                "{n}: C++ gave nothing; Rust {} in {:?}",
                if r.is_ok() { "finished" } else { "PANICKED" },
                t.elapsed()
            );
            assert!(r.is_ok());
            skipped += 1;
            continue;
        }
        let r = std::panic::catch_unwind(|| compare(n, &run_script(&script), &want));
        match r {
            Ok(()) => ok += 1,
            Err(e) => bad.push(
                e.downcast_ref::<String>()
                    .cloned()
                    .unwrap_or_else(|| format!("{n}: panic")),
            ),
        }
    }
    eprintln!("fuzz: {ok} equal, {skipped} skipped, {} differ", bad.len());
    assert!(
        bad.is_empty(),
        "{}",
        bad.iter().take(10).cloned().collect::<Vec<_>>().join("\n")
    );
}

/// Two inputs on which the classic `ReduceList` never finishes (the C++
/// harness was killed after 10 s; its merge, split, merge loop has no
/// cap). The port cuts them off and says so.
#[test]
fn classic_endless_reduce_is_cut_off() {
    for name in ["endless_reduce.loop", "endless_reduce_2.loop"] {
        let script = fs::read_to_string(golden_dir().join(name)).unwrap();
        let t = std::time::Instant::now();
        let out = run_script(&script);
        assert!(out.lines().any(|l| l == "truncated"), "{name}");
        assert!(t.elapsed().as_secs() < 20, "{name} took {:?}", t.elapsed());
    }
}
