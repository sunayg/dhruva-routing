// SPDX-License-Identifier: GPL-3.0-or-later
//! Task A6 tests: ring merging (`IsoRoute`) and its helpers.
//!
//! Part 1 ports the upstream `test/IsoRoute_tests.cpp` cases of
//! weather_routing_pi (v1.15.45.7) that run without OpenCPN. Their
//! expectations are the upstream ones, kept as written (some are
//! "empirical", see the comments there). Cases that call `Propagate`,
//! `PropagateToEnd` and the debug printers (`Print`, `PrintSkip`) are not
//! ported: they belong to Task A5/A7 or print to stdout.
//!
//! Upstream notice for that test file: weather_routing_pi, Copyright (C)
//! 2015 by OpenCPN development team, GPL-2.0-or-later (here under GPL-3.0
//! or later, as upstream's headers allow).
//!
//! Part 2 is the plan's list; part 3 the property test.

use isochrone::geo::LatLon;
use isochrone::merge::{MergeResult, test_intersection_xy, update_state};
use isochrone::reduce::{DEFAULT_MAX_POINTS, ReduceError};
use isochrone::ring::{IsoPoint, Pool, RingError, RouteId, RouteList};

/// A payload that is more than a position, to see it ride along.
#[derive(Clone, Debug, PartialEq)]
struct Tagged {
    lat: f64,
    lon: f64,
    tag: u32,
    copied: bool,
}

impl IsoPoint for Tagged {
    fn lat_deg(&self) -> f64 {
        self.lat
    }
    fn lon_deg(&self) -> f64 {
        self.lon
    }
    fn mark_copied(&mut self) {
        self.copied = true;
    }
}
use proptest::prelude::*;

type P = Pool<LatLon>;

/// What the classic `Position` constructor does to a coordinate.
fn snap(x: f64) -> f64 {
    const EPSILON: f64 = 2e-11;
    EPSILON * libm::round(x / EPSILON)
}

fn ll(lat: f64, lon: f64) -> LatLon {
    LatLon {
        lat_deg: snap(lat),
        lon_deg: snap(lon),
    }
}

/// Points given as `(x = lon, y = lat)`.
fn xy(pts: &[(f64, f64)]) -> Vec<LatLon> {
    pts.iter().map(|&(x, y)| ll(y, x)).collect()
}

/// A square, wound the way a normal (direction 1) region is: clockwise
/// with longitude to the right and latitude up.
fn square(x0: f64, y0: f64, x1: f64, y1: f64) -> Vec<LatLon> {
    xy(&[(x0, y0), (x0, y1), (x1, y1), (x1, y0)])
}

/// Signed area of a ring (shoelace, lon = x, lat = y). Negative: clockwise.
fn signed_area(coords: &[(f64, f64)]) -> f64 {
    let n = coords.len();
    let mut a = 0.0;
    for i in 0..n {
        let (la1, lo1) = coords[i];
        let (la2, lo2) = coords[(i + 1) % n];
        a += lo1 * la2 - lo2 * la1;
    }
    a / 2.0
}

fn ring_area(pool: &P, r: RouteId) -> f64 {
    signed_area(&pool.ring_coords(r)).abs()
}

/// Area of a ring minus the holes (children).
fn region_area(pool: &P, r: RouteId) -> f64 {
    ring_area(pool, r)
        - pool
            .children(r)
            .iter()
            .map(|&c| ring_area(pool, c))
            .sum::<f64>()
}

fn total_area(pool: &P, rl: &RouteList) -> f64 {
    rl.iter().map(|&r| region_area(pool, r)).sum()
}

// ===================================================== part 1: upstream ===

/// The upstream fixture: sequences of points (i, i*i), (i+1, -(i*i+1)),
/// a zigzag, as (lat, lon); the second ring is a child of the first.
struct Fixture {
    pool: P,
    a: RouteId,
    b: RouteId,
    /// position `i` of ring A (`m_position[i]`)
    pos: Vec<(f64, f64)>,
}

const COUNT: usize = 8;

fn fixture() -> Fixture {
    let mut p0 = Vec::new();
    let mut p1 = Vec::new();
    for i in (0..COUNT).step_by(2) {
        let f = i as f64;
        p0.push(ll(f, f * f));
        p0.push(ll(f + 1.0, -(f * f + 1.0)));
        p1.push(ll(f + 1.0, f * f + 1.0));
        p1.push(ll(f + 2.0, -(f * f + 2.0)));
    }
    let pos: Vec<(f64, f64)> = p0.iter().map(|p| (p.lat_deg, p.lon_deg)).collect();
    let mut pool = P::new();
    let a = pool.add_ring(p0, 1).unwrap();
    let b = pool.add_ring(p1, 1).unwrap();
    pool.add_child(a, b);
    Fixture { pool, a, b, pos }
}

#[test]
fn upstream_constructor() {
    let f = fixture();
    assert!(f.pool.skip_head(f.a).is_some());
    assert_eq!(f.pool.direction(f.a), 1);
    assert!(f.pool.parent(f.a).is_none());
    assert!(!f.pool.children(f.a).is_empty());
    assert!(f.pool.parent(f.b).is_some());
    assert!(f.pool.children(f.b).is_empty());
}

