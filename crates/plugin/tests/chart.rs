// SPDX-License-Identifier: GPL-3.0-or-later
//! B2: the `Hazards` implementation over `chart-query` (design §6.2, G17).
//! The service's answer is translated by name, never by number; a busy
//! service is waited for, never skipped; whatever cannot be answered comes
//! back as a *short* answer, which the engine refuses whole (fail safe).

use dhruva_plugin_sdk::dhruva::plugin::chart_query as wit;
use dhruva_plugin_sdk::dhruva::plugin::types::{HostError, LatLon as WitLatLon};
use isochrone::geo::LatLon;
use isochrone::hazards::{
    Cell, CheckOptions, Hazards, MaskRequest, Segment, SegmentCheck, SegmentClass,
};
use routing_plugin::chart::{ChartCalls, ChartHazards, Policy};
use routing_plugin::job::JobIo;
use std::cell::{Cell as StdCell, RefCell};
use std::collections::VecDeque;

fn ll(lat: f64, lon: f64) -> LatLon {
    LatLon {
        lat_deg: lat,
        lon_deg: lon,
    }
}

fn seg(i: usize) -> Segment {
    Segment {
        from: ll(50.0 + i as f64 * 1e-4, -5.0),
        to: ll(50.0 + i as f64 * 1e-4, -4.9),
    }
}

fn segs(n: usize) -> Vec<Segment> {
    (0..n).map(seg).collect()
}

const OPTS: CheckOptions = CheckOptions {
    min_depth_m: 3.0,
    clearance_m: 50.0,
};

fn result(class: wit::SegmentClass) -> wit::SegmentResult {
    wit::SegmentResult {
        class,
        first_fail: None,
        base_map_only: false,
    }
}

/// What the fake service does with the next call.
enum Reply {
    Busy,
    TooLarge,
    Error(HostError),
    /// One answer too few.
    Short,
    Classes(Vec<wit::SegmentClass>),
    /// Every leg clear, those marked `true` flagged base-map-only.
    BaseMap(Vec<bool>),
}

struct FakeCalls {
    script: RefCell<VecDeque<Reply>>,
    batch_sizes: RefCell<Vec<usize>>,
    asked_area: RefCell<Option<wit::MaskArea>>,
    grid: RefCell<Option<Result<wit::SafetyGrid, HostError>>>,
    depth: Result<f64, HostError>,
}

impl FakeCalls {
    fn new() -> FakeCalls {
        FakeCalls {
            script: RefCell::new(VecDeque::new()),
            batch_sizes: RefCell::new(Vec::new()),
            asked_area: RefCell::new(None),
            grid: RefCell::new(None),
            depth: Ok(3.0),
        }
    }
    fn then(self, r: Reply) -> FakeCalls {
        self.script.borrow_mut().push_back(r);
        self
    }
}

impl ChartCalls for FakeCalls {
    fn check_segments(
        &self,
        segments: &[wit::Segment],
        _options: &wit::CheckOptions,
    ) -> Result<Vec<wit::SegmentResult>, HostError> {
        self.batch_sizes.borrow_mut().push(segments.len());
        match self.script.borrow_mut().pop_front() {
            None => Ok(segments
                .iter()
                .map(|_| result(wit::SegmentClass::Clear))
                .collect()),
            Some(Reply::Busy) => Err(HostError::Busy),
            Some(Reply::TooLarge) => Err(HostError::TooLarge),
            Some(Reply::Error(e)) => Err(e),
            Some(Reply::Short) => Ok((1..segments.len())
                .map(|_| result(wit::SegmentClass::Clear))
                .collect()),
            Some(Reply::Classes(c)) => Ok(c.into_iter().map(result).collect()),
            Some(Reply::BaseMap(flags)) => Ok(flags
                .into_iter()
                .map(|b| wit::SegmentResult {
                    base_map_only: b,
                    ..result(wit::SegmentClass::Clear)
                })
                .collect()),
        }
    }

