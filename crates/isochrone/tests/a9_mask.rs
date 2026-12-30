// SPDX-License-Identifier: GPL-3.0-or-later
//
// Task A9 tests: the safety mask and the distance grid.

use isochrone::geo::LatLon;
use isochrone::hazards::Cell;
use isochrone::mask::{DistanceGrid, MAX_MASK_CELLS, Mask, MaskError};
use proptest::prelude::*;

fn ll(lat_deg: f64, lon_deg: f64) -> LatLon {
    LatLon { lat_deg, lon_deg }
}

#[test]
fn mask_over_cap_refused_not_panic() {
    // exactly the cap is fine
    assert!(Mask::new(50.0, -5.0, 0.01, 2000, 2000).is_ok());
    assert_eq!(MAX_MASK_CELLS, 4_000_000);
    // one more row is not
    assert!(matches!(
        Mask::new(50.0, -5.0, 0.01, 2000, 2001),
        Err(MaskError::TooManyCells { .. })
    ));
    // sizes that overflow a u32 product are refused, not wrapped
    assert!(matches!(
        Mask::new(50.0, -5.0, 0.01, u32::MAX, u32::MAX),
        Err(MaskError::TooManyCells { .. })
    ));
    assert!(matches!(
        Mask::from_packed(50.0, -5.0, 0.01, u32::MAX, 2, Vec::new()),
        Err(MaskError::TooManyCells { .. })
    ));
    // no cells, a cell that is not a size, a place that is not a number
    assert_eq!(Mask::new(50.0, -5.0, 0.01, 0, 5), Err(MaskError::NoCells));
    for bad in [0.0, -0.01, f64::NAN, f64::INFINITY] {
        assert_eq!(Mask::new(50.0, -5.0, bad, 4, 4), Err(MaskError::NotFinite));
    }
    assert_eq!(
        Mask::new(f64::NAN, -5.0, 0.01, 4, 4),
        Err(MaskError::NotFinite)
    );
    // bytes of the wrong length are refused: 4 x 4 cells need 4 bytes
    assert!(matches!(
        Mask::from_packed(50.0, -5.0, 0.01, 4, 4, vec![0; 3]),
        Err(MaskError::WrongByteLength {
            expected: 4,
            got: 3
        })
    ));
    assert!(Mask::from_packed(50.0, -5.0, 0.01, 4, 4, vec![0; 4]).is_ok());
}

#[test]
fn a_new_mask_is_all_check_and_the_fourth_code_is_open_uncharted() {
    let m = Mask::new(50.0, -5.0, 0.01, 3, 2).expect("mask");
    for r in 0..2 {
        for c in 0..3 {
            assert_eq!(m.get(c, r), Some(Cell::Check));
        }
    }
    assert_eq!(m.get(3, 0), None);
    assert_eq!(m.get(0, 2), None);
    // 2 bits a cell: 0 open, 1 land, 2 check, 3 open-uncharted
    let m = Mask::from_packed(50.0, -5.0, 0.01, 4, 1, vec![0b11_10_01_00]).expect("mask");
    assert_eq!(m.get(0, 0), Some(Cell::Open));
    assert_eq!(m.get(1, 0), Some(Cell::Land));
    assert_eq!(m.get(2, 0), Some(Cell::Check));
    assert_eq!(m.get(3, 0), Some(Cell::OpenUncharted));
    // and it is written back as 3
    let mut m = Mask::new(50.0, -5.0, 0.01, 4, 1).expect("mask");
    m.set(1, 0, Cell::OpenUncharted);
    assert_eq!(m.get(1, 0), Some(Cell::OpenUncharted));
    assert_eq!(m.packed()[0] >> 2 & 3, 3);
}

fn open_mask(cols: u32, rows: u32) -> Mask {
    let mut m = Mask::new(50.0, -5.0, 0.01, cols, rows).expect("mask");
    for r in 0..rows {
        for c in 0..cols {
            m.set(c, r, Cell::Open);
        }
    }
    m
}