#[test]
fn upstream_copy_constructor() {
    let mut f = fixture();
    let c = f.pool.copy_route(f.a, None).unwrap();
    assert!(f.pool.skip_head(c).is_some());
    assert_eq!(f.pool.direction(c), f.pool.direction(f.a));
    assert!(f.pool.parent(c).is_none());
    assert!(f.pool.children(c).is_empty());
    assert_eq!(f.pool.ring_coords(c), f.pool.ring_coords(f.a));
    assert_eq!(f.pool.skip_entries(c), f.pool.skip_entries(f.a));
}

#[test]
fn upstream_closest_position_basic() {
    let f = fixture();
    // exact coordinates of an existing position give that position
    let (p, _) = f
        .pool
        .closest_position(f.a, f.pos[0].0, f.pos[0].1)
        .unwrap();
    assert_eq!((f.pool.lat_deg(p), f.pool.lon_deg(p)), f.pos[0]);
    // the point (4, 16) is the closest to (10, 10)
    let (p, _) = f.pool.closest_position(f.a, 10.0, 10.0).unwrap();
    assert_eq!((f.pool.lat_deg(p), f.pool.lon_deg(p)), f.pos[4]);
}

#[test]
fn upstream_completely_contained_basic() {
    let f = fixture();
    assert!(!f.pool.completely_contained(f.a, f.a));
}

#[test]
fn upstream_contains_route_basic() {
    let f = fixture();
    assert!(!f.pool.contains_route(f.a, f.a));
}

#[test]
fn upstream_find_iso_route_bounds_basic() {
    let mut f = fixture();
    let b = f.pool.find_bounds(f.a).unwrap();
    assert_eq!(b[0], f.pos[COUNT - 1].1); // min lon
    assert_eq!(b[1], f.pos[COUNT - 2].1); // max lon
    assert_eq!(b[2], f.pos[0].0); // min lat
    assert_eq!(b[3], f.pos[COUNT - 1].0); // max lat
}

#[test]
fn upstream_reduce_close_points_basic() {
    let mut f = fixture();
    f.pool.reduce_close_points(f.a);
    assert_eq!(f.pool.count(f.a), COUNT); // no points removed
}

#[test]
fn upstream_remove_position_basic() {
    let mut f = fixture();
    let head = f.pool.skip_head(f.a).unwrap();
    let pts = f.pool.ring_points(f.a);
    let to_remove = pts[0];
    let (lat, lon) = (f.pool.lat_deg(to_remove), f.pool.lon_deg(to_remove));
    assert_eq!((lat, lon), f.pos[0]);
    f.pool.remove_position(f.a, head, to_remove);
    assert_eq!(f.pool.count(f.a), COUNT - 1);
    let (closest, _) = f.pool.closest_position(f.a, lat, lon).unwrap();
    assert_ne!(closest, to_remove);
}

#[test]
fn upstream_update_statistics_basic() {
    let f = fixture();
    let initial_routes = f.pool.count(f.a);
    let initial_inv = initial_routes - 1;
    let initial_skip = f.pool.skip_count(f.a);
    let initial_positions = COUNT;
    let (mut routes, mut inv, mut skip, mut positions) =
        (initial_routes, initial_inv, initial_inv, initial_positions);
    f.pool
        .update_statistics(f.a, &mut routes, &mut inv, &mut skip, &mut positions);
    assert_eq!(routes, initial_routes + 2);
    assert_eq!(inv, initial_inv + 1);
    assert_eq!(skip, initial_skip * 3 - 1);
    assert_eq!(positions, initial_positions * 3);
}

#[test]
fn upstream_normalize_basic() {
    // Upstream passes the route and its own child to Normalize. Here the
    // second ring is a copy that is nobody's child (the classic code then
    // deletes a ring its parent still lists).
    let mut f = fixture();
    let b2 = f.pool.copy_route(f.b, None).unwrap();
    let rl = f.pool.normalize_pair(f.a, b2, 0, false);
    let rl = rl.expect("Normalize returned true");
    assert!(!rl.is_empty());
}

#[test]
fn upstream_skip_count_and_count_basic() {
    let f = fixture();
    assert_eq!(f.pool.skip_count(f.a), COUNT);
    assert_eq!(f.pool.count(f.a), COUNT);
}

#[test]
fn upstream_minimize_lat_basic() {
    let mut f = fixture();
    let head = f.pool.skip_head(f.a).unwrap();
    let lat_of = |pool: &P, s| {
        let _ = s;
        pool.lat_deg(pool.ring_points(f.a)[0])
    };
    let initial = lat_of(&f.pool, head);
    f.pool.minimize_lat(f.a);
    assert!(lat_of(&f.pool, head) <= initial);
}