    fn safety_mask(
        &self,
        area: wit::MaskArea,
        _cell_deg: f64,
        _options: &wit::CheckOptions,
    ) -> Result<wit::SafetyGrid, HostError> {
        *self.asked_area.borrow_mut() = Some(area);
        self.grid
            .borrow_mut()
            .take()
            .unwrap_or(Err(HostError::Unavailable("no grid scripted".into())))
    }

    fn safety_depth_m(&self) -> Result<f64, HostError> {
        self.depth.clone()
    }
}

struct FakeIo {
    said: RefCell<Vec<String>>,
    slept_ms: StdCell<u64>,
    sleeps: RefCell<Vec<u64>>,
    /// The clock (ms slept) at each progress line.
    stamps: RefCell<Vec<u64>>,
    /// Cancel once this many ms have been slept.
    cancel_after_ms: StdCell<Option<u64>>,
}

impl FakeIo {
    fn new() -> FakeIo {
        FakeIo {
            said: RefCell::new(Vec::new()),
            slept_ms: StdCell::new(0),
            sleeps: RefCell::new(Vec::new()),
            stamps: RefCell::new(Vec::new()),
            cancel_after_ms: StdCell::new(None),
        }
    }
}

impl JobIo for FakeIo {
    fn cancelled(&self) -> bool {
        self.cancel_after_ms
            .get()
            .is_some_and(|ms| self.slept_ms.get() >= ms)
    }
    fn report(&self, _fraction: Option<f32>, text: &str) {
        self.stamps.borrow_mut().push(self.slept_ms.get());
        self.said.borrow_mut().push(text.to_string());
    }
    fn elapsed_s(&self) -> f64 {
        self.slept_ms.get() as f64 / 1000.0
    }
    fn sleep_ms(&self, ms: u64) {
        self.slept_ms.set(self.slept_ms.get() + ms);
        self.sleeps.borrow_mut().push(ms);
    }
}

fn policy() -> Policy {
    Policy {
        first_backoff_ms: 100,
        max_backoff_ms: 800,
        give_up_after_ms: 5_000,
        min_batch: 100,
    }
}

fn open<'a>(calls: &'a FakeCalls, io: &'a FakeIo) -> ChartHazards<'a> {
    ChartHazards::open(calls, io, policy()).expect("opens")
}

// ---------------------------------------------------------------- classes

#[test]
fn classes_are_mapped_by_name() {
    // The WIT enum runs land, shallow, unknown, clear; the engine's runs
    // the other way. Asymmetric on purpose.
    let calls = FakeCalls::new().then(Reply::Classes(vec![
        wit::SegmentClass::Land,
        wit::SegmentClass::Shallow,
        wit::SegmentClass::Unknown,
        wit::SegmentClass::Clear,
    ]));
    let io = FakeIo::new();
    let h = open(&calls, &io);
    let got = h.check_segments(&segs(4), &OPTS);
    let classes: Vec<_> = got.iter().map(|c| c.class).collect();
    assert_eq!(
        classes,
        [
            SegmentClass::Land,
            SegmentClass::Shallow,
            SegmentClass::Unknown,
            SegmentClass::Clear
        ]
    );
}

#[test]
fn the_first_failing_point_comes_through() {
    let mut r = result(wit::SegmentClass::Land);
    r.first_fail = Some(WitLatLon {
        lat_deg: 50.5,
        lon_deg: -4.5,
    });
    struct One(wit::SegmentResult);
    impl ChartCalls for One {
        fn check_segments(
            &self,
            _s: &[wit::Segment],
            _o: &wit::CheckOptions,
        ) -> Result<Vec<wit::SegmentResult>, HostError> {
            Ok(vec![self.0])
        }
        fn safety_mask(
            &self,
            _a: wit::MaskArea,
            _c: f64,
            _o: &wit::CheckOptions,
        ) -> Result<wit::SafetyGrid, HostError> {
            Err(HostError::Busy)
        }
        fn safety_depth_m(&self) -> Result<f64, HostError> {
            Ok(3.0)
        }
    }
    let calls = One(r);
    let io = FakeIo::new();
    let h = ChartHazards::open(&calls, &io, policy()).unwrap();
    let got = h.check_segments(&segs(1), &OPTS);
    assert_eq!(
        got,
        [SegmentCheck {
            class: SegmentClass::Land,
            first_failure: Some(ll(50.5, -4.5))
        }]
    );
}

