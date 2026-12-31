// SPDX-License-Identifier: GPL-3.0-or-later
//! B2: the `Hazards` implementation over `chart-query` (design §6.2, G17).
//! The service's answer is translated by name, never by number; a busy
//! service is waited for, never skipped; whatever cannot be answered comes
//! back as a *short* answer, which the engine refuses whole (fail safe).

use dhruva_plugin_sdk::dhruva::plugin::chart_query as wit;
use dhruva_plugin_sdk::dhruva::plugin::types::{HostError, LatLon as WitLatLon};
use isochrone::config::{BoatModel, Config};
use isochrone::geo::LatLon;
use isochrone::hazards::{
    Cell, CheckOptions, Hazards, MaskRequest, Segment, SegmentCheck, SegmentClass,
};
use isochrone::result::NoControl;
use isochrone::run::{Request, route};
use isochrone::weather::{Coverage, Waves, Weather};
use polar::{Boat, Polar};
use routing_plugin::chart::{ChartCalls, ChartHazards, Policy};
use routing_plugin::job::JobIo;
use std::cell::{Cell as StdCell, RefCell};
use std::collections::{BTreeMap, BTreeSet, HashMap, VecDeque};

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
    /// Time the chart calls took.
    called_ms: StdCell<u64>,
    sleeps: RefCell<Vec<u64>>,
    /// The clock (ms slept and called) at each progress line.
    stamps: RefCell<Vec<u64>>,
    /// Cancel once this many ms have been slept.
    cancel_after_ms: StdCell<Option<u64>>,
}

impl FakeIo {
    fn new() -> FakeIo {
        FakeIo {
            said: RefCell::new(Vec::new()),
            slept_ms: StdCell::new(0),
            called_ms: StdCell::new(0),
            sleeps: RefCell::new(Vec::new()),
            stamps: RefCell::new(Vec::new()),
            cancel_after_ms: StdCell::new(None),
        }
    }
    fn now_ms(&self) -> u64 {
        self.slept_ms.get() + self.called_ms.get()
    }
    fn take_ms(&self, ms: u64) {
        self.called_ms.set(self.called_ms.get() + ms);
    }
}

impl JobIo for FakeIo {
    fn cancelled(&self) -> bool {
        self.cancel_after_ms
            .get()
            .is_some_and(|ms| self.slept_ms.get() >= ms)
    }
    fn report(&self, _fraction: Option<f32>, text: &str) {
        self.stamps.borrow_mut().push(self.now_ms());
        self.said.borrow_mut().push(text.to_string());
    }
    fn elapsed_s(&self) -> f64 {
        self.now_ms() as f64 / 1000.0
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
        mask_budget_ms: 60_000,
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
        passage: (ll(south, west), ll(north, east)),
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
    // off the fixed grid: one call with the box as it is, one scripted grid
    let calls = FakeCalls::new();
    *calls.grid.borrow_mut() = Some(Ok(grid(
        area(50.25, -5.0, 51.25, -4.0),
        0.5,
        2,
        2,
        vec![packed],
    )));
    let io = FakeIo::new();
    let h = open(&calls, &io);
    let m = h
        .mask(&request(50.25, -5.0, 51.25, -4.0, 0.5))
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
    assert_eq!((m.south_deg(), m.west_deg()), (50.25, -5.0));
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
    assert_eq!(m.get(0, 1), Some(Cell::Open));
    // the row past the asked south is never taken from an answer
    assert_eq!(m.get(0, 0), Some(Cell::Check));
}

#[test]
fn a_mask_across_180_is_asked_as_a_wrapping_area() {
    let calls = FakeCalls::new();
    *calls.grid.borrow_mut() = Some(Ok(grid(
        area(10.25, 179.5, 10.75, -179.5),
        0.5,
        2,
        1,
        vec![0b00_00_10_10],
    )));
    let io = FakeIo::new();
    let h = open(&calls, &io);
    let m = h
        .mask(&request(10.25, 179.5, 10.75, 180.5, 0.5))
        .expect("a mask");
    let a = calls.asked_area.borrow().unwrap();
    assert_eq!((a.west_deg, a.east_deg), (179.5, -179.5));
    assert_eq!(m.west_deg(), 179.5, "the engine keeps its own longitudes");
    assert_eq!(m.get(1, 0), Some(Cell::Open));
}

#[test]
fn a_mask_west_of_minus_180_is_shifted_into_range_for_the_service() {
    let calls = FakeCalls::new();
    *calls.grid.borrow_mut() = Some(Ok(grid(
        area(10.25, 179.5, 10.75, -179.5),
        0.5,
        2,
        1,
        vec![0b10_10],
    )));
    let io = FakeIo::new();
    let h = open(&calls, &io);
    assert!(
        h.mask(&request(10.25, -180.5, 10.75, -179.5, 0.5))
            .is_some()
    );
    let a = calls.asked_area.borrow().unwrap();
    assert_eq!((a.west_deg, a.east_deg), (179.5, -179.5));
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
    *calls.grid.borrow_mut() = Some(Ok(grid(area(50.25, -5.0, 51.25, -4.0), 0.5, 2, 2, vec![])));
    let io = FakeIo::new();
    let h = open(&calls, &io);
    assert!(h.mask(&request(50.25, -5.0, 51.25, -4.0, 0.5)).is_none());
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
    assert!(h.mask(&request(50.25, -5.0, 51.25, -4.0, 0.5)).is_some());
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
        mask_budget_ms: 60_000,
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
        area(50.25, -5.0, 51.25, -4.0),
        0.25,
        4,
        4,
        vec![0b10_10_10_10; 4],
    )));
    let io = FakeIo::new();
    let h = open(&calls, &io);
    assert!(h.mask(&request(50.25, -5.0, 51.25, -4.0, 0.5)).is_none());
}