#[test]
fn upstream_intersection_count_inside_and_outside() {
    let f = fixture();
    // inside the test polygon: odd; outside: even
    assert_eq!(f.pool.intersection_count(f.a, snap(0.1), snap(-0.2)) % 2, 1);
    assert_eq!(f.pool.intersection_count(f.a, 100.0, 100.0) % 2, 0);
}

// Upstream: "The tests below are empirical, based on the current behavior
// of the ray casting algorithm used."
#[test]
fn upstream_intersection_count_vertices() {
    let f = fixture();
    let result = [0, 1, 0, 1, 0, 1, 0, 0];
    for i in 0..COUNT {
        assert_eq!(
            f.pool.intersection_count(f.a, f.pos[i].0, f.pos[i].1) % 2,
            result[i],
            "vertex {i}"
        );
    }
}

#[test]
fn upstream_intersection_count_boundaries() {
    let f = fixture();
    let result = [0, 1, 0, 1, 0, 1, 0, 1];
    for i in 0..COUNT {
        let (a, b) = (f.pos[i], f.pos[(i + 1) % COUNT]);
        let (lat, lon) = (snap(a.0 + (b.0 - a.0) / 2.0), snap(a.1 + (b.1 - a.1) / 2.0));
        assert_eq!(
            f.pool.intersection_count(f.a, lat, lon) % 2,
            result[i],
            "edge {i}"
        );
    }
}

#[test]
fn upstream_contains_inside_and_outside() {
    let f = fixture();
    assert_eq!(f.pool.contains(f.a, snap(0.1), snap(-0.2), true), 1);
    // upstream calls this one "outside" and expects it to be inside
    assert_eq!(f.pool.contains(f.a, snap(2.0), snap(3.0), true), 1);
}

#[test]
fn upstream_contains_boundary_points() {
    // Upstream's helper builds `Position(p1.lon + .., p1.lat + ..)`: the
    // arguments are swapped (latitude first). Kept.
    let f = fixture();
    let mid = |a: (f64, f64), b: (f64, f64)| {
        (snap(a.1 + (b.1 - a.1) / 2.0), snap(a.0 + (b.0 - a.0) / 2.0))
    };
    let edges = [(0, 1), (1, 2), (2, 0)];
    let inside = [0, 1, 1];
    for (k, (s, e)) in edges.into_iter().enumerate() {
        let (lat, lon) = mid(f.pos[s], f.pos[e]);
        assert_eq!(
            f.pool.contains(f.a, lat, lon, true),
            inside[k],
            "edge {s}->{e}"
        );
    }
}

// ================================================ the C++ macro tables ===

fn golden(name: &str) -> String {
    std::fs::read_to_string(format!(
        "{}/tests/golden_isoroute/{name}",
        env!("CARGO_MANIFEST_DIR")
    ))
    .unwrap()
}

#[test]
fn update_state_matches_the_classic_macro_for_every_state_and_place() {
    let xs = [5.0, 10.0, 15.0, 20.0, 25.0];
    let ys = [50.0, 100.0, 150.0, 200.0, 250.0];
    let bounds = [10.0, 20.0, 100.0, 200.0];
    let text = golden("updtable.out");
    let mut lines = text.lines();
    let mut n = 0;
    for st in (0..=32).step_by(4) {
        for q in 0..4 {
            for (xi, &x) in xs.iter().enumerate() {
                for (yi, &y) in ys.iter().enumerate() {
                    let mut state = st;
                    let skip = update_state(&mut state, q, x, y, &bounds);
                    let want = format!("upd {st} {q} {xi} {yi} -> {} {state}", skip as i32);
                    assert_eq!(lines.next().unwrap(), want);
                    n += 1;
                }
            }
        }
    }
    assert_eq!(n, 9 * 4 * 25);
    assert!(lines.next().is_none());
}

#[test]
fn segment_test_matches_the_classic_code_on_a_grid_and_near_misses() {
    // `inttable.out`: one result per line for every segment pair on the
    // 4^8 integer grid (a outermost, h innermost: the inputs are the
    // loop indices), then `intf` lines with their own inputs.
    let text = golden("inttable.out");
    let mut lines = text.lines();
    let mut n = 0;
    for a in 0..4 {
        for b in 0..4 {
            for c in 0..4 {
                for d in 0..4 {
                    for e in 0..4 {
                        for f in 0..4 {
                            for g in 0..4 {
                                for h in 0..4 {
                                    let want: i32 = lines.next().unwrap().parse().unwrap();
                                    let got = test_intersection_xy(
                                        a as f64, b as f64, c as f64, d as f64, e as f64, f as f64,
                                        g as f64, h as f64,
                                    );
                                    assert_eq!(got, want, "grid {a} {b} {c} {d} {e} {f} {g} {h}");
                                    n += 1;
                                }
                            }
                        }
                    }
                }
            }
        }
    }
    assert_eq!(n, 65_536);
    let mut near = 0;
    for line in lines {
        let t: Vec<&str> = line.split_whitespace().collect();
        assert_eq!(t[0], "intf");
        let v: Vec<f64> = t[1..9].iter().map(|x| x.parse().unwrap()).collect();
        let want: i32 = t[10].parse().unwrap();
        let got = test_intersection_xy(v[0], v[1], v[2], v[3], v[4], v[5], v[6], v[7]);
        assert_eq!(got, want, "{line}");
        near += 1;
    }
    assert!(near >= 30);
}