#[test]
fn the_safety_depth_is_read_once_at_the_start() {
    let calls = FakeCalls::new();
    let io = FakeIo::new();
    assert_eq!(open(&calls, &io).safety_depth_m(), Some(3.0));
}

#[test]
fn no_chart_query_at_all_is_an_error_at_the_start_not_an_empty_route() {
    let mut calls = FakeCalls::new();
    calls.depth = Err(HostError::NotAllowed);
    let io = FakeIo::new();
    let e = ChartHazards::open(&calls, &io, policy())
        .err()
        .expect("an error");
    assert_eq!(e.0, "Charts unchecked: no permission");
    let mut calls = FakeCalls::new();
    calls.depth = Err(HostError::Unavailable("no charts".into()));
    assert!(ChartHazards::open(&calls, &io, policy()).is_err());
}

// ---------------------------------------------------------------- batches

#[test]
fn batches_are_at_most_10000_segments() {
    let calls = FakeCalls::new();
    let io = FakeIo::new();
    let h = open(&calls, &io);
    let got = h.check_segments(&segs(25_000), &OPTS);
    assert_eq!(got.len(), 25_000);
    assert_eq!(*calls.batch_sizes.borrow(), [10_000, 10_000, 5_000]);
}

#[test]
fn too_large_splits_the_batch_and_answers_all() {
    let calls = FakeCalls::new().then(Reply::TooLarge);
    let io = FakeIo::new();
    let h = open(&calls, &io);
    let got = h.check_segments(&segs(1_000), &OPTS);
    assert_eq!(got.len(), 1_000);
    assert!(got.iter().all(|c| c.class == SegmentClass::Clear));
    assert_eq!(*calls.batch_sizes.borrow(), [1_000, 500, 500]);
}

// ---------------------------------------------------------------- busy

#[test]
fn busy_waits_with_a_growing_pause_then_asks_again_and_never_skips() {
    let calls = FakeCalls::new()
        .then(Reply::Busy)
        .then(Reply::Busy)
        .then(Reply::Busy)
        .then(Reply::Busy)
        .then(Reply::Busy);
    let io = FakeIo::new();
    let h = open(&calls, &io);
    let got = h.check_segments(&segs(300), &OPTS);
    assert_eq!(got.len(), 300, "all answered in the end");
    assert!(got.iter().all(|c| c.class == SegmentClass::Clear));
    // 100, 200, 400, 800, 800: doubling up to the cap
    assert_eq!(*io.sleeps.borrow(), [100, 200, 400, 800, 800]);
}

#[test]
fn busy_halves_the_batch_down_to_the_minimum() {
    let calls = FakeCalls::new()
        .then(Reply::Busy)
        .then(Reply::Busy)
        .then(Reply::Busy);
    let io = FakeIo::new();
    let h = open(&calls, &io);
    let got = h.check_segments(&segs(1_000), &OPTS);
    assert_eq!(got.len(), 1_000);
    let sizes = calls.batch_sizes.borrow().clone();
    assert_eq!(&sizes[..4], [1_000, 500, 250, 125]);
    assert!(
        sizes
            .iter()
            .all(|&s| s >= 100 || s == *sizes.last().unwrap())
    );
}

#[test]
fn busy_says_checking_charts_while_it_waits() {
    let calls = FakeCalls::new().then(Reply::Busy);
    let io = FakeIo::new();
    let h = open(&calls, &io);
    h.check_segments(&segs(10), &OPTS);
    assert_eq!(*io.said.borrow(), ["Checking charts…"]);
}

