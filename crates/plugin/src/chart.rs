// SPDX-License-Identifier: GPL-3.0-or-later
//! `Hazards` over `chart-query` (design §6.2, G17).
//!
//! The engine asks, this asks the service. Four rules that keep it safe:
//!
//! - **By name, never by number.** The service's classes and mask cells
//!   have other numbers than the engine's (and the mask has its rows the
//!   other way up), so each one is translated by what it is called.
//! - **Busy is waited for, never skipped.** A busy service gets a growing
//!   pause and a smaller batch, and the progress line says "Checking
//!   charts…". Only a cancel, or a service that stays busy for minutes,
//!   ends the wait.
//! - **Over the rate limit is waited for too** ([`crate::rate`]). The engine
//!   takes 100 calls a second and a run near a coast makes more, so this is
//!   normal: a short pause, the same batch again (the limit is on calls, not
//!   legs), and no word unless it lasts.
//! - **What cannot be answered is a short answer.** The engine refuses an
//!   answer of the wrong length whole (every leg counts as failed), so
//!   nothing is ever padded with `Clear`; the reason is kept in
//!   [`ChartHazards::failure`] for the job to tell the person.
//!
//! This is built inside the job only: the calls are slow and go through the
//! engine's CPU budget, so a quick call (an event, a panel press) never
//! makes one.

use crate::job::JobIo;
use crate::progress::CHECKING_CHARTS;
use crate::rate;
use crate::text;
use dhruva_plugin_sdk::dhruva::plugin::chart_query as wit;
use dhruva_plugin_sdk::dhruva::plugin::types::{HostError, LatLon as WitLatLon};
use isochrone::geo::LatLon;
use isochrone::hazards::{
    Cell, CheckOptions, Hazards, MaskRequest, Segment, SegmentCheck, SegmentClass,
};
use isochrone::mask::Mask;
use std::cell::{Cell as StdCell, RefCell};
use std::collections::HashSet;

/// Most legs in one `check-segments` call (the service's limit).
pub const MAX_BATCH: usize = 10_000;

/// The three calls of `chart-query`.
pub trait ChartCalls {
    fn check_segments(
        &self,
        segments: &[wit::Segment],
        options: &wit::CheckOptions,
    ) -> Result<Vec<wit::SegmentResult>, HostError>;
    fn safety_mask(
        &self,
        area: wit::MaskArea,
        cell_deg: f64,
        options: &wit::CheckOptions,
    ) -> Result<wit::SafetyGrid, HostError>;
    fn safety_depth_m(&self) -> Result<f64, HostError>;
}

/// How long to wait for a busy service.
#[derive(Clone, Copy, Debug)]
pub struct Policy {
    pub first_backoff_ms: u64,
    pub max_backoff_ms: u64,
    /// Give up when this much waiting has gone by with no answer.
    pub give_up_after_ms: u64,
    /// A busy service gets smaller batches, down to this.
    pub min_batch: usize,
}

impl Default for Policy {
    fn default() -> Policy {
        Policy {
            first_backoff_ms: 100,
            max_backoff_ms: 2_000,
            give_up_after_ms: 300_000,
            min_batch: 100,
        }
    }
}

/// Why the charts cannot be used. The text is for the person.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ChartError(pub String, bool);

impl ChartError {
    /// The person cancelled while the charts were being asked.
    pub fn is_cancelled(&self) -> bool {
        self.1
    }
}

impl core::fmt::Display for ChartError {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.write_str(&self.0)
    }
}

fn describe(e: &HostError) -> String {
    match e {
        HostError::NotAllowed => text::REASON_NO_PERMISSION.to_string(),
        HostError::InvalidInput(t) => text::refused(t),
        HostError::RateLimited => text::REASON_RATE.to_string(),
        HostError::TooLarge => text::REASON_TOO_LARGE.to_string(),
        HostError::Busy => text::REASON_BUSY.to_string(),
        HostError::Unavailable(t) => text::unavailable(t),
        HostError::Failed(t) => text::failed(t),
        HostError::Offline => text::REASON_OFFLINE.to_string(),
        HostError::TimedOut => text::REASON_TIMED_OUT.to_string(),
        HostError::NoRoom => text::REASON_NO_ROOM.to_string(),
        HostError::NotFound => text::REASON_NOT_FOUND.to_string(),
    }
}

pub struct ChartHazards<'a> {
    calls: &'a dyn ChartCalls,
    io: &'a dyn JobIo,
    policy: Policy,
    depth_m: f64,
    failure: RefCell<Option<String>>,
    cancelled: StdCell<bool>,
    /// The legs the service flagged `base-map-only`, by their end points.
    base_map: RefCell<HashSet<[u64; 4]>>,
    base_map_full: StdCell<bool>,
}

