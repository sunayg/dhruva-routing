// SPDX-License-Identifier: GPL-3.0-or-later
//! A start whose way out leads away from the destination (dhruva-nav #270),
//! and one that cannot be left at all.

mod support;

use isochrone::geo::gc_destination;
use isochrone::hazards::{CheckOptions, Hazards, NoHazards, Segment, SegmentCheck};
use isochrone::result::{BlockReason, Control, Finish, Isochrone, NoControl, Progress};
use support::*;
use trip::{Trip, TripControl, TripStatus, plan};

fn box_nm(x0: f64, y0: f64, x1: f64, y1: f64) -> [f64; 4] {
    let kx = 60.0 * 50f64.to_radians().cos();
    [
        50.0 + y0 / 60.0,
        -5.0 + x0 / kx,
        50.0 + y1 / 60.0,
        -5.0 + x1 / kx,
    ]
}

/// Walls 0.6 nm from the start, with a mouth `half_nm` either side of north.
fn basin(half_nm: f64) -> BoxLand {
    BoxLand(vec![
        box_nm(-0.8, -0.8, 0.8, -0.6),
        box_nm(-0.8, -0.8, -0.6, 0.8),
        box_nm(0.6, -0.8, 0.8, 0.8),
        box_nm(-0.8, 0.6, -half_nm, 0.8),
        box_nm(half_nm, 0.6, 0.8, 0.8),
    ])
}

fn trip() -> Trip {
    let start = ll(50.0, -5.0);
    // south east: behind the mouth
    let end = gc_destination(start, 143.0, 5.0);
    Trip::new(start, T0, Vec::new(), end)
}

#[test]
fn a_basin_whose_mouth_leads_away_is_left() {
    let land = basin(0.25);
    let w = uniform_wind(6.0, 270.0, 48);
    let out = plan(&trip(), &settings(), &w, &land, &mut NoControl);
    assert_eq!(out.status, TripStatus::Complete);
    let o = CheckOptions {
        min_depth_m: 0.0,
        clearance_m: 0.0,
    };
    for c in out.legs[0].route.windows(2) {
        let s = Segment {
            from: c[0].at,
            to: c[1].at,
        };
        assert_eq!(land.check_segments(&[s], &o)[0], SegmentCheck::CLEAR);
    }
}

#[test]
fn a_shut_basin_is_still_blocked() {
    let w = uniform_wind(6.0, 270.0, 48);
    let out = plan(&trip(), &settings(), &w, &basin(0.0), &mut NoControl);
    assert!(
        matches!(out.status, TripStatus::Blocked { leg: 0, .. }),
        "{:?}",
        out.status
    );
}

/// Says stop once some progress has been made.
#[derive(Default)]
struct StopOnceUnderWay(bool);

impl Control for StopOnceUnderWay {
    fn cancelled(&mut self) -> bool {
        self.0
    }
    fn progress(&mut self, _: &Progress) {
        self.0 = true;
    }
    fn isochrone(&mut self, _: &Isochrone) {}
}

impl TripControl for StopOnceUnderWay {}

#[test]
fn a_cancel_during_the_search_cancels_the_trip() {
    let start = ll(50.0, -5.0);
    let t = Trip::new(start, T0, Vec::new(), ll(50.0, -3.0));
    let w = uniform_wind(6.0, 270.0, 48);
    let mut ctl = StopOnceUnderWay::default();
    let out = plan(&t, &settings(), &w, &BoxLand(Vec::new()), &mut ctl);
    assert!(ctl.0, "the search was under way");
    assert_eq!(out.status, TripStatus::Cancelled { leg: 0 });
}

/// The polar is read below its lightest wind too, so with any course
/// allowed a sailing boat would creep off in a flat calm.
#[test]
fn a_sailing_boat_with_no_wind_goes_nowhere() {
    let w = uniform_wind(0.0, 225.0, 72);
    let t = Trip::new(ll(50.0, -5.0), T0, Vec::new(), ll(49.99, -3.45));
    let out = plan(&t, &settings(), &w, &NoHazards, &mut NoControl);
    assert!(
        !matches!(out.status, TripStatus::Complete),
        "{:?}",
        out.status
    );
}

#[test]
fn a_becalmed_sailing_boat_in_a_basin_goes_nowhere() {
    let w = uniform_wind(0.0, 225.0, 72);
    let out = plan(&trip(), &settings(), &w, &basin(0.25), &mut NoControl);
    assert_ne!(out.status, TripStatus::Complete);
}

/// An end shut in by land is not reached, and the draft does not cross land to get there.
#[test]
fn an_end_shut_in_by_land_is_not_reached() {
    let start = ll(50.0, -5.0);
    let t = Trip::new(start, T0, Vec::new(), ll(50.0 + 5.0 / 60.0, -5.0));
    let land = BoxLand(vec![
        box_nm(-0.8, 4.2, 0.8, 4.4),
        box_nm(-0.8, 4.2, -0.6, 5.8),
        box_nm(0.6, 4.2, 0.8, 5.8),
        box_nm(-0.8, 5.6, 0.8, 5.8),
    ]);
    let w = uniform_wind(6.0, 270.0, 48);
    let out = plan(&t, &settings(), &w, &land, &mut NoControl);
    assert!(
        matches!(
            out.status,
            TripStatus::Blocked {
                leg: 0,
                finish: Finish::Blocked {
                    reason: BlockReason::NoPointCouldMove,
                    ..
                }
            }
        ),
        "{:?}",
        out.status
    );
    assert_eq!(out.legs[0].arrival_ms, None);
    let at: Vec<_> = out.draft.points.iter().map(|p| p.at).collect();
    for c in at.windows(2) {
        let s = Segment {
            from: c[0],
            to: c[1],
        };
        let o = CheckOptions {
            min_depth_m: 0.0,
            clearance_m: 0.0,
        };
        assert_eq!(land.check_segments(&[s], &o)[0], SegmentCheck::CLEAR);
    }
}
