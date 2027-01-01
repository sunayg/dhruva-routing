// SPDX-License-Identifier: GPL-3.0-or-later
//! The world land map and the grid over a trip.

use isochrone::geo::{LatLon, gc_distance_nm};
use passage::{Hint, HintGrid, Land, Res};

/// Grows that give each size for any trip of up to a few degrees.
const FINE: f64 = 1.0;
const COARSE: f64 = 12.0;

fn ll(lat_deg: f64, lon_deg: f64) -> LatLon {
    LatLon { lat_deg, lon_deg }
}

fn land(res: Res, p: LatLon) -> bool {
    let per = match res {
        Res::Fine => 50.0,
        Res::Coarse => 10.0,
    };
    let row = ((p.lat_deg + 90.0) * per).floor() as u32;
    let col = ((p.lon_deg + 180.0) * per).floor() as u32;
    Land::world().is_land(res, row, col)
}

fn grid(a: LatLon, b: LatLon, grow: f64) -> HintGrid {
    let mut g = HintGrid::over(a, b, grow);
    g.measure(a, b);
    g
}

/// Close every cell of a box (south, west, north, east).
fn close_box(g: &mut HintGrid, s: f64, w: f64, n: f64, e: f64) {
    let mut lat = s;
    while lat <= n {
        let mut lon = w;
        while lon <= e {
            if let Some(c) = g.cell(ll(lat, lon)) {
                g.close(c);
            }
            lon += 0.01;
        }
        lat += 0.01;
    }
}

#[test]
fn known_places() {
    for res in [Res::Fine, Res::Coarse] {
        assert!(land(res, ll(28.61, 77.21)), "Delhi");
        assert!(!land(res, ll(15.0, 65.0)), "Arabian Sea");
    }
    let (a, b) = (ll(9.6, -79.9), ll(8.7, -79.6));
    for (grow, res) in [(3.0, Res::Fine), (COARSE, Res::Coarse)] {
        let g = grid(a, b, grow);
        assert_eq!(g.res(), res);
        let d = g.to_end_nm(a);
        assert!(d >= 1000.0, "Panama leaks at {res:?}: {d} nm");
    }
}

#[test]
fn straits_are_open() {
    // name, from, to, most nm by water, boxes that shut other ways round
    type Boxes = &'static [[f64; 4]];
    let cases: [(&str, LatLon, LatLon, f64, Boxes); 5] = [
        ("Gibraltar", ll(35.9, -6.5), ll(36.0, -4.5), 130.0, &[]),
        ("Dardanelles", ll(39.9, 25.8), ll(40.65, 27.6), 130.0, &[]),
        ("Bosphorus", ll(40.85, 28.9), ll(41.4, 29.2), 60.0, &[]),
        (
            "Great Belt",
            ll(56.1, 11.0),
            ll(54.6, 11.0),
            140.0,
            // the Sound and the Little Belt
            &[[55.3, 12.0, 56.3, 13.2], [54.9, 9.4, 55.8, 10.1]],
        ),
        ("Hormuz", ll(25.8, 57.1), ll(26.1, 55.6), 170.0, &[]),
    ];
    let mut shut = Vec::new();
    for (name, a, b, most, boxes) in cases {
        for (grow, res) in [(FINE, Res::Fine), (COARSE, Res::Coarse)] {
            let mut g = HintGrid::over(a, b, grow);
            assert_eq!(g.res(), res, "{name}");
            for &[s, w, n, e] in boxes {
                close_box(&mut g, s, w, n, e);
            }
            g.measure(a, b);
            let d = g.to_end_nm(a);
            if d.is_nan() || d >= most {
                shut.push(format!("{name} {res:?}: {d}"));
            }
        }
    }
    assert!(shut.is_empty(), "{shut:?}");
}

#[test]
fn distance_goes_round() {
    let (mumbai, chennai) = (ll(18.9, 72.7), ll(13.1, 80.4));
    for grow in [FINE, COARSE] {
        let mut g = HintGrid::over(mumbai, chennai, grow);
        // Adam's Bridge and the Pamban channel, from well inside India: the
        // cells the coast touches are water, on both sides of it
        close_box(&mut g, 8.95, 78.0, 9.35, 80.1);
        g.measure(mumbai, chennai);
        let d = g.to_end_nm(mumbai);
        assert!((1350.0..1600.0).contains(&d), "{d}");
    }
}