/// Most legs remembered as base-map-only; past it every route is said to
/// be (the safe side).
const BASE_MAP_CAP: usize = 100_000;

/// The longest the progress row stays silent while waiting on a busy
/// service, apart from the call itself: a pause and a call stay within 2 s.
const MAX_SILENCE_MS: u64 = 1_000;

fn leg_key(a: (f64, f64), b: (f64, f64)) -> [u64; 4] {
    [a.0.to_bits(), a.1.to_bits(), b.0.to_bits(), b.1.to_bits()]
}

/// Why a call is to be asked again.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Again {
    Busy,
    /// Over the engine's calls a second.
    Rate,
}

/// Is `e` an answer that passes by itself?
fn again(e: &HostError) -> Option<Again> {
    match e {
        HostError::Busy => Some(Again::Busy),
        HostError::RateLimited => Some(Again::Rate),
        _ => None,
    }
}

/// The waits for one call: the next pause while busy, and what has been
/// waited so far.
struct Backoff {
    pause_ms: u64,
    waited_ms: u64,
}

impl<'a> ChartHazards<'a> {
    /// Asks the charts for their safety depth, which also finds out that
    /// there is no `chart-query` at all (then the run must not start: it
    /// would only say "no route").
    pub fn open(
        calls: &'a dyn ChartCalls,
        io: &'a dyn JobIo,
        policy: Policy,
    ) -> Result<ChartHazards<'a>, ChartError> {
        let mut h = ChartHazards {
            calls,
            io,
            policy,
            depth_m: 0.0,
            failure: RefCell::new(None),
            cancelled: StdCell::new(false),
            base_map: RefCell::new(HashSet::new()),
            base_map_full: StdCell::new(false),
        };
        let mut wait = h.backoff();
        let depth = loop {
            match calls.safety_depth_m() {
                Ok(d) if d.is_finite() && d >= 0.0 => break d,
                Ok(_) => {
                    return Err(ChartError(
                        text::charts_unchecked(text::NO_SAFETY_DEPTH),
                        false,
                    ));
                }
                Err(e) if let Some(why) = again(&e) => {
                    if !h.wait(why, &mut wait) {
                        if h.cancelled.get() {
                            return Err(ChartError(text::CANCELLED.to_string(), true));
                        }
                        return Err(ChartError(text::charts_unchecked(text::CHARTS_BUSY), false));
                    }
                }
                Err(e) => {
                    return Err(ChartError(text::charts_unchecked(&describe(&e)), false));
                }
            }
        };
        h.depth_m = depth;
        Ok(h)
    }

    /// Why a call went unanswered, if one did (the person is told).
    pub fn failure(&self) -> Option<String> {
        self.failure.borrow().clone()
    }

    /// True if the job was cancelled while the charts were being asked.
    pub fn was_cancelled(&self) -> bool {
        self.cancelled.get()
    }

    /// Did the service flag a leg of this route (consecutive points) as
    /// checked against the world base map only?
    pub fn base_map_only_on(&self, points: &[(f64, f64)]) -> bool {
        if self.base_map_full.get() {
            return true;
        }
        let set = self.base_map.borrow();
        !set.is_empty()
            && points
                .windows(2)
                .any(|w| set.contains(&leg_key(w[0], w[1])))
    }

    /// Asks about a finished route's own legs again, so that what is said
    /// about them does not depend on how much the search asked (the memory
    /// of the flags is bounded). One answer a leg: true if its depth is not
    /// known or only the world map is under it. An unanswered question
    /// counts as that, and is kept as a failure.
    pub fn look_again(&self, legs: &[Segment], options: &CheckOptions) -> Vec<(bool, bool)> {
        self.base_map.borrow_mut().clear();
        self.base_map_full.set(false);
        let answers = Hazards::check_segments(self, legs, options);
        if answers.len() != legs.len() {
            return vec![(true, true); legs.len()];
        }
        legs.iter()
            .zip(answers)
            .map(|(l, a)| {
                let ends = [l.from, l.to].map(|p| (p.lat_deg, p.lon_deg));
                let base = self.base_map_only_on(&ends);
                (base || a.class != SegmentClass::Clear, base)
            })
            .collect()
    }

    fn note_base_map(&self, from: LatLon, to: LatLon) {
        let mut set = self.base_map.borrow_mut();
        if set.len() >= BASE_MAP_CAP {
            self.base_map_full.set(true);
        } else {
            set.insert(leg_key(
                (from.lat_deg, from.lon_deg),
                (to.lat_deg, to.lon_deg),
            ));
        }
    }

    /// A call already failed or the job was cancelled: later calls answer
    /// at once (short), so one give-up is one wait, not one per call.
    fn stopped(&self) -> bool {
        self.cancelled.get() || self.failure.borrow().is_some()
    }

    fn backoff(&self) -> Backoff {
        Backoff {
            pause_ms: self.policy.first_backoff_ms,
            waited_ms: 0,
        }
    }

    fn fail(&self, why: String) {
        let mut f = self.failure.borrow_mut();
        if f.is_none() {
            *f = Some(why);
        }
    }

    /// One wait before the same call is made again. False: stop asking
    /// (cancelled, or no answer for too long; the reason is kept).
    fn wait(&self, why: Again, wait: &mut Backoff) -> bool {
        if self.io.cancelled() {
            self.cancelled.set(true);
            return false;
        }
        if wait.waited_ms >= self.policy.give_up_after_ms {
            self.fail(text::charts_busy_for(wait.waited_ms / 1000));
            return false;
        }
        if why == Again::Rate {
            // The limit is per second, so it passes within one. Only a wait
            // that goes on past that is worth a word.
            if wait.waited_ms >= MAX_SILENCE_MS {
                self.io.report(None, CHECKING_CHARTS);
            }
            self.io.sleep_ms(rate::PAUSE_MS);
            wait.waited_ms += rate::PAUSE_MS;
            return true;
        }
        // The pause in pieces, each with its line, so the row never goes
        // quiet for long (a call takes time too).
        let mut left = wait.pause_ms;
        while left > 0 {
            self.io.report(None, CHECKING_CHARTS);
            let ms = left.min(MAX_SILENCE_MS);
            self.io.sleep_ms(ms);
            left -= ms;
            if left > 0 && self.io.cancelled() {
                self.cancelled.set(true);
                return false;
            }
        }
        wait.waited_ms += wait.pause_ms;
        wait.pause_ms = (wait.pause_ms * 2).min(self.policy.max_backoff_ms);
        true
    }
}

