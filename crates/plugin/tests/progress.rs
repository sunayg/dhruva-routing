// SPDX-License-Identifier: GPL-3.0-or-later
//! B2: what the job says while it runs (design §7.4): two stage lines, then
//! "<time> · <n> nm to go", and a time-left estimate once the run passes
//! 10 s. Cancel is asked at every step.

use dhruva_plugin_sdk::prelude::{Feature, Geometry, LineStyle};
use isochrone::geo::LatLon;
use isochrone::result::{Control, Isochrone, Progress, Ring};
use routing_plugin::job::JobIo;
use routing_plugin::progress::{
    CHECKING_CHARTS, LOADING_WEATHER, Reporter, day_name, left_text, progress_line, time_left_s,
};
use routing_plugin::text::SEARCHING_CLOSER;
use std::cell::{Cell, RefCell};
use trip::TripControl;

struct FakeIo {
    said: RefCell<Vec<(Option<f32>, String)>>,
    elapsed_s: Cell<f64>,
    cancel: Cell<bool>,
    cancel_asked: Cell<u32>,
    /// `(elapsed, features)` of each isochrone layer shown.
    layers: RefCell<Vec<(f64, usize)>>,
    /// The features of the last one.
    shown: RefCell<Vec<Feature>>,
}

impl FakeIo {
    fn new() -> FakeIo {
        FakeIo {
            said: RefCell::new(Vec::new()),
            elapsed_s: Cell::new(0.0),
            cancel: Cell::new(false),
            cancel_asked: Cell::new(0),
            layers: RefCell::new(Vec::new()),
            shown: RefCell::new(Vec::new()),
        }
    }
    fn texts(&self) -> Vec<String> {
        self.said.borrow().iter().map(|(_, t)| t.clone()).collect()
    }
}

impl JobIo for FakeIo {
    fn cancelled(&self) -> bool {
        self.cancel_asked.set(self.cancel_asked.get() + 1);
        self.cancel.get()
    }
    fn report(&self, fraction: Option<f32>, text: &str) {
        self.said.borrow_mut().push((fraction, text.to_string()));
    }
    fn elapsed_s(&self) -> f64 {
        self.elapsed_s.get()
    }
    fn show_isochrones(&self, features: Vec<Feature>) {
        self.layers
            .borrow_mut()
            .push((self.elapsed_s.get(), features.len()));
        *self.shown.borrow_mut() = features;
    }
    fn sleep_ms(&self, ms: u64) {
        self.elapsed_s
            .set(self.elapsed_s.get() + ms as f64 / 1000.0);
    }
}

fn step(n: u32, time_ms: i64, nm_to_go: f64) -> Progress {
    Progress {
        step: n,
        time_ms,
        fraction: 1.0 - nm_to_go / 100.0,
        nm_to_go,
        candidates: 0,
    }
}

// 2027-01-06 was a Wednesday: 1_798_761_600_000 is 2027-01-01 00:00 UTC, a Friday.
const FRI_0000: i64 = 1_798_761_600_000;

#[test]
fn day_name_is_the_utc_weekday() {
    assert_eq!(day_name(FRI_0000), "Fri");
    assert_eq!(day_name(FRI_0000 + 5 * 86_400_000 + 14 * 3_600_000), "Wed");
    assert_eq!(day_name(-86_400_000), "Wed");
}

#[test]
fn progress_line_reads_nm_to_go_and_no_time() {
    assert_eq!(progress_line(182.4, None), "182 nm to go");
    assert_eq!(progress_line(7.26, None), "7.3 nm to go");
    assert_eq!(
        progress_line(182.4, Some(130.0)),
        "182 nm to go · 2 min left"
    );
}

#[test]
fn no_time_left_before_ten_seconds() {
    assert_eq!(time_left_s(9.99, 5, 100.0, 50.0), None);
    assert!(time_left_s(10.0, 5, 100.0, 50.0).is_some());
}

#[test]
fn no_time_left_when_no_progress_yet() {
    assert_eq!(time_left_s(30.0, 3, 100.0, 100.0), None);
    assert_eq!(time_left_s(30.0, 0, 100.0, 90.0), None);
}

#[test]
fn time_left_is_the_time_per_step_times_the_steps_still_needed() {
    // 20 s for 4 steps that covered 40 of 100 nm: 10 nm a step, 5 s a
    // step, 60 nm to go is 6 more steps, 30 s.
    let left = time_left_s(20.0, 4, 100.0, 60.0).unwrap();
    assert!((left - 30.0).abs() < 1e-9, "{left}");
}

#[test]
fn left_text_rounds_to_ten_seconds_under_a_minute_and_a_half() {
    assert_eq!(left_text(4.0), "10 s left");
    assert_eq!(left_text(34.0), "30 s left");
    assert_eq!(left_text(86.0), "90 s left");
}

