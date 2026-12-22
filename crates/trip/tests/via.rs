// SPDX-License-Identifier: GPL-3.0-or-later
//! The no-go circle supplied to a leg through the hazards.

mod support;

use isochrone::geo::gc_destination;
use isochrone::hazards::{
    Cell, CheckOptions, Hazards, Mask, MaskRequest, NoHazards, Segment, SegmentClass,
};
use support::*;
use trip::via::{Circle, WithCircles};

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
        Some(Mask {
            south_deg: r.south_deg,
            west_deg: r.west_deg,
            cell_deg: r.cell_deg,
            columns,
            rows,
            cells: vec![Cell::Open; (columns * rows) as usize],
        })
    }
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
    };
    let m = h.mask(&req).expect("a mask");
    let at = |lat: f64, lon: f64| {
        let r = ((lat - m.south_deg) / m.cell_deg) as usize;
        let c = ((lon - m.west_deg) / m.cell_deg) as usize;
        m.cells[r * m.columns as usize + c]
    };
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
