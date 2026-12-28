// SPDX-License-Identifier: GPL-3.0-or-later
//! B2: what the job says while it runs (design §7.4): two stage lines, then
//! "<time> · <n> nm to go", and a time-left estimate once the run passes
//! 10 s. Cancel is asked at every step.

use isochrone::result::{Control, Progress};
use routing_plugin::job::JobIo;
use routing_plugin::progress::{
    CHECKING_CHARTS, LOADING_WEATHER, Reporter, clock_text, left_text, progress_line, time_left_s,
};
use std::cell::{Cell, RefCell};

struct FakeIo {
    said: RefCell<Vec<(Option<f32>, String)>>,
    elapsed_s: Cell<f64>,
    cancel: Cell<bool>,
    cancel_asked: Cell<u32>,
}

impl FakeIo {
    fn new() -> FakeIo {
        FakeIo {
            said: RefCell::new(Vec::new()),
            elapsed_s: Cell::new(0.0),
            cancel: Cell::new(false),
            cancel_asked: Cell::new(0),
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
    fn sleep_ms(&self, ms: u64) {
        self.elapsed_s.set(self.elapsed_s.get() + ms as f64 / 1000.0);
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
fn clock_text_is_weekday_hour_minute_utc() {
    assert_eq!(clock_text(FRI_0000), "Fri 00:00 UTC");
    assert_eq!(clock_text(FRI_0000 + 5 * 86_400_000 + 14 * 3_600_000), "Wed 14:00 UTC");
    assert_eq!(clock_text(FRI_0000 + 59 * 60_000 + 59_999), "Fri 00:59 UTC");
    // before 1970 still gives a weekday
    assert_eq!(clock_text(-86_400_000), "Wed 00:00 UTC");
}

#[test]
fn progress_line_reads_time_then_nm_to_go() {
    assert_eq!(
        progress_line(FRI_0000, 182.4, None),
        "Fri 00:00 UTC · 182 nm to go"
    );
    assert_eq!(
        progress_line(FRI_0000, 7.26, None),
        "Fri 00:00 UTC · 7.3 nm to go"
    );
    assert_eq!(
        progress_line(FRI_0000, 182.4, Some(130.0)),
        "Fri 00:00 UTC · 182 nm to go · about 2 min left"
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
    assert_eq!(left_text(4.0), "about 10 s left");
    assert_eq!(left_text(34.0), "about 30 s left");
    assert_eq!(left_text(86.0), "about 90 s left");
}

#[test]
fn left_text_rounds_to_whole_minutes_after_that() {
    assert_eq!(left_text(95.0), "about 2 min left");
    assert_eq!(left_text(130.0), "about 2 min left");
    assert_eq!(left_text(3000.0), "about 50 min left");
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
        [
            "Loading weather…",
            "Checking charts…",
            "Fri 00:00 UTC · 95 nm to go"
        ]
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
    assert_eq!(t[1], "Fri 04:00 UTC · 60 nm to go · about 30 s left");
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