#[test]
fn left_text_rounds_to_whole_minutes_after_that() {
    assert_eq!(left_text(95.0), "2 min left");
    assert_eq!(left_text(130.0), "2 min left");
    assert_eq!(left_text(3000.0), "50 min left");
}

#[test]
fn stage_lines_come_before_the_first_isochrone() {
    let io = FakeIo::new();
    let mut r = Reporter::new(&io, 100.0);
    r.stage(LOADING_WEATHER);
    r.stage(CHECKING_CHARTS);
    r.progress(&step(1, FRI_0000, 95.0));
    assert_eq!(
        io.texts(),
        ["Loading weather…", "Checking charts…", "95 nm to go"]
    );
    // a stage line has no fraction; a step has one
    assert_eq!(io.said.borrow()[0].0, None);
    assert!(io.said.borrow()[2].0.is_some());
}

#[test]
fn the_fraction_is_the_share_of_the_distance_covered() {
    let io = FakeIo::new();
    let mut r = Reporter::new(&io, 100.0);
    r.progress(&step(1, FRI_0000, 75.0));
    let f = io.said.borrow()[0].0.unwrap();
    assert!((f - 0.25).abs() < 1e-6, "{f}");
}

#[test]
fn past_ten_seconds_the_line_adds_time_left() {
    let io = FakeIo::new();
    let mut r = Reporter::new(&io, 100.0);
    io.elapsed_s.set(2.0);
    r.progress(&step(1, FRI_0000, 90.0));
    io.elapsed_s.set(20.0);
    r.progress(&step(4, FRI_0000 + 4 * 3_600_000, 60.0));
    let t = io.texts();
    assert!(!t[0].contains("left"), "{t:?}");
    assert_eq!(t[1], "60 nm to go · 30 s left");
}

#[test]
fn many_progress_calls_in_one_step_are_thinned() {
    let io = FakeIo::new();
    let mut r = Reporter::new(&io, 100.0);
    for _ in 0..50 {
        r.progress(&step(1, FRI_0000, 90.0));
    }
    assert_eq!(io.said.borrow().len(), 1);
    io.elapsed_s.set(1.0);
    r.progress(&step(1, FRI_0000, 90.0));
    assert_eq!(io.said.borrow().len(), 2, "a second later it is said again");
    r.progress(&step(2, FRI_0000, 85.0));
    assert_eq!(io.said.borrow().len(), 3, "a new step is always said");
}

#[test]
fn cancel_is_asked_every_time_the_engine_asks() {
    let io = FakeIo::new();
    let mut r = Reporter::new(&io, 100.0);
    assert!(!r.cancelled());
    assert!(!r.cancelled());
    assert_eq!(io.cancel_asked.get(), 2);
    io.cancel.set(true);
    assert!(r.cancelled());
}

#[test]
fn with_via_points_the_fraction_and_distance_run_over_the_whole_trip() {
    // two legs of 60 and 40 nm
    let io = FakeIo::new();
    let mut r = Reporter::with_legs(&io, &[60.0, 40.0]);
    r.leg_started(0, 2, FRI_0000);
    r.progress(&step(1, FRI_0000, 30.0));
    // halfway along leg 1: 30 + 40 nm to go of 100
    assert_eq!(io.texts()[0], "70 nm to go");
    let f1 = io.said.borrow()[0].0.unwrap();
    assert!((f1 - 0.30).abs() < 1e-6, "{f1}");
    r.leg_started(1, 2, FRI_0000 + 3_600_000);
    // the engine counts steps and distance again from zero for leg 2
    r.progress(&step(1, FRI_0000 + 3_600_000, 40.0));
    let f2 = io.said.borrow()[1].0.unwrap();
    assert!(f2 >= f1, "the fraction never goes back: {f1} then {f2}");
    assert!((f2 - 0.60).abs() < 1e-6, "{f2}");
    assert!(io.texts()[1].contains("40 nm to go"), "{:?}", io.texts());
}

#[test]
fn with_via_points_the_time_left_counts_steps_of_all_legs() {
    let io = FakeIo::new();
    let mut r = Reporter::with_legs(&io, &[50.0, 50.0]);
    r.leg_started(0, 2, FRI_0000);
    r.progress(&step(5, FRI_0000, 0.0));
    r.leg_started(1, 2, FRI_0000);
    io.elapsed_s.set(20.0);
    // 10 steps in all so far (5 + 5): 20 s for 75 nm covered of 100
    r.progress(&step(5, FRI_0000, 25.0));
    let t = io.texts();
    // 25 nm left at 7.5 nm a step is 3.33 steps, 2 s a step: about 10 s
    assert!(t[1].ends_with("10 s left"), "{t:?}");
}

