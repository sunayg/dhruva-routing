// SPDX-License-Identifier: GPL-3.0-or-later
//! The kept isochrones of each route: beside the routes, in a file of their
//! own.

mod common;

use common::*;
use routing_plugin::fronts::{Front, Fronts, MAX_ROUTE_POINTS, load_switch, save_switch};
use routing_plugin::job::{Summary, run_compute};
use routing_plugin::keep::{Boats, Files, MemFiles};
use routing_plugin::routes::{Found, Routes};
use std::sync::OnceLock;

const FILE: &str = "isochrones.json";

fn summary() -> Summary {
    static SUMMARY: OnceLock<Summary> = OnceLock::new();
    SUMMARY
        .get_or_init(|| {
            let h = FakeHost::uniform_w();
            run_compute(&h, &uniform_w_spec("")).unwrap().summary
        })
        .clone()
}

fn found(found_ms: i64) -> Found {
    let spec = serde_json::from_str(&uniform_w_spec("")).unwrap();
    Found::of(spec, summary(), &Boats::default(), found_ms)
}

fn routes(n: i64) -> Routes {
    let mut r = Routes::default();
    for i in 0..n {
        r.add(found(T0 + i)).unwrap();
    }
    r
}

/// One front of one ring at `lat`.
fn one(lat: f64) -> Vec<Front> {
    vec![vec![vec![[lat, -5.0], [lat, -4.9], [lat, -5.0]]]]
}

/// As much as the plugin writes for a route.
fn full() -> Vec<Front> {
    let ring: Vec<[f64; 2]> = (0..201)
        .map(|i| [-12.3456789, -123.456789 + i as f64 * 1e-3])
        .collect();
    vec![vec![ring; 3]; 13]
}

fn of<'a>(f: &'a Fronts, r: &Routes, i: usize) -> &'a [Front] {
    f.of(&r.all()[i])
}

#[test]
fn what_is_kept_comes_back_rounded() {
    let files = MemFiles::new();
    let r = routes(2);
    let mut f = Fronts::default();
    let a = &r.all()[0];
    f.put(a.letter, a.found_ms, &one(50.123_456_789));
    f.save(&files).unwrap();
    let f = Fronts::load(&files);
    assert_eq!(of(&f, &r, 0), one(50.12346));
    assert!(of(&f, &r, 1).is_empty());
}

#[test]
fn a_replaced_route_does_not_get_the_old_lines() {
    let mut r = routes(2);
    let mut f = Fronts::default();
    for x in r.all() {
        f.put(x.letter, x.found_ms, &one(50.0));
    }
    r.replace('A', found(T0 + 99));
    assert!(of(&f, &r, 0).is_empty(), "before any pruning too");
    f.prune(&r);
    assert!(of(&f, &r, 0).is_empty());
    assert_eq!(of(&f, &r, 1), one(50.0));
}

#[test]
fn removed_cleared_and_other_trips_lines_leave_the_file() {
    let files = MemFiles::new();
    let mut r = routes(2);
    let mut f = Fronts::default();
    for x in r.all() {
        f.put(x.letter, x.found_ms, &one(50.0 + x.found_ms as f64 % 7.0));
    }
    let both = r.clone();
    r.remove('A');
    f.prune(&r);
    f.save(&files).unwrap();
    let kept = Fronts::load(&files);
    assert!(of(&kept, &both, 0).is_empty());
    assert!(!of(&kept, &both, 1).is_empty());
    // a route of another trip starts the list again
    let mut other = found(T0 + 50);
    other.spec.end.lat_deg += 1.0;
    r.keep(other);
    f.prune(&r);
    f.save(&files).unwrap();
    assert!(!files.exists(FILE), "{:?}", files.names());
    r.clear();
    f.put('A', T0, &one(50.0));
    f.prune(&r);
    f.save(&files).unwrap();
    assert!(!files.exists(FILE));
}

