// SPDX-License-Identifier: GPL-3.0-or-later
//! B4: what is drawn on the chart. Pure functions: the isochrones as a
//! timed layer (replaced at most once a second), the route (unchecked legs
//! dashed in `caution`), the marks and gates.

use dhruva_plugin_sdk::prelude::*;
use isochrone::geo::{LatLon, gc_distance_nm};
use isochrone::result::{Isochrone, Ring};
use routing_plugin::job::RoutePt;
use routing_plugin::layers::{IsoLayer, Mark, Throttle, limit_features, route_features};

const H: i64 = 3_600_000;
const T0: i64 = 1_798_761_600_000;

fn ll(lat: f64, lon: f64) -> LatLon {
    LatLon {
        lat_deg: lat,
        lon_deg: lon,
    }
}

fn ring(n: usize, r: f64) -> Ring {
    let points = (0..n)
        .map(|i| {
            let a = i as f64 / n as f64 * std::f64::consts::TAU;
            ll(50.0 + r * a.sin(), -5.0 + r * a.cos())
        })
        .collect::<Vec<_>>();
    Ring {
        inverted: false,
        parent: None,
        nodes: vec![0; points.len()],
        points,
    }
}

fn iso(hours: i64, rings: Vec<Ring>) -> Isochrone {
    Isochrone {
        time_ms: T0 + hours * H,
        delta_s: 3600.0,
        rings,
    }
}

fn line_points(f: &Feature) -> usize {
    match &f.geometry {
        Geometry::Polyline(p) => p.points.len(),
        other => panic!("{other:?}"),
    }
}

// ---------------------------------------------------------------- throttle

#[test]
fn the_layer_is_replaced_at_most_once_a_second() {
    let mut t = Throttle::new(1.0);
    assert!(t.ready(0.0), "the first is always allowed");
    assert!(!t.ready(0.4));
    assert!(!t.ready(0.99));
    assert!(t.ready(1.0));
    assert!(!t.ready(1.5));
    assert!(t.ready(2.6));
}

#[test]
fn how_long_to_wait_before_the_last_replacement() {
    let mut t = Throttle::new(1.0);
    assert_eq!(t.wait_s(0.0), 0.0, "nothing sent yet: no wait");
    assert!(t.ready(10.0));
    let w = t.wait_s(10.25);
    assert!((w - 0.75).abs() < 1e-9, "{w}");
    assert_eq!(t.wait_s(12.0), 0.0);
}

// -------------------------------------------------------------- isochrones

#[test]
fn each_front_is_a_line_with_the_time_range_until_the_next() {
    let mut l = IsoLayer::new();
    l.push(&iso(0, vec![ring(8, 0.1)]));
    l.push(&iso(1, vec![ring(8, 0.2)]));
    l.push(&iso(3, vec![ring(8, 0.3)]));
    let f = l.features();
    assert_eq!(f.len(), 3);
    assert_eq!((f[0].from_ms, f[0].to_ms), (T0, T0 + H));
    assert_eq!((f[1].from_ms, f[1].to_ms), (T0 + H, T0 + 3 * H));
    // the newest lasts one step
    assert_eq!((f[2].from_ms, f[2].to_ms), (T0 + 3 * H, T0 + 4 * H));
    // a ring is closed
    assert_eq!(line_points(&f[0].feature), 9);
}

#[test]
fn fronts_use_the_ramp_and_every_sixth_hour_is_labelled() {
    let mut l = IsoLayer::new();
    for h in 0..=13 {
        l.push(&iso(h, vec![ring(6, 0.05 * (h + 1) as f64)]));
    }
    let f = l.features();
    let labels: Vec<_> = f
        .iter()
        .filter_map(|t| match &t.feature.geometry {
            Geometry::Polyline(p) => p.label.clone(),
            _ => None,
        })
        .collect();
    assert_eq!(labels, ["+6h", "+12h"]);
    assert!(matches!(f[0].feature.role, ColourRole::Ramp0));
    assert!(matches!(f[1].feature.role, ColourRole::Ramp1));
    assert!(matches!(f[10].feature.role, ColourRole::Ramp0), "it cycles");
}

