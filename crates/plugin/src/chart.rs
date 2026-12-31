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
//!   ends the wait (the mask, below, gives up sooner and harms nothing).
//! - **Over the rate limit is waited for too** ([`crate::rate`]). The engine
//!   takes 100 calls a second and a run near a coast makes more, so this is
//!   normal: a short pause, the same batch again (the limit is on calls, not
//!   legs), and no word unless it lasts.
//! - **The mask is asked in blocks** of at most a degree a side, nearest
//!   to the passage first, so that no call runs out of the host's time (a
//!   call that does is asked again in smaller parts). The mask only saves
//!   calls, so an unfinished one never fails a run: what was not answered
//!   stays `check`, after at most [`Policy::mask_budget_ms`].
//! - **The blocks are the same for every passage.** A box on the fixed
//!   grid's lines is cut at fixed lines of the globe and each block is asked
//!   from its own edges alone, so the app can keep a finished block and give
//!   it back at once. Blocks cut short by the box's edge are not shared.
//!   The plugin keeps none itself: it cannot know when the charts change.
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
use isochrone::mask::{MAX_MASK_CELLS, Mask};
use std::cell::{Cell as StdCell, RefCell};
use std::collections::{HashSet, VecDeque};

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
    /// The longest one mask may take, calls and pauses both.
    pub mask_budget_ms: u64,
}