#[test]
fn cancel_while_busy_gives_a_short_answer_never_clear() {
    let mut calls = FakeCalls::new();
    for _ in 0..50 {
        calls = calls.then(Reply::Busy);
    }
    let io = FakeIo::new();
    io.cancel_after_ms.set(Some(300));
    let h = open(&calls, &io);
    let got = h.check_segments(&segs(500), &OPTS);
    assert!(
        got.len() < 500,
        "short, so the engine refuses it: {}",
        got.len()
    );
    assert!(
        got.iter().all(|c| c.class != SegmentClass::Clear) || got.is_empty(),
        "nothing is passed off as clear"
    );
    assert!(io.slept_ms.get() < 1_000, "it stopped waiting soon");
}

#[test]
fn busy_for_too_long_gives_up_with_a_short_answer_and_says_why() {
    let mut calls = FakeCalls::new();
    for _ in 0..200 {
        calls = calls.then(Reply::Busy);
    }
    let io = FakeIo::new();
    let h = open(&calls, &io);
    let got = h.check_segments(&segs(500), &OPTS);
    assert!(got.len() < 500);
    assert!(io.slept_ms.get() >= 5_000 && io.slept_ms.get() < 7_000);
    let why = h.failure().expect("the reason is kept");
    assert!(why.contains("busy"), "{why}");
}

#[test]
fn another_error_gives_a_short_answer_and_is_kept() {
    let calls = FakeCalls::new().then(Reply::Error(HostError::Failed("disk".into())));
    let io = FakeIo::new();
    let h = open(&calls, &io);
    let got = h.check_segments(&segs(50), &OPTS);
    assert!(got.len() < 50);
    assert!(h.failure().unwrap().contains("disk"));
}

#[test]
fn an_answer_of_the_wrong_length_is_never_passed_on_as_whole() {
    let calls = FakeCalls::new().then(Reply::Short);
    let io = FakeIo::new();
    let h = open(&calls, &io);
    let got = h.check_segments(&segs(50), &OPTS);
    assert!(got.len() < 50);
    assert!(h.failure().is_some());
}

#[test]
fn a_clean_run_leaves_no_failure() {
    let calls = FakeCalls::new();
    let io = FakeIo::new();
    let h = open(&calls, &io);
    h.check_segments(&segs(5), &OPTS);
    assert_eq!(h.failure(), None);
}

// ---------------------------------------------------------------- the mask

fn request(south: f64, west: f64, north: f64, east: f64, cell: f64) -> MaskRequest {
    MaskRequest {
        south_deg: south,
        west_deg: west,
        north_deg: north,
        east_deg: east,
        cell_deg: cell,
        options: OPTS,
    }
}

fn grid(
    area: wit::MaskArea,
    cell: f64,
    columns: u32,
    rows: u32,
    cells: Vec<u8>,
) -> wit::SafetyGrid {
    wit::SafetyGrid {
        area,
        cell_deg: cell,
        columns,
        rows,
        cells,
    }
}

fn area(south: f64, west: f64, north: f64, east: f64) -> wit::MaskArea {
    wit::MaskArea {
        south_deg: south,
        west_deg: west,
        north_deg: north,
        east_deg: east,
    }
}