#[test]
fn a_sleep_is_taken_in_small_slices_and_stops_when_cancelled() {
    let mut slept = Vec::new();
    let mut asked = 0;
    routing_plugin::progress::sleep_in_slices(
        2_000,
        100,
        || {
            asked += 1;
            asked > 3
        },
        |ms| slept.push(ms),
    );
    assert_eq!(slept, [100, 100, 100], "cancelled after three slices");
    let mut total = 0;
    routing_plugin::progress::sleep_in_slices(950, 100, || false, |ms| total += ms);
    assert_eq!(total, 950, "the whole time when not cancelled");
}

// ------------------------------------------------- the isochrone layer

fn front(n: i64) -> Isochrone {
    let points: Vec<LatLon> = (0..6)
        .map(|i| LatLon {
            lat_deg: 50.0 + 0.01 * (n + 1) as f64 * (i as f64).sin(),
            lon_deg: -5.0 + 0.01 * (n + 1) as f64 * (i as f64).cos(),
        })
        .collect();
    Isochrone {
        time_ms: FRI_0000 + n * 3_600_000,
        delta_s: 3600.0,
        rings: vec![Ring {
            inverted: false,
            parent: None,
            nodes: vec![0; points.len()],
            points,
        }],
    }
}

/// What the engine does with a new front: shows it, its best way, then
/// says how far it is.
fn made(r: &mut Reporter, iso: &Isochrone, way: &[LatLon]) {
    r.isochrone(iso);
    r.best_so_far(way);
    r.progress(&step(1, iso.time_ms, 50.0));
}

/// A way of `n` points north from `lat`.
fn way(lat: f64, n: usize) -> Vec<LatLon> {
    (0..n)
        .map(|i| LatLon {
            lat_deg: lat + 0.1 * i as f64,
            lon_deg: -5.0,
        })
        .collect()
}

/// The latitudes of the dotted line shown, if any.
fn dotted(io: &FakeIo) -> Vec<f64> {
    let shown = io.shown.borrow();
    let mut lines = shown.iter().filter_map(|f| match &f.geometry {
        Geometry::Polyline(p) if matches!(p.style, LineStyle::Dot) => Some(p),
        _ => None,
    });
    let line = lines.next();
    assert!(lines.next().is_none(), "one way");
    line.map_or_else(Vec::new, |l| {
        l.points
            .iter()
            .map(|p| (p.lat_deg * 10.0).round() / 10.0)
            .collect()
    })
}

#[test]
fn the_isochrone_layer_is_replaced_at_most_once_a_second() {
    let io = FakeIo::new();
    let mut r = Reporter::new(&io, 100.0);
    for (i, t) in [0.0, 0.3, 0.6, 1.0, 1.2].into_iter().enumerate() {
        io.elapsed_s.set(t);
        made(&mut r, &front(i as i64), &[]);
    }
    // at 0.0 and at 1.0; the second holds the four fronts so far
    assert_eq!(*io.layers.borrow(), [(0.0, 1), (1.0, 4)]);
}

#[test]
fn a_front_and_its_way_are_shown_together() {
    let io = FakeIo::new();
    let mut r = Reporter::new(&io, 100.0);
    made(&mut r, &front(0), &way(50.0, 2));
    assert_eq!(*io.layers.borrow(), [(0.0, 2)]);
    io.elapsed_s.set(1.0);
    r.isochrone(&front(1));
    assert_eq!(io.layers.borrow().len(), 1, "waits for its way");
    r.best_so_far(&way(50.0, 3));
    r.progress(&step(2, FRI_0000, 50.0));
    assert_eq!(dotted(&io), [50.0, 50.1, 50.2]);
    assert_eq!(io.layers.borrow()[1], (1.0, 3));
}

#[test]
fn a_front_with_no_way_is_still_shown() {
    let io = FakeIo::new();
    let mut r = Reporter::new(&io, 100.0);
    made(&mut r, &front(0), &way(50.0, 2));
    io.elapsed_s.set(1.0);
    r.isochrone(&front(1));
    r.progress(&step(2, FRI_0000, 50.0));
    assert_eq!(*io.layers.borrow(), [(0.0, 2), (1.0, 2)]);
    assert!(dotted(&io).is_empty(), "not the way of the front before");
}

#[test]
fn a_front_held_back_is_shown_by_a_later_word_in_the_same_step() {
    let io = FakeIo::new();
    let mut r = Reporter::new(&io, 100.0);
    made(&mut r, &front(0), &[]);
    io.elapsed_s.set(0.5);
    made(&mut r, &front(1), &[]);
    io.elapsed_s.set(1.5);
    r.progress(&step(1, FRI_0000, 50.0));
    assert_eq!(*io.layers.borrow(), [(0.0, 1), (1.5, 2)]);
}