#[test]
fn a_segment_is_open_only_if_every_cell_it_touches_is_open() {
    let mut m = open_mask(20, 20); // 50.00..50.20 N, 5.00..4.80 W
    let a = ll(50.015, -4.985);
    let b = ll(50.185, -4.815);
    assert!(m.segment_is_open(a, b));
    // a check cell on the diagonal
    m.set(10, 10, Cell::Check);
    assert!(!m.segment_is_open(a, b));
    // a check cell well off the line does not matter
    let mut m = open_mask(20, 20);
    m.set(15, 2, Cell::Land);
    assert!(m.segment_is_open(a, b));
    // a segment that only grazes the corner of a cell counts as touching it:
    // from the corner (50.05, -4.95) to the corner (50.10, -4.90)
    let mut m = open_mask(20, 20);
    m.set(5, 4, Cell::Check); // the cell north-west of the corner they pass
    assert!(
        !m.segment_is_open(ll(50.05, -4.95), ll(50.10, -4.90)),
        "a corner graze was called open"
    );
    // on a line along a cell edge, both neighbours count
    let mut m = open_mask(20, 20);
    m.set(3, 4, Cell::Land);
    assert!(!m.segment_is_open(ll(50.05, -4.99), ll(50.05, -4.93)));
    // anything outside the mask is not open
    assert!(!open_mask(20, 20).segment_is_open(ll(50.1, -4.9), ll(50.3, -4.9)));
    assert!(!open_mask(20, 20).segment_is_open(ll(50.1, -4.9), ll(50.1, -4.0)));
    // nor is a place that is not a number
    assert!(!open_mask(20, 20).segment_is_open(ll(f64::NAN, -4.9), ll(50.1, -4.9)));
}

#[test]
fn a_mask_over_the_antimeridian_is_read_across_it() {
    // 20 columns from 179.90 E: 179.90 to 180.10 (= -179.90)
    let mut m = Mask::new(10.0, 179.90, 0.01, 20, 5).expect("mask");
    for r in 0..5 {
        for c in 0..20 {
            m.set(c, r, Cell::Open);
        }
    }
    assert!(m.segment_is_open(ll(10.02, 179.92), ll(10.02, -179.92)));
    m.set(11, 2, Cell::Land); // 180.01 E
    assert!(!m.segment_is_open(ll(10.025, 179.92), ll(10.025, -179.92)));
}

/// Hazard cells and the brute-force distance to the nearest of them, in nm,
/// centre to centre, with the grid's own cell sizes.
fn brute(mask: &Mask, grid: &DistanceGrid) -> Vec<f64> {
    let (cols, rows) = (mask.columns(), mask.rows());
    let (dx, dy) = (grid.x_nm_per_cell(), grid.y_nm_per_cell());
    let hazards: Vec<(u32, u32)> = (0..rows)
        .flat_map(|r| (0..cols).map(move |c| (c, r)))
        .filter(|&(c, r)| mask.get(c, r) != Some(Cell::Open))
        .collect();
    let mut out = Vec::new();
    for r in 0..rows {
        for c in 0..cols {
            let d = hazards
                .iter()
                .map(|&(hc, hr)| {
                    let x = (f64::from(c) - f64::from(hc)) * dx;
                    let y = (f64::from(r) - f64::from(hr)) * dy;
                    (x * x + y * y).sqrt()
                })
                .fold(f64::INFINITY, f64::min);
            out.push(d);
        }
    }
    out
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(64))]

    #[test]
    fn distance_grid_matches_brute_force(
        cols in 1u32..24,
        rows in 1u32..24,
        density in 0u32..40,
        seed in any::<u64>(),
        south in -70.0f64..70.0,
        cell in prop::sample::select(vec![0.005f64, 0.01, 0.05]),
    ) {
        let mut m = Mask::new(south, 10.0, cell, cols, rows).unwrap();
        let mut s = seed | 1;
        for r in 0..rows {
            for c in 0..cols {
                s ^= s << 13; s ^= s >> 7; s ^= s << 17;
                let v = (s % 100) as u32;
                let cell_value = if v < density { if v.is_multiple_of(2) { Cell::Land } else { Cell::Check } } else { Cell::Open };
                m.set(c, r, cell_value);
            }
        }
        let g = DistanceGrid::from_mask(&m);
        let want = brute(&m, &g);
        let mut i = 0;
        for r in 0..rows {
            for c in 0..cols {
                let got = g.centre_distance_nm(c, r).unwrap();
                let w = want[i];
                i += 1;
                if w.is_infinite() {
                    prop_assert!(got.is_infinite(), "({c},{r}) got {got}");
                } else {
                    prop_assert!((got - w).abs() <= 1e-4 * w.max(1.0), "({c},{r}) got {got} want {w}");
                }
            }
        }
    }
}