#[test]
fn mask_cells_are_decoded_by_name_and_rows_flip_to_south_first() {
    // 2×2 cells of 0.5°, row 0 the NORTH row. WIT numbers: check 0, land 1,
    // open 2, open-uncharted 3. NW check, NE land, SW open, SE uncharted:
    // 0 | 1<<2 | 2<<4 | 3<<6.
    let packed = 0b11_10_01_00;
    let calls = FakeCalls::new();
    *calls.grid.borrow_mut() = Some(Ok(grid(
        area(50.0, -5.0, 51.0, -4.0),
        0.5,
        2,
        2,
        vec![packed],
    )));
    let io = FakeIo::new();
    let h = open(&calls, &io);
    let m = h
        .mask(&request(50.0, -5.0, 51.0, -4.0, 0.5))
        .expect("a mask");
    assert_eq!((m.columns(), m.rows()), (2, 2));
    // the engine's rows run from the south
    assert_eq!(m.get(0, 0), Some(Cell::Open), "SW");
    assert_eq!(m.get(1, 0), Some(Cell::OpenUncharted), "SE");
    assert_eq!(
        m.get(0, 1),
        Some(Cell::Check),
        "NW: WIT 0 is check, not open"
    );
    assert_eq!(m.get(1, 1), Some(Cell::Land), "NE");
    assert_eq!((m.south_deg(), m.west_deg()), (50.0, -5.0));
}

#[test]
fn the_engine_mask_hangs_from_the_north_edge_not_the_asked_south() {
    // The asked height 0.8° is not a whole number of 0.5° cells: the WIT
    // grid has 2 rows from the north edge, so it reaches 0.2° past the
    // asked south, and that padding is `check`.
    let calls = FakeCalls::new();
    *calls.grid.borrow_mut() = Some(Ok(grid(
        area(50.2, -5.0, 51.0, -4.0),
        0.5,
        2,
        2,
        vec![0b10_10_10_10],
    )));
    let io = FakeIo::new();
    let h = open(&calls, &io);
    let m = h
        .mask(&request(50.2, -5.0, 51.0, -4.0, 0.5))
        .expect("a mask");
    assert!((m.south_deg() - 50.0).abs() < 1e-12, "{}", m.south_deg());
    assert_eq!(m.get(0, 0), Some(Cell::Open));
}

#[test]
fn a_mask_across_180_is_asked_as_a_wrapping_area() {
    let calls = FakeCalls::new();
    *calls.grid.borrow_mut() = Some(Ok(grid(
        area(10.0, 179.0, 11.0, -179.0),
        1.0,
        2,
        1,
        vec![0b00_00_10_10],
    )));
    let io = FakeIo::new();
    let h = open(&calls, &io);
    let m = h
        .mask(&request(10.0, 179.0, 11.0, 181.0, 1.0))
        .expect("a mask");
    let a = calls.asked_area.borrow().unwrap();
    assert_eq!((a.west_deg, a.east_deg), (179.0, -179.0));
    assert_eq!(m.west_deg(), 179.0, "the engine keeps its own longitudes");
    assert_eq!(m.get(1, 0), Some(Cell::Open));
}

#[test]
fn a_mask_west_of_minus_180_is_shifted_into_range_for_the_service() {
    let calls = FakeCalls::new();
    *calls.grid.borrow_mut() = Some(Ok(grid(
        area(10.0, 179.0, 11.0, -179.0),
        1.0,
        2,
        1,
        vec![0b10_10],
    )));
    let io = FakeIo::new();
    let h = open(&calls, &io);
    assert!(h.mask(&request(10.0, -181.0, 11.0, -179.0, 1.0)).is_some());
    let a = calls.asked_area.borrow().unwrap();
    assert_eq!((a.west_deg, a.east_deg), (179.0, -179.0));
}

#[test]
fn no_mask_when_the_service_cannot_give_one_so_every_segment_is_checked() {
    let calls = FakeCalls::new();
    *calls.grid.borrow_mut() = Some(Err(HostError::TooLarge));
    let io = FakeIo::new();
    let h = open(&calls, &io);
    assert!(h.mask(&request(50.0, -5.0, 51.0, -4.0, 0.5)).is_none());
}

#[test]
fn a_mask_that_does_not_fit_its_own_size_is_refused() {
    let calls = FakeCalls::new();
    *calls.grid.borrow_mut() = Some(Ok(grid(area(50.0, -5.0, 51.0, -4.0), 0.5, 2, 2, vec![])));
    let io = FakeIo::new();
    let h = open(&calls, &io);
    assert!(h.mask(&request(50.0, -5.0, 51.0, -4.0, 0.5)).is_none());
}