#[test]
fn a_mask_of_another_area_is_no_mask() {
    let calls = FakeCalls::new();
    *calls.grid.borrow_mut() = Some(Ok(grid(
        area(50.25, -6.0, 51.25, -5.0),
        0.5,
        2,
        2,
        vec![0b10_10_10_10],
    )));
    let io = FakeIo::new();
    let h = open(&calls, &io);
    assert!(h.mask(&request(50.25, -5.0, 51.25, -4.0, 0.5)).is_none());
}

#[test]
fn a_mask_with_other_rows_than_the_area_needs_is_no_mask() {
    // the asked area is 2 × 2 cells; the grid says 2 × 3 (and has the bytes
    // for it), so its rows would not lie where the engine thinks they do
    let calls = FakeCalls::new();
    *calls.grid.borrow_mut() = Some(Ok(grid(
        area(50.25, -5.0, 51.25, -4.0),
        0.5,
        2,
        3,
        vec![0b10_10_10_10, 0b10_10],
    )));
    let io = FakeIo::new();
    let h = open(&calls, &io);
    assert!(h.mask(&request(50.25, -5.0, 51.25, -4.0, 0.5)).is_none());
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

// ------------------------------------------------- the mask in blocks (#310)

/// The service's grid for an area, by its own rules: plain `ceil` counts, a
/// cell that sticks out of the box is `check` (0), and every other cell is
/// what `value` says for its middle (longitude in -180…180).
fn host_grid(
    a: wit::MaskArea,
    cell: f64,
    value: &mut dyn FnMut(f64, f64) -> Result<u8, HostError>,
) -> Result<wit::SafetyGrid, HostError> {
    let ok = a.south_deg < a.north_deg
        && a.south_deg >= -90.0
        && a.north_deg <= 90.0
        && a.west_deg.abs() <= 180.0
        && a.east_deg.abs() <= 180.0
        && a.west_deg != a.east_deg;
    if !ok {
        return Err(HostError::InvalidInput(format!("bad area {a:?}")));
    }
    let east_u = if a.west_deg < a.east_deg {
        a.east_deg
    } else {
        a.east_deg + 360.0
    };
    let columns = ((east_u - a.west_deg) / cell).ceil() as u32;
    let rows = ((a.north_deg - a.south_deg) / cell).ceil() as u32;
    let mut cells = vec![0u8; (u64::from(columns) * u64::from(rows)).div_ceil(4) as usize];
    for r in 0..rows {
        for c in 0..columns {
            let north = a.north_deg - f64::from(r) * cell;
            let south = north - cell;
            let west = a.west_deg + f64::from(c) * cell;
            let east = west + cell;
            if south < a.south_deg - 1e-12 || east > east_u + 1e-12 {
                continue;
            }
            let lon = ((west + east) / 2.0 + 180.0).rem_euclid(360.0) - 180.0;
            let v = value((south + north) / 2.0, lon)?;
            let i = (u64::from(r) * u64::from(columns) + u64::from(c)) as usize;
            cells[i / 4] |= v << ((i % 4) * 2);
        }
    }
    Ok(grid(a, cell, columns, rows, cells))
}

const OPEN: u8 = 2;

/// What the fake does with a mask call.
type MaskReply = Result<wit::SafetyGrid, HostError>;

/// A service whose mask calls are answered by `reply(call number, area,
/// cell)`; every area asked is kept.
struct Masks<F: Fn(usize, wit::MaskArea, f64) -> MaskReply> {
    reply: F,
    asked: RefCell<Vec<wit::MaskArea>>,
    segment_calls: StdCell<usize>,
    segments_busy: bool,
}

fn masks<F: Fn(usize, wit::MaskArea, f64) -> MaskReply>(reply: F) -> Masks<F> {
    Masks {
        reply,
        asked: RefCell::new(Vec::new()),
        segment_calls: StdCell::new(0),
        segments_busy: false,
    }
}

impl<F: Fn(usize, wit::MaskArea, f64) -> MaskReply> ChartCalls for Masks<F> {
    fn check_segments(
        &self,
        s: &[wit::Segment],
        _o: &wit::CheckOptions,
    ) -> Result<Vec<wit::SegmentResult>, HostError> {
        self.segment_calls.set(self.segment_calls.get() + 1);
        if self.segments_busy {
            return Err(HostError::Busy);
        }
        Ok(s.iter().map(|_| result(wit::SegmentClass::Clear)).collect())
    }
    fn safety_mask(&self, a: wit::MaskArea, cell: f64, _o: &wit::CheckOptions) -> MaskReply {
        let n = self.asked.borrow().len();
        self.asked.borrow_mut().push(a);
        (self.reply)(n, a, cell)
    }
    fn safety_depth_m(&self) -> Result<f64, HostError> {
        Ok(3.0)
    }
}

fn all_open(a: wit::MaskArea, cell: f64) -> MaskReply {
    host_grid(a, cell, &mut |_, _| Ok(OPEN))
}

/// Cells of the engine's mask that are `want`.
fn count(m: &isochrone::mask::Mask, want: Cell) -> u64 {
    let mut n = 0;
    for r in 0..m.rows() {
        for c in 0..m.columns() {
            n += u64::from(m.get(c, r) == Some(want));
        }
    }
    n
}

/// The request for a passage, with the margins `mask_request` in run.rs
/// gives it.
fn passage_request(from: LatLon, to: LatLon, cell: f64) -> MaskRequest {
    let (lat0, lat1) = (from.lat_deg.min(to.lat_deg), from.lat_deg.max(to.lat_deg));
    let (lon0, lon1) = (from.lon_deg.min(to.lon_deg), from.lon_deg.max(to.lon_deg));
    let mid_cos = ((lat0 + lat1) / 2.0).to_radians().cos();
    let margin = (lat1 - lat0).max((lon1 - lon0) * mid_cos).max(0.5);
    let (south, west) = (lat0 - margin, lon0 - margin / mid_cos);
    let cols = ((lon1 + margin / mid_cos - west) / cell).ceil();
    let rows = ((lat1 + margin - south) / cell).ceil();
    MaskRequest {
        passage: (from, to),
        ..request(
            south,
            west,
            south + (rows - 0.25) * cell,
            west + (cols - 0.25) * cell,
            cell,
        )
    }
}

fn mumbai() -> MaskRequest {
    passage_request(ll(18.9075, 72.8488), ll(16.568, 73.32), 0.05)
}

/// Tiles by `(x, y)` with the last use of each; the oldest goes first.
#[derive(Default)]
struct Lru {
    tick: u64,
    held: HashMap<(i64, i64), u64>,
    by_use: BTreeMap<u64, (i64, i64)>,
}

impl Lru {
    /// True if the tile is held (and now the newest).
    fn get(&mut self, key: (i64, i64)) -> bool {
        let Some(old) = self.held.get(&key).copied() else {
            return false;
        };
        self.by_use.remove(&old);
        self.put(key);
        true
    }
    fn put(&mut self, key: (i64, i64)) {
        self.tick += 1;
        self.held.insert(key, self.tick);
        self.by_use.insert(self.tick, key);
        if self.held.len() > 2_048 {
            let (_, oldest) = self.by_use.pop_first().unwrap();
            self.held.remove(&oldest);
        }
    }
}

#[test]
fn the_mask_of_a_long_passage_is_made_though_no_one_call_could_make_it() {
    // As measured in #310: 2.5 ms to build a 1/12 degree tile, 8 s a call,
    // the last 2,048 tiles held.
    let io = FakeIo::new();
    let lru = RefCell::new(Lru::default());
    let calls = masks(|_, a, cell| {
        let mut us = 0u64;
        let got = host_grid(a, cell, &mut |lat, lon| {
            let key = ((lon * 12.0).floor() as i64, (lat * 12.0).floor() as i64);
            if !lru.borrow_mut().get(key) {
                if us > 8_000_000 {
                    return Err(HostError::Busy);
                }
                us += 2_500;
                lru.borrow_mut().put(key);
            }
            Ok(OPEN)
        });
        io.take_ms(us / 1000);
        got
    });
    let h = ChartHazards::open(&calls, &io, Policy::default()).unwrap();
    let got = h.mask(&mumbai());
    assert_eq!(h.failure(), None);
    let m = got.expect("a mask");
    // every cell inside the box: all but the last row and column
    let inside = u64::from(m.columns() - 1) * u64::from(m.rows() - 1);
    assert_eq!(count(&m, Cell::Open), inside);
    assert!(io.now_ms() < 30_000, "{} ms", io.now_ms());
}

/// A fixed pseudo-random run (the same every time).
struct Rng(u64);

impl Rng {
    fn unit(&mut self) -> f64 {
        self.0 = self
            .0
            .wrapping_mul(6_364_136_223_846_793_005)
            .wrapping_add(1_442_695_040_888_963_407);
        (self.0 >> 11) as f64 / (1u64 << 53) as f64
    }
    fn between(&mut self, a: f64, b: f64) -> f64 {
        a + (b - a) * self.unit()
    }
    fn pick<T: Copy>(&mut self, of: &[T]) -> T {
        of[(self.unit() * of.len() as f64) as usize % of.len()]
    }
}

#[test]
fn a_mask_from_blocks_is_cell_for_cell_the_mask_of_one_call() {
    let mut rng = Rng(310);
    let mut many_blocks = 0;
    for case in 0..400 {
        let cell = match case % 3 {
            0 => rng.pick(&[0.005, 0.01, 0.05, 0.1, 0.25, 0.3]),
            _ => rng.between(0.005, 0.3),
        };
        // up to about three blocks a side
        let most = (3.0 / cell).min(150.0);
        let (cols, rows) = (
            rng.between(1.0, most).floor(),
            rng.between(1.0, most).floor(),
        );
        // the far edges: exact, a quarter cell short, or anywhere
        let short = |rng: &mut Rng| match (rng.unit() * 3.0) as u32 {
            0 => 0.0,
            1 => 0.25,
            _ => rng.unit(),
        };
        let (width, height) = (
            (cols - short(&mut rng)).max(0.3) * cell,
            (rows - short(&mut rng)).max(0.3) * cell,
        );
        let west = match case % 4 {
            0 => 180.0 - rng.between(0.0, width.min(170.0)),
            1 => -180.0 - rng.between(0.0, width.min(170.0)),
            2 => (rng.between(-179.0, 170.0) / cell).round() * cell,
            _ => rng.between(-179.0, 170.0),
        };
        let south = match case % 5 {
            0 => 89.9 - height,
            1 => -89.9,
            2 => (rng.between(-60.0, 60.0) / cell).round() * cell,
            _ => rng.between(-60.0, 60.0),
        };
        let mut r = request(south, west, south + height, west + width, cell);
        r.passage = (
            ll(south + rng.unit() * height, west + rng.unit() * width),
            ll(south + rng.unit() * height, west + rng.unit() * width),
        );
        // a value for each place, on a mesh no cell middle falls between
        let value = move |lat: f64, lon: f64| -> Result<u8, HostError> {
            let at = |v: f64| (v / (cell * 0.173_205) + 0.414_213).floor() as i64;
            let h = (at(lat) as u64)
                .wrapping_mul(0x9E37_79B9_7F4A_7C15)
                .wrapping_add((at((lon + 180.0 + 0.001_234).rem_euclid(360.0)) as u64) << 1)
                .wrapping_mul(0xD6E8_FEB8_6659_FD93);
            Ok((h >> 62) as u8)
        };
        let io = FakeIo::new();
        let calls = masks(|_, a, cell| {
            let mut v = value;
            host_grid(a, cell, &mut v)
        });
        let h = ChartHazards::open(&calls, &io, policy()).unwrap();
        let got = h.mask(&r);
        if calls.asked.borrow().len() > 1 {
            many_blocks += 1;
        }

        // one call for the whole box, as the service would answer it
        let norm = |lon: f64| {
            if lon > 180.0 {
                lon - 360.0
            } else if lon < -180.0 {
                lon + 360.0
            } else {
                lon
            }
        };
        let whole = area(r.south_deg, norm(r.west_deg), r.north_deg, norm(r.east_deg));
        let mut v = value;
        let one = host_grid(whole, cell, &mut v).expect("a valid area");
        let east_u = if whole.east_deg > whole.west_deg {
            whole.east_deg
        } else {
            whole.east_deg + 360.0
        };
        let snapped = |x: f64| {
            if (x - x.round()).abs() < 1e-9 {
                x.round() as u32
            } else {
                x.ceil() as u32
            }
        };
        let columns = snapped((east_u - whole.west_deg) / cell);
        let rows = snapped((r.north_deg - r.south_deg) / cell);
        let what = format!("case {case}: {r:?}");
        let Some(m) = got else {
            // nothing inside the box: nothing to ask
            assert!(calls.asked.borrow().is_empty(), "{what}");
            assert!(one.cells.iter().all(|&b| b == 0), "{what}");
            continue;
        };
        assert_eq!((m.columns(), m.rows()), (columns, rows), "{what}");
        assert_eq!(m.west_deg(), r.west_deg, "{what}");
        assert_eq!(
            m.south_deg(),
            r.north_deg - f64::from(rows) * cell,
            "{what}"
        );
        for row in 0..rows {
            for col in 0..columns {
                let i = (row * one.columns + col) as usize;
                let want = match (one.cells[i / 4] >> ((i % 4) * 2)) & 3 {
                    0 => Cell::Check,
                    1 => Cell::Land,
                    2 => Cell::Open,
                    _ => Cell::OpenUncharted,
                };
                assert_eq!(m.get(col, rows - 1 - row), Some(want), "{what} {col},{row}");
            }
        }
        assert_eq!(h.failure(), None, "{what}");
    }
    assert!(many_blocks > 100, "{many_blocks}");
}

#[test]
fn when_the_time_is_used_up_the_mask_is_what_was_answered_near_the_passage() {
    let io = FakeIo::new();
    // every call takes 7 s: slow, but in time
    let calls = masks(|_, a, cell| {
        io.take_ms(7_000);
        all_open(a, cell)
    });
    let h = ChartHazards::open(&calls, &io, Policy::default()).unwrap();
    let r = mumbai();
    let m = h.mask(&r).expect("a part of a mask");
    assert_eq!(h.failure(), None);
    assert!((60_000..68_000).contains(&io.now_ms()), "{}", io.now_ms());
    assert_eq!(calls.asked.borrow().len(), 9);
    let (open_cells, check) = (count(&m, Cell::Open), count(&m, Cell::Check));
    assert!(open_cells > 0 && check > open_cells, "{open_cells} {check}");
    assert_eq!(open_cells + check, u64::from(m.columns() * m.rows()));
    // the blocks answered lie along the passage; the far corners do not
    for p in [r.passage.0, r.passage.1] {
        assert!(m.segment_is_open(p, p), "{p:?}");
    }
    assert_eq!(m.get(0, 0), Some(Cell::Check));
    assert_eq!(m.get(m.columns() - 1, m.rows() - 1), Some(Cell::Check));
    // the row is not left quiet: a line before every call after the first
    // (the job has just said it then)
    let stamps = io.stamps.borrow();
    assert_eq!(stamps.len(), 8, "{stamps:?}");
    // and the legs are still asked
    assert_eq!(h.check_segments(&segs(3), &OPTS).len(), 3);
    assert_eq!(calls.segment_calls.get(), 1);
}

#[test]
fn a_service_always_busy_costs_the_mask_its_time_and_fails_at_the_legs() {
    let io = FakeIo::new();
    let mut calls = masks(|_, _, _| Err(HostError::Busy));
    calls.segments_busy = true;
    let p = Policy {
        mask_budget_ms: 3_000,
        ..policy()
    };
    let h = ChartHazards::open(&calls, &io, p).unwrap();
    assert!(h.mask(&mumbai()).is_none());
    assert_eq!(h.failure(), None);
    assert_eq!(io.now_ms(), 3_000);
    let first = calls.asked.borrow()[0];
    assert!(
        calls
            .asked
            .borrow()
            .iter()
            .all(|a| format!("{a:?}") == format!("{first:?}")),
        "a quick busy does not split"
    );
    assert!(h.check_segments(&segs(500), &OPTS).is_empty());
    assert!(h.failure().unwrap().contains("busy"));
    assert!(io.now_ms() >= 8_000);
}

/// Cells of an asked area, by the service's count.
fn cells_of(a: wit::MaskArea, cell: f64) -> f64 {
    ((a.east_deg - a.west_deg) / cell).ceil() * ((a.north_deg - a.south_deg) / cell).ceil()
}

#[test]
fn a_block_too_slow_for_one_call_is_asked_in_parts() {
    for why in [HostError::Busy, HostError::TooLarge] {
        let io = FakeIo::new();
        let calls = masks(|_, a, cell| {
            if cells_of(a, cell) > 150.0 {
                if matches!(why, HostError::Busy) {
                    io.take_ms(8_000);
                }
                return Err(why.clone());
            }
            all_open(a, cell)
        });
        let p = Policy {
            mask_budget_ms: 3_600_000,
            ..policy()
        };
        let h = ChartHazards::open(&calls, &io, p).unwrap();
        let r = request(50.0, -5.0, 51.0, -4.0, 0.05);
        let m = h.mask(&r).expect("a mask");
        assert_eq!(count(&m, Cell::Open), 400, "{why:?}");
        assert_eq!(calls.asked.borrow().len(), 5, "{why:?}: one, then four");
        // only a busy is paused for
        assert_eq!(io.slept_ms.get() > 0, matches!(why, HostError::Busy));
        assert_eq!(h.failure(), None);
    }
}

#[test]
fn a_quick_busy_asks_the_same_block_again() {
    let io = FakeIo::new();
    let calls = masks(|n, a, cell| {
        if n < 2 {
            io.take_ms(1_900);
            return Err(HostError::Busy);
        }
        all_open(a, cell)
    });
    let h = ChartHazards::open(&calls, &io, policy()).unwrap();
    let m = h.mask(&request(50.0, -5.0, 51.0, -4.0, 0.05)).unwrap();
    assert_eq!(count(&m, Cell::Open), 400);
    let asked = calls.asked.borrow();
    assert_eq!(asked.len(), 3);
    assert!(
        asked
            .iter()
            .all(|a| format!("{a:?}") == format!("{:?}", asked[0]))
    );
    assert_eq!(*io.sleeps.borrow(), [100, 200]);
}

#[test]
fn a_call_over_the_rate_limit_asks_the_same_block_again() {
    let io = FakeIo::new();
    let calls = masks(|n, a, cell| {
        if n == 0 {
            return Err(HostError::RateLimited);
        }
        all_open(a, cell)
    });
    let h = ChartHazards::open(&calls, &io, policy()).unwrap();
    assert!(h.mask(&request(50.0, -5.0, 51.0, -4.0, 0.05)).is_some());
    assert_eq!(calls.asked.borrow().len(), 2);
}

#[test]
fn a_single_cell_too_slow_stays_check_and_the_rest_are_filled() {
    let io = FakeIo::new();
    let calls = masks(|_, a, cell| {
        let got = host_grid(a, cell, &mut |lat, lon| {
            if (lat - 50.525).abs() < 0.01 && (lon + 4.475).abs() < 0.01 {
                return Err(HostError::Busy);
            }
            Ok(OPEN)
        });
        if got.is_err() {
            io.take_ms(8_000);
        }
        got
    });
    let p = Policy {
        mask_budget_ms: 3_600_000,
        ..policy()
    };
    let h = ChartHazards::open(&calls, &io, p).unwrap();
    let m = h.mask(&request(50.0, -5.0, 51.0, -4.0, 0.05)).unwrap();
    assert_eq!(count(&m, Cell::Open), 399);
    assert_eq!(count(&m, Cell::Check), 1);
    assert_eq!(m.cell_at(ll(50.525, -4.475)), Some((10, 10)));
    assert_eq!(m.get(10, 10), Some(Cell::Check));
    assert_eq!(h.failure(), None);
}

#[test]
fn another_error_part_way_keeps_what_was_answered() {
    let io = FakeIo::new();
    let calls = masks(|n, a, cell| {
        if n == 2 {
            return Err(HostError::Failed("disk".into()));
        }
        all_open(a, cell)
    });
    let h = ChartHazards::open(&calls, &io, policy()).unwrap();
    let m = h.mask(&mumbai()).expect("a part of a mask");
    assert_eq!(calls.asked.borrow().len(), 3);
    assert_eq!(count(&m, Cell::Open), 800);
    assert_eq!(h.failure(), None);
}

#[test]
fn one_wrong_block_means_no_mask() {
    let io = FakeIo::new();
    let calls = masks(|n, a, cell| {
        let mut g = all_open(a, cell)?;
        if n == 2 {
            g.area.north_deg += 0.05;
        }
        Ok(g)
    });
    let h = ChartHazards::open(&calls, &io, policy()).unwrap();
    assert!(h.mask(&mumbai()).is_none());
    assert_eq!(calls.asked.borrow().len(), 3);
    assert_eq!(h.failure(), None);
}

#[test]
fn a_cancel_part_way_gives_no_mask_and_says_cancelled() {
    let io = FakeIo::new();
    let calls = masks(|n, a, cell| {
        if n == 2 {
            io.cancel_after_ms.set(Some(0));
        }
        all_open(a, cell)
    });
    let h = ChartHazards::open(&calls, &io, policy()).unwrap();
    assert!(h.mask(&mumbai()).is_none());
    assert!(h.was_cancelled());
    assert_eq!(calls.asked.borrow().len(), 3);
    assert_eq!(h.failure(), None);
}

#[test]
fn the_same_mask_asked_twice_asks_the_service_once() {
    let io = FakeIo::new();
    let calls = masks(|_, a, cell| all_open(a, cell));
    let h = ChartHazards::open(&calls, &io, policy()).unwrap();
    let r = mumbai();
    let first = h.mask(&r).expect("a mask");
    let asked = calls.asked.borrow().len();
    assert!(asked > 1);
    assert_eq!(h.mask(&r), Some(first));
    assert_eq!(calls.asked.borrow().len(), asked);
    // another request is asked for
    assert!(h.mask(&request(50.0, -5.0, 51.0, -4.0, 0.05)).is_some());
    assert_eq!(calls.asked.borrow().len(), asked + 1);
}

// ------------------------------------------- the same blocks for any passage

struct Calm;

impl Weather for Calm {
    fn wind(&self, _: LatLon, _: i64) -> Option<(f64, f64)> {
        None
    }
    fn current(&self, _: LatLon, _: i64) -> Option<(f64, f64)> {
        None
    }
    fn waves(&self, _: LatLon, _: i64) -> Option<Waves> {
        None
    }
    fn covers(&self, _: i64, _: bool) -> Coverage {
        Coverage::Covered
    }
}

#[derive(Default)]
struct Capture(StdCell<Option<MaskRequest>>);

impl Hazards for Capture {
    fn check_segments(&self, _: &[Segment], _: &CheckOptions) -> Vec<SegmentCheck> {
        Vec::new()
    }
    fn mask(&self, request: &MaskRequest) -> Option<isochrone::mask::Mask> {
        self.0.set(Some(*request));
        None
    }
}

/// The request the engine itself makes for a passage.
fn real_request(from: LatLon, to: LatLon) -> MaskRequest {
    let path = concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../../testdata/polars/flat-6kn.pol"
    );
    let bytes = std::fs::read(path).expect("polar file");
    let boat = BoatModel::Sail(Boat {
        polars: vec![Polar::open_bytes("flat-6kn.pol", &bytes).expect("polar")],
    });
    let mut req = Request::new(from, to, 0, Config::new(boat));
    req.max_steps = 1;
    let got = Capture::default();
    // only the request matters, not how the run ends
    let _ = route(&req, &Calm, &got, &mut NoControl);
    got.0.get().expect("a mask is asked for")
}