#[test]
fn distance_is_a_lower_bound_and_zero_inside_a_hazard_cell() {
    let mut m = open_mask(40, 40);
    m.set(20, 20, Cell::Land);
    let g = DistanceGrid::from_mask(&m);
    // in the land cell itself
    assert_eq!(g.distance_nm(ll(50.205, -4.795)), 0.0);
    // outside the mask: not known, so 0
    assert_eq!(g.distance_nm(ll(49.0, -4.8)), 0.0);
    // 10 cells west of it (0.10° of latitude is 6 nm, so about 4.6 nm of
    // longitude at 50°N): never more than the true distance
    let p = ll(50.205, -4.895);
    let d = g.distance_nm(p);
    let true_nm = isochrone::geo::gc_inverse(p, ll(50.205, -4.80)).1; // to the land cell's west edge is nearer
    assert!(d > 0.0 && d <= true_nm, "{d} against {true_nm}");
    // no hazard at all: nothing in the way
    let g2 = DistanceGrid::from_mask(&open_mask(10, 10));
    assert!(g2.distance_nm(ll(50.05, -4.95)).is_infinite());
}

// ------------------------------------------- the leg is a great circle ----
//
// The host's `check-segments` may follow the great circle or the straight
// chord on the map (G17 does not say yet). A mask that clears a leg must be
// right for either, so both must be open.

mod against_the_fake {
    use super::*;
    use isochrone::fake_hazards::FakeHazards;
    use isochrone::hazards::{CheckOptions, Hazards, MaskRequest, Segment, SegmentClass};

    const OPTS: CheckOptions = CheckOptions {
        min_depth_m: 0.0,
        clearance_m: 0.0,
    };

    fn land_boxes(boxes: &[[f64; 4]]) -> FakeHazards {
        let feats: Vec<String> = boxes
            .iter()
            .map(|b| {
                format!(
                    r#"{{"type":"Feature","properties":{{"kind":"land","source":"vector"}},"geometry":{{"type":"Polygon","coordinates":[[[{w},{s}],[{e},{s}],[{e},{n}],[{w},{n}],[{w},{s}]]]}}}}"#,
                    s = b[0],
                    w = b[1],
                    n = b[2],
                    e = b[3]
                )
            })
            .collect();
        FakeHazards::from_geojson(&format!(
            r#"{{"type":"FeatureCollection","features":[{}]}}"#,
            feats.join(",")
        ))
        .expect("geojson")
    }

    fn mask_of(hz: &FakeHazards, s: f64, w: f64, n: f64, e: f64, cell: f64) -> Mask {
        hz.mask(&MaskRequest {
            south_deg: s,
            west_deg: w,
            north_deg: n,
            east_deg: e,
            cell_deg: cell,
            options: OPTS,
            passage: (
                isochrone::geo::LatLon {
                    lat_deg: s,
                    lon_deg: w,
                },
                isochrone::geo::LatLon {
                    lat_deg: n,
                    lon_deg: e,
                },
            ),
        })
        .expect("mask")
    }

    #[test]
    fn land_under_the_chord_but_off_the_great_circle_is_not_cleared() {
        // 70N, 10 degrees of longitude (205 nm): the great circle bows about
        // 4 nm north of the chord, so a strip of land on the chord, a few
        // cells wide, is clear of the great circle's cells
        let hz = land_boxes(&[[69.995, 4.5, 70.005, 5.5]]);
        let m = mask_of(&hz, 69.5, -1.0, 71.0, 11.0, 0.01);
        let (a, b) = (ll(70.0, 0.0), ll(70.0, 10.0));
        let fake = hz.check_segments(&[Segment { from: a, to: b }], &OPTS)[0];
        assert_eq!(fake.class, SegmentClass::Land, "the chord crosses the land");
        assert!(!m.segment_is_open(a, b), "the mask must not clear it");
    }