#[test]
fn the_ways_of_the_legs_finished_lead_to_this_legs() {
    let io = FakeIo::new();
    let mut r = Reporter::with_legs(&io, &[50.0, 50.0, 50.0]);
    r.leg_started(0, 3, FRI_0000);
    made(&mut r, &front(0), &way(50.0, 2));
    io.elapsed_s.set(1.0);
    made(&mut r, &front(1), &way(50.0, 3));
    r.leg_started(1, 3, FRI_0000);
    io.elapsed_s.set(2.0);
    made(&mut r, &front(2), &way(51.0, 2));
    assert_eq!(dotted(&io), [50.0, 50.1, 50.2, 51.0, 51.1]);
    r.leg_started(2, 3, FRI_0000);
    io.elapsed_s.set(3.0);
    made(&mut r, &front(3), &way(52.0, 2));
    assert_eq!(dotted(&io), [50.0, 50.1, 50.2, 51.0, 51.1, 52.0, 52.1]);
    // run again: this leg's way goes, the others stay
    r.leg_again(2);
    io.elapsed_s.set(4.0);
    r.progress(&step(1, FRI_0000, 50.0));
    assert_eq!(dotted(&io), [50.0, 50.1, 50.2, 51.0, 51.1]);
}

#[test]
fn a_front_shown_twice_in_a_step_is_one_front() {
    let io = FakeIo::new();
    let mut r = Reporter::new(&io, 100.0);
    made(&mut r, &front(0), &[]);
    io.elapsed_s.set(2.0);
    made(&mut r, &front(0), &[]);
    assert_eq!(io.layers.borrow()[1].1, 1);
}

fn front_at(time_ms: i64) -> Isochrone {
    Isochrone {
        time_ms,
        delta_s: 3600.0,
        rings: vec![Ring {
            inverted: false,
            parent: None,
            points: vec![
                LatLon {
                    lat_deg: 50.0,
                    lon_deg: -5.0,
                },
                LatLon {
                    lat_deg: 50.1,
                    lon_deg: -5.0,
                },
            ],
            nodes: vec![0, 1],
        }],
    }
}

#[test]
fn a_leg_run_again_takes_its_first_fronts_off_the_chart() {
    let h = 3_600_000;
    let io = FakeIo::new();
    let mut r = Reporter::with_legs(&io, &[50.0, 50.0]);
    r.leg_started(0, 2, FRI_0000);
    made(&mut r, &front_at(FRI_0000), &[]);
    r.leg_started(1, 2, FRI_0000 + h);
    made(&mut r, &front_at(FRI_0000 + h), &[]);
    made(&mut r, &front_at(FRI_0000 + 2 * h), &[]);
    r.leg_again(1);
    io.elapsed_s.set(5.0);
    made(&mut r, &front_at(FRI_0000 + h), &[]);
    // one front of the first leg and one of the second
    assert_eq!(io.layers.borrow().last().unwrap().1, 2);
}

/// The second run takes minutes: the panel says so, in a line with no
/// fraction (a line with one shows only as a percentage).
#[test]
fn a_leg_run_again_says_it_is_searching_closer_to_land() {
    let io = FakeIo::new();
    let mut r = Reporter::with_legs(&io, &[50.0, 50.0]);
    let p = |step| Progress {
        step,
        time_ms: FRI_0000,
        nm_to_go: 20.0,
        fraction: 0.6,
        candidates: 0,
    };
    r.leg_started(0, 2, FRI_0000);
    r.progress(&p(1));
    r.leg_again(0);
    r.progress(&p(1));
    io.elapsed_s.set(1.0);
    r.progress(&p(2));
    {
        let said = io.said.borrow();
        for line in &said[1..] {
            assert_eq!(line, &(None, SEARCHING_CLOSER.to_string()));
        }
        assert!(said.len() > 1);
    }
    // the next leg is an ordinary run again
    r.leg_started(1, 2, FRI_0000);
    r.progress(&p(1));
    let said = io.said.borrow();
    assert!(said.last().unwrap().0.is_some());
}

/// The first front is the start alone: it must not use up the first second.
#[test]
fn a_front_with_nothing_to_draw_does_not_hold_the_next_one_back() {
    let io = FakeIo::new();
    let mut r = Reporter::new(&io, 100.0);
    let mut start = front(0);
    start.rings[0].points.truncate(1);
    made(&mut r, &start, &way(50.0, 1));
    assert!(io.layers.borrow().is_empty());
    io.elapsed_s.set(0.2);
    made(&mut r, &front(1), &way(50.0, 2));
    assert_eq!(*io.layers.borrow(), [(0.2, 2)]);
}