#[test]
fn mask_says_checking_charts_and_waits_when_busy() {
    let calls = FakeCalls::new();
    *calls.grid.borrow_mut() = Some(Err(HostError::Busy));
    let io = FakeIo::new();
    let h = open(&calls, &io);
    // busy once, then nothing scripted: the fake answers unavailable
    assert!(h.mask(&request(50.0, -5.0, 51.0, -4.0, 0.5)).is_none());
    assert_eq!(
        io.said.borrow().first().map(String::as_str),
        Some("Checking charts…")
    );
}

#[test]
fn after_giving_up_later_calls_answer_at_once_without_waiting_again() {
    let mut calls = FakeCalls::new();
    for _ in 0..400 {
        calls = calls.then(Reply::Busy);
    }
    let io = FakeIo::new();
    let h = open(&calls, &io);
    h.check_segments(&segs(500), &OPTS);
    let waited = io.slept_ms.get();
    assert!(waited >= 5_000);
    // the engine goes on asking: legs, then a mask. None waits again.
    for _ in 0..20 {
        assert!(h.check_segments(&segs(50), &OPTS).is_empty());
    }
    assert_eq!(
        io.slept_ms.get(),
        waited,
        "no second wait for the same failure"
    );
    assert!(h.failure().is_some());
}

#[test]
fn after_a_cancel_later_calls_answer_at_once() {
    let calls = FakeCalls::new();
    let io = FakeIo::new();
    io.cancel_after_ms.set(Some(0));
    let h = open(&calls, &io);
    assert!(h.check_segments(&segs(10), &OPTS).is_empty());
    assert!(h.was_cancelled());
    io.cancel_after_ms.set(None);
    let before = calls.batch_sizes.borrow().len();
    assert!(h.check_segments(&segs(10), &OPTS).is_empty());
    assert_eq!(
        calls.batch_sizes.borrow().len(),
        before,
        "no chart call after a cancel"
    );
}

// ------------------------------------------------- too many calls (#214)

/// The engine's limit as it is: `per_s` calls in a window of one second,
/// then `rate-limited` until the next window. The clock is the time slept.
struct Limited<'a> {
    io: &'a FakeIo,
    per_s: u32,
    window: RefCell<(u64, u32)>,
    refused: StdCell<u32>,
    answered: RefCell<Vec<usize>>,
}

impl Limited<'_> {
    fn call(&self) -> Result<(), HostError> {
        let now = self.io.slept_ms.get();
        let mut w = self.window.borrow_mut();
        if now - w.0 >= 1_000 {
            *w = (now, 0);
        }
        w.1 += 1;
        if w.1 > self.per_s {
            self.refused.set(self.refused.get() + 1);
            return Err(HostError::RateLimited);
        }
        Ok(())
    }
}

impl ChartCalls for Limited<'_> {
    fn check_segments(
        &self,
        s: &[wit::Segment],
        _o: &wit::CheckOptions,
    ) -> Result<Vec<wit::SegmentResult>, HostError> {
        self.call()?;
        self.answered.borrow_mut().push(s.len());
        Ok(s.iter().map(|_| result(wit::SegmentClass::Clear)).collect())
    }
    fn safety_mask(
        &self,
        a: wit::MaskArea,
        cell_deg: f64,
        _o: &wit::CheckOptions,
    ) -> Result<wit::SafetyGrid, HostError> {
        self.call()?;
        Ok(grid(a, cell_deg, 2, 2, vec![0b10_10_10_10]))
    }
    fn safety_depth_m(&self) -> Result<f64, HostError> {
        self.call().map(|()| 3.0)
    }
}

fn limited(io: &FakeIo, per_s: u32) -> Limited<'_> {
    Limited {
        io,
        per_s,
        window: RefCell::new((0, 0)),
        refused: StdCell::new(0),
        answered: RefCell::new(Vec::new()),
    }
}