#[test]
fn box_over_180() {
    let (a, b) = (ll(-17.8, 177.4), ll(-13.8, -171.8));
    let g = grid(a, b, FINE);
    let d = g.to_end_nm(a);
    assert!(d > 600.0 && d < 800.0, "{d}");
    let c = g.cell(ll(-15.0, -179.99)).unwrap();
    assert!(g.cell(ll(-15.0, 179.99)).is_some());
    assert!((-180.0..=180.0).contains(&g.centre(c).lon_deg));
}

#[test]
fn same_answer_twice() {
    let (a, b) = (ll(18.9, 72.7), ll(13.1, 80.4));
    let (g, h) = (grid(a, b, FINE), grid(a, b, FINE));
    for p in [a, b, ll(8.0, 77.0), ll(15.0, 70.0)] {
        assert_eq!(g.to_end_nm(p).to_bits(), h.to_end_nm(p).to_bits());
        assert_eq!(g.to_closed_nm(p).to_bits(), h.to_closed_nm(p).to_bits());
    }
    assert_eq!(g.bytes(), h.bytes());
}

#[test]
fn file_under_2_mb() {
    let n = include_bytes!("../data/land.bin").len();
    assert!(n <= 2_000_000, "{n}");
}

#[test]
fn close_and_reopen() {
    let (a, b) = (ll(15.0, 65.0), ll(15.0, 68.0));
    let mut g = grid(a, b, FINE);
    let straight = gc_distance_nm(a, b);
    assert!((g.to_end_nm(a) / straight - 1.0).abs() < 0.04);
    assert!(g.to_closed_nm(a) > 100.0);
    let mid = g.cell(ll(15.0, 66.5)).unwrap();
    assert_eq!(g.hint(mid), Hint::Water);
    close_box(&mut g, 14.0, 66.5, 16.0, 66.5);
    g.measure(a, b);
    assert_eq!(g.hint(mid), Hint::Closed);
    assert!(g.to_end_nm(a) > straight * 1.1);
    assert!(g.to_closed_nm(ll(15.0, 66.5)) == 0.0);
    g.reopen_all();
    g.measure(a, b);
    assert_eq!(g.hint(mid), Hint::Water);
    assert!((g.to_end_nm(a) / straight - 1.0).abs() < 0.04);
    let delhi = HintGrid::over(ll(28.61, 77.21), ll(28.7, 77.3), 1.0);
    assert_eq!(
        delhi.hint(delhi.cell(ll(28.61, 77.21)).unwrap()),
        Hint::Land
    );
}

#[test]
fn ends_count_as_water() {
    // both ends far inland, a few cells apart
    let (a, b) = (ll(28.61, 77.21), ll(28.61, 77.25));
    let g = grid(a, b, FINE);
    assert!(g.to_end_nm(a) < 4.0);
    // but no way from one far end to another
    let far = ll(28.61, 78.2);
    assert!(grid(a, far, FINE).to_end_nm(a).is_infinite());
}

#[test]
fn strip_round_a_route() {
    let (a, b) = (ll(15.0, 65.0), ll(15.0, 68.0));
    let g = grid(a, b, FINE);
    let s = g.within(&[a, b], 30.0);
    let on = ll(15.01, 66.5);
    let off = ll(15.25, 66.5); // 15 nm north
    assert!(s.holds(on) && s.edge(on) < 0.15);
    assert!(s.holds(off) && (0.35..0.65).contains(&s.edge(off)));
    let out = ll(15.8, 66.5);
    assert!(!s.holds(out) && s.edge(out) == 1.0);
    assert!(!s.holds(ll(-40.0, 10.0)));
}

#[test]
fn odd_input_does_not_panic() {
    let nan = ll(f64::NAN, f64::INFINITY);
    let ok = ll(15.0, 65.0);
    for (a, b, grow) in [
        (nan, ok, 1.0),
        (ok, nan, 1.0),
        (ok, ok, f64::NAN),
        (ok, ok, -1.0),
        (ll(89.9, 0.0), ll(89.9, 10.0), 1.0),
        (ll(-200.0, 900.0), ok, 1.0),
    ] {
        let mut g = HintGrid::over(a, b, grow);
        g.measure(a, b);
        g.close(u32::MAX);
        let _ = (g.to_end_nm(a), g.to_closed_nm(nan), g.centre(u32::MAX));
        let s = g.within(&[a, nan, b], f64::NAN);
        let _ = (s.holds(a), s.edge(nan));
        let _ = g.within(&[], 10.0);
    }
    assert!(!Land::world().is_land(Res::Fine, u32::MAX, u32::MAX));
}