// ======================================================= part 2: the plan ==

#[test]
fn two_overlapping_squares_union() {
    let mut pool = P::new();
    let a = pool.add_ring(square(0.0, 0.0, 2.0, 2.0), 1).unwrap();
    let b = pool.add_ring(square(1.0, 1.0, 3.0, 3.0), 1).unwrap();
    let MergeResult::Merged(rl) = pool.merge(a, b, false) else {
        panic!("expected a merge")
    };
    assert_eq!(rl.len(), 1);
    let r = rl[0];
    assert_eq!(pool.direction(r), 1);
    assert_eq!(pool.count(r), 6);
    // The classic merge joins existing vertices: it does not add the
    // crossing points (1,2) and (2,1), so the corners are cut the other
    // way and the area is 8, not 7 (C++ gives the same ring).
    assert!((ring_area(&pool, r) - 8.0).abs() < 1e-9);
    // the inputs are consumed
    assert!(!pool.is_live(a) || !pool.is_live(b));
}

#[test]
fn disjoint_rings_stay_two() {
    let mut pool = P::new();
    let a = pool.add_ring(square(0.0, 0.0, 2.0, 2.0), 1).unwrap();
    let b = pool.add_ring(square(5.0, 5.0, 7.0, 7.0), 1).unwrap();
    assert_eq!(pool.merge(a, b, false), MergeResult::Unmerged);
    assert!(pool.is_live(a) && pool.is_live(b));
    let red = pool
        .reduce_list([a, b].into_iter().collect(), false, &mut || false)
        .unwrap();
    assert_eq!(red.routes.len(), 2);
    assert!(!red.truncated);
    assert!((ring_area(&pool, red.routes[0]) - 4.0).abs() < 1e-9);
    assert!((ring_area(&pool, red.routes[1]) - 4.0).abs() < 1e-9);
    // a ring that lies right inside the other is absorbed
    let c = pool.add_ring(square(0.5, 0.5, 1.0, 1.0), 1).unwrap();
    assert!(matches!(
        pool.merge(red.routes[0], c, false),
        MergeResult::Merged(_)
    ));
}

/// Six overlapping circles round an island: the union has a hole where
/// the island is.
fn island_circles(pool: &mut P) -> RouteList {
    let mut rl = RouteList::new();
    for k in 0..6 {
        let ang = 2.0 * std::f64::consts::PI * k as f64 / 6.0;
        let (cx, cy) = (2.5 * libm::cos(ang), 2.5 * libm::sin(ang));
        let phase = 0.05 * k as f64;
        let mut pts = Vec::new();
        // clockwise: angle going down
        for i in 0..36 {
            let t = phase - 2.0 * std::f64::consts::PI * i as f64 / 36.0;
            pts.push(ll(cy + 1.6 * libm::sin(t), cx + 1.6 * libm::cos(t)));
        }
        rl.push_back(pool.add_ring(pts, 1).unwrap());
    }
    rl
}

#[test]
fn ring_round_an_island_gets_a_hole_when_inverted_regions_on() {
    let mut pool = P::new();
    let rl = island_circles(&mut pool);
    let red = pool.reduce_list(rl, true, &mut || false).unwrap();
    assert_eq!(red.routes.len(), 1);
    let r = red.routes[0];
    assert_eq!(pool.direction(r), 1);
    let kids = pool.children(r);
    assert_eq!(kids.len(), 1, "one hole");
    let hole = kids[0];
    assert_eq!(pool.direction(hole), -1);
    assert_eq!(pool.parent(hole), Some(r));
    assert!(pool.count(hole) >= 24);
    // the island is outside the region, the sea round it inside
    assert_eq!(pool.contains(r, 0.0, 0.0, true), 0);
    assert_eq!(pool.contains(r, 0.0, 0.0, false), 1);
    assert_eq!(pool.contains(r, 0.0, 2.5, true), 1);
    assert!(region_area(&pool, r) < ring_area(&pool, r));
}

#[test]
fn hole_dropped_when_off() {
    let mut pool = P::new();
    let rl = island_circles(&mut pool);
    let red = pool.reduce_list(rl, false, &mut || false).unwrap();
    assert_eq!(red.routes.len(), 1);
    let r = red.routes[0];
    assert!(pool.children(r).is_empty());
    assert_eq!(
        pool.contains(r, 0.0, 0.0, true),
        1,
        "the island is filled in"
    );
}

/// No two segments of the ring that are not neighbours cross each other.
fn is_simple(coords: &[(f64, f64)]) -> bool {
    let n = coords.len();
    for i in 0..n {
        let (a1, a2) = (coords[i], coords[(i + 1) % n]);
        for j in (i + 1)..n {
            if j == i + 1 || (i == 0 && j == n - 1) {
                continue;
            }
            let (b1, b2) = (coords[j], coords[(j + 1) % n]);
            let r = test_intersection_xy(a1.1, a1.0, a2.1, a2.0, b1.1, b1.0, b2.1, b2.0);
            if r == 1 || r == -1 {
                return false;
            }
        }
    }
    true
}

