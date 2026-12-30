// SPDX-License-Identifier: GPL-3.0-or-later
//! Which picked places a run would refuse, asked of the charts.

use dhruva_plugin_sdk::dhruva::plugin::chart_query::{
    CheckOptions, Segment, SegmentClass, SegmentResult,
};
use dhruva_plugin_sdk::dhruva::plugin::types::HostError;
use routing_plugin::job::Pos;
use routing_plugin::limits::{Limits, run_min_depth_m};
use routing_plugin::verdict::{Checker, Verdict};
use std::cell::RefCell;

use SegmentClass::{Clear, Land, Shallow, Unknown};

fn at(lat_deg: f64) -> Pos {
    Pos {
        lat_deg,
        lon_deg: -3.0,
    }
}

/// What the charts say of one place: at the point, within the clearance,
/// and whether only the world map is there.
#[derive(Clone, Copy)]
struct Here(SegmentClass, SegmentClass, bool);

/// The charts, by latitude; they keep what they were asked.
struct Charts<'a> {
    here: &'a dyn Fn(f64) -> Here,
    asked: RefCell<Vec<(usize, f64, f64)>>,
}

impl<'a> Charts<'a> {
    fn new(here: &'a dyn Fn(f64) -> Here) -> Charts<'a> {
        Charts {
            here,
            asked: RefCell::new(Vec::new()),
        }
    }

    fn check(
        &self,
        segments: &[Segment],
        options: CheckOptions,
    ) -> Result<Vec<SegmentResult>, HostError> {
        self.asked
            .borrow_mut()
            .push((segments.len(), options.min_depth_m, options.clearance_m));
        Ok(segments
            .iter()
            .map(|s| {
                assert_eq!(s.from.lat_deg, s.to.lat_deg, "a leg of no length");
                let Here(point, near, base_map_only) = (self.here)(s.from.lat_deg);
                SegmentResult {
                    class: if options.clearance_m > 0.0 {
                        near
                    } else {
                        point
                    },
                    base_map_only,
                    first_fail: None,
                }
            })
            .collect())
    }

    fn bad(
        &self,
        known: &mut Checker,
        places: &[Pos],
        depth: f64,
        off: f64,
    ) -> Vec<(Pos, Verdict)> {
        known.bad(places, depth, off, |s, o| self.check(s, o))
    }
}

fn water(lat: f64) -> Here {
    match lat as i64 {
        1 => Here(Land, Land, false),
        2 => Here(Shallow, Shallow, false),
        3 => Here(Clear, Land, false),
        4 => Here(Clear, Shallow, false),
        5 => Here(Unknown, Unknown, false),
        6 => Here(Land, Land, true),
        7 => Here(Unknown, Land, false),
        _ => Here(Clear, Clear, false),
    }
}

#[test]
fn the_point_is_asked_first_then_its_clearance() {
    let charts = Charts::new(&water);
    let places: Vec<Pos> = (0..8).map(|i| at(i as f64)).collect();
    let bad = charts.bad(&mut Checker::default(), &places, 8.0, 185.2);
    assert_eq!(
        bad,
        [
            (at(1.0), Verdict::OnLand),
            (at(2.0), Verdict::TooShallow),
            (at(3.0), Verdict::TooClose),
            (at(4.0), Verdict::TooClose),
            (at(7.0), Verdict::TooClose),
        ]
    );
    // the run's own limits; what is bad at the point is not asked again
    assert_eq!(*charts.asked.borrow(), [(8, 8.0, 0.0), (6, 8.0, 185.2)]);
}

#[test]
fn with_no_clearance_there_is_one_question() {
    let charts = Charts::new(&water);
    assert!(
        charts
            .bad(&mut Checker::default(), &[at(3.0)], 2.0, 0.0)
            .is_empty()
    );
    assert_eq!(*charts.asked.borrow(), [(1, 2.0, 0.0)]);
}

#[test]
fn only_a_clear_place_is_remembered() {
    let charts = Charts::new(&water);
    let mut known = Checker::default();
    for _ in 0..2 {
        charts.bad(&mut known, &[at(0.0), at(2.0)], 8.0, 185.2);
    }
    // the second time only the bad one is asked
    assert_eq!(
        *charts.asked.borrow(),
        [(2, 8.0, 0.0), (1, 8.0, 185.2), (1, 8.0, 0.0)]
    );
    // nothing to ask: no call at all
    charts.asked.borrow_mut().clear();
    charts.bad(&mut known, &[at(0.0)], 8.0, 185.2);
    assert!(charts.asked.borrow().is_empty());
    // other limits, another question
    charts.bad(&mut known, &[at(0.0)], 9.0, 185.2);
    charts.bad(&mut known, &[at(0.0)], 8.0, 200.0);
    assert_eq!(charts.asked.borrow().len(), 4);
}

#[test]
fn a_better_chart_clears_a_bad_place_at_once() {
    let mut known = Checker::default();
    let coarse = |_| Here(Shallow, Shallow, false);
    assert_eq!(
        Charts::new(&coarse).bad(&mut known, &[at(0.0)], 8.0, 185.2),
        [(at(0.0), Verdict::TooShallow)]
    );
    assert!(
        Charts::new(&water)
            .bad(&mut known, &[at(0.0)], 8.0, 185.2)
            .is_empty()
    );
}

#[test]
fn sixty_four_places_are_remembered() {
    let charts = Charts::new(&|_| Here(Clear, Clear, false));
    let mut known = Checker::default();
    let places: Vec<Pos> = (0..65).map(|i| at(i as f64 / 10.0)).collect();
    charts.bad(&mut known, &places, 8.0, 0.0);
    charts.asked.borrow_mut().clear();
    charts.bad(&mut known, &places[1..], 8.0, 0.0);
    assert!(charts.asked.borrow().is_empty());
    charts.bad(&mut known, &places[..1], 8.0, 0.0);
    assert_eq!(charts.asked.borrow().len(), 1, "the oldest went");
}

#[test]
fn no_answer_an_error_and_the_world_map_say_nothing() {
    let mut known = Checker::default();
    let failed = known.bad(&[at(1.0)], 8.0, 185.2, |_, _| Err(HostError::Busy));
    assert!(failed.is_empty());
    let short = known.bad(&[at(1.0)], 8.0, 185.2, |_, _| Ok(Vec::new()));
    assert!(short.is_empty());
    // the second question fails: the first still counts
    let charts = Charts::new(&water);
    let half = known.bad(&[at(1.0), at(3.0)], 8.0, 185.2, |s, o| {
        if o.clearance_m > 0.0 {
            Err(HostError::RateLimited)
        } else {
            charts.check(s, o)
        }
    });
    assert_eq!(half, [(at(1.0), Verdict::OnLand)]);
    // nothing of all that was remembered
    assert_eq!(
        charts.bad(&mut known, &[at(3.0)], 8.0, 185.2),
        [(at(3.0), Verdict::TooClose)]
    );
    assert!(charts.bad(&mut known, &[at(6.0)], 8.0, 185.2).is_empty());
}

#[test]
fn the_limits_are_the_runs() {
    // never under the chart's safety depth
    assert_eq!(run_min_depth_m(0.0, Some(10.0)), 10.0);
    assert_eq!(run_min_depth_m(12.0, Some(10.0)), 12.0);
    assert_eq!(run_min_depth_m(3.0, None), 3.0);
    let l = Limits {
        off_land_nm: 0.5,
        ..Limits::default()
    };
    assert_eq!(l.clearance_m(), 926.0);
}