type Bits = [u64; 5];

fn bits(a: &wit::MaskArea, cell: f64) -> Bits {
    [a.south_deg, a.west_deg, a.north_deg, a.east_deg, cell].map(f64::to_bits)
}

/// What the charts are asked for one mask, `answer` deciding each call.
fn asked_by(r: &MaskRequest, answer: impl Fn(wit::MaskArea, f64) -> MaskReply) -> BTreeSet<Bits> {
    let io = FakeIo::new();
    let calls = masks(|_, a, cell| answer(a, cell));
    let p = Policy {
        mask_budget_ms: 3_600_000,
        ..policy()
    };
    let h = ChartHazards::open(&calls, &io, p).unwrap();
    assert!(h.mask(r).is_some(), "{r:?}");
    calls
        .asked
        .borrow()
        .iter()
        .map(|a| bits(a, r.cell_deg))
        .collect()
}

/// An asked area without its quarter cell: south, west, north, east.
fn lines(b: &Bits) -> [f64; 4] {
    let [s, w, n, e, cell] = b.map(f64::from_bits);
    [s + cell / 4.0, w, n, e - cell / 4.0]
}

#[test]
fn passages_a_few_miles_apart_share_their_whole_blocks() {
    let (a, b) = (ll(18.9075, 72.8488), ll(16.568, 73.32));
    let first_r = real_request(a, b);
    let first = asked_by(&first_r, all_open);
    assert_eq!(first, asked_by(&real_request(b, a), all_open), "reversed");
    for (c, d) in [
        (ll(18.95, 72.80), ll(16.52, 73.36)),
        (ll(18.87, 72.90), ll(16.62, 73.27)),
        (ll(19.00, 72.82), ll(16.50, 73.30)),
    ] {
        let second_r = real_request(c, d);
        let second = asked_by(&second_r, all_open);
        assert_eq!(first_r.cell_deg, second_r.cell_deg);
        // every whole degree block inside both boxes
        let inside = |r: &MaskRequest, lat: f64, lon: f64| {
            lat >= r.south_deg
                && lat + 1.0 <= r.north_deg
                && lon >= r.west_deg
                && lon + 1.0 <= r.east_deg
        };
        let whole = |set: &BTreeSet<Bits>, lat: f64, lon: f64| {
            set.iter()
                .find(|k| {
                    lines(k).map(f64::round) == [lat, lon, lat + 1.0, lon + 1.0]
                        && lines(k)[2] - lines(k)[0] > 0.999
                        && lines(k)[3] - lines(k)[1] > 0.999
                })
                .copied()
        };
        let mut common = 0;
        for lat in 10..25 {
            for lon in 65..80 {
                let (lat, lon) = (f64::from(lat), f64::from(lon));
                if inside(&first_r, lat, lon) && inside(&second_r, lat, lon) {
                    let k = whole(&second, lat, lon).expect("asked");
                    assert_eq!(Some(k), whole(&first, lat, lon));
                    common += 1;
                }
            }
        }
        assert!(common >= 15, "{common}");
        let size = |k: &Bits| {
            let [s, w, n, e] = lines(k);
            (n - s) * (e - w)
        };
        let shared: f64 = second.intersection(&first).map(size).sum();
        let all: f64 = second.iter().map(size).sum();
        println!(
            "{c:?}: {shared:.1} of {all:.1} square degrees, {:.0} %",
            100.0 * shared / all
        );
        // 56 to 70 % here: the blocks cut short by the box's edge are not
        // shared
        assert!(shared > 0.55 * all, "{shared:.1} of {all:.1}");
    }
}