#[test]
fn self_crossing_ring_normalised() {
    // a bow tie
    for inverted in [false, true] {
        let mut pool = P::new();
        let a = pool
            .add_ring(xy(&[(0.0, 0.0), (2.0, 2.0), (2.0, 0.0), (0.0, 2.0)]), 1)
            .unwrap();
        let rl = pool.normalize_ring(a, 0, inverted);
        assert!(!rl.is_empty());
        for &r in &rl {
            assert_eq!(pool.direction(r), 1);
            assert!(is_simple(&pool.ring_coords(r)));
        }
    }
    // a square with a pigtail loop on its top edge
    let pig = [
        (0.0, 0.0),
        (0.0, 4.0),
        (1.5, 4.0),
        (2.5, 5.0),
        (2.5, 3.5),
        (1.8, 4.8),
        (4.0, 4.0),
        (4.0, 0.0),
    ];
    for inverted in [false, true] {
        let mut pool = P::new();
        let a = pool.add_ring(xy(&pig), 1).unwrap();
        assert!(!is_simple(&pool.ring_coords(a)));
        let rl = pool.normalize_ring(a, 0, inverted);
        assert!(!rl.is_empty());
        for &r in &rl {
            assert!(is_simple(&pool.ring_coords(r)));
        }
    }
}

fn circle(pool: &mut P, cx: f64, cy: f64, rad: f64, n: usize, phase: f64) -> RouteId {
    let pts: Vec<LatLon> = (0..n)
        .map(|i| {
            let t = phase - 2.0 * std::f64::consts::PI * i as f64 / n as f64;
            ll(cy + rad * libm::sin(t), cx + rad * libm::cos(t))
        })
        .collect();
    pool.add_ring(pts, 1).unwrap()
}

#[test]
fn merge_order_does_not_change_area_more_than_1e_9() {
    // Three circles, and four of them; every order.
    fn perms(n: usize) -> Vec<Vec<usize>> {
        if n == 1 {
            return vec![vec![0]];
        }
        let mut out = Vec::new();
        for p in perms(n - 1) {
            for i in 0..n {
                let mut q = p.clone();
                q.insert(i, n - 1);
                out.push(q);
            }
        }
        out
    }
    let spec = [
        (0.0, 0.0, 2.0, 40, 0.1),
        (1.5, 0.5, 2.0, 40, 0.3),
        (0.5, 1.8, 2.0, 40, 0.2),
        (-1.2, 1.0, 1.7, 36, 0.4),
    ];
    for m in [3usize, 4] {
        let mut areas = Vec::new();
        for order in perms(m) {
            let mut pool = P::new();
            let ids: Vec<RouteId> = spec[..m]
                .iter()
                .map(|&(x, y, r, n, ph)| circle(&mut pool, x, y, r, n, ph))
                .collect();
            let list: RouteList = order.iter().map(|&i| ids[i]).collect();
            let red = pool.reduce_list(list, false, &mut || false).unwrap();
            assert_eq!(red.routes.len(), 1);
            areas.push(total_area(&pool, &red.routes));
        }
        let (lo, hi) = areas
            .iter()
            .fold((f64::MAX, f64::MIN), |(l, h), &a| (l.min(a), h.max(a)));
        assert!(hi - lo < 1e-9, "{m} circles: areas differ by {}", hi - lo);
    }
}

#[test]
fn cap_thins_evenly() {
    let mut pool = P::new();
    let n = 12_000;
    let r = circle(&mut pool, 0.0, 0.0, 3.0, n, 0.0);
    let before: Vec<(f64, f64)> = pool.ring_coords(r);
    let rl: RouteList = [r].into_iter().collect();
    let t = pool.thin_to_max_points(&rl, DEFAULT_MAX_POINTS);
    assert_eq!(t.before, n);
    assert_eq!(t.after, DEFAULT_MAX_POINTS);
    assert_eq!(pool.count(r), DEFAULT_MAX_POINTS);
    // every kept point was in the ring, in the same order, and the gaps
    // (in points) differ by at most one
    let after = pool.ring_coords(r);
    let first = before.iter().position(|&c| c == after[0]).unwrap();
    let mut idx = Vec::new();
    for c in &after {
        idx.push(before.iter().position(|b| b == c).unwrap());
    }
    let _ = first;
    let k = idx.len();
    let mut gaps: Vec<usize> = (0..k)
        .map(|i| (idx[(i + 1) % k] + n - idx[i]) % n)
        .collect();
    gaps.sort();
    assert!(
        gaps[k - 1] - gaps[0] <= 1,
        "gaps {}..{}",
        gaps[0],
        gaps[k - 1]
    );
    assert_eq!(gaps.iter().sum::<usize>(), n);
    // the skip list is whole: the ring still merges
    let c2 = circle(&mut pool, 2.0, 0.0, 3.0, 400, 0.0);
    assert!(matches!(pool.merge(r, c2, false), MergeResult::Merged(_)));
}

