// SPDX-License-Identifier: GPL-3.0-or-later
//! The no-go circle supplied to a leg through the hazards.

mod support;

use isochrone::geo::gc_destination;
use isochrone::hazards::{
    Cell, CheckOptions, Hazards, Mask, MaskRequest, NoHazards, Segment, SegmentClass,
};
use support::*;
use trip::gate::Gate;
use trip::via::{Circle, WithBarriers, WithCircles};

const OPTS: CheckOptions = CheckOptions {
    min_depth_m: 0.0,
    clearance_m: 0.0,
};

#[test]
fn circle_is_land_even_when_the_caller_has_no_hazards() {
    let mark = ll(50.0, -5.0);
    let h = WithCircles {
        inner: &NoHazards,
        circles: vec![Circle::of_mark(mark, 0.5)],
    };
    // NoHazards is inactive: the engine would skip every check
    assert!(h.active());
    let west = gc_destination(mark, 270.0, 3.0);
    let east = gc_destination(mark, 90.0, 3.0);
    let north = gc_destination(mark, 0.0, 3.0);
    let r = h.check_segments(
        &[
            Segment {
                from: west,
                to: east,
            },
            Segment {
                from: west,
                to: north,
            },
        ],
        &OPTS,
    );
    assert_eq!(r[0].class, SegmentClass::Land);
    let hit = r[0].first_failure.expect("where");
    // it enters the circle on the west side, about 0.5 nm from the mark
    assert!(hit.lon_deg < mark.lon_deg);
    assert!((isochrone::geo::gc_distance_nm(hit, mark) - 0.505).abs() < 0.01);
    assert_eq!(r[1].class, SegmentClass::Clear);
    // a segment that ends inside, and one that starts inside
    let inside = gc_destination(mark, 45.0, 0.2);
    let r = h.check_segments(
        &[
            Segment {
                from: west,
                to: inside,
            },
            Segment {
                from: inside,
                to: east,
            },
        ],
        &OPTS,
    );
    assert_eq!(r[0].class, SegmentClass::Land);
    assert_eq!(r[1].class, SegmentClass::Land);
    // no circles, no hazards: still inactive
    let none = WithCircles {
        inner: &NoHazards,
        circles: vec![],
    };
    assert!(!none.active());
}

/// A source that says "open water" everywhere in the mask, and has a safety
/// depth.
struct OpenMask;
impl Hazards for OpenMask {
    fn check_segments(
        &self,
        s: &[Segment],
        _o: &CheckOptions,
    ) -> Vec<isochrone::hazards::SegmentCheck> {
        vec![isochrone::hazards::SegmentCheck::CLEAR; s.len()]
    }
    fn mask(&self, r: &MaskRequest) -> Option<Mask> {
        let columns = ((r.east_deg - r.west_deg) / r.cell_deg).ceil() as u32;
        let rows = ((r.north_deg - r.south_deg) / r.cell_deg).ceil() as u32;
        let mut m = Mask::new(r.south_deg, r.west_deg, r.cell_deg, columns, rows).ok()?;
        for row in 0..rows {
            for col in 0..columns {
                m.set(col, row, Cell::Open);
            }
        }
        Some(m)
    }
    fn safety_depth_m(&self) -> Option<f64> {
        Some(7.5)
    }
}

fn cell_of(m: &Mask, lat: f64, lon: f64) -> Cell {
    let (c, r) = m.cell_at(ll(lat, lon)).expect("inside the mask");
    m.get(c, r).expect("a cell")
}

#[test]
fn wrapping_keeps_the_charts_safety_depth() {
    let c = WithCircles {
        inner: &OpenMask,
        circles: vec![Circle::of_mark(ll(50.0, -5.0), 1.0)],
    };
    assert_eq!(c.safety_depth_m(), Some(7.5));
    let b = WithBarriers {
        inner: &OpenMask,
        gates: vec![],
        own: vec![],
    };
    assert_eq!(b.safety_depth_m(), Some(7.5));
}

#[test]
fn circle_past_180_marks_the_right_cells() {
    // a mask from 179E to 179W (west edge 179, 2 degrees wide)
    let req = MaskRequest {
        south_deg: 10.0,
        west_deg: 179.0,
        north_deg: 10.5,
        east_deg: 181.0,
        cell_deg: 0.05,
        options: OPTS,
        passage: (
            isochrone::geo::LatLon {
                lat_deg: 10.0,
                lon_deg: 179.0,
            },
            isochrone::geo::LatLon {
                lat_deg: 10.5,
                lon_deg: 181.0,
            },
        ),
    };
    let h = WithCircles {
        inner: &OpenMask,
        circles: vec![Circle::of_mark(ll(10.25, -179.5), 1.0)],
    };
    let m = h.mask(&req).expect("a mask");
    assert_eq!(cell_of(&m, 10.25, -179.5), Cell::Check, "the circle's cell");
    assert_eq!(cell_of(&m, 10.26, -179.51), Cell::Check);
    assert_eq!(cell_of(&m, 10.25, 179.2), Cell::Open, "far west of it");
    assert_eq!(cell_of(&m, 10.25, -179.1), Cell::Open, "far east of it");
}

#[test]
fn gate_past_180_marks_the_right_cells() {
    let req = MaskRequest {
        south_deg: 10.0,
        west_deg: 179.0,
        north_deg: 10.5,
        east_deg: 181.0,
        cell_deg: 0.05,
        options: OPTS,
        passage: (
            isochrone::geo::LatLon {
                lat_deg: 10.0,
                lon_deg: 179.0,
            },
            isochrone::geo::LatLon {
                lat_deg: 10.5,
                lon_deg: 181.0,
            },
        ),
    };
    let a = ll(10.1, -179.5);
    let b = ll(10.4, -179.5);
    let g = Gate {
        a,
        b,
        forward_deg: 90.0,
        target: ll(10.25, -179.5),
    };
    let h = WithBarriers {
        inner: &OpenMask,
        gates: vec![g],
        own: vec![],
    };
    let m = h.mask(&req).expect("a mask");
    assert_eq!(cell_of(&m, 10.25, -179.5), Cell::Check, "on the line");
    assert_eq!(cell_of(&m, 10.25, 179.3), Cell::Open, "far from it");
}

#[test]
fn cells_a_circle_touches_are_not_waved_through_as_open() {
    let mark = ll(50.05, -5.05);
    let h = WithCircles {
        inner: &OpenMask,
        circles: vec![Circle::of_mark(mark, 1.0)],
    };
    let req = MaskRequest {
        south_deg: 50.0,
        west_deg: -5.5,
        north_deg: 50.5,
        east_deg: -5.0,
        cell_deg: 0.05,
        options: OPTS,
        passage: (
            isochrone::geo::LatLon {
                lat_deg: 50.0,
                lon_deg: -5.5,
            },
            isochrone::geo::LatLon {
                lat_deg: 50.5,
                lon_deg: -5.0,
            },
        ),
    };
    let m = h.mask(&req).expect("a mask");
    let at = |lat: f64, lon: f64| cell_of(&m, lat, lon);
    assert_eq!(at(50.05, -5.05), Cell::Check, "the mark's own cell");
    assert_eq!(at(50.06, -5.06), Cell::Check);
    // far off (about 15 nm): still open
    assert_eq!(at(50.4, -5.4), Cell::Open);
    // no mask from the caller: none from us (every segment is checked)
    let h2 = WithCircles {
        inner: &NoHazards,
        circles: vec![Circle::of_mark(mark, 1.0)],
    };
    assert!(h2.mask(&req).is_none());
}