#[test]
fn the_parts_of_a_slow_block_are_the_same_for_any_passage() {
    let slow = |a: wit::MaskArea, cell: f64| {
        if cells_of(a, cell) > 30.0 {
            return Err(HostError::TooLarge);
        }
        all_open(a, cell)
    };
    let first_r = real_request(ll(50.02, -5.0), ll(50.61, -3.6));
    let second_r = real_request(ll(50.07, -4.94), ll(50.52, -3.25));
    assert_eq!(first_r.cell_deg, second_r.cell_deg);
    let side = if first_r.cell_deg < 0.05 { 0.5 } else { 1.0 };
    // the parts of the blocks both boxes hold whole
    let in_common = |k: &&Bits| {
        let [s, w, _, _] = lines(k);
        let at = |x: f64| (x / side + 1e-6).floor() * side;
        [&first_r, &second_r].iter().all(|r| {
            at(s) >= r.south_deg
                && at(s) + side <= r.north_deg
                && at(w) >= r.west_deg
                && at(w) + side <= r.east_deg
        })
    };
    let first = asked_by(&first_r, slow);
    let second = asked_by(&second_r, slow);
    let first: Vec<_> = first.iter().filter(in_common).collect();
    let second: Vec<_> = second.iter().filter(in_common).collect();
    assert!(first.len() > 100, "{}", first.len());
    assert_eq!(first, second);
}