#[test]
fn past_the_rate_limit_every_leg_is_still_checked() {
    let io = FakeIo::new();
    let calls = limited(&io, 100);
    let h = ChartHazards::open(&calls, &io, policy()).expect("opens");
    // As the engine asks: one small batch for each point it steps from.
    for i in 0..450 {
        let got = h.check_segments(&segs(40), &OPTS);
        assert_eq!(got.len(), 40, "call {i}: {:?}", h.failure());
    }
    assert!(calls.refused.get() > 0, "the limit was met");
    assert_eq!(h.failure(), None);
    // The limit is on calls: a smaller batch would only make more of them.
    assert_eq!(*calls.answered.borrow(), vec![40; 450]);
    // 451 calls need four more windows, and little is lost beside that.
    let slept = io.slept_ms.get();
    assert!((4_000..5_000).contains(&slept), "{slept} ms");
    // It is met every second of a long run: the line stays as it was.
    assert!(io.said.borrow().is_empty(), "{:?}", io.said.borrow());
}

#[test]
fn past_the_rate_limit_the_mask_and_the_safety_depth_are_asked_again() {
    let io = FakeIo::new();
    let calls = limited(&io, 1);
    assert!(calls.call().is_ok(), "the window is used up");
    let h = ChartHazards::open(&calls, &io, policy()).expect("opens");
    assert_eq!(h.safety_depth_m(), Some(3.0));
    assert!(h.mask(&request(50.0, -5.0, 51.0, -4.0, 0.5)).is_some());
    assert_eq!(h.failure(), None);
}

#[test]
fn a_rate_limit_that_never_ends_gives_up_and_nothing_passes_as_clear() {
    let io = FakeIo::new();
    let mut calls = limited(&io, 1);
    let h = ChartHazards::open(&calls, &io, policy()).expect("opens");
    drop(h);
    calls.per_s = 0;
    let e = ChartHazards::open(&calls, &io, policy())
        .err()
        .expect("an error");
    assert!(!e.is_cancelled(), "{e}");
    let mut script = FakeCalls::new();
    for _ in 0..200 {
        script = script.then(Reply::Error(HostError::RateLimited));
    }
    let io = FakeIo::new();
    let h = open(&script, &io);
    assert!(h.check_segments(&segs(50), &OPTS).is_empty());
    assert!(h.failure().is_some());
    assert!((5_000..7_000).contains(&io.slept_ms.get()));
    // By then the row says what it waits for, with no long silence.
    assert!(io.said.borrow().iter().all(|t| t == "Checking charts…"));
    let stamps = io.stamps.borrow();
    assert!(stamps[0] <= 1_000, "{stamps:?}");
    assert!(
        stamps.windows(2).all(|w| w[1] - w[0] <= 1_000),
        "{stamps:?}"
    );
}

#[test]
fn cancel_while_rate_limited_gives_a_short_answer() {
    let mut script = FakeCalls::new();
    for _ in 0..50 {
        script = script.then(Reply::Error(HostError::RateLimited));
    }
    let io = FakeIo::new();
    io.cancel_after_ms.set(Some(300));
    let h = open(&script, &io);
    assert!(h.check_segments(&segs(50), &OPTS).is_empty());
    assert!(h.was_cancelled());
    assert!(io.slept_ms.get() < 1_000);
}

// ------------------------------------------------------- review fixes

#[test]
fn a_cancel_during_the_first_busy_wait_says_cancelled_not_busy() {
    let mut calls = FakeCalls::new();
    calls.depth = Err(HostError::Busy);
    let io = FakeIo::new();
    io.cancel_after_ms.set(Some(250));
    let e = ChartHazards::open(&calls, &io, policy())
        .err()
        .expect("an error");
    assert!(e.is_cancelled(), "{e}");
    assert!(!e.0.contains("busy"), "{e}");
    // a busy service that is just busy is not a cancel
    let io = FakeIo::new();
    let e = ChartHazards::open(&calls, &io, policy())
        .err()
        .expect("an error");
    assert!(!e.is_cancelled() && e.0.contains("busy"), "{e}");
}