impl Default for Policy {
    fn default() -> Policy {
        Policy {
            first_backoff_ms: 100,
            max_backoff_ms: 2_000,
            give_up_after_ms: 300_000,
            min_batch: 100,
            mask_budget_ms: 60_000,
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
    /// The last mask and what it was asked for: the second run of a leg
    /// asks for the same one.
    last_mask: RefCell<Option<(MaskRequest, Option<Mask>)>>,
}

/// Most legs remembered as base-map-only; past it every route is said to
/// be (the safe side).
const BASE_MAP_CAP: usize = 100_000;

/// The longest the progress row stays silent while waiting on a busy
/// service, apart from the call itself: a pause and a call stay within 2 s.
const MAX_SILENCE_MS: u64 = 1_000;

/// The most one side of a block of the mask spans, degrees (at least one
/// cell).
const MASK_BLOCK_DEG: f64 = 1.0;

/// On the grid, cells under this are cut into blocks of half a degree,
/// others into blocks of a degree: by the cell size alone, so that short and
/// long passages with the same cells share blocks.
const HALF_BLOCK_UNDER_CELL_DEG: f64 = 0.05;

/// A call that was busy after this long ran out of its own time: the block
/// is too big for one call. A busy at once is the host's CPU budget.
const SLOW_CALL_S: f64 = 2.0;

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
            last_mask: RefCell::new(None),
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
    /// of the flags is bounded). One answer a leg: its class, and whether
    /// only the world map is under it. An unanswered question is unknown,
    /// and is kept as a failure.
    pub fn look_again(
        &self,
        legs: &[Segment],
        options: &CheckOptions,
    ) -> Vec<(SegmentClass, bool)> {
        self.base_map.borrow_mut().clear();
        self.base_map_full.set(false);
        let answers = Hazards::check_segments(self, legs, options);
        if answers.len() != legs.len() {
            return vec![(SegmentClass::Unknown, true); legs.len()];
        }
        legs.iter()
            .zip(answers)
            .map(|(l, a)| {
                let ends = [l.from, l.to].map(|p| (p.lat_deg, p.lon_deg));
                (a.class, self.base_map_only_on(&ends))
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
        self.pause(why, wait, u64::MAX)
    }

    /// The pause before a call is made again, at most `most_ms` long. False:
    /// cancelled.
    fn pause(&self, why: Again, wait: &mut Backoff, most_ms: u64) -> bool {
        if why == Again::Rate {
            // The limit is per second, so it passes within one. Only a wait
            // that goes on past that is worth a word.
            if wait.waited_ms >= MAX_SILENCE_MS {
                self.io.report(None, CHECKING_CHARTS);
            }
            let ms = rate::PAUSE_MS.min(most_ms);
            self.io.sleep_ms(ms);
            wait.waited_ms += ms;
            return true;
        }
        // The pause in pieces, each with its line, so the row never goes
        // quiet for long (a call takes time too).
        let pause_ms = wait.pause_ms.min(most_ms);
        let mut left = pause_ms;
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
        wait.waited_ms += pause_ms;
        wait.pause_ms = (wait.pause_ms * 2).min(self.policy.max_backoff_ms);
        true
    }
}

/// A rectangle of the whole grid's cells; `row` counts from the north, as
/// the service's rows do.
#[derive(Clone, Copy)]
struct Block {
    col: u32,
    row: u32,
    columns: u32,
    rows: u32,
}

impl Block {
    /// In up to four parts; none for a single cell.
    fn split(self) -> Vec<Block> {
        if self.columns <= 1 && self.rows <= 1 {
            return Vec::new();
        }
        let halves = |from: u32, n: u32| {
            let first = n.div_ceil(2);
            [(from, first), (from + first, n - first)]
        };
        let mut out = Vec::with_capacity(4);
        for (row, rows) in halves(self.row, self.rows) {
            for (col, columns) in halves(self.col, self.columns) {
                if rows > 0 && columns > 0 {
                    out.push(Block {
                        col,
                        row,
                        columns,
                        rows,
                    });
                }
            }
        }
        out
    }
}

/// The whole mask as one call would have it, and what of it can be asked.
struct Whole {
    request: MaskRequest,
    /// The request's east edge, east of its west edge (past 180 if need be).
    east_deg: f64,
    columns: u32,
    rows: u32,
    /// The cells inside the asked box. The rest stick out past its south or
    /// east edge: the service says `check` for them, so they are not asked.
    ask_columns: u32,
    ask_rows: u32,
    grid: Option<Grid>,
}

/// Where a box on the grid lies on the globe, counted in whole cells, so
/// that a block's edges come out the same to the last bit from any box.
#[derive(Clone, Copy)]
struct Grid {
    /// Cells in a degree.
    per_deg: i64,
    /// The north and west edges, in cells north of 0° and east of 0°.
    north: i64,
    west: i64,
    /// The box's size in cells.
    rows: u32,
    columns: u32,
    /// Cells a side of a block.
    side: u32,
}

impl Grid {
    /// `None` unless all four edges are on cell lines counted from 0° (to a
    /// millionth of a cell) and half a degree is a whole number of cells.
    fn of(r: &MaskRequest) -> Option<Grid> {
        let half_cells = (0.5 / r.cell_deg).round();
        if half_cells < 1.0 || (half_cells * r.cell_deg - 0.5).abs() > 1e-12 {
            return None;
        }
        let per_deg = 2 * half_cells as i64;
        let line = |x: f64| {
            let cells = x * per_deg as f64;
            ((cells - cells.round()).abs() <= 1e-6).then_some(cells.round() as i64)
        };
        let block_deg = if r.cell_deg < HALF_BLOCK_UNDER_CELL_DEG - 1e-12 {
            0.5
        } else {
            1.0
        };
        let (north, west) = (line(r.north_deg)?, line(r.west_deg)?);
        let rows = u32::try_from(north - line(r.south_deg)?).ok()?;
        let mut columns = line(r.east_deg)? - west;
        if columns <= 0 {
            columns += 360 * per_deg;
        }
        Some(Grid {
            per_deg,
            north,
            west,
            rows,
            columns: u32::try_from(columns).ok()?,
            side: (block_deg * per_deg as f64) as u32,
        })
    }

    /// A block's area, from its own edges only. It asks a quarter cell more
    /// to the south and east than it needs (so a service that rounds up has
    /// all its cells), at the box's edge too.
    fn area(&self, b: &Block, cell: f64) -> wit::MaskArea {
        let per = self.per_deg as f64;
        let north = self.north - i64::from(b.row);
        // the west edge in -180…180, never 180 itself
        let lap = 360 * self.per_deg;
        let west = (self.west + i64::from(b.col) + lap / 2).rem_euclid(lap) - lap / 2;
        let mut east = (west + i64::from(b.columns)) as f64 / per + cell / 4.0;
        if east > 180.0 {
            east -= 360.0;
        }
        wit::MaskArea {
            south_deg: ((north - i64::from(b.rows)) as f64 / per - cell / 4.0).max(-90.0),
            west_deg: west as f64 / per,
            north_deg: north as f64 / per,
            east_deg: east,
        }
    }
}

impl Whole {
    fn of(request: &MaskRequest) -> Option<Whole> {
        let area = wit_area(request)?;
        // the service refuses a full circle and an area with no height
        if area.west_deg == area.east_deg || area.south_deg >= area.north_deg {
            return None;
        }
        let cell = request.cell_deg;
        let east_u = east_of(&area);
        let grid = Grid::of(request);
        let (columns, rows) = match grid {
            Some(g) => (g.columns, g.rows),
            None => (
                snapped_cells((east_u - area.west_deg) / cell) as u32,
                snapped_cells((area.north_deg - area.south_deg) / cell) as u32,
            ),
        };
        // bounds the counts before anything walks them
        if u64::from(columns) * u64::from(rows) > MAX_MASK_CELLS {
            return None;
        }
        // the service's own rule for a cell that sticks out
        let ask_columns = (0..columns)
            .rev()
            .find(|&c| area.west_deg + f64::from(c) * cell + cell <= east_u + 1e-12)
            .map_or(0, |c| c + 1);
        let ask_rows = (0..rows)
            .rev()
            .find(|&r| area.north_deg - f64::from(r) * cell - cell >= area.south_deg - 1e-12)
            .map_or(0, |r| r + 1);
        Some(Whole {
            request: *request,
            east_deg: if request.east_deg > request.west_deg {
                request.east_deg
            } else {
                request.east_deg + 360.0
            },
            columns,
            rows,
            // on the grid every cell is inside the box
            ask_columns: if grid.is_some() { columns } else { ask_columns },
            ask_rows: if grid.is_some() { rows } else { ask_rows },
            grid,
        })
    }

    /// The blocks to ask, nearest to the passage line first.
    fn blocks(&self) -> VecDeque<Block> {
        // how far the first block goes: to the next fixed line on the grid
        let (side, first_rows, first_columns) = match self.grid {
            Some(g) => {
                let s = i64::from(g.side);
                let rows = (g.north - 1).rem_euclid(s) + 1;
                let columns = s - g.west.rem_euclid(s);
                (g.side, rows as u32, columns as u32)
            }
            None => {
                let s = ((MASK_BLOCK_DEG / self.request.cell_deg + 1e-9).floor() as u32).max(1);
                (s, s, s)
            }
        };
        let mut out = Vec::new();
        let mut row = 0;
        while row < self.ask_rows {
            let rows = if row == 0 { first_rows } else { side }.min(self.ask_rows - row);
            let mut col = 0;
            while col < self.ask_columns {
                let columns =
                    if col == 0 { first_columns } else { side }.min(self.ask_columns - col);
                out.push(Block {
                    col,
                    row,
                    columns,
                    rows,
                });
                col += columns;
            }
            row += rows;
        }
        self.sort(&mut out);
        out.into()
    }

    /// Nearest to the passage first; equals stay as they are.
    fn sort(&self, blocks: &mut [Block]) {
        blocks.sort_by(|a, b| self.off_passage(a).total_cmp(&self.off_passage(b)));
    }

    /// How far a block's middle is from the passage line, in degrees of
    /// latitude on a flat map: only used to order the blocks.
    fn off_passage(&self, b: &Block) -> f64 {
        let r = &self.request;
        let (from, to) = r.passage;
        let k = libm::cos(((from.lat_deg + to.lat_deg) / 2.0).to_radians()).max(0.01);
        let near = |lon: f64, to: f64| lon - 360.0 * ((lon - to) / 360.0).round();
        let mid_lon = r.west_deg + (f64::from(b.col) + f64::from(b.columns) / 2.0) * r.cell_deg;
        let mid_lat = r.north_deg - (f64::from(b.row) + f64::from(b.rows) / 2.0) * r.cell_deg;
        let from_lon = near(from.lon_deg, (r.west_deg + self.east_deg) / 2.0);
        let (dx, dy) = (
            (near(to.lon_deg, from_lon) - from_lon) * k,
            to.lat_deg - from.lat_deg,
        );
        let (px, py) = (
            (near(mid_lon, from_lon) - from_lon) * k,
            mid_lat - from.lat_deg,
        );
        let len2 = dx * dx + dy * dy;
        let t = if len2 > 0.0 {
            ((px * dx + py * dy) / len2).clamp(0.0, 1.0)
        } else {
            0.0
        };
        libm::hypot(px - t * dx, py - t * dy)
    }

    /// What to ask for a block. On the grid: see [`Grid::area`]. Off it: a
    /// quarter cell more to the south and east than it needs, and never past
    /// the request's own edges. A block at the last cells asks to those
    /// edges, so a mask of one block is asked as it is.
    fn area(&self, b: &Block) -> Option<wit::MaskArea> {
        let r = &self.request;
        if let Some(g) = &self.grid {
            return Some(g.area(b, r.cell_deg));
        }
        let cell = r.cell_deg;
        let north = r.north_deg - f64::from(b.row) * cell;
        let west = r.west_deg + f64::from(b.col) * cell;
        let south = if b.row + b.rows == self.ask_rows {
            r.south_deg
        } else {
            (north - (f64::from(b.rows) + 0.25) * cell).max(r.south_deg)
        };
        let east = if b.col + b.columns == self.ask_columns {
            self.east_deg
        } else {
            (west + (f64::from(b.columns) + 0.25) * cell).min(self.east_deg)
        };
        wit_area(&MaskRequest {
            south_deg: south,
            west_deg: west,
            north_deg: north,
            east_deg: east,
            ..*r
        })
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

impl ChartHazards<'_> {
    /// The safety mask, asked in blocks. What was not answered stays
    /// `check`. `None`: nothing was answered, an answer was not what was
    /// asked, or the job was cancelled. Never sets a failure.
    fn mask_in_blocks(&self, request: &MaskRequest) -> Option<Mask> {
        let whole = Whole::of(request)?;
        let cell = request.cell_deg;
        // hangs from the north edge, so it may reach past the asked south
        let south = request.north_deg - f64::from(whole.rows) * cell;
        let mut mask = Mask::new(south, request.west_deg, cell, whole.columns, whole.rows).ok()?;
        let opts = wit_options(&request.options);
        let mut queue = whole.blocks();
        let mut answered = false;
        let mut wait = self.backoff();
        let started_s = self.io.elapsed_s();
        let left_ms = || {
            let gone = ((self.io.elapsed_s() - started_s) * 1000.0) as u64;
            self.policy.mask_budget_ms.saturating_sub(gone)
        };
        // the job has just said what it is doing: no second line at once
        let mut said_s = started_s;
        while let Some(&block) = queue.front() {
            if self.io.cancelled() {
                self.cancelled.set(true);
                return None;
            }
            if left_ms() == 0 {
                break;
            }
            let asked_s = self.io.elapsed_s();
            // half the silence allowed, as a call follows
            if (asked_s - said_s) * 1000.0 >= MAX_SILENCE_MS as f64 / 2.0 {
                self.io.report(None, CHECKING_CHARTS);
                said_s = asked_s;
            }
            let area = whole.area(&block)?;
            let why = match self.calls.safety_mask(area, cell, &opts) {
                Ok(g) => {
                    decode_block(&g, &area, &block, &mut mask)?;
                    answered = true;
                    queue.pop_front();
                    wait = self.backoff();
                    continue;
                }
                Err(e) => {
                    let too_large = matches!(e, HostError::TooLarge);
                    let too_slow = matches!(e, HostError::Busy)
                        && self.io.elapsed_s() - asked_s >= SLOW_CALL_S;
                    if too_slow || too_large {
                        // in parts, next; a single cell stays `check`
                        queue.pop_front();
                        let mut parts = block.split();
                        whole.sort(&mut parts);
                        for part in parts.into_iter().rev() {
                            queue.push_front(part);
                        }
                    }
                    match again(&e) {
                        Some(why) => why,
                        None if too_large => continue,
                        // the rest is left to `check-segments`
                        None => break,
                    }
                }
            };
            if !self.pause(why, &mut wait, left_ms()) {
                return None;
            }
        }
        if self.io.cancelled() {
            self.cancelled.set(true);
            return None;
        }
        answered.then_some(mask)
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
        if let Some((asked, mask)) = &*self.last_mask.borrow()
            && asked == request
        {
            return mask.clone();
        }
        let mask = self.mask_in_blocks(request);
        if !self.cancelled.get() {
            *self.last_mask.borrow_mut() = Some((*request, mask.clone()));
        }
        mask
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

/// The east edge of an area, east of its west edge.
fn east_of(a: &wit::MaskArea) -> f64 {
    if a.east_deg > a.west_deg {
        a.east_deg
    } else {
        a.east_deg + 360.0
    }
}

/// How many cells cover `x` cell widths, a hair over a whole number taken
/// as that number.
fn snapped_cells(x: f64) -> f64 {
    if (x - x.round()).abs() < 1e-9 {
        x.round()
    } else {
        x.ceil()
    }
}

/// Puts the service's answer for a block (row 0 north, 2 bits a cell with
/// `check` 0, `land` 1, `open` 2, `open-uncharted` 3) into the engine's
/// mask (row 0 south, its own codes). `None`: the answer is not what was
/// asked. The cells are placed by the area, the size and the counts, so any
/// difference puts land in the wrong place.
fn decode_block(
    g: &wit::SafetyGrid,
    asked: &wit::MaskArea,
    block: &Block,
    mask: &mut Mask,
) -> Option<()> {
    let cell_deg = mask.cell_deg();
    let near = |a: f64, b: f64| (a - b).abs() <= 1e-9;
    if !near(g.cell_deg, cell_deg)
        || !near(g.area.south_deg, asked.south_deg)
        || !near(g.area.west_deg, asked.west_deg)
        || !near(g.area.north_deg, asked.north_deg)
        || !near(g.area.east_deg, asked.east_deg)
    {
        return None;
    }
    // The service rounds up; a count a hair over a whole number may also
    // be taken as that number. Either places every cell the same.
    let count_ok = |n: u32, len: f64| {
        let x = len / cell_deg;
        f64::from(n) == x.ceil() || f64::from(n) == snapped_cells(x)
    };
    if !count_ok(g.columns, east_of(asked) - asked.west_deg)
        || !count_ok(g.rows, asked.north_deg - asked.south_deg)
        || g.columns < block.columns
        || g.rows < block.rows
    {
        return None;
    }
    let cells = u64::from(g.columns) * u64::from(g.rows);
    if g.cells.len() as u64 != cells.div_ceil(4) {
        return None;
    }
    for row in 0..block.rows {
        for col in 0..block.columns {
            let i = (u64::from(row) * u64::from(g.columns) + u64::from(col)) as usize;
            let code = (g.cells[i / 4] >> ((i % 4) * 2)) & 3;
            let cell = match code {
                0 => Cell::Check,
                1 => Cell::Land,
                2 => Cell::Open,
                _ => Cell::OpenUncharted,
            };
            mask.set(block.col + col, mask.rows() - 1 - (block.row + row), cell);
        }
    }
    Some(())
}