#[test]
fn a_bad_file_means_no_lines_and_no_route_is_lost() {
    let files = MemFiles::new();
    let r = routes(1);
    r.save(&files).unwrap();
    let entry = |fronts: &str| format!(r#"[{{"letter":"A","found_ms":{T0},"fronts":{fronts}}}]"#);
    let good = entry("[[[[50.0,-5.0],[50.0,-4.9]]]]");
    files.write(FILE, good.as_bytes()).unwrap();
    assert!(!of(&Fronts::load(&files), &r, 0).is_empty());
    let ring = |n: usize| {
        let p = vec!["[50.0,-5.0]"; n].join(",");
        format!("[{p}]")
    };
    let many_fronts = format!("[{}]", vec![format!("[{}]", ring(2)); 14].join(","));
    let too_many_points = MAX_ROUTE_POINTS / 201 + 1;
    let many_points = format!("[[{}]]", vec![ring(201); too_many_points].join(","));
    let bad = [
        String::new(),
        "{nope".to_string(),
        "{}".to_string(),
        entry("7"),
        entry("[[[[50.0]]]]"),
        entry("[[[[null,-5.0],[50.0,-5.0]]]]"),
        entry("[[[[1e999,-5.0],[50.0,-5.0]]]]"),
        entry("[[[[91.0,-5.0],[50.0,-5.0]]]]"),
        entry("[[[[50.0,181.0],[50.0,-5.0]]]]"),
        entry(&format!("[[{}]]", ring(202))),
        entry(&format!("[[{}]]", ring(1))),
        entry(&many_fronts),
        entry(&many_points),
    ];
    for b in bad {
        files.write(FILE, b.as_bytes()).unwrap();
        let f = Fronts::load(&files);
        assert!(of(&f, &r, 0).is_empty(), "{b:.80}");
        assert_eq!(Routes::load(&files).all().len(), 1);
    }
    files.remove(FILE).unwrap();
    assert!(of(&Fronts::load(&files), &r, 0).is_empty());
}

#[test]
fn one_bad_route_leaves_the_others_their_lines() {
    let files = MemFiles::new();
    let r = routes(2);
    let file = format!(
        r#"[{{"letter":"A","found_ms":{T0},"fronts":7}},
            {{"letter":"B","found_ms":{},"fronts":[[[[50.0,-5.0],[50.0,-4.9]]]]}}]"#,
        T0 + 1
    );
    files.write(FILE, file.as_bytes()).unwrap();
    let f = Fronts::load(&files);
    assert!(of(&f, &r, 0).is_empty());
    assert!(!of(&f, &r, 1).is_empty());
}

#[test]
fn six_routes_with_full_lines_add_little() {
    let files = MemFiles::new();
    let r = routes(6);
    let mut f = Fronts::default();
    for x in r.all() {
        f.put(x.letter, x.found_ms, &full());
    }
    for i in 0..6 {
        let points: usize = of(&f, &r, i).iter().flatten().map(Vec::len).sum();
        assert!(points > 2_000 && points <= MAX_ROUTE_POINTS, "{points}");
    }
    f.save(&files).unwrap();
    let bytes = files.read(FILE).unwrap().len();
    assert!(bytes < 900 << 10, "{bytes}");
    // and all of it reads back
    let back = Fronts::load(&files);
    assert_eq!(of(&back, &r, 5), of(&f, &r, 5));
}

#[test]
fn a_failed_save_is_tried_again() {
    struct Full;
    impl Files for Full {
        fn list(&self) -> Result<Vec<(String, u64)>, String> {
            Ok(Vec::new())
        }
        fn read(&self, _: &str) -> Result<Vec<u8>, String> {
            Err("no".into())
        }
        fn write(&self, _: &str, _: &[u8]) -> Result<(), String> {
            Err("full".into())
        }
        fn remove(&self, _: &str) -> Result<(), String> {
            Err("full".into())
        }
    }
    let mut f = Fronts::default();
    f.put('A', T0, &one(50.0));
    assert!(f.save(&Full).is_err());
    let files = MemFiles::new();
    f.save(&files).unwrap();
    assert!(files.exists(FILE));
}

#[test]
fn the_switch_is_on_at_first_and_remembered() {
    let files = MemFiles::new();
    assert!(load_switch(&files));
    save_switch(&files, false).unwrap();
    assert!(!load_switch(&files));
    save_switch(&files, true).unwrap();
    assert!(load_switch(&files));
    files.write("show-isochrones.json", b"{nope").unwrap();
    assert!(load_switch(&files), "unreadable is on");
}