    proptest! {
        #![proptest_config(ProptestConfig::with_cases(200))]

        /// Never "open" when the fake says the leg is not clear: long legs,
        /// high latitudes, land in the way.
        #[test]
        fn open_never_overrules_the_fake(
            lat in -70.0f64..70.0,
            lon in -20.0f64..20.0,
            len_nm in 20.0f64..200.0,
            brg in 0.0f64..360.0,
            seed in any::<u64>(),
        ) {
            let a = ll(lat, lon);
            let b = isochrone::geo::gc_destination(a, brg, len_nm);
            // blocks of land scattered along both the chord and the circle
            let mut s = seed | 1;
            let mut next = || { s ^= s << 13; s ^= s >> 7; s ^= s << 17; (s % 10_000) as f64 / 10_000.0 };
            let mut boxes = Vec::new();
            for _ in 0..6 {
                let t = next();
                let (clat, clon) = (a.lat_deg + t * (b.lat_deg - a.lat_deg) + (next() - 0.5) * 0.3,
                                    a.lon_deg + t * (b.lon_deg - a.lon_deg) + (next() - 0.5) * 0.3);
                let h = 0.01 + next() * 0.03;
                boxes.push([clat - h, clon - h, clat + h, clon + h]);
            }
            let hz = land_boxes(&boxes);
            let m = mask_of(&hz,
                a.lat_deg.min(b.lat_deg) - 1.0, a.lon_deg.min(b.lon_deg) - 1.0,
                a.lat_deg.max(b.lat_deg) + 1.0, a.lon_deg.max(b.lon_deg) + 1.0, 0.01);
            let fake = hz.check_segments(&[Segment { from: a, to: b }], &OPTS)[0];
            if fake.class != SegmentClass::Clear {
                prop_assert!(!m.segment_is_open(a, b), "open, but the fake says {:?}", fake.class);
            }
        }
    }
}

// ---------------------------------------- the distance never overstates ----

/// The true (great-circle) distance from `p` to the nearest point of any
/// hazard cell, by sampling each cell on a 7 × 7 net (so a little more than
/// the truth, never less than it by more than the net's spacing).
fn true_nearest_nm(mask: &Mask, p: LatLon) -> f64 {
    let (cell, n) = (mask.cell_deg(), 6);
    let mut best = f64::INFINITY;
    for r in 0..mask.rows() {
        for c in 0..mask.columns() {
            if mask.get(c, r) == Some(Cell::Open) {
                continue;
            }
            for i in 0..=n {
                for j in 0..=n {
                    let q = ll(
                        mask.south_deg() + (f64::from(r) + f64::from(i) / f64::from(n)) * cell,
                        mask.west_deg() + (f64::from(c) + f64::from(j) / f64::from(n)) * cell,
                    );
                    best = best.min(isochrone::geo::gc_inverse(p, q).1);
                }
            }
        }
    }
    best
}

fn scatter(m: &mut Mask, seed: u64, per_cent: u64) {
    let mut s = seed | 1;
    for r in 0..m.rows() {
        for c in 0..m.columns() {
            s ^= s << 13;
            s ^= s >> 7;
            s ^= s << 17;
            if s % 100 < per_cent {
                m.set(
                    c,
                    r,
                    if s.is_multiple_of(2) {
                        Cell::Land
                    } else {
                        Cell::Check
                    },
                );
            } else {
                m.set(c, r, Cell::Open);
            }
        }
    }
}

fn never_overstates(south: f64, rows: u32, cols: u32, cell: f64, seed: u64) {
    let mut m = Mask::new(south, 10.0, cell, cols, rows).unwrap();
    scatter(&mut m, seed, 4);
    let g = DistanceGrid::from_mask(&m);
    let mut s = seed | 3;
    let mut checked = 0;
    for r in 0..rows {
        for c in 0..cols {
            // a few places in each cell: corners and the middle
            for (fx, fy) in [(0.0, 0.0), (1.0, 1.0), (0.5, 0.5), (0.0, 1.0), (1.0, 0.0)] {
                s ^= s << 13;
                s ^= s >> 7;
                s ^= s << 17;
                let p = ll(
                    south + (f64::from(r) + fy * 0.999) * cell,
                    10.0 + (f64::from(c) + fx * 0.999) * cell,
                );
                let d = g.distance_nm(p);
                if d.is_infinite() {
                    continue;
                }
                let truth = true_nearest_nm(&m, p);
                assert!(
                    d <= truth + 1e-6,
                    "cell ({c},{r}) at {p:?}: grid {d} nm, truth {truth} nm"
                );
                checked += 1;
            }
        }
    }
    assert!(checked > 100);
}

#[test]
fn distance_never_overstates_across_the_equator() {
    never_overstates(-2.0, 16, 12, 0.25, 7);
    never_overstates(-1.0, 40, 6, 0.05, 99);
}

#[test]
fn distance_never_overstates_from_the_equator_to_60n() {
    // coarse cells over a tall grid: the cell is twice as wide at the bottom
    never_overstates(0.0, 24, 10, 2.5, 5);
    never_overstates(0.0, 20, 9, 3.0, 11);
}

#[test]
fn distance_never_overstates_at_high_latitude() {
    never_overstates(55.0, 12, 12, 0.5, 3);
    never_overstates(-70.0, 8, 12, 1.0, 21);
}
