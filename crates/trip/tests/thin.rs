// SPDX-License-Identifier: GPL-3.0-or-later
//! Thinning: isochrones of finished legs, and the draft route.

mod support;

use isochrone::hazards::{CheckOptions, Hazards, Segment, SegmentCheck, SegmentClass};
use isochrone::result::{Isochrone, Ring};
use support::*;
use trip::thin::{MAX_ISOCHRONE_POINTS, ThinPoint, thin_isochrone, thin_route, thin_route_checked};

fn ring(n: usize, inverted: bool, parent: Option<usize>) -> Ring {
    Ring {
        inverted,
        parent,
        points: (0..n).map(|i| ll(50.0 + i as f64 * 1e-4, -5.0)).collect(),
        nodes: (0..n as u32).collect(),
    }
}

#[test]
fn isochrone_thinned_to_500_points_keeps_rings_and_nodes_in_step() {
    let iso = Isochrone {
        time_ms: T0,
        delta_s: 3600.0,
        rings: vec![
            ring(3000, false, None),
            ring(900, true, Some(0)),
            ring(5, false, None),
        ],
    };
    let t = thin_isochrone(&iso, MAX_ISOCHRONE_POINTS);
    let total: usize = t.rings.iter().map(|r| r.points.len()).sum();
    assert!(total <= 500, "{total}");
    assert_eq!(t.rings.len(), 3);
    for (a, b) in iso.rings.iter().zip(&t.rings) {
        assert_eq!(a.inverted, b.inverted);
        assert_eq!(a.parent, b.parent);
        assert_eq!(b.points.len(), b.nodes.len());
        assert!(b.points.len() >= 3.min(a.points.len()));
        // the thinned points are points of the ring, in order
        let mut at = 0;
        for p in &b.points {
            at += a.points[at..]
                .iter()
                .position(|q| q == p)
                .expect("a point of the ring");
        }
    }
    // small ones are left alone
    let small = Isochrone {
        time_ms: T0,
        delta_s: 60.0,
        rings: vec![ring(40, false, None)],
    };
    assert_eq!(thin_isochrone(&small, 500), small);
    // a front of very many rings still stays under the cap
    let many = Isochrone {
        time_ms: T0,
        delta_s: 60.0,
        rings: (0..400).map(|_| ring(10, false, None)).collect(),
    };
    let t = thin_isochrone(&many, 500);
    assert!(t.rings.iter().map(|r| r.points.len()).sum::<usize>() <= 500);
}

fn tp(lat: f64, lon: f64, h: i64, forced: bool) -> ThinPoint {
    ThinPoint {
        at: ll(lat, lon),
        time_ms: T0 + h * HOUR_MS,
        forced,
    }
}

#[test]
fn route_thinned_by_course_change_and_six_hours() {
    // a straight run north, one point an hour, forced ends: only the ends
    // and one point every 6 h stay
    let line: Vec<ThinPoint> = (0..=14)
        .map(|h| tp(50.0 + h as f64 * 0.05, -5.0, h, h == 0 || h == 14))
        .collect();
    let keep = thin_route(&line);
    assert_eq!(keep, vec![0, 6, 12, 14]);
    // a corner of 40° is kept; a wobble of 5° is not
    let bent = vec![
        tp(50.0, -5.0, 0, true),
        tp(50.05, -5.0, 1, false),
        tp(50.10, -5.0, 2, false),
        tp(50.15, -4.96, 3, false), // turns right ~ 40°
        tp(50.20, -4.92, 4, false),
        tp(50.25, -4.88, 5, true),
    ];
    let keep = thin_route(&bent);
    assert!(keep.contains(&2), "{keep:?}");
    assert!(!keep.contains(&1) && !keep.contains(&4), "{keep:?}");
    assert_eq!(keep[0], 0);
    assert_eq!(*keep.last().unwrap(), 5);
    // a slow curve adds up: 4° at a time, kept once it passes 10° in all
    let curve: Vec<ThinPoint> = (0..8)
        .map(|i| {
            let a = (i * i) as f64 * 0.002;
            tp(50.0 + i as f64 * 0.05, -5.0 + a, i, i == 0 || i == 7)
        })
        .collect();
    let keep = thin_route(&curve);
    assert!(keep.len() > 2, "{keep:?}");
}

/// Uncharted water in a small patch that only a chord would cross.
struct Patch;

impl Hazards for Patch {
    fn check_segments(&self, s: &[Segment], _: &CheckOptions) -> Vec<SegmentCheck> {
        let in_patch = |s: &Segment| {
            (0..=1000).any(|i| {
                let k = f64::from(i) / 1000.0;
                let lat = s.from.lat_deg + (s.to.lat_deg - s.from.lat_deg) * k;
                let lon = s.from.lon_deg + (s.to.lon_deg - s.from.lon_deg) * k;
                (49.9999..50.0003).contains(&lat) && (-4.95..-4.93).contains(&lon)
            })
        };
        s.iter()
            .map(|s| SegmentCheck {
                class: if in_patch(s) {
                    SegmentClass::Unknown
                } else {
                    SegmentClass::Clear
                },
                first_failure: None,
            })
            .collect()
    }
}

#[test]
fn a_chord_over_uncharted_water_never_replaces_charted_legs() {
    let p = [
        tp(50.0, -5.0, 0, false),
        tp(50.0012, -4.94, 0, false),
        tp(50.0, -4.88, 0, false),
    ];
    let options = CheckOptions {
        min_depth_m: 2.0,
        clearance_m: 185.0,
    };
    assert_eq!(thin_route_checked(&p, &Patch, &options, 0.1), vec![0, 1, 2]);
}