#[test]
fn cap_spreads_over_rings_and_holes_and_keeps_three_points() {
    let mut pool = P::new();
    let big = circle(&mut pool, 0.0, 0.0, 3.0, 900, 0.0);
    let hole = circle(&mut pool, 0.0, 0.0, 1.0, 300, 0.0);
    pool.add_child(big, hole);
    let tiny = pool.add_ring(square(10.0, 10.0, 11.0, 11.0), 1).unwrap();
    let rl: RouteList = [big, tiny].into_iter().collect();
    let t = pool.thin_to_max_points(&rl, 600);
    assert_eq!(t.before, 1204);
    assert!(pool.count(big) <= 450 && pool.count(big) >= 440);
    assert!(pool.count(hole) <= 150 && pool.count(hole) >= 145);
    assert_eq!(pool.count(tiny), 4, "a small ring is not thinned");
    // under the cap: nothing happens
    let t = pool.thin_to_max_points(&rl, 5_000);
    assert_eq!(t.before, t.after);
}

// ----------------------------------------------- refusing bad input --------

#[test]
fn bad_input_is_refused_not_a_panic() {
    let mut pool = P::new();
    let bad = [
        ll(0.0, 0.0),
        ll(0.0, 1.0),
        LatLon {
            lat_deg: f64::NAN,
            lon_deg: 1.0,
        },
    ];
    assert_eq!(pool.add_ring(bad, 1), Err(RingError::NotFinite));
    let inf = [
        ll(0.0, 0.0),
        ll(0.0, 1.0),
        LatLon {
            lat_deg: 1.0,
            lon_deg: f64::INFINITY,
        },
    ];
    assert_eq!(pool.add_ring(inf, 1), Err(RingError::NotFinite));
    assert_eq!(
        pool.add_ring([ll(0.0, 0.0), ll(1.0, 1.0)], 1),
        Err(RingError::TooFewPoints)
    );
    assert_eq!(
        pool.add_ring(square(0.0, 0.0, 1.0, 1.0), 0),
        Err(RingError::BadDirection)
    );
    assert_eq!(
        pool.live_points(),
        0,
        "a refused ring leaves nothing behind"
    );
}

#[test]
fn degenerate_rings_do_not_panic() {
    // zero area (all on one line), all the same point, duplicates,
    // collinear runs, a spike
    let shapes: Vec<Vec<LatLon>> = vec![
        xy(&[(0.0, 0.0), (1.0, 0.0), (2.0, 0.0), (3.0, 0.0)]),
        xy(&[(1.0, 1.0), (1.0, 1.0), (1.0, 1.0)]),
        xy(&[
            (0.0, 0.0),
            (0.0, 0.0),
            (2.0, 0.0),
            (2.0, 2.0),
            (2.0, 2.0),
            (0.0, 2.0),
        ]),
        xy(&[
            (0.0, 0.0),
            (0.0, 1.0),
            (0.0, 2.0),
            (1.0, 2.0),
            (2.0, 2.0),
            (2.0, 1.0),
            (2.0, 0.0),
            (1.0, 0.0),
        ]),
        xy(&[
            (0.0, 0.0),
            (0.0, 2.0),
            (1.0, 5.0),
            (0.0, 2.0),
            (2.0, 2.0),
            (2.0, 0.0),
        ]),
        xy(&[(0.0, 0.0), (1e-12, 0.0), (0.0, 1e-12)]),
    ];
    for inv in [false, true] {
        for a in &shapes {
            for b in &shapes {
                let mut pool = P::new();
                let ra = pool.add_ring(a.clone(), 1).unwrap();
                let rb = pool.add_ring(b.clone(), 1).unwrap();
                let _ = pool.merge(ra, rb, inv);
            }
            let mut pool = P::new();
            let ra = pool.add_ring(a.clone(), 1).unwrap();
            let rl = pool.normalize_ring(ra, 0, inv);
            for r in rl {
                pool.reduce_close_points(r);
            }
        }
    }
    // two inverted rings are not merged (the classic code exits)
    let mut pool = P::new();
    let a = pool.add_ring(square(0.0, 0.0, 2.0, 2.0), -1).unwrap();
    let b = pool.add_ring(square(1.0, 1.0, 3.0, 3.0), -1).unwrap();
    assert_eq!(pool.merge(a, b, true), MergeResult::Unmerged);
}

#[test]
fn reduce_list_stops_when_asked() {
    let mut pool = P::new();
    let a = pool.add_ring(square(0.0, 0.0, 2.0, 2.0), 1).unwrap();
    let b = pool.add_ring(square(1.0, 1.0, 3.0, 3.0), 1).unwrap();
    let before = pool.live_points();
    assert_eq!(before, 8);
    let r = pool.reduce_list([a, b].into_iter().collect(), false, &mut || true);
    assert_eq!(r, Err(ReduceError::Aborted));
    assert_eq!(
        pool.live_points(),
        0,
        "everything the reduction held is freed"
    );
}