fn wit_point(p: LatLon) -> WitLatLon {
    WitLatLon {
        lat_deg: p.lat_deg,
        lon_deg: p.lon_deg,
    }
}

fn engine_point(p: WitLatLon) -> LatLon {
    LatLon {
        lat_deg: p.lat_deg,
        lon_deg: p.lon_deg,
    }
}

fn wit_options(o: &CheckOptions) -> wit::CheckOptions {
    wit::CheckOptions {
        min_depth_m: o.min_depth_m,
        clearance_m: o.clearance_m,
    }
}

/// By name. (The service's enum runs land first; the engine's, clear first.)
fn engine_class(c: wit::SegmentClass) -> SegmentClass {
    match c {
        wit::SegmentClass::Land => SegmentClass::Land,
        wit::SegmentClass::Shallow => SegmentClass::Shallow,
        wit::SegmentClass::Unknown => SegmentClass::Unknown,
        wit::SegmentClass::Clear => SegmentClass::Clear,
    }
}

impl Hazards for ChartHazards<'_> {
    fn check_segments(&self, segments: &[Segment], options: &CheckOptions) -> Vec<SegmentCheck> {
        if self.stopped() {
            return Vec::new();
        }
        let n = segments.len();
        let opts = wit_options(options);
        let mut out = Vec::with_capacity(n);
        let mut batch = n.clamp(1, MAX_BATCH);
        let mut wait = self.backoff();
        let mut i = 0;
        while i < n {
            if self.io.cancelled() {
                self.cancelled.set(true);
                return out;
            }
            let end = (i + batch).min(n);
            let asked: Vec<wit::Segment> = segments[i..end]
                .iter()
                .map(|s| wit::Segment {
                    from: wit_point(s.from),
                    to: wit_point(s.to),
                })
                .collect();
            match self.calls.check_segments(&asked, &opts) {
                Ok(answers) if answers.len() == asked.len() => {
                    for (leg, a) in segments[i..end].iter().zip(&answers) {
                        if a.base_map_only {
                            self.note_base_map(leg.from, leg.to);
                        }
                    }
                    out.extend(answers.into_iter().map(|a| SegmentCheck {
                        class: engine_class(a.class),
                        first_failure: a.first_fail.map(engine_point),
                    }));
                    i = end;
                    wait = self.backoff();
                }
                Ok(answers) => {
                    self.fail(text::charts_answered(answers.len(), asked.len()));
                    return out;
                }
                Err(e) if let Some(why) = again(&e) => {
                    if !self.wait(why, &mut wait) {
                        return out;
                    }
                    if why == Again::Busy {
                        batch = (batch / 2).max(self.policy.min_batch).max(1);
                    }
                }
                Err(HostError::TooLarge) if end - i > 1 => {
                    batch = (end - i) / 2;
                }
                Err(e) => {
                    self.fail(describe(&e));
                    return out;
                }
            }
        }
        out
    }

    fn mask(&self, request: &MaskRequest) -> Option<Mask> {
        if self.stopped() {
            return None;
        }
        let area = wit_area(request)?;
        let opts = wit_options(&request.options);
        let mut wait = self.backoff();
        let grid = loop {
            match self.calls.safety_mask(area, request.cell_deg, &opts) {
                Ok(g) => break g,
                Err(e) if let Some(why) = again(&e) => {
                    if !self.wait(why, &mut wait) {
                        return None;
                    }
                }
                // No mask is safe: every leg is then checked.
                Err(_) => return None,
            }
        };
        decode_mask(&grid, request.west_deg, &area, request.cell_deg)
    }

    fn safety_depth_m(&self) -> Option<f64> {
        Some(self.depth_m)
    }
}

