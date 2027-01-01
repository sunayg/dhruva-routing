// SPDX-License-Identifier: GPL-3.0-or-later
//! Shapes known by geometry (`Hazards::keeps_out`), and charts that answer
//! no mask.

mod common;

use common::charts::{Box4, TestCharts};
use common::sky::{Ctl, Sky, T0};
use isochrone::config::{BoatModel, Config};
use isochrone::geo::{LatLon, gc_destination, gc_distance_nm};
use isochrone::hazards::{CheckOptions, Hazards, NoHazards, Segment, SegmentCheck};
use isochrone::result::{Finish, Outcome};
use isochrone::run::Request;
use passage::{Chart, LegSays, route};
use polar::{Boat, Polar};
use trip::via::{Circle, WithCircles};

const OPTS: CheckOptions = CheckOptions {
    min_depth_m: 0.0,
    clearance_m: 0.0,
};

fn ll(lat_deg: f64, lon_deg: f64) -> LatLon {
    LatLon { lat_deg, lon_deg }
}

/// 6 kn at every angle.
fn flat() -> Config {
    let bytes = include_bytes!("../../../testdata/polars/flat-6kn.pol");
    Config::new_route_defaults(BoatModel::Sail(Boat {
        polars: vec![Polar::open_bytes("flat-6kn.pol", bytes).expect("polar")],
    }))
}

fn go(a: LatLon, b: LatLon, charts: &dyn Hazards) -> Outcome {
    let req = Request::new(a, b, T0, flat());
    // 6 m/s from the west
    let sky = Sky::steady(270.0, 6.0 * 3.6 / 1.852);
    route(&req, &sky, charts, &mut Ctl::default()).expect("an outcome")
}

/// Open water, with one shape known by geometry alone: its check says clear.
struct Shape;
impl Hazards for Shape {
    fn check_segments(&self, s: &[Segment], _o: &CheckOptions) -> Vec<SegmentCheck> {
        vec![SegmentCheck::CLEAR; s.len()]
    }
    fn keeps_out(&self, s: &Segment) -> bool {
        s.from.lon_deg.max(s.to.lon_deg) > 60.1
    }
}

#[test]
fn a_leg_a_shape_forbids_is_shut_without_asking_the_charts() {
    let mut c = Chart::new(&Shape, OPTS, false);
    let says = c.leg(ll(10.0, 60.0), ll(10.0, 60.2), false);
    assert!(matches!(says, LegSays::Shut { .. }), "{says:?}");
    let says = c.leg(ll(10.0, 60.0), ll(10.0, 60.05), true);
    assert!(!matches!(says, LegSays::Shut { .. }), "{says:?}");
}

#[test]
fn goes_round_a_circle_next_to_the_start() {
    // (in open sea: the land map, which guides the sketch, has no land here)
    let mark = ll(48.999488, -7.0);
    let start = gc_destination(mark, 330.0, 0.5064);
    let end = gc_destination(mark, 120.0, 30.0);
    let round = WithCircles {
        inner: &NoHazards,
        circles: vec![Circle::of_mark(mark, 0.5)],
    };
    let free = go(start, end, &NoHazards);
    let out = go(start, end, &round);
    assert_eq!(out.finish, Finish::Reached);
    for w in out.route.windows(2) {
        assert!(
            Circle::of_mark(mark, 0.5)
                .first_hit(w[0].at, w[1].at)
                .is_none(),
            "{:?}",
            w
        );
    }
    let (a, b) = (
        (out.arrival_ms.expect("there") - T0) as f64,
        (free.arrival_ms.expect("there") - T0) as f64,
    );
    assert!(a <= 1.02 * b, "{:.3} h, free {:.3} h", a / 3.6e6, b / 3.6e6);
    assert!(gc_distance_nm(start, mark) < 0.51, "on the edge");
}

#[test]
fn charts_with_no_mask_but_checks_give_a_route() {
    let mut sea = TestCharts::open();
    sea.answer.set(common::charts::Answer::NoMask);
    let (a, b) = (ll(15.0, 65.0), ll(15.0, 65.7));
    let out = go(a, b, &sea);
    assert_eq!(out.finish, Finish::Reached);
    assert!(out.route_check.as_ref().is_some_and(|c| c.complete));
    // and the exact check still has the last word
    sea.walls.push(Box4(14.9, 65.35, 15.1, 65.4));
    let out = go(a, b, &sea);
    assert_eq!(out.finish, Finish::Reached);
    let path: Vec<LatLon> = out.route.iter().map(|p| p.at).collect();
    assert_eq!(sea.touches(&path), None);
}