#[test]
fn extract_moves_rings_into_a_fresh_pool() {
    let mut pool = P::new();
    let rl = island_circles(&mut pool);
    let red = pool.reduce_list(rl, true, &mut || false).unwrap();
    assert!(pool.live_points() < pool.count_slots());
    let ex = pool.extract(&red.routes.iter().copied().collect::<Vec<_>>());
    let (fresh, ids) = (ex.pool, ex.routes);
    assert_eq!(ids.len(), 1);
    assert_eq!(fresh.ring_coords(ids[0]), pool.ring_coords(red.routes[0]));
    assert_eq!(fresh.skip_entries(ids[0]), pool.skip_entries(red.routes[0]));
    assert_eq!(fresh.children(ids[0]).len(), 1);
    assert_eq!(fresh.count_slots(), fresh.live_points());
}

// ================================================ part 3: property test ===

/// A star-shaped ring round `(cx, cy)`: angles sorted, so it is simple.
/// Points on a 1e-3 grid, clockwise. `spiky`: radii anywhere in 1..3 (a
/// jagged outline); otherwise a smooth blob like a real isochrone (a
/// radius of 2 to 3 that changes slowly with the angle).
fn star_strategy(spiky: bool) -> impl Strategy<Value = Vec<(f64, f64)>> {
    (
        -1.5f64..1.5,
        -1.5f64..1.5,
        0.0f64..std::f64::consts::TAU,
        0.0f64..0.5,
        1u32..4,
        proptest::collection::vec((0.0f64..1.0, 1.0f64..3.0), 12..40),
    )
        .prop_map(move |(cx, cy, phase, amp, lobes, v)| {
            let n = v.len();
            let mut pts: Vec<(f64, f64)> = Vec::new();
            for (i, (jit, rnd)) in v.into_iter().enumerate() {
                // distinct, increasing angles; clockwise: the angle goes down
                let t = (i as f64 + 0.4 * jit) / n as f64 * 2.0 * std::f64::consts::PI;
                let r = if spiky {
                    rnd
                } else {
                    2.5 + amp * libm::sin(lobes as f64 * t + phase)
                };
                let ang = -t;
                let (x, y) = (cx + r * libm::cos(ang), cy + r * libm::sin(ang));
                pts.push(((x * 1000.0).round() / 1000.0, (y * 1000.0).round() / 1000.0));
            }
            pts
        })
}

/// Distance from a point to a segment (all as (lat, lon)).
fn dist_to_segment(p: (f64, f64), a: (f64, f64), b: (f64, f64)) -> f64 {
    let (dx, dy) = (b.0 - a.0, b.1 - a.1);
    let l2 = dx * dx + dy * dy;
    let t = if l2 == 0.0 {
        0.0
    } else {
        (((p.0 - a.0) * dx + (p.1 - a.1) * dy) / l2).clamp(0.0, 1.0)
    };
    let (qx, qy) = (a.0 + t * dx, a.1 + t * dy);
    ((p.0 - qx).powi(2) + (p.1 - qy).powi(2)).sqrt()
}

/// Independent point-in-polygon (even-odd) with a margin: inside, or
/// within `tol` of the boundary.
fn inside_or_on(coords: &[(f64, f64)], p: (f64, f64), tol: f64) -> bool {
    let n = coords.len();
    let mut inside = false;
    let mut near = false;
    for i in 0..n {
        let (a, b) = (coords[i], coords[(i + 1) % n]);
        if dist_to_segment(p, a, b) <= tol {
            near = true;
        }
        if (a.1 > p.1) != (b.1 > p.1) {
            let x = a.0 + (p.1 - a.1) / (b.1 - a.1) * (b.0 - a.0);
            if p.0 < x {
                inside = !inside;
            }
        }
    }
    inside || near
}

/// The failing case as a harness script (run it with the classic code
/// first: if the C++ loses the point too, it is classic behaviour).
fn script_for(a: &[(f64, f64)], b: &[(f64, f64)], inverted: bool) -> String {
    let mut s = String::new();
    for (name, pts) in [("A", a), ("B", b)] {
        s += &format!("ring {name} 1 {}\n", pts.len());
        for (x, y) in pts {
            s += &format!("{y:?} {x:?}\n");
        }
    }
    s + &format!("merge A B {}\n", inverted as i32)
}

/// Reduce two rings the way a run does (`ReduceList`): the outer rings
/// that remain. One `merge` can leave a second ring (the overlap) that
/// the next round of `reduce_list` then absorbs.
fn merged_outlines(pool: &mut P, ra: RouteId, rb: RouteId, inverted: bool) -> RouteList {
    let red = pool
        .reduce_list([ra, rb].into_iter().collect(), inverted, &mut || false)
        .unwrap();
    assert!(!red.truncated);
    red.routes
}