/// A value for each place, on a mesh no cell middle falls between.
fn speckled(cell: f64) -> impl Fn(f64, f64) -> Result<u8, HostError> {
    move |lat, lon| {
        let at = |v: f64| (v / (cell * 0.173_205) + 0.414_213).floor() as i64;
        let h = (at(lat) as u64)
            .wrapping_mul(0x9E37_79B9_7F4A_7C15)
            .wrapping_add((at((lon + 180.0 + 0.001_234).rem_euclid(360.0)) as u64) << 1)
            .wrapping_mul(0xD6E8_FEB8_6659_FD93);
        Ok((h >> 62) as u8)
    }
}

#[test]
fn a_mask_on_the_grid_is_cell_for_cell_the_mask_of_one_call() {
    let mut rng = Rng(311);
    let (mut half_blocks, mut degree_blocks) = (0, 0);
    for case in 0..320 {
        let cell: f64 = [0.01, 0.0125, 0.02, 0.025, 0.05, 0.1, 0.25, 0.5][case % 8];
        // a few blocks a side, or many
        let most: f64 = if case % 8 < 6 || cell < 0.05 {
            3.0
        } else {
            15.0
        };
        let per = (1.0 / cell).round();
        let on_grid = |x: f64| (x * per).round() / per;
        let (width, height) = (
            on_grid(rng.between(cell, most.max(2.0 * cell))),
            on_grid(rng.between(cell, most.max(2.0 * cell))),
        );
        let west = match case % 5 {
            0 => on_grid(180.0 - rng.between(0.0, width)),
            1 => on_grid(-180.0 - rng.between(0.0, width)),
            2 => 180.0,
            3 => -180.0,
            _ => on_grid(rng.between(-179.0, 160.0)),
        };
        let south = match case % 7 {
            0 => on_grid(89.9 - height),
            1 => on_grid(-89.9),
            _ => on_grid(rng.between(-60.0, 40.0)),
        };
        let (north, east) = (on_grid(south + height), on_grid(west + width));
        let mut r = request(south, west, north, east, cell);
        r.passage = (
            ll(south + rng.unit() * height, west + rng.unit() * width),
            ll(south + rng.unit() * height, west + rng.unit() * width),
        );
        let what = format!("case {case}: {r:?}");
        let value = speckled(cell);
        let io = FakeIo::new();
        let calls = masks(|_, a, cell| {
            let mut v = &value;
            host_grid(a, cell, &mut v)
        });
        let h = ChartHazards::open(&calls, &io, policy()).unwrap();
        let m = h.mask(&r).expect(&what);
        assert_eq!(h.failure(), None, "{what}");

        let columns = (width / cell).round() as u32;
        let rows = (height / cell).round() as u32;
        assert_eq!((m.columns(), m.rows()), (columns, rows), "{what}");
        assert_eq!(m.west_deg(), r.west_deg, "{what}");
        assert!((m.south_deg() - south).abs() < 1e-9, "{what}");

        // one call for the whole box, as the service would answer it
        let norm = |lon: f64| (lon + 180.0).rem_euclid(360.0) - 180.0;
        let whole = area(r.south_deg, norm(r.west_deg), r.north_deg, norm(r.east_deg));
        let mut v = &value;
        let one = host_grid(whole, cell, &mut v).expect("a valid area");
        for row in 0..rows {
            for col in 0..columns {
                let i = (row * one.columns + col) as usize;
                let want = match (one.cells[i / 4] >> ((i % 4) * 2)) & 3 {
                    0 => Cell::Check,
                    1 => Cell::Land,
                    2 => Cell::Open,
                    _ => Cell::OpenUncharted,
                };
                assert_eq!(m.get(col, rows - 1 - row), Some(want), "{what} {col},{row}");
            }
        }

        // each block: fixed lines, and a quarter cell past the south and east
        let side = if cell < 0.05 {
            half_blocks += 1;
            0.5
        } else {
            degree_blocks += 1;
            1.0
        };
        for a in calls.asked.borrow().iter() {
            assert!(a.west_deg >= -180.0 && a.west_deg < 180.0, "{what} {a:?}");
            // the south edge is held at the pole, with no quarter cell there
            let south_line = if a.south_deg == -90.0 {
                -90.0
            } else {
                a.south_deg + cell / 4.0
            };
            let east_u = if a.east_deg > a.west_deg {
                a.east_deg
            } else {
                a.east_deg + 360.0
            };
            let east_line = east_u - cell / 4.0;
            let (h, w) = (a.north_deg - south_line, east_line - a.west_deg);
            assert!(h > 0.0 && h <= side + 1e-9, "{what} {a:?}");
            assert!(w > 0.0 && w <= side + 1e-9, "{what} {a:?}");
            // cut only at multiples of the side, or at the box's edge
            let line = |x: f64| (x / side - (x / side).round()).abs() < 1e-9;
            let at = |x: f64, edge: f64| (norm(x) - norm(edge)).abs() < 1e-9;
            assert!(
                line(a.west_deg) || at(a.west_deg, r.west_deg),
                "{what} {a:?}"
            );
            assert!(line(east_line) || at(east_line, r.east_deg), "{what} {a:?}");
            assert!(
                line(a.north_deg) || a.north_deg == r.north_deg,
                "{what} {a:?}"
            );
            assert!(
                line(south_line) || (south_line - r.south_deg).abs() < 1e-9,
                "{what} {a:?}"
            );
        }
    }
    assert!(
        half_blocks > 100 && degree_blocks > 5,
        "{half_blocks} {degree_blocks}"
    );
}

#[test]
fn the_long_passage_box_the_engine_asks_is_still_made_in_time() {
    let io = FakeIo::new();
    let lru = RefCell::new(Lru::default());
    let calls = masks(|_, a, cell| {
        let mut us = 0u64;
        let got = host_grid(a, cell, &mut |lat, lon| {
            let key = ((lon * 12.0).floor() as i64, (lat * 12.0).floor() as i64);
            if !lru.borrow_mut().get(key) {
                if us > 8_000_000 {
                    return Err(HostError::Busy);
                }
                us += 2_500;
                lru.borrow_mut().put(key);
            }
            Ok(OPEN)
        });
        io.take_ms(us / 1000);
        got
    });
    let h = ChartHazards::open(&calls, &io, Policy::default()).unwrap();
    let r = real_request(ll(18.9075, 72.8488), ll(16.568, 73.32));
    let m = h.mask(&r).expect("a mask");
    assert_eq!(h.failure(), None);
    assert_eq!(count(&m, Cell::Open), u64::from(m.columns() * m.rows()));
    assert!(io.now_ms() < 30_000, "{} ms", io.now_ms());
}