#[test]
fn while_busy_no_two_progress_lines_are_more_than_a_second_apart() {
    // A pause of 2 s plus the call must never leave the row silent for
    // more than 2 s: the pause is cut into pieces of one second, each with
    // its line.
    let mut calls = FakeCalls::new();
    for _ in 0..30 {
        calls = calls.then(Reply::Busy);
    }
    let io = FakeIo::new();
    let p = Policy {
        first_backoff_ms: 100,
        max_backoff_ms: 2_000,
        give_up_after_ms: 20_000,
        min_batch: 100,
    };
    let h = ChartHazards::open(&calls, &io, p).expect("opens");
    h.check_segments(&segs(500), &OPTS);
    let stamps = io.stamps.borrow();
    assert!(stamps.len() > 8, "{stamps:?}");
    let worst = stamps.windows(2).map(|w| w[1] - w[0]).max().unwrap();
    assert!(worst <= 1_000, "{worst} ms between lines: {stamps:?}");
    // and the total wait is what the policy says
    assert!(io.slept_ms.get() >= 20_000);
}

#[test]
fn a_mask_of_another_cell_size_is_no_mask() {
    let calls = FakeCalls::new();
    // 4 × 4 cells of 0.25°: well formed, but not what was asked
    *calls.grid.borrow_mut() = Some(Ok(grid(
        area(50.0, -5.0, 51.0, -4.0),
        0.25,
        4,
        4,
        vec![0b10_10_10_10; 4],
    )));
    let io = FakeIo::new();
    let h = open(&calls, &io);
    assert!(h.mask(&request(50.0, -5.0, 51.0, -4.0, 0.5)).is_none());
}

#[test]
fn a_mask_of_another_area_is_no_mask() {
    let calls = FakeCalls::new();
    *calls.grid.borrow_mut() = Some(Ok(grid(
        area(50.0, -6.0, 51.0, -5.0),
        0.5,
        2,
        2,
        vec![0b10_10_10_10],
    )));
    let io = FakeIo::new();
    let h = open(&calls, &io);
    assert!(h.mask(&request(50.0, -5.0, 51.0, -4.0, 0.5)).is_none());
}

#[test]
fn a_mask_with_other_rows_than_the_area_needs_is_no_mask() {
    // the asked area is 2 × 2 cells; the grid says 2 × 3 (and has the bytes
    // for it), so its rows would not lie where the engine thinks they do
    let calls = FakeCalls::new();
    *calls.grid.borrow_mut() = Some(Ok(grid(
        area(50.0, -5.0, 51.0, -4.0),
        0.5,
        2,
        3,
        vec![0b10_10_10_10, 0b10_10],
    )));
    let io = FakeIo::new();
    let h = open(&calls, &io);
    assert!(h.mask(&request(50.0, -5.0, 51.0, -4.0, 0.5)).is_none());
}

#[test]
fn legs_flagged_base_map_only_are_remembered_by_their_end_points() {
    let calls = FakeCalls::new().then(Reply::BaseMap(vec![false, true, false]));
    let io = FakeIo::new();
    let h = open(&calls, &io);
    let legs = segs(3);
    assert_eq!(h.check_segments(&legs, &OPTS).len(), 3);
    let pt = |s: Segment| {
        [
            (s.from.lat_deg, s.from.lon_deg),
            (s.to.lat_deg, s.to.lon_deg),
        ]
    };
    // a route over leg 1 only
    assert!(h.base_map_only_on(&pt(legs[1])));
    // a route over the other legs only
    assert!(!h.base_map_only_on(&pt(legs[0])));
    assert!(!h.base_map_only_on(&pt(legs[2])));
}
