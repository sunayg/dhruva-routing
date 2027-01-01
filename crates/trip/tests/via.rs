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

fn seg(from: isochrone::geo::LatLon, to: isochrone::geo::LatLon) -> Segment {
    Segment { from, to }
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
fn a_shape_past_180_keeps_legs_out() {
    let h = WithCircles {
        inner: &NoHazards,
        circles: vec![Circle::of_mark(ll(10.25, -179.5), 1.0)],
    };
    assert!(h.keeps_out(&seg(ll(10.25, 179.9), ll(10.25, -179.0))));
    assert!(!h.keeps_out(&seg(ll(10.25, 179.2), ll(10.25, 179.9))));
    let g = Gate::new(ll(10.1, -179.5), ll(10.4, -179.5), 90.0, ll(10.25, -179.5));
    let b = WithBarriers {
        inner: &NoHazards,
        gates: vec![g],
        own: vec![],
    };
    assert!(b.keeps_out(&seg(ll(10.25, -179.4), ll(10.25, -179.6))));
    assert!(!b.keeps_out(&seg(ll(10.25, -179.6), ll(10.25, -179.4))));
}

/// Open water with no depths.
struct Uncharted;
impl Hazards for Uncharted {
    fn check_segments(
        &self,
        s: &[Segment],
        _o: &CheckOptions,
    ) -> Vec<isochrone::hazards::SegmentCheck> {
        vec![isochrone::hazards::SegmentCheck::CLEAR; s.len()]
    }
    fn mask(&self, r: &MaskRequest) -> Option<Mask> {
        let mut m = OpenMask.mask(r)?;
        for row in 0..m.rows() {
            for col in 0..m.columns() {
                m.set(col, row, Cell::OpenUncharted);
            }
        }
        Some(m)
    }
}

/// A fine block of the mask round 50°N 5°W.
fn fine_block() -> MaskRequest {
    MaskRequest {
        south_deg: 49.975,
        west_deg: -5.025,
        north_deg: 50.025,
        east_deg: -4.975,
        cell_deg: 0.001,
        options: OPTS,
        passage: (ll(49.975, -5.025), ll(50.025, -4.975)),
    }
}

/// The chart's mask is given on as it is: shapes are told by geometry.
#[test]
fn the_wrappers_paint_nothing() {
    let c = WithCircles {
        inner: &Uncharted,
        circles: vec![Circle::of_mark(ll(50.0, -5.0), 0.2)],
    };
    let line = Gate::new(ll(49.9, -5.0), ll(50.1, -5.0), 90.0, ll(50.0, -5.0));
    let b = WithBarriers {
        inner: &c,
        gates: vec![line.clone()],
        own: vec![line],
    };
    assert_eq!(b.mask(&fine_block()), Uncharted.mask(&fine_block()));
    let none = WithCircles {
        inner: &NoHazards,
        circles: vec![Circle::of_mark(ll(50.0, -5.0), 0.2)],
    };
    assert_eq!(none.mask(&fine_block()), None);
}

#[test]
fn keeps_out_is_what_the_check_says_and_passes_on_to_the_inner() {
    let mark = ll(50.0, -5.0);
    let c = WithCircles {
        inner: &NoHazards,
        circles: vec![Circle::of_mark(mark, 0.5)],
    };
    let line = Gate::new(ll(49.9, -4.9), ll(50.1, -4.9), 90.0, ll(50.0, -4.9));
    let b = WithBarriers {
        inner: &c,
        gates: vec![],
        own: vec![line],
    };
    let west = gc_destination(mark, 270.0, 3.0);
    let east = gc_destination(mark, 90.0, 5.0);
    let north = gc_destination(mark, 0.0, 3.0);
    for s in [
        seg(west, north),
        seg(west, mark),
        seg(east, ll(50.0, -4.95)),
        seg(ll(50.0, -4.95), east),
    ] {
        let land = b.check_segments(&[s], &OPTS)[0].class == SegmentClass::Land;
        assert_eq!(b.keeps_out(&s), land, "{s:?}");
    }
}