#[test]
fn a_front_shown_twice_is_replaced_not_added() {
    let mut l = IsoLayer::new();
    l.push(&iso(1, vec![ring(6, 0.1)]));
    l.push(&iso(1, vec![ring(6, 0.2)]));
    assert_eq!(l.len(), 1);
}

#[test]
fn holes_are_left_out_and_big_rings_are_thinned() {
    let mut hole = ring(6, 0.05);
    hole.inverted = true;
    hole.parent = Some(0);
    let mut l = IsoLayer::new();
    l.push(&iso(0, vec![ring(5000, 0.5), hole]));
    let f = l.features();
    assert_eq!(f.len(), 1, "the hole is not drawn");
    assert!(line_points(&f[0].feature) <= 201);
    assert!(line_points(&f[0].feature) >= 100);
}

#[test]
fn a_front_with_many_rings_is_many_features_with_the_same_range() {
    let mut l = IsoLayer::new();
    l.push(&iso(0, vec![ring(8, 0.1), ring(8, 0.3)]));
    let f = l.features();
    assert_eq!(f.len(), 2);
    assert_eq!(f[0].from_ms, f[1].from_ms);
}

// ------------------------------------------------------------------- route

fn pt(i: i64, unchecked: bool) -> RoutePt {
    RoutePt {
        lat_deg: 50.0 + i as f64 * 0.01,
        lon_deg: -5.0,
        time_ms: T0 + i * H,
        depth_unchecked: unchecked,
        tws_kn: None,
        twd_deg: None,
        twa_deg: None,
        sog_kn: None,
    }
}

#[test]
fn the_route_is_a_primary_line_and_unknown_depth_legs_are_dashed_caution() {
    // legs into points 3 and 4 are unchecked
    let r: Vec<_> = (0..7).map(|i| pt(i, i == 3 || i == 4)).collect();
    let f = route_features(&r);
    assert_eq!(f.len(), 3, "ok, unchecked, ok");
    let kinds: Vec<_> = f
        .iter()
        .map(|x| match (&x.role, &x.geometry) {
            (ColourRole::Primary, Geometry::Polyline(p)) => {
                assert!(matches!(p.style, LineStyle::Solid));
                ("primary", p.points.len())
            }
            (ColourRole::Caution, Geometry::Polyline(p)) => {
                assert!(matches!(p.style, LineStyle::Dash));
                ("caution", p.points.len())
            }
            other => panic!("{other:?}"),
        })
        .collect();
    // the lines share their joints, so the route has no gap
    assert_eq!(kinds, [("primary", 3), ("caution", 3), ("primary", 3)]);
}

#[test]
fn a_fully_checked_route_is_one_line_and_an_empty_one_is_none() {
    let r: Vec<_> = (0..5).map(|i| pt(i, false)).collect();
    assert_eq!(route_features(&r).len(), 1);
    assert!(route_features(&[]).is_empty());
    assert!(route_features(&[pt(0, false)]).is_empty());
}

// ------------------------------------------------------------ marks, gates

#[test]
fn a_circle_is_a_polygon_all_round_the_mark() {
    let f = limit_features(&[Mark::Circle {
        at: ll(50.0, -4.0),
        radius_nm: 1.0,
    }]);
    assert_eq!(f.len(), 1);
    match &f[0].geometry {
        Geometry::Polygon(p) => {
            assert!(p.points.len() >= 24);
            for q in &p.points {
                let d = gc_distance_nm(ll(50.0, -4.0), ll(q.lat_deg, q.lon_deg));
                assert!((d - 1.0).abs() < 0.01, "{d}");
            }
        }
        other => panic!("{other:?}"),
    }
}

#[test]
fn a_gate_is_a_line_between_its_ends() {
    let f = limit_features(&[Mark::Gate {
        a: ll(50.0, -4.0),
        b: ll(50.1, -4.0),
    }]);
    assert_eq!(f.len(), 1);
    assert_eq!(line_points(&f[0]), 2);
    assert!(limit_features(&[]).is_empty());
}