/// The request as the service wants it: longitudes in -180…180, a box
/// that crosses 180° written with west above east.
fn wit_area(r: &MaskRequest) -> Option<wit::MaskArea> {
    if ![r.south_deg, r.west_deg, r.north_deg, r.east_deg, r.cell_deg]
        .iter()
        .all(|v| v.is_finite())
        || r.cell_deg <= 0.0
    {
        return None;
    }
    let (mut west, mut east) = (r.west_deg, r.east_deg);
    if west < -180.0 {
        west += 360.0;
        east += 360.0;
    }
    if west > 180.0 {
        west -= 360.0;
        east -= 360.0;
    }
    if east > 180.0 {
        east -= 360.0;
    }
    if !(-180.0..=180.0).contains(&west) || !(-180.0..=180.0).contains(&east) {
        return None;
    }
    Some(wit::MaskArea {
        south_deg: r.south_deg,
        west_deg: west,
        north_deg: r.north_deg,
        east_deg: east,
    })
}

/// The service's grid (row 0 north, 2 bits a cell with `check` 0, `land`
/// 1, `open` 2, `open-uncharted` 3) as the engine's mask (row 0 south,
/// its own codes). The grid hangs from the north edge, so the engine's
/// south edge is `north - rows * cell`, which may lie past the asked
/// south (those rows are `check` from the service).
fn decode_mask(
    g: &wit::SafetyGrid,
    engine_west_deg: f64,
    asked: &wit::MaskArea,
    asked_cell_deg: f64,
) -> Option<Mask> {
    // What came back must be what was asked: the cells are placed by the
    // area, the size and the counts, so any difference puts land in the
    // wrong place. Then there is no mask, and every leg is checked.
    let near = |a: f64, b: f64| (a - b).abs() <= 1e-9;
    if !near(g.cell_deg, asked_cell_deg)
        || !near(g.area.south_deg, asked.south_deg)
        || !near(g.area.west_deg, asked.west_deg)
        || !near(g.area.north_deg, asked.north_deg)
        || !near(g.area.east_deg, asked.east_deg)
    {
        return None;
    }
    let width = if asked.east_deg > asked.west_deg {
        asked.east_deg - asked.west_deg
    } else {
        asked.east_deg + 360.0 - asked.west_deg
    };
    let height = asked.north_deg - asked.south_deg;
    let count_ok = |n: u32, len: f64| {
        let x = len / asked_cell_deg;
        let n = f64::from(n);
        let snapped = if (x - x.round()).abs() < 1e-9 {
            x.round()
        } else {
            x.ceil()
        };
        n == snapped
    };
    if !count_ok(g.columns, width) || !count_ok(g.rows, height) {
        return None;
    }
    let (columns, rows) = (g.columns, g.rows);
    let cells = u64::from(columns) * u64::from(rows);
    if cells == 0 || g.cells.len() as u64 != cells.div_ceil(4) {
        return None;
    }
    let south = g.area.north_deg - f64::from(rows) * g.cell_deg;
    let mut mask = Mask::new(south, engine_west_deg, g.cell_deg, columns, rows).ok()?;
    for row in 0..rows {
        for col in 0..columns {
            let i = (u64::from(row) * u64::from(columns) + u64::from(col)) as usize;
            let code = (g.cells[i / 4] >> ((i % 4) * 2)) & 3;
            let cell = match code {
                0 => Cell::Check,
                1 => Cell::Land,
                2 => Cell::Open,
                _ => Cell::OpenUncharted,
            };
            mask.set(col, rows - 1 - row, cell);
        }
    }
    Some(mask)
}
