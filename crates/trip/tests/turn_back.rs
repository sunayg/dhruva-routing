// SPDX-License-Identifier: GPL-3.0-or-later
//! A start whose way out leads away from the destination (dhruva-nav #270):
//! the leg is run once more with any diverted course.

mod support;

use isochrone::config::Step;
use isochrone::geo::gc_destination;
use isochrone::hazards::{CheckOptions, Hazards, NoHazards, Segment, SegmentCheck};
use isochrone::result::{BlockReason, Control, Finish, Isochrone, NoControl, Progress};
use isochrone::run::{Request, route};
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

const WATER: Step = Step::FollowWater {
    min_s: 300.0,
    max_s: 10800.0,
};

/// One run of the leg as it was made before, with this diverted course.
fn one_run(land: &BoxLand, diverted_deg: f64) -> isochrone::result::Outcome {
    run_with(land, diverted_deg, settings().config.step)
}

fn run_with(land: &BoxLand, diverted_deg: f64, step: Step) -> isochrone::result::Outcome {
    let t = trip();
    let mut config = settings().config;
    config.step = step;
    config.max_diverted_course_deg = diverted_deg;
    config.keep_start_with_any_child = true;
    let w = uniform_wind(6.0, 270.0, 48);
    let req = Request::new(t.start, t.end, T0, config);
    route(&req, &w, land, &mut NoControl).expect("run")
}

#[test]
fn a_leg_no_point_could_leave_is_run_again_with_any_diverted_course() {
    let land = basin(0.25);
    let first = one_run(&land, 120.0);
    assert!(
        matches!(
            first.finish,
            Finish::Blocked {
                reason: BlockReason::NoPointCouldMove,
                ..
            }
        ),
        "{:?}",
        first.finish
    );
    let second = one_run(&land, 180.0);
    let w = uniform_wind(6.0, 270.0, 48);
    let out = plan(&trip(), &settings(), &w, &land, &mut NoControl);
    assert_eq!(out.status, TripStatus::Complete);
    assert_eq!(out.legs[0].route, second.route);
    // the work of both runs was done
    let done = out.legs[0].work;
    assert_eq!(
        done.candidates,
        first.work.candidates + second.work.candidates
    );
    assert_eq!(
        done.isochrones,
        first.work.isochrones + second.work.isochrones
    );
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

/// Says stop as soon as the steps start over.
#[derive(Default)]
struct StopAtTheSecondRun {
    last_step: u32,
    again: bool,
}

impl Control for StopAtTheSecondRun {
    fn cancelled(&mut self) -> bool {
        self.again
    }
    fn progress(&mut self, p: &Progress) {
        self.again |= p.step < self.last_step;
        self.last_step = p.step;
    }
    fn isochrone(&mut self, _: &Isochrone) {}
}

impl TripControl for StopAtTheSecondRun {}

#[test]
fn a_cancel_during_the_second_run_cancels_the_trip() {
    // shut in, but with room for a few steps before no point can move
    let land = BoxLand(vec![
        box_nm(-20.0, -20.0, 20.0, -18.0),
        box_nm(-20.0, -20.0, -18.0, 20.0),
        box_nm(18.0, -20.0, 20.0, 20.0),
        box_nm(-20.0, 18.0, 20.0, 20.0),
    ]);
    let start = ll(50.0, -5.0);
    let t = Trip::new(start, T0, Vec::new(), ll(50.0, -3.0));
    let w = uniform_wind(6.0, 270.0, 48);
    let mut ctl = StopAtTheSecondRun::default();
    let out = plan(&t, &settings(), &w, &land, &mut ctl);
    assert!(ctl.again, "there was a second run");
    assert_eq!(out.status, TripStatus::Cancelled { leg: 0 });
}

/// The polar is read below its lightest wind too, so with any course
/// allowed a sailing boat would creep off in a flat calm.
#[test]
fn a_sailing_boat_with_no_wind_is_not_run_again() {
    let w = uniform_wind(0.0, 225.0, 72);
    let t = Trip::new(ll(50.0, -5.0), T0, Vec::new(), ll(49.99, -3.45));
    let out = plan(&t, &settings(), &w, &NoHazards, &mut NoControl);
    assert!(
        !matches!(out.status, TripStatus::Complete),
        "{:?}",
        out.status
    );
}

/// The second run has both the step that follows the water and any diverted
/// course; the first has neither.
#[test]
fn the_second_run_follows_the_water_too() {
    let land = basin(0.25);
    let first = one_run(&land, 120.0);
    let second = run_with(&land, 180.0, WATER);
    let w = uniform_wind(6.0, 270.0, 48);
    let mut s = settings();
    s.retry_step = Some(WATER);
    let out = plan(&trip(), &s, &w, &land, &mut NoControl);
    assert_eq!(out.status, TripStatus::Complete);
    assert_eq!(out.legs[0].route, second.route);
    assert_eq!(
        out.legs[0].work.candidates,
        first.work.candidates + second.work.candidates
    );
}

/// Counts the legs run again.
#[derive(Default)]
struct CountAgain(u32);

impl Control for CountAgain {
    fn cancelled(&mut self) -> bool {
        false
    }
    fn progress(&mut self, _: &Progress) {}
    fn isochrone(&mut self, _: &Isochrone) {}
}

impl TripControl for CountAgain {
    fn leg_again(&mut self, _leg: usize) {
        self.0 += 1;
    }
}

#[test]
fn a_becalmed_sailing_boat_gets_no_second_run_of_either_kind() {
    let w = uniform_wind(0.0, 225.0, 72);
    let mut s = settings();
    s.retry_step = Some(WATER);
    let mut ctl = CountAgain::default();
    let out = plan(&trip(), &s, &w, &basin(0.0), &mut ctl);
    assert_ne!(out.status, TripStatus::Complete);
    assert_eq!(ctl.0, 0);
}

/// The engine says the front holds the end, but no leg to it is clear: the
/// end is not reached, and the draft does not cross land to get there.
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

/// The second run is stopped at its chart calls, and then the first run's
/// result is what there is.
#[test]
fn a_second_run_out_of_chart_calls_leaves_the_first_result() {
    let land = basin(0.25);
    let first = one_run(&land, 120.0);
    let w = uniform_wind(6.0, 270.0, 48);
    let mut s = settings();
    s.retry_step = Some(WATER);
    s.retry_max_chart_calls = 3;
    let mut ctl = CountAgain::default();
    let out = plan(&trip(), &s, &w, &land, &mut ctl);
    assert_eq!(ctl.0, 1);
    assert_eq!(
        out.status,
        TripStatus::Blocked {
            leg: 0,
            finish: first.finish.clone()
        }
    );
    assert_eq!(out.legs[0].route, first.route);
}

/// The same for a second run that does not fit the memory left, or ends in
/// any other way than at the end.
#[test]
fn a_second_run_that_hits_the_step_limit_leaves_the_first_result() {
    let land = basin(0.25);
    let first = one_run(&land, 120.0);
    let w = uniform_wind(6.0, 270.0, 48);
    let mut s = settings();
    s.retry_step = Some(Step::Fixed(60.0));
    // room for the first run, far too little for minute steps
    s.max_steps = first.isochrones.len() as u32 + 2;
    let out = plan(&trip(), &s, &w, &land, &mut NoControl);
    assert_eq!(
        out.status,
        TripStatus::Blocked {
            leg: 0,
            finish: first.finish
        }
    );
}