proptest! {
    #![proptest_config(ProptestConfig { cases: 500, failure_persistence: None, ..ProptestConfig::default() })]

    /// Any two star-shaped rings, however jagged: the union is at least as
    /// big as each.
    #[test]
    fn merged_area_is_at_least_each_input(a in star_strategy(true), b in star_strategy(true), inverted in any::<bool>()) {
        let mut pool = P::new();
        let ra = pool.add_ring(xy(&a), 1).unwrap();
        let rb = pool.add_ring(xy(&b), 1).unwrap();
        let (area_a, area_b) = (ring_area(&pool, ra), ring_area(&pool, rb));
        let result = merged_outlines(&mut pool, ra, rb, inverted);
        let outline: f64 = result.iter().map(|&r| ring_area(&pool, r)).sum();
        prop_assert!(outline >= area_a - 1e-9, "area {} < input {}\n{}", outline, area_a, script_for(&a, &b, inverted));
        prop_assert!(outline >= area_b - 1e-9, "area {} < input {}\n{}", outline, area_b, script_for(&a, &b, inverted));
    }

    /// Smooth blobs like real isochrones: the area, and every point of
    /// both inputs is inside the result or on its edge. (Not for jagged
    /// stars: the classic merge can lose a spike's tip, and the C++ does
    /// too; see PORTING.md.)
    #[test]
    fn merged_result_covers_both_inputs(a in star_strategy(false), b in star_strategy(false), inverted in any::<bool>()) {
        let mut pool = P::new();
        let ra = pool.add_ring(xy(&a), 1).unwrap();
        let rb = pool.add_ring(xy(&b), 1).unwrap();
        let (area_a, area_b) = (ring_area(&pool, ra), ring_area(&pool, rb));
        let pa = pool.ring_coords(ra);
        let pb = pool.ring_coords(rb);
        let result = merged_outlines(&mut pool, ra, rb, inverted);
        let outline: f64 = result.iter().map(|&r| ring_area(&pool, r)).sum();
        prop_assert!(outline >= area_a - 1e-9);
        prop_assert!(outline >= area_b - 1e-9);
        let rings: Vec<Vec<(f64, f64)>> = result.iter().map(|&r| pool.ring_coords(r)).collect();
        for p in pa.iter().chain(pb.iter()) {
            prop_assert!(
                rings.iter().any(|c| inside_or_on(c, *p, 1e-4)),
                "point {:?} lost; script:\n{}", p, script_for(&a, &b, inverted)
            );
        }
    }
}

#[test]
fn payload_rides_along_and_copies_are_marked() {
    let mk = |pts: &[(f64, f64)], base: u32| -> Vec<Tagged> {
        pts.iter()
            .enumerate()
            .map(|(i, &(x, y))| Tagged {
                lat: snap(y),
                lon: snap(x),
                tag: base + i as u32,
                copied: false,
            })
            .collect()
    };
    let a_xy = [(0.0, 0.0), (0.0, 2.0), (2.0, 2.0), (2.0, 0.0)];
    let b_xy = [(1.0, 1.0), (1.0, 3.0), (3.0, 3.0), (3.0, 1.0)];
    let mut pool: Pool<Tagged> = Pool::new();
    let a = pool.add_ring(mk(&a_xy, 100), 1).unwrap();
    let b = pool.add_ring(mk(&b_xy, 200), 1).unwrap();
    // a copy marks its points, the original does not
    let c = pool.copy_route(a, None).unwrap();
    assert!(
        pool.ring_points(c)
            .iter()
            .all(|&p| pool.payload(p).unwrap().copied)
    );
    assert!(
        pool.ring_points(a)
            .iter()
            .all(|&p| !pool.payload(p).unwrap().copied)
    );
    let MergeResult::Merged(rl) = pool.merge(a, b, false) else {
        panic!("no merge")
    };
    // every point of the result carries the tag of the input point it was
    let all: Vec<(f64, f64, u32)> = a_xy
        .iter()
        .enumerate()
        .map(|(i, &(x, y))| (snap(y), snap(x), 100 + i as u32))
        .chain(
            b_xy.iter()
                .enumerate()
                .map(|(i, &(x, y))| (snap(y), snap(x), 200 + i as u32)),
        )
        .collect();
    for &r in &rl {
        for p in pool.ring_points(r) {
            let d = pool.payload(p).unwrap();
            assert!(all.contains(&(d.lat, d.lon, d.tag)), "{d:?}");
            assert_eq!((pool.lat_deg(p), pool.lon_deg(p)), (d.lat, d.lon));
        }
    }
}

#[test]
fn big_rings_merge_in_reasonable_work() {
    // two rings of 5,000 points each (the default cap), overlapping
    let mut pool = P::new();
    let a = circle(&mut pool, 0.0, 0.0, 3.0, 5_000, 0.0);
    let b = circle(&mut pool, 2.0, 1.0, 3.0, 5_000, 0.001);
    let area_a = ring_area(&pool, a);
    let red = pool
        .reduce_list([a, b].into_iter().collect(), false, &mut || false)
        .unwrap();
    assert_eq!(red.routes.len(), 1);
    assert!(ring_area(&pool, red.routes[0]) > area_a * 1.3);
    assert!(pool.count(red.routes[0]) < 10_000);
}
