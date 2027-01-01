// SPDX-License-Identifier: GPL-3.0-or-later
//! The rounds (design `2026-12-31-routing-method-design.md` §4): sketch the
//! trip on the land map, see that water follows it, search finely in a strip
//! round it, and prove the result. What the proof refuses is shut, and a new
//! round starts.

use crate::search::{GRID_TRUE, LOOK_CLOSE_NM, LOOK_NM, OVER_COST, STRONG_KN, last_covered_ms};
use crate::{
    Arrivals, BlockCache, Chart, Found, Hint, HintClear, HintGrid, Judge, KeptBlocks, LegSays,
    Steps, Stop, Strip, Track, Unproved, Verdict, Watch,
    anchor::{MIN_WAIT_MS, Wait, leaves},
    fronts,
    proof::{Proved, ProvedLeg, arrival_watched, sail, wrapped},
    prove_with, search,
    straighten::straighten_watched,
    tacks::{LEAST_NM, Mended, best_boards, mend_watched},
    water::{enclosed, follow_wider, way_out},
};
use isochrone::budget::Budget;
use isochrone::config::{BoatModel, Config};
use isochrone::end_line::{End, LineGeom};
use isochrone::geo::{LatLon, gc_destination, gc_distance_nm, gc_inverse};
use isochrone::hazards::{CheckOptions, Hazards, MaskRequest, Segment, SegmentCheck};
use isochrone::mask::Mask;
use isochrone::motion::{Helm, Limits, Motion, Refusal, is_tack};
use isochrone::position::DataMask;
use isochrone::propagate::Counts;
use isochrone::result::{
    BlockReason, Control, Error, Finish, Isochrone, Outcome, Partial, Progress, RouteCheck,
    RoutePoint, Warning, Work,
};
use isochrone::run::{Request, fuel_input_warnings, fuel_warning, leg_data, leg_fuel};
use isochrone::weather::{Coverage, Weather};
use libm::{cos, hypot};
use polar::PowerProfile;
use std::cell::{Cell, RefCell};

const MOST_ROUNDS: u32 = 8;
/// The most points one search takes before it starts again with steps twice
/// as long, and how often. A small budget takes fewer (each point taken
/// holds about 350 bytes of search).
const MOST_TAKEN: u64 = 200_000;
const BYTES_A_TAKEN_POINT: u64 = 700;
const MOST_COARSER: u32 = 3;
/// A boat that may wait has every hour at every place to try. All searches
/// with waits together take no more points than this many times those
/// without, or than this where that is more; then the first way stands.
const WAITS_TAKE: u64 = 2;
const WAITS_TAKE_LEAST: u64 = 100_000;
const MOST_SKETCHES: u32 = 6;
/// The margin of the hint grid, and the one tried if that holds no way.
const GROW: [f64; 2] = [1.0, 3.0];
/// A harbour the land map calls land is opened this far round, nm.
const HARBOUR_NM: [f64; 2] = [3.0, 10.0];
/// How far round the ends the steps stay short once it matters, nm.
const HARBOUR_CARE_NM: f64 = 2.0;
/// The step in a channel too narrow for those, nm: its cells are about 30 m.
const TIGHT_NM: f64 = 0.025;
/// Trying that takes nothing from the other rounds: so many more then.
const TIGHT_ROUNDS: u32 = 2;
/// A route to the forecast's end stops this long before it, ms.
const CUT_MS: i64 = 120_000;
/// A part of a route shorter than this helps nobody, ms.
const LEAST_PART_MS: i64 = 1_200_000;
/// A route this much later than the search had it is searched for again, each
/// step sailed as the proof does.
const LATE: f64 = 0.02;
/// The narrowest strip: a short trip may have a long way round, nm.
const LEAST_WIDTH_NM: f64 = 5.0;
/// A route that ends this near a goal line has arrived, nm.
const ON_GOAL_NM: f64 = 0.005;
/// A place the proof found no anchorage is not anchored at this near, nm.
const NO_ANCHOR_NM: f64 = 0.1;
/// A wait is tried shorter by these, ms.
const SHORTER_MS: [i64; 2] = [1_800_000, 900_000];
/// The sketch is coarse: it may take this much longer than the way to beat.
const SKETCH_SLACK: f64 = 1.2;
/// A leg that makes less than this toward the goal, kn, or less over the
/// ground than this share of its speed through the water, is slow: a wait
/// may pay. (Toward the goal, as a boat carried back may be fast over the
/// ground.)
const SLOW_KN: f64 = 1.5;
const SLOW_SHARE: f64 = 0.6;
/// (A shorter time says little: a turn alone makes it slow.)
const SLOW_LEAST_MS: i64 = 600_000;
/// A place the proof refused is kept this clear of, nm.
const SHUT_NM: f64 = 0.05;
/// The most first shut in the middle of a stretch, nm.
const MOST_MIDDLE_NM: f64 = 0.5;
/// The deepest a route can ask for, as `isochrone::run` holds it, m.
const MAX_DEPTH_M: f64 = 10_000.0;

/// What the rounds did.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Tally {
    pub sketches: u32,
    pub fine: u32,
    /// The proof found a leg the charts refuse.
    pub chart_failures: u32,
    /// The proof found a leg the boat cannot sail.
    pub not_sailable: u32,
    /// A stretch where no tacks fit was shut.
    pub unheld: u32,
    pub widened: u32,
    /// Rounds run again with waits at anchor.
    pub anchored_runs: u32,
}

/// [`route_with`] with blocks of its own.
pub fn route(
    req: &Request,
    weather: &dyn Weather,
    hazards: &dyn Hazards,
    ctl: &mut dyn Control,
) -> Result<Outcome, Error> {
    let kept = BlockCache::new();
    let hazards = KeptBlocks {
        inner: hazards,
        kept: &kept,
    };
    route_with(req, weather, &hazards, &kept, ctl)
}

/// Where a route is over the boat's limits.
#[derive(Clone, Debug, PartialEq)]
pub struct OverLimits {
    pub hours: f64,
    /// The highest true wind and waves of the whole route.
    pub max_tws_kn: f64,
    pub max_hs_m: Option<f64>,
    /// Where and when a limit is first passed.
    pub at: LatLon,
    pub at_ms: i64,
    /// The legs over a limit: leg `i` is from route point `i` to `i + 1`.
    pub legs: Vec<u32>,
}

/// What a route says of the boat's limits.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Limited {
    /// `None`: within them all the way, or no route.
    pub over: Option<OverLimits>,
    /// Some of the route has no wave height: the wave limit was not checked
    /// there.
    pub waves_unchecked: bool,
    /// The most wind of the whole route, kn, and when: between its points
    /// too. `None`: no route.
    pub top_wind: Option<(f64, i64)>,
}

/// [`route_with`], and what the route says of the limits. With `allow_over`,
/// if no way stays under the wind and wave limits, it searches once more
/// counting the time over them, and [`Limited::over`] says so. Never for a
/// stop, memory, charts that do not answer or a forecast that ended.
pub fn route_limited(
    req: &Request,
    weather: &dyn Weather,
    hazards: &dyn Hazards,
    kept: &BlockCache,
    allow_over: bool,
    ctl: &mut dyn Control,
) -> Result<(Outcome, Limited), Error> {
    let mut tally = Tally::default();
    let mut limited = Limited::default();
    let out = run(
        req,
        weather,
        hazards,
        kept,
        ctl,
        &mut tally,
        allow_over,
        &mut limited,
    )?;
    Ok((out, limited))
}

/// A route from the request's start to its end, every leg of it proved.
///
/// To share blocks between leaving times, the caller keeps one `kept`, puts
/// [`KeptBlocks`] over the charts **under** any wrapper (a mark's circles),
/// and gives both here: a block found wrong is dropped from `kept`.
pub fn route_with(
    req: &Request,
    weather: &dyn Weather,
    hazards: &dyn Hazards,
    kept: &BlockCache,
    ctl: &mut dyn Control,
) -> Result<Outcome, Error> {
    route_counted(req, weather, hazards, kept, ctl).0
}

/// [`route_with`], and what it took.
pub fn route_counted(
    req: &Request,
    weather: &dyn Weather,
    hazards: &dyn Hazards,
    kept: &BlockCache,
    ctl: &mut dyn Control,
) -> (Result<Outcome, Error>, Tally) {
    let mut tally = Tally::default();
    let out = run(
        req,
        weather,
        hazards,
        kept,
        ctl,
        &mut tally,
        false,
        &mut Limited::default(),
    );
    (out, tally)
}

// ------------------------------------------------------- what is shut ----

/// A place the proof refused.
#[derive(Clone, Copy)]
struct Shut {
    at: LatLon,
    nm: f64,
}

/// The distance from `p` to the leg `a → b`, nm; flat, for short legs.
fn off_nm(p: LatLon, a: LatLon, b: LatLon) -> f64 {
    let wide = cos(p.lat_deg.to_radians());
    let flat = |q: LatLon| {
        let east = (q.lon_deg - p.lon_deg + 180.0).rem_euclid(360.0) - 180.0;
        (east * wide * 60.0, (q.lat_deg - p.lat_deg) * 60.0)
    };
    let ((ax, ay), (bx, by)) = (flat(a), flat(b));
    let (dx, dy) = (bx - ax, by - ay);
    let len2 = dx * dx + dy * dy;
    let t = if len2 > 0.0 {
        (-(ax * dx + ay * dy) / len2).clamp(0.0, 1.0)
    } else {
        0.0
    };
    hypot(ax + t * dx, ay + t * dy)
}

/// The radius first shut in the middle of a stretch of this length, nm.
fn middle_nm(length_nm: f64) -> f64 {
    (length_nm / 8.0).clamp(SHUT_NM, MOST_MIDDLE_NM)
}

/// Shut the middle of a stretch that cannot be held and where no tacks fit.
fn shut_middle(shut: &mut Vec<Shut>, from: LatLon, to: LatLon, ends: [LatLon; 2]) {
    let (bearing, length) = gc_inverse(from, to);
    let middle = gc_destination(from, bearing, length / 2.0);
    shut_at(shut, middle, middle_nm(length), ends);
}

/// Shut a place, `least` nm round. Near one already shut it is shut wider, so that a long
/// danger does not take a round for every few metres of it; never so wide
/// that it swallows the start or the end.
fn shut_at(shut: &mut Vec<Shut>, at: LatLon, least: f64, ends: impl IntoIterator<Item = LatLon>) {
    let wider = shut
        .iter()
        .filter(|s| gc_distance_nm(s.at, at) < 4.0 * s.nm)
        .map(|s| 2.0 * s.nm)
        .fold(least, f64::max);
    let room = ends
        .into_iter()
        .map(|e| 0.5 * gc_distance_nm(at, e))
        .fold(wider, f64::min);
    shut.push(Shut {
        at,
        nm: room.max(0.005),
    });
}

/// The sketch's judge: the hint map, and the shapes.
struct Sketching<'a, 'c> {
    clear: HintClear<'a>,
    chart: &'a Chart<'c>,
    no_anchor: &'a [Shut],
}

/// Not where the proof found no anchorage.
fn anchor_open(no_anchor: &[Shut], at: LatLon) -> bool {
    no_anchor.iter().all(|s| gc_distance_nm(s.at, at) > s.nm)
}

impl Judge for Sketching<'_, '_> {
    fn maybe(&mut self, from: LatLon, to: LatLon) -> bool {
        !self.chart.keeps_out(from, to) && self.clear.maybe(from, to)
    }

    fn sure(&mut self, from: LatLon, to: LatLon) -> Verdict {
        self.clear.sure(from, to)
    }

    fn keeps_out(&mut self, from: LatLon, to: LatLon) -> bool {
        self.chart.keeps_out(from, to)
    }

    /// Anywhere on the map: the fine search looks at the charts.
    fn may_anchor(&mut self, at: LatLon) -> bool {
        anchor_open(self.no_anchor, at)
    }
}

/// The fine search's judge: the strip, what is shut, and the chart blocks.
struct Blocks<'a, 'c> {
    chart: &'a mut Chart<'c>,
    hint: &'a HintGrid,
    strip: &'a Strip,
    shut: &'a [Shut],
    held: &'a Cell<u64>,
    deepest_m: f64,
    no_anchor: &'a [Shut],
    /// The strip's edge or a shut place turned a step back: there may be
    /// more water than was looked at.
    bounded: bool,
}

impl Judge for Blocks<'_, '_> {
    fn may_anchor(&mut self, at: LatLon) -> bool {
        let may = self.strip.holds(at)
            && anchor_open(self.no_anchor, at)
            && self.chart.may_anchor(at, self.deepest_m);
        self.held.set(self.chart.bytes());
        may
    }

    fn tight(&mut self, at: LatLon) -> bool {
        self.chart.tight(at)
    }

    fn keeps_out(&mut self, from: LatLon, to: LatLon) -> bool {
        self.chart.keeps_out(from, to)
    }

    fn maybe(&mut self, from: LatLon, to: LatLon) -> bool {
        let free = self.strip.holds(to) && self.shut.iter().all(|s| off_nm(s.at, from, to) > s.nm);
        self.bounded |= !free;
        free && !matches!(self.chart.leg(from, to, false), LegSays::Shut { .. })
    }

    fn asks(&mut self, from: LatLon, to: LatLon, read: bool) -> bool {
        if !self.shut.iter().all(|s| off_nm(s.at, from, to) > s.nm) {
            return false;
        }
        // far from land `sure` does not ask: nor do we
        if read && !self.chart.wants(self.hint, from, to) {
            return false;
        }
        let asks = self.chart.asks(from, to, read);
        self.held.set(self.chart.bytes());
        asks
    }

    fn ask_all(&mut self, legs: &[Segment]) {
        self.chart.ask_all(legs);
        self.held.set(self.chart.bytes());
    }

    fn sure(&mut self, from: LatLon, to: LatLon) -> Verdict {
        if !self.shut.iter().all(|s| off_nm(s.at, from, to) > s.nm) {
            return Verdict::Shut {
                at: from,
                land: false,
            };
        }
        let ask = self.chart.wants(self.hint, from, to);
        let says = self.chart.leg(from, to, ask);
        self.held.set(self.chart.bytes());
        match says {
            // not asked: far from land, and the proof looks at every leg
            LegSays::Open | LegSays::NotAsked => Verdict::Open,
            LegSays::Shut { at, land } => Verdict::Shut { at, land },
        }
    }
}

// ------------------------------------------------- what the caller sees ----

/// The caller's [`Control`], which the charts are asked through too.
type Caller<'a, 'c> = RefCell<&'a mut (dyn Control + 'c)>;

/// The charts, not asked again once the caller says stop: the reader and the
/// checks go on for many calls without looking up.
struct Stoppable<'a, 'c, 'd> {
    inner: &'a dyn Hazards,
    ctl: &'a Caller<'c, 'd>,
    stopped: &'a Cell<bool>,
}

impl Stoppable<'_, '_, '_> {
    fn stop(&self) -> bool {
        if !self.stopped.get() && self.ctl.borrow_mut().cancelled() {
            self.stopped.set(true);
        }
        self.stopped.get()
    }
}

impl Hazards for Stoppable<'_, '_, '_> {
    fn active(&self) -> bool {
        self.inner.active()
    }

    fn check_segments(&self, segments: &[Segment], options: &CheckOptions) -> Vec<SegmentCheck> {
        if self.stop() {
            return Vec::new();
        }
        self.inner.check_segments(segments, options)
    }

    fn keeps_out(&self, segment: &Segment) -> bool {
        self.inner.keeps_out(segment)
    }

    fn mask(&self, request: &MaskRequest) -> Option<Mask> {
        if self.stop() {
            return None;
        }
        self.inner.mask(request)
    }

    fn safety_depth_m(&self) -> Option<f64> {
        self.inner.safety_depth_m()
    }
}

/// How far the bar may get while sketching, and while searching finely.
const SKETCH_SHARE: (f64, f64) = (0.3, 0.7);
const FINE_SHARE: (f64, f64) = (0.95, 0.85);
/// The way so far is told at most once in this many points taken.
const WAY_EVERY: u64 = 4096;

struct Seen<'a, 'c, 'd> {
    ctl: &'a Caller<'c, 'd>,
    /// The caller said stop during a chart call.
    charts_stopped: &'a Cell<bool>,
    kept: &'a BlockCache,
    /// Bytes of the hint grid and the strip.
    fixed: u64,
    /// Bytes of the search that waits while another is made for it.
    outer: u64,
    chart: &'a Cell<u64>,
    limit: u64,
    departure_ms: i64,
    start: LatLon,
    trip_nm: f64,
    taken: u64,
    peak: u64,
    fraction: f64,
    nm_to_go: f64,
    /// The way over water at the first point taken, nm.
    water_nm: Option<f64>,
    /// The share of the bar this search may fill.
    base: f64,
    span: f64,
    /// This search's first and nearest distance to go, nm.
    first_nm: Option<f64>,
    near_nm: f64,
    /// The point just taken is the nearest of this search.
    nearer: bool,
    /// The nearest point, not yet told, and when a way was last told.
    best: Option<u32>,
    told_at: u64,
    /// The arrivals of the sketch running, until lines have been drawn.
    arrivals: Option<Arrivals>,
    painting: bool,
    /// The lines the caller has been given.
    lines: Vec<Isochrone>,
    /// Why the watch stopped a search.
    stopped: Option<Stop>,
    /// This search may still take so many points; `over` once it wants more.
    left: u64,
    over: bool,
    /// So many points may still be taken in this run of the rounds.
    purse: u64,
    /// Why no way may have been found: the wind or a limit refused the boat,
    /// and land (as the world map has it) walls an end in.
    boat_refused: bool,
    walled_in: bool,
    /// A wind or wave limit refused the boat in a search that found no way.
    limit_refused: bool,
    /// How wide the last way sketched had to look: the grid, and how far
    /// round the ends harbours were opened, nm.
    grow: f64,
    harbours_nm: f64,
}

impl Seen<'_, '_, '_> {
    fn total(&mut self, search: u64) -> u64 {
        let total = search
            + self.fixed
            + self.outer
            + self.chart.get()
            + self.kept.bytes()
            + self.arrivals.as_ref().map_or(0, Arrivals::bytes);
        self.peak = self.peak.max(total);
        total
    }

    fn cancelled(&mut self) -> Result<(), Stop> {
        if self.charts_stopped.get() || self.ctl.borrow_mut().cancelled() {
            Err(Stop::Cancelled)
        } else {
            Ok(())
        }
    }

    fn room(&mut self, more: u64) -> Result<(), Stop> {
        let needed = self.total(more);
        if needed > self.limit {
            Err(Stop::TooBig {
                needed_bytes: needed,
                limit_bytes: self.limit,
            })
        } else {
            Ok(())
        }
    }

    /// A search starts, which may fill `share` of what is left of the bar up
    /// to its cap.
    fn begin(&mut self, share: (f64, f64)) {
        self.base = self.fraction;
        self.span = (share.0 - self.base).max(0.0) * share.1;
        self.first_nm = None;
        self.near_nm = f64::INFINITY;
        self.best = None;
        self.told_at = self.taken;
    }

    fn say(&mut self, time_ms: i64) {
        let water = self.water_nm.unwrap_or(self.trip_nm);
        self.nm_to_go = self.nm_to_go.min(water * (1.0 - self.fraction));
        let progress = Progress {
            step: 0,
            time_ms: time_ms.max(self.departure_ms),
            fraction: self.fraction,
            nm_to_go: self.nm_to_go,
            candidates: self.taken,
        };
        self.ctl.borrow_mut().progress(&progress);
    }

    /// The next sketch's arrivals are kept, unless lines are out already: the
    /// caller keeps what it was given, so it gets one set.
    fn paint(&mut self) {
        if self.lines.is_empty() {
            let cell_nm = (self.trip_nm / 60.0).max(0.1);
            self.arrivals = Some(Arrivals::new(self.start, self.departure_ms, cell_nm));
            self.painting = true;
        }
    }

    /// Give the caller the lines of the last sketch, once; `track` is what it
    /// found.
    fn draw(&mut self, hint: &HintGrid, track: Option<&Track>) {
        let Some(arrivals) = self.arrivals.take() else {
            return;
        };
        // a sketch that found a way: lines up to a little past its arrival
        let span_s = track.map_or_else(
            || arrivals.latest_s(),
            |t| ((t.arrival_ms - self.departure_ms) / 1000).clamp(0, 1 << 31) as u32,
        );
        let most_s = span_s.saturating_add(span_s / 10);
        let water = |p: LatLon| hint.cell(p).is_some_and(|c| hint.hint(c) == Hint::Water);
        self.lines = fronts::lines(&arrivals, fronts::every_s(span_s), most_s, &water);
        let mut ctl = self.ctl.borrow_mut();
        for line in &self.lines {
            ctl.isochrone(line);
        }
        if let Some(track) = track {
            ctl.best_so_far(&track.points);
        }
        drop(ctl);
        self.say(self.departure_ms);
    }
}

impl Watch for Seen<'_, '_, '_> {
    fn taken(&mut self, _at: LatLon, time_ms: i64, to_go_nm: f64) -> bool {
        if self.left == 0 {
            self.over = true;
            return true;
        }
        if self.purse == 0 {
            self.stopped = Some(Stop::TooBig {
                needed_bytes: self.peak,
                limit_bytes: self.limit,
            });
            return true;
        }
        self.left -= 1;
        self.purse -= 1;
        self.taken += 1;
        self.water_nm.get_or_insert(to_go_nm.max(self.trip_nm));
        let first = *self.first_nm.get_or_insert(to_go_nm);
        self.nearer = to_go_nm < self.near_nm;
        self.near_nm = self.near_nm.min(to_go_nm);
        if !self.taken.is_multiple_of(256) {
            return false;
        }
        if let Err(stop) = self.room(0).and_then(|()| self.cancelled()) {
            self.stopped = Some(stop);
            return true;
        }
        if first > 0.0 {
            let done = (1.0 - self.near_nm / first).clamp(0.0, 1.0);
            self.fraction = self.fraction.max(self.base + self.span * done);
        }
        self.say(time_ms);
        false
    }

    fn bytes(&mut self, held: u64) -> Option<u64> {
        // the refusal says all that would be held, not the search's part
        let refused = self.room(held).err();
        if refused.is_some() {
            self.stopped = refused;
        }
        refused.map(|_| self.limit)
    }

    fn refused(&mut self, by_the_boat: bool) {
        self.boat_refused |= by_the_boat;
    }

    fn limit_refused(&mut self, by_a_limit: bool) {
        self.limit_refused |= by_a_limit;
    }

    fn leg(&mut self, from: LatLon, from_ms: i64, to: LatLon, to_ms: i64) {
        if self.painting
            && let Some(arrivals) = &mut self.arrivals
        {
            arrivals.leg(from, from_ms, to, to_ms);
        }
    }

    fn way(&mut self, n: u32, way: &dyn Fn(u32) -> Vec<LatLon>) {
        if self.nearer {
            self.best = Some(n);
        }
        if self.taken - self.told_at >= WAY_EVERY
            && let Some(best) = self.best.take()
        {
            self.told_at = self.taken;
            self.ctl.borrow_mut().best_so_far(&way(best));
        }
    }
}

// ------------------------------------------------------------ the rounds ----

/// How the rounds ended.
enum End_ {
    Proved(Box<Proved>),
    /// As far as the forecast goes, and how far short that is, nm.
    Part(Box<Proved>, f64),
    No {
        nearest_nm: f64,
        forecast_ended: bool,
        no_answer: bool,
    },
}

/// When a route arrives, with each hour over a limit (or motored for want of
/// another way) counted as the search
/// counts it.
fn weighed_ms(proved: &Proved) -> i64 {
    let over_s = |l: &ProvedLeg| l.sailed.over_s + l.sailed.motor_needed_s;
    let over_s: f64 = proved.legs().iter().map(over_s).sum();
    let more_ms = (OVER_COST * over_s * 1000.0) as i64;
    proved.arrival_ms().saturating_add(more_ms)
}

impl End_ {
    /// No way, though the forecast reached and the charts answered.
    fn none(&self) -> bool {
        matches!(
            self,
            End_::No {
                forecast_ended: false,
                no_answer: false,
                ..
            }
        )
    }

    /// Stopped by the forecast's end.
    fn unfinished(&self) -> bool {
        matches!(
            self,
            End_::Part(..)
                | End_::No {
                    forecast_ended: true,
                    no_answer: false,
                    ..
                }
        )
    }

    /// Is this answer better than `first`, which was found before?
    fn beats(&self, first: &End_) -> bool {
        match (self, first) {
            (End_::Proved(now), End_::Proved(was)) => weighed_ms(now) < weighed_ms(was),
            (End_::Proved(_), _) => true,
            (_, End_::Proved(_)) => false,
            (End_::Part(_, short), End_::Part(_, was)) => short < was,
            (End_::Part(..), _) => true,
            (End_::No { .. }, _) => false,
        }
    }
}

/// What came of a motor boat's way.
enum Aided {
    /// No boat gets there.
    NoWay,
    Way(Proved),
    /// Not for this boat, or not to be told.
    Unsure,
}

/// Motored no longer than this, a way is not searched again for one that is
/// sailed, s.
const MOTORED_SHORT_S: f64 = 900.0;
/// ... if it takes no longer than this many times the sketch.
const NEAR_ENOUGH: f64 = 2.5;
/// Tacks that take more than this many times as long as the motor are not
/// worth it.
const MOST_TACKING: f64 = 3.0;
/// The parts a leg is cut in to motor no more of it than needed, nm.
const PART_NM: f64 = 0.1;

const NONE: End_ = End_::No {
    nearest_nm: f64::INFINITY,
    forecast_ended: false,
    no_answer: false,
};

/// The answer, when a better one than `spare` was looked for.
fn settled(end: Result<End_, Stop>, spare: Option<End_>) -> Result<End_, Stop> {
    match (end, spare) {
        (Ok(end), Some(first)) if !end.beats(&first) => Ok(first),
        // that came to nothing, and the first is proved
        (Err(Stop::TooBig { .. } | Stop::NoAnswer), Some(first)) => Ok(first),
        (end, _) => end,
    }
}

/// How far the boat has sailed since its last turn once it has gone through
/// `points`, `since_nm` of it before them. `None`: two turns are closer
/// together than [`LEAST_NM`].
fn turns_apart(
    motion: &Motion,
    from: LatLon,
    points: &[LatLon],
    depart_ms: i64,
    helm: Helm,
    mut since_nm: f64,
) -> Option<f64> {
    let (mut at, mut time_ms, mut helm) = (from, depart_ms, helm);
    for &to in points {
        let leg = sail(motion, at, to, time_ms, helm).ok()?;
        let side = |h: Helm| h.twa_deg.map_or(0.0, f64::signum);
        if side(helm) * side(leg.helm) < 0.0 {
            if since_nm < LEAST_NM {
                return None;
            }
            since_nm = 0.0;
        }
        since_nm += gc_distance_nm(at, to);
        (at, time_ms, helm) = (to, leg.time_ms, leg.helm);
    }
    Some(since_nm)
}

/// A way for a motor boat, of which a sailing boat sails what it can.
#[derive(Clone, Copy)]
struct Aid<'a, 'm> {
    /// A motor boat at the speed of the boat's motor.
    motor: &'a Motion<'m>,
    /// The boat, motoring outside its angles to the wind.
    past: &'a Motion<'m>,
    /// The boat is to use its motor. If not, a way with a stretch under
    /// motor is only what is left when no other is found: the caller says so.
    may: bool,
}

/// What stays the same through the rounds.
#[derive(Clone, Copy)]
struct Job<'a, 'm> {
    motion: &'a Motion<'m>,
    goal: End,
    start: LatLon,
    /// The end point, or the nearest point of the end line.
    target: LatLon,
    departure_ms: i64,
    trip_nm: f64,
    /// The fastest current the first look found, kn.
    current_kn: f64,
    /// The boat may wait at anchor in water no deeper than this, m.
    anchor_deepest_m: Option<f64>,
    /// For a boat that sails: what to do where no way is found.
    aid: Option<Aid<'a, 'm>>,
}

/// A run of the rounds with waits at anchor.
#[derive(Clone, Copy)]
struct Anchoring {
    deepest_m: f64,
    /// Only a way sooner than this is wanted, s after leaving.
    before_s: f64,
}

/// A found way made ready for the proof.
enum Shaped {
    Way {
        points: Vec<LatLon>,
        waits: Vec<Wait>,
        /// The forecast ends before its end.
        cut: bool,
    },
    Shut {
        from: LatLon,
        to: LatLon,
    },
}

const NO_HELM: Helm = Helm {
    twa_deg: None,
    polar: None,
};

impl Job<'_, '_> {
    /// [`search`], again with coarser steps if it takes too many points. With
    /// `last`, the coarsest runs as long as memory lasts; without, too many
    /// points is no way.
    fn search(
        &self,
        hint: &HintGrid,
        steps: &Steps,
        strict: bool,
        last: bool,
        judge: &mut dyn Judge,
        seen: &mut Seen,
    ) -> Result<Found, Stop> {
        // half the purse at most: coarser steps may still do it
        let most = MOST_TAKEN
            .min(seen.limit / BYTES_A_TAKEN_POINT)
            .min(seen.purse / 2);
        // in strong tide every step is sailed as the proof will sail it: steps
        // twice as long take a quarter of the time, and arrive within 1 to 2 %
        let mut coarser = u32::from(strict && last && steps.current_kn >= STRONG_KN);
        loop {
            seen.cancelled()?;
            seen.left = if last && coarser == MOST_COARSER {
                u64::MAX
            } else {
                most
            };
            seen.over = false;
            // points are numbered afresh
            seen.best = None;
            let found = search(
                self.motion,
                hint,
                &self.goal,
                self.start,
                self.departure_ms,
                NO_HELM,
                &steps.coarser(coarser),
                strict,
                judge,
                seen,
            );
            seen.left = u64::MAX;
            crate::trace::say(|| {
                let came = match &found {
                    Found::Track(t) => {
                        let h = (t.arrival_ms - self.departure_ms) as f64 / 3_600_000.0;
                        format!("a way of {} points, {h:.2} h", t.points.len())
                    }
                    Found::None {
                        nearest_nm,
                        forecast_ended,
                        cut,
                        ..
                    } => format!(
                        "none, {nearest_nm:.3} nm short, forecast ended {forecast_ended}, cut {}",
                        cut.is_some()
                    ),
                    Found::Stopped(_) if seen.over => "too many points".into(),
                    Found::Stopped(stop) => format!("{stop:?}"),
                };
                let kind = if last { "fine" } else { "sketch" };
                let s = steps;
                format!(
                    "{kind} strict {strict} coarser {coarser} harbour {} tight {} exact {} \
                     longest {:.3} nm, {} points so far: {came}",
                    s.harbour_nm, s.tight_nm, s.exact, s.longest_nm, seen.taken
                )
            });
            match found {
                Found::Stopped(_) if seen.over => {}
                // the watch says only "stop": it kept why
                Found::Stopped(stop) => return Err(seen.stopped.take().unwrap_or(stop)),
                found => return Ok(found),
            }
            if coarser == MOST_COARSER {
                return Ok(Found::None {
                    nearest_nm: self.trip_nm,
                    reached: Vec::new(),
                    forecast_ended: false,
                    cut: None,
                });
            }
            coarser += 1;
        }
    }

    /// A way on the land map that water can follow, as far as can be seen.
    /// Cells the charts say water cannot pass are closed on the way; if that
    /// leaves no way, they open again and the fine search decides.
    #[allow(clippy::too_many_arguments)]
    fn sketch(
        &self,
        hint: &mut HintGrid,
        chart: &mut Chart,
        seen: &mut Seen,
        follows: bool,
        look_nm: f64,
        tally: &mut Tally,
        anchoring: Option<Anchoring>,
        no_anchor: &[Shut],
    ) -> Result<Result<Track, End_>, Stop> {
        let mut closed = false;
        let mut closings = 0;
        let mut follows = follows;
        let mut harbours = HARBOUR_NM.iter();
        let mut sketches = 0;
        // ends up a river the map has filled in: the charts show the way out
        let ends = [(self.start, self.target), (self.target, self.start)];
        let sought = hint.sought;
        for (at, other) in ends.into_iter().filter(|_| !sought) {
            seen.fixed = hint.bytes();
            way_out(hint, chart, at, other, &mut |bytes| {
                seen.cancelled()?;
                seen.room(bytes)
            })?;
        }
        // a run with waits costs far more a sketch: it looks as wide as the
        // one before it did, at once, and no wider
        if anchoring.is_some() && !sought && seen.harbours_nm > 0.0 {
            hint.open_round(self.start, seen.harbours_nm);
            hint.open_round(self.target, seen.harbours_nm);
        }
        hint.sought = true;
        seen.chart.set(chart.bytes());
        loop {
            seen.cancelled()?;
            hint.measure(self.start, self.target);
            let mut steps = Steps::sketch(self.trip_nm, hint.cell_nm(), self.current_kn);
            steps.look_nm = look_nm;
            if let Some(a) = anchoring {
                steps.anchor_deepest_m = Some(a.deepest_m);
                steps.before_s = SKETCH_SLACK * a.before_s;
            }
            tally.sketches += 1;
            sketches += 1;
            seen.begin(SKETCH_SHARE);
            seen.paint();
            let found = {
                let mut judge = Sketching {
                    clear: HintClear {
                        hint,
                        start: self.start,
                        end: self.target,
                    },
                    chart,
                    no_anchor,
                };
                if judge.clear.shut_in() {
                    seen.walled_in = true;
                    Found::None {
                        nearest_nm: self.trip_nm,
                        reached: Vec::new(),
                        forecast_ended: false,
                        cut: None,
                    }
                } else {
                    self.search(hint, &steps, false, false, &mut judge, seen)?
                }
            };
            seen.painting = false;
            // the forecast ended: the strip goes along as far as it got
            let found = match found {
                Found::None {
                    cut: Some((track, _)),
                    ..
                } => Found::Track(track),
                found => found,
            };
            match found {
                Found::Track(track) => {
                    if !follows || sketches >= MOST_SKETCHES {
                        return Ok(Ok(track));
                    }
                    seen.cancelled()?;
                    let mut cells = follow_wider(hint, chart, &track.points, 0, closings)?;
                    cells.retain(|&c| !hint.is_way(c));
                    seen.chart.set(chart.bytes());
                    if cells.is_empty() {
                        return Ok(Ok(track));
                    }
                    closed = true;
                    closings += 1;
                    for c in cells {
                        hint.close(c);
                    }
                }
                Found::None {
                    nearest_nm,
                    forecast_ended,
                    ..
                } => {
                    if closed {
                        hint.reopen_all();
                        closed = false;
                        follows = false;
                    } else if let Some(&nm) = harbours
                        .next()
                        .filter(|_| !forecast_ended && anchoring.is_none())
                    {
                        seen.harbours_nm = nm;
                        hint.open_round(self.start, nm);
                        hint.open_round(self.target, nm);
                    } else {
                        return Ok(Err(End_::No {
                            nearest_nm,
                            forecast_ended,
                            no_answer: false,
                        }));
                    }
                }
                Found::Stopped(stop) => return Err(stop),
            }
        }
    }

    /// How far short of the goal a route that ends at `end` stops.
    fn short_by_nm(&self, hint: &HintGrid, end: LatLon) -> f64 {
        match self.goal {
            End::Line { a, b, forward_deg } => {
                LineGeom::new(a, b, forward_deg).map_or(0.0, |l| l.distance_nm(end))
            }
            End::Point(p) => {
                let straight = gc_distance_nm(end, p);
                let water = GRID_TRUE * hint.to_end_nm(end);
                if water.is_finite() {
                    water.max(straight)
                } else {
                    straight
                }
            }
        }
    }

    /// `points`, left at `leave_ms`, as far as they can be sailed by
    /// `margin_ms` before the forecast ends, the last leg cut there.
    fn trimmed(
        &self,
        points: &[LatLon],
        waits: &[Wait],
        leave_ms: i64,
        margin_ms: i64,
    ) -> Vec<LatLon> {
        let by = last_covered_ms(self.motion, self.departure_ms) - margin_ms;
        let (mut time_ms, mut helm) = (leave_ms, NO_HELM);
        let mut out: Vec<LatLon> = points.iter().take(1).copied().collect();
        for (i, w) in points.windows(2).enumerate() {
            if let Some(leave_ms) = leaves(waits, i, time_ms) {
                // no leaving after the forecast: the way ends at anchor
                if leave_ms > by {
                    break;
                }
                (time_ms, helm) = (leave_ms, NO_HELM);
            }
            let (from, to) = (wrapped(w[0]), wrapped(w[1]));
            let sailed = |to| {
                sail(self.motion, from, to, time_ms, helm)
                    .ok()
                    .filter(|l| l.time_ms <= by)
            };
            if let Some(leg) = sailed(to) {
                (time_ms, helm) = (leg.time_ms, leg.helm);
                out.push(w[1]);
                continue;
            }
            // the longest part of this leg that is done in time
            let (bearing, nm) = gc_inverse(from, to);
            let (mut lo, mut hi) = (0.0, nm);
            for _ in 0..20 {
                let mid = (lo + hi) / 2.0;
                if sailed(wrapped(gc_destination(from, bearing, mid))).is_some() {
                    lo = mid;
                } else {
                    hi = mid;
                }
            }
            if lo > 0.01 {
                out.push(wrapped(gc_destination(from, bearing, lo)));
            }
            // a leg that only needs tacks is not cut away here
            if lo <= 0.01 && sail(self.motion, from, to, time_ms, helm).is_err_and(|s| s.tackable) {
                out.push(w[1]);
                return out;
            }
            break;
        }
        out
    }

    /// The found track made ready for the proof: corners cut, and what
    /// can't be held tacked. The straightened route, unless it arrives later.
    #[allow(clippy::too_many_arguments)]
    fn shape(
        &self,
        track: &[LatLon],
        hint: &HintGrid,
        shut: &[Shut],
        chart: &mut Chart,
        seen: &mut Seen,
        // the forecast ends on the way: no goal line need be crossed
        cut_short: bool,
        leave: i64,
        // the piece that ends at the goal
        last_piece: bool,
    ) -> Result<Mended, Stop> {
        let motion = self.motion;
        let mut go_on = || seen.cancelled();
        let line = match self.goal {
            End::Line { a, b, forward_deg } => LineGeom::new(a, b, forward_deg),
            End::Point(_) => None,
        };
        let line = line.as_ref();
        let end_line = line.filter(|_| last_piece);
        let plain = ended(
            end_line,
            cut_short,
            mend_watched(track, leave, motion, chart, &mut go_on)?,
        );
        let last = track.last().copied();
        let mut open = |chart: &mut Chart, a: LatLon, b: LatLon| {
            // a line is crossed by the last leg and by no other, the right way
            line.is_none_or(|l| {
                l.crossing(a, b).is_some() == (last_piece && !cut_short && Some(b) == last)
            }) && shut.iter().all(|s| off_nm(s.at, a, b) > s.nm)
                && {
                    let ask = chart.wants(hint, a, b);
                    !matches!(chart.leg(a, b, ask), LegSays::Shut { .. })
                }
        };
        let cut = straighten_watched(track, leave, motion, chart, &mut open, &mut go_on)?;
        if cut == track {
            return Ok(plain);
        }
        let cut = ended(
            end_line,
            cut_short,
            mend_watched(&cut, leave, motion, chart, &mut go_on)?,
        );
        Ok(match (cut, plain) {
            (Mended::Route(cut), Mended::Route(plain)) => {
                let sooner = arrival_watched(motion, &plain, leave, &mut go_on)?
                    < arrival_watched(motion, &cut, leave, &mut go_on)?;
                Mended::Route(if sooner { plain } else { cut })
            }
            // as far as the forecast lasts: the one that gets nearer
            (Mended::Cut(cut), Mended::Cut(plain)) => {
                let short = |way: &[LatLon]| {
                    let way = self.trimmed(way, &[], leave, CUT_MS);
                    way.last()
                        .map_or(f64::INFINITY, |&p| self.short_by_nm(hint, p))
                };
                let nearer = short(&plain) < short(&cut);
                Mended::Cut(if nearer { plain } else { cut })
            }
            (Mended::Route(way), _) | (_, Mended::Route(way)) => Mended::Route(way),
            (Mended::Cut(way), _) | (_, Mended::Cut(way)) => Mended::Cut(way),
            (_, plain) => plain,
        })
    }

    /// [`Job::shape`] for each piece between two waits, one after another.
    #[allow(clippy::too_many_arguments)]
    fn pieces(
        &self,
        points: &[LatLon],
        waits: &[Wait],
        hint: &HintGrid,
        shut: &[Shut],
        chart: &mut Chart,
        seen: &mut Seen,
        mut cut: bool,
    ) -> Result<Shaped, Stop> {
        let last = points.len() - 1;
        let stops = waits.iter().filter(|w| w.point < last);
        let ends = stops.map(|w| (w.point, Some(w.leave_ms)));
        let mut out = vec![points[0]];
        let mut kept = Vec::new();
        let (mut from, mut leave_ms) = (0, self.departure_ms);
        for (to, wait) in ends.chain([(last, None)]) {
            let mut arrival = Some(leave_ms);
            if to > from {
                let piece = &points[from..=to];
                let (way, ends_here) =
                    match self.shape(piece, hint, shut, chart, seen, cut, leave_ms, to == last)? {
                        Mended::Route(way) => (way, false),
                        Mended::Cut(way) => (way, true),
                        Mended::Shut { from, to } => return Ok(Shaped::Shut { from, to }),
                    };
                // (the first piece as it came)
                if from == 0 {
                    out.clone_from(&way);
                } else {
                    out.extend(way.iter().skip(1));
                }
                if ends_here {
                    cut = true;
                    break;
                }
                if wait.is_some() {
                    let mut go_on = || seen.cancelled();
                    arrival = arrival_watched(self.motion, &way, leave_ms, &mut go_on)?;
                }
            }
            if let Some(wait_ms) = wait {
                kept.push(Wait {
                    point: out.len() - 1,
                    leave_ms: wait_ms,
                });
                // late: on it goes, if that is no wait any more
                leave_ms = arrival
                    .filter(|a| wait_ms.saturating_sub(*a) < MIN_WAIT_MS)
                    .unwrap_or(wait_ms);
            }
            from = to;
        }
        Ok(Shaped::Way {
            points: out,
            waits: kept,
            cut,
        })
    }

    /// Boards and legs take another time than the search had: each wait of a
    /// proved way is tried shorter, and kept so if all of it is proved again
    /// and arrives sooner.
    fn shortened(
        &self,
        mut best: Proved,
        points: &[LatLon],
        mut waits: Vec<Wait>,
        chart: &mut Chart,
        seen: &mut Seen,
    ) -> Result<Proved, Stop> {
        for i in 0..waits.len() {
            for less_ms in SHORTER_MS {
                seen.cancelled()?;
                let mut tried = waits.clone();
                tried[i].leave_ms -= less_ms;
                let proved = prove_with(
                    points,
                    &tried,
                    self.anchor_deepest_m,
                    self.departure_ms,
                    self.motion,
                    chart,
                );
                match proved {
                    // (a wait left out is not a shorter one)
                    Ok(p)
                        if p.waits().len() == best.waits().len()
                            && weighed_ms(&p) < weighed_ms(&best) =>
                    {
                        (best, waits) = (p, tried);
                    }
                    Err(Unproved::Stop(stop)) => return Err(stop),
                    _ => {}
                }
            }
        }
        Ok(best)
    }

    /// Did the wind, a limit or the forecast hold the way back, so that a
    /// wait may do better?
    fn held_back(&self, first: &End_, chart: &Chart, seen: &Seen) -> bool {
        match first {
            End_::Proved(proved) => slow(self.motion, proved, self.target),
            End_::Part(..) => true,
            End_::No {
                forecast_ended,
                no_answer,
                ..
            } => {
                !no_answer
                    && !seen.walled_in
                    && (*forecast_ended || seen.boat_refused || !chart.refused())
            }
        }
    }

    /// The rounds; and if that way is slow or short for the wind, once more
    /// with waits at anchor. The better of the two.
    fn rounds(&self, chart: &mut Chart, seen: &mut Seen, tally: &mut Tally) -> Result<End_, Stop> {
        let before = seen.taken;
        let mut spare = None;
        let end = self.rounds_with(chart, seen, tally, &mut spare, None);
        let first = settled(end, spare)?;
        let Some(deepest_m) = self.anchor_deepest_m else {
            return Ok(first);
        };
        if !self.held_back(&first, chart, seen) {
            return Ok(first);
        }
        tally.anchored_runs += 1;
        let before_s = match &first {
            End_::Proved(p) => (weighed_ms(p) - self.departure_ms) as f64 / 1000.0,
            _ => f64::INFINITY,
        };
        let said = (seen.boat_refused, seen.walled_in, seen.limit_refused);
        let refused = chart.refused();
        let mut spare = None;
        let anchoring = Anchoring {
            deepest_m,
            before_s,
        };
        seen.purse = WAITS_TAKE_LEAST.max(WAITS_TAKE * (seen.taken - before));
        let end = self.rounds_with(chart, seen, tally, &mut spare, Some(anchoring));
        seen.purse = u64::MAX;
        match settled(end, spare) {
            Ok(second) if second.beats(&first) => Ok(second),
            // what is said of the first answer stays as it was
            end => {
                (seen.boat_refused, seen.walled_in, seen.limit_refused) = said;
                chart.set_refused(refused);
                settled(end, Some(first))
            }
        }
    }

    /// Looks for a motor boat's way, and sails, tacks or gybes each part of
    /// it that the boat can, and motors the rest.
    fn aided(
        &self,
        aid: Aid,
        chart: &mut Chart,
        seen: &mut Seen,
        tally: &mut Tally,
    ) -> Result<Aided, Stop> {
        let motor = Job {
            motion: aid.motor,
            anchor_deepest_m: None,
            aid: None,
            ..*self
        };
        let (boat_refused, walled_in) = (seen.boat_refused, seen.walled_in);
        let mut spare = None;
        let end = motor.rounds_with(chart, seen, tally, &mut spare, None);
        let end = settled(end, spare)?;
        if end.none() {
            // nothing of the boat's stops it, so no wait would help
            seen.boat_refused = false;
            return Ok(Aided::NoWay);
        }
        (seen.boat_refused, seen.walled_in) = (boat_refused, walled_in);
        let End_::Proved(way) = end else {
            return Ok(Aided::Unsure);
        };
        let Some(points) = self.part_sailed(aid, way.points(), chart, seen)? else {
            return Ok(Aided::Unsure);
        };
        match prove_with(&points, &[], None, self.departure_ms, aid.past, chart) {
            Ok(proved) => Ok(Aided::Way(proved)),
            Err(Unproved::Stop(stop)) => Err(stop),
            Err(_) => Ok(Aided::Unsure),
        }
    }

    /// `way` with what the boat cannot hold turned into tacks or gybes, and
    /// what has no room for them left for the motor, in parts as short as
    /// [`PART_NM`]. `None`: not even so.
    fn part_sailed(
        &self,
        aid: Aid,
        way: &[LatLon],
        chart: &mut Chart,
        seen: &mut Seen,
    ) -> Result<Option<Vec<LatLon>>, Stop> {
        let mut out = vec![way[0]];
        let (mut time_ms, mut helm) = (self.departure_ms, NO_HELM);
        // how far it has sailed since the last turn
        let mut since_nm = f64::INFINITY;
        for w in way.windows(2) {
            // the parts of this leg still to go, the next one last
            let mut ahead = vec![w[1]];
            // motored from here on: where, when and how it began
            let mut motored: Option<(LatLon, i64, Helm)> = None;
            while let Some(&to) = ahead.last() {
                seen.cancelled()?;
                let at = out[out.len() - 1];
                if let Ok(leg) = sail(self.motion, at, to, time_ms, helm)
                    && let Some(nm) = turns_apart(self.motion, at, &[to], time_ms, helm, since_nm)
                {
                    since_nm = nm;
                    out.push(to);
                    (time_ms, helm) = (leg.time_ms, leg.helm);
                    motored = None;
                    ahead.pop();
                    continue;
                }
                // many short tacks in a channel: a boat that may motors there
                let took = |ms: i64| ms.saturating_sub(time_ms) as f64;
                let most_ms = match sail(aid.past, at, to, time_ms, helm) {
                    Ok(leg) if aid.may => MOST_TACKING * took(leg.time_ms),
                    _ => f64::INFINITY,
                };
                if let Some(set) = best_boards(at, to, time_ms, helm, self.motion, chart)?
                    && took(set.time_ms) <= most_ms
                    && let Some(nm) =
                        turns_apart(self.motion, at, &set.points, time_ms, helm, since_nm)
                {
                    since_nm = nm;
                    out.extend(set.points);
                    (time_ms, helm) = (set.time_ms, set.helm);
                    motored = None;
                    ahead.pop();
                    continue;
                }
                let length_nm = gc_distance_nm(at, to);
                if length_nm > PART_NM {
                    let half = gc_destination(at, gc_inverse(at, to).0, length_nm / 2.0);
                    ahead.push(wrapped(half));
                    continue;
                }
                // one leg for all of it that is motored
                let (from, leave_ms, was) = motored.unwrap_or((at, time_ms, helm));
                let Ok(leg) = sail(aid.past, from, to, leave_ms, was) else {
                    return Ok(None);
                };
                if motored.is_some() {
                    out.pop();
                }
                motored = Some((from, leave_ms, was));
                since_nm = f64::INFINITY;
                out.push(to);
                (time_ms, helm) = (leg.time_ms, leg.helm);
                ahead.pop();
            }
        }
        Ok(Some(out))
    }

    /// The rounds. `spare` is a proved answer that may be bettered: what
    /// comes out may be worse than it.
    fn rounds_with(
        &self,
        chart: &mut Chart,
        seen: &mut Seen,
        tally: &mut Tally,
        spare: &mut Option<End_>,
        anchoring: Option<Anchoring>,
    ) -> Result<End_, Stop> {
        // there is a way already: one round that finds none sooner is enough
        let only_sooner = anchoring.is_some_and(|a| a.before_s.is_finite());
        let deepest_m = anchoring.map_or(0.0, |a| a.deepest_m);
        let mut no_anchor: Vec<Shut> = Vec::new();
        let kept = seen.kept;
        let held = seen.chart;
        let mut grows = GROW.iter();
        let mut grow = *grows.next().unwrap_or(&1.0);
        if anchoring.is_some() {
            grow = seen.grow;
        } else {
            seen.harbours_nm = 0.0;
        }
        seen.cancelled()?;
        let mut hint = HintGrid::over(self.start, self.target, grow);
        let mut sketch: Option<Track> = None;
        let mut shut: Vec<Shut> = Vec::new();
        let mut strict = false;
        // a leg was refused, so steps must stay strict
        let mut must = false;
        // every step sailed as the proof does
        let mut exact = false;
        let mut follows = true;
        // short steps round the ends, once no way was found without
        let mut harbour_nm = 0.0;
        // then shorter still, where the charts are in doubt
        let mut tight_nm = 0.0;
        // for a boat that sails: is there a way at all?
        let mut aid = self.aid.filter(|_| anchoring.is_none());
        // `spare` is a motor boat's way, part sailed: the steps to come may
        // still find a better one, so none of them is left out
        let mut aided = false;
        let mut width = 1.0;
        let mut look_nm = LOOK_NM;
        let mut current_kn = self.current_kn;
        // the track in the narrower strip
        let mut narrower: Option<Track> = None;
        // more room was tried, and did not help
        let mut roomy = false;
        let mut last = NONE;
        let mut most = MOST_ROUNDS;
        for round in 0..MOST_ROUNDS + TIGHT_ROUNDS {
            if round >= most {
                break;
            }
            seen.fixed = hint.bytes();
            seen.room(0)?;
            let line = match &sketch {
                Some(line) => line,
                None => match self.sketch(
                    &mut hint, chart, seen, follows, look_nm, tally, anchoring, &no_anchor,
                )? {
                    Ok(track) => {
                        seen.draw(&hint, Some(&track));
                        seen.grow = grow;
                        sketch.insert(track)
                    }
                    Err(end) => match grows.next() {
                        // no way on this grid: look wider
                        Some(&g)
                            if anchoring.is_none()
                                && !matches!(
                                    end,
                                    End_::No {
                                        forecast_ended: true,
                                        ..
                                    }
                                ) =>
                        {
                            grow = g;
                            seen.cancelled()?;
                            hint = HintGrid::over(self.start, self.target, grow);
                            continue;
                        }
                        _ => {
                            seen.draw(&hint, None);
                            return Ok(end);
                        }
                    },
                },
            };
            seen.cancelled()?;
            // a narrow race the first look missed
            current_kn = current_kn.max(current_along(self.motion, line));
            // the tide may make a way farther out the sooner one, and looking
            // there at once costs less than looking twice
            if current_kn >= STRONG_KN {
                width = f64::max(width, 2.0);
            }
            let strip = hint.within(
                &line.points,
                width * (self.trip_nm / 20.0).max(LEAST_WIDTH_NM),
            );
            seen.fixed = hint.bytes() + strip.bytes();
            seen.room(0)?;
            // in strong tide, steps end where the wind turns, from the first:
            // tacks put in afterwards cost hours there (docs/DECISIONS.md)
            strict |= !must && current_kn >= STRONG_KN;
            let mut steps = Steps::fine(self.trip_nm, current_kn);
            steps.look_nm = look_nm;
            steps.longest_nm = steps.longest_nm.max(0.2);
            steps.harbour_nm = harbour_nm;
            steps.tight_nm = tight_nm;
            steps.exact = exact;
            if let Some(a) = anchoring {
                steps.anchor_deepest_m = Some(a.deepest_m);
                steps.before_s = a.before_s;
            }
            tally.fine += 1;
            seen.begin(FINE_SHARE);
            let bounded;
            let found = {
                let mut judge = Blocks {
                    chart: &mut *chart,
                    hint: &hint,
                    strip: &strip,
                    shut: &shut,
                    held,
                    deepest_m,
                    no_anchor: &no_anchor,
                    bounded: false,
                };
                let found = self.search(&hint, &steps, strict, true, &mut judge, seen)?;
                bounded = judge.bounded;
                found
            };
            // `cut`: the forecast ends before arrival, and this is the way
            // as far as it goes
            let mut cut = false;
            let track = match found {
                Found::Track(track) => track,
                Found::None {
                    cut: Some((track, _)),
                    ..
                } => {
                    cut = true;
                    track
                }
                Found::Stopped(stop) => return Err(stop),
                Found::None {
                    nearest_nm,
                    forecast_ended,
                    ..
                } => {
                    last = End_::No {
                        nearest_nm,
                        forecast_ended,
                        no_answer: false,
                    };
                    if forecast_ended || (spare.is_some() && !aided) || only_sooner {
                        return Ok(last);
                    }
                    // no way for a motor boat is none for any; one it has
                    // may be sailed, but for a stretch under motor
                    if let Some(aid) = aid.take() {
                        seen.outer = hint.bytes();
                        let found = self.aided(aid, chart, seen, tally);
                        seen.outer = 0;
                        match found? {
                            Aided::NoWay => return Ok(last),
                            Aided::Way(proved) => {
                                let needed = |l: &ProvedLeg| l.sailed.motor_needed_s;
                                let needed_s: f64 = proved.legs().iter().map(needed).sum();
                                let arrival_ms = proved.arrival_ms();
                                *spare = Some(End_::Proved(Box::new(proved)));
                                aided = true;
                                let took = |to_ms: i64| (to_ms - self.departure_ms) as f64;
                                let soon = took(arrival_ms) <= NEAR_ENOUGH * took(line.arrival_ms);
                                let short =
                                    aid.may && needed_s > 0.0 && needed_s <= MOTORED_SHORT_S;
                                if soon && short {
                                    return Ok(last);
                                }
                            }
                            Aided::Unsure => {}
                        }
                    }
                    // a harbour mouth may be too narrow for the steps taken
                    if harbour_nm == 0.0 {
                        harbour_nm = HARBOUR_CARE_NM;
                        continue;
                    }
                    // only where the charts left some water in doubt
                    if tight_nm == 0.0 && chart.doubted() {
                        tight_nm = TIGHT_NM;
                        most += TIGHT_ROUNDS;
                        // a shut place may fill such a channel: try afresh
                        let ends = [self.start, self.target];
                        shut.retain(|s| {
                            ends.iter()
                                .all(|&e| gc_distance_nm(s.at, e) > crate::strip::END_NM)
                        });
                        continue;
                    }
                    // a boat that goes where it likes has been everywhere
                    if self.motion.motors() && !bounded && !seen.limit_refused {
                        return Ok(last);
                    }
                    // strict steps may find no way where tacks would
                    if strict && !must {
                        strict = false;
                        must = true;
                        continue;
                    }
                    // more room, then without what was closed, so that a
                    // coarse cell hides nothing; each with a fresh sketch
                    if width < 4.0 {
                        width *= 2.0;
                        tally.widened += 1;
                    } else if follows {
                        hint.reopen_all();
                        follows = false;
                    } else {
                        return Ok(last);
                    }
                    sketch = None;
                    narrower = None;
                    continue;
                }
            };

            // hemmed in by the strip?
            let late = (track.arrival_ms - self.departure_ms) as f64
                > 1.03 * (line.arrival_ms - self.departure_ms) as f64;
            let helped = narrower.as_ref().is_none_or(|was| {
                (was.arrival_ms - track.arrival_ms) as f64
                    > 0.01 * (track.arrival_ms - self.departure_ms) as f64
            });
            roomy |= !helped;
            if !cut
                && width < 4.0
                && !roomy
                && round + 2 < most
                && (late || along_edge(&strip, &track.points) > 0.1)
            {
                narrower = Some(track);
                width *= 2.0;
                tally.widened += 1;
                continue;
            }

            // more room is not always better: keep the sooner
            let track = match narrower.take() {
                Some(was) if !cut && was.arrival_ms < track.arrival_ms => was,
                _ => track,
            };

            let arrival_ms = track.arrival_ms;
            let track_end = track.points.last().copied().unwrap_or(self.start);
            let (points, waits) = (track.points, track.waits);
            // short of the goal is not sooner
            if cut && only_sooner {
                return Ok(NONE);
            }
            // the forecast ends before the boat has got anywhere
            let nowhere = End_::No {
                nearest_nm: self.trip_nm,
                forecast_ended: true,
                no_answer: false,
            };
            if points.len() < 2 {
                return Ok(nowhere);
            }
            let shaped = self.pieces(&points, &waits, &hint, &shut, chart, seen, cut)?;
            held.set(chart.bytes());
            let (points, waits) = match shaped {
                Shaped::Way {
                    points,
                    waits,
                    cut: short,
                } => {
                    cut = short;
                    (points, waits)
                }
                Shaped::Shut { from, to } => {
                    crate::trace::say(|| {
                        let (course, nm) = gc_inverse(from, to);
                        format!("round {round}: {nm:.3} nm on {course:.0} cannot be held or tacked")
                    });
                    tally.unheld += 1;
                    seen.boat_refused = true;
                    if spare.is_some() && !aided {
                        return Ok(NONE);
                    }
                    // it may be a limit: see better, and sketch again
                    if look_nm > LOOK_CLOSE_NM
                        && over_limit(self.motion, from, to, arrival_ms, self.departure_ms)
                    {
                        look_nm = LOOK_CLOSE_NM;
                        sketch = None;
                        narrower = None;
                        last = NONE;
                        continue;
                    }
                    shut_middle(&mut shut, from, to, [self.start, self.target]);
                    (strict, must, exact) = (true, true, true);
                    last = NONE;
                    continue;
                }
            };

            seen.cancelled()?;
            let points = if cut {
                self.trimmed(&points, &waits, self.departure_ms, CUT_MS)
            } else {
                points
            };
            if cut && points.len() < 2 {
                return Ok(nowhere);
            }
            let proved = prove_with(
                &points,
                &waits,
                self.anchor_deepest_m,
                self.departure_ms,
                self.motion,
                chart,
            );
            let proved = match proved {
                Ok(p) => Ok(self.shortened(p, &points, waits, chart, seen)?),
                no => no,
            };
            crate::trace::say(|| {
                let came = match &proved {
                    Ok(_) => "proved".into(),
                    Err(Unproved::Chart { others, .. }) => {
                        format!("the charts refuse {} legs", 1 + others.len())
                    }
                    Err(Unproved::NoAnchor { .. }) => "no anchorage".into(),
                    Err(Unproved::NotSailable { .. }) => "a leg cannot be sailed".into(),
                    Err(Unproved::Stop(stop)) => format!("{stop:?}"),
                };
                format!("round {round}, width {width}, {} shut: {came}", shut.len())
            });
            match proved {
                Ok(proved) if cut => {
                    let end = proved.points().last().copied().unwrap_or(self.start);
                    let short_by_nm = self.short_by_nm(&hint, end);
                    // it got to the goal line after all
                    if matches!(self.goal, End::Line { .. }) && short_by_nm < ON_GOAL_NM {
                        return Ok(End_::Proved(Box::new(proved)));
                    }
                    // a way that only waits for the forecast to end, or
                    // leads off, is not handed out
                    let brief = proved.arrival_ms() - self.departure_ms < LEAST_PART_MS;
                    if brief || short_by_nm >= self.short_by_nm(&hint, self.start) {
                        return Ok(nowhere);
                    }
                    let gone = self.short_by_nm(&hint, track_end);
                    let part = End_::Part(Box::new(proved), short_by_nm);
                    if exact || round + 1 == most || short_by_nm - gone < LATE * self.trip_nm {
                        return Ok(part);
                    }
                    // (a whole way, if there is one, before a part of one)
                    if !aided {
                        *spare = Some(part);
                    }
                    aided = false;
                    (strict, exact) = (true, true);
                    roomy = true;
                }
                Ok(proved) => {
                    let took = |ms: i64| ms.saturating_sub(self.departure_ms) as f64;
                    let late = took(proved.arrival_ms()) > (1.0 + LATE) * took(arrival_ms);
                    let proved = End_::Proved(Box::new(proved));
                    if exact || !late || round + 1 == most {
                        return Ok(proved);
                    }
                    // the wind turned on the way, and the tacks put in
                    // cost more than the search knew: search as it is sailed
                    *spare = settled(Ok(proved), spare.take()).ok();
                    aided = false;
                    (strict, exact) = (true, true);
                    roomy = true;
                }
                Err(Unproved::Stop(stop)) => return Err(stop),
                Err(Unproved::Chart { at, others, .. }) => {
                    tally.chart_failures += 1;
                    // every place at once: a round each would soon be all.
                    // Where the search did not ask the charts, so far from
                    // land, now it will, and they tell more than a shut
                    // place, which could fill a narrow channel.
                    let places: Vec<(LatLon, bool)> = core::iter::once(at)
                        .chain(others)
                        .map(|at| (at, chart.wants(&hint, at, at)))
                        .collect();
                    for (at, asked) in places {
                        chart.forget_near(at);
                        kept.forget_near(at);
                        if asked {
                            shut_at(&mut shut, at, SHUT_NM, [self.start, self.target]);
                        }
                    }
                    // sketch again: the charts there are read now, and may
                    // say that water does not pass. A strip that more room
                    // did not help is not widened again.
                    sketch = None;
                }
                Err(Unproved::NoAnchor { at }) => {
                    // the whole of it, near an end too: no way is shut by it
                    shut_at(&mut no_anchor, at, NO_ANCHOR_NM, []);
                }
                Err(Unproved::NotSailable { at, .. }) => {
                    tally.not_sailable += 1;
                    look_nm = LOOK_CLOSE_NM;
                    shut_at(&mut shut, at, SHUT_NM, [self.start, self.target]);
                    (strict, must) = (true, true);
                }
            }
            last = NONE;
        }
        Ok(last)
    }
}

/// For a goal line: the route as far as its first crossing the right way,
/// which is where it ends. One that never crosses so (tacks that came at
/// the line from beyond it) is shut on its last leg.
fn ended(line: Option<&LineGeom>, cut_short: bool, mended: Mended) -> Mended {
    let (Some(line), Mended::Route(points) | Mended::Cut(points)) = (line, &mended) else {
        return mended;
    };
    let cut_short = cut_short || matches!(mended, Mended::Cut(_));
    let mut points = points.clone();
    let first = points
        .windows(2)
        .enumerate()
        .find_map(|(i, w)| line.crossing(w[0], w[1]).map(|c| (i, c.at)));
    match first {
        Some((i, at)) => {
            // the crossing itself, if the leg does not end there already
            if gc_distance_nm(points[i + 1], wrapped(at)) > 0.002 {
                points[i + 1] = wrapped(at);
            }
            points.truncate(i + 2);
            Mended::Route(points)
        }
        None if cut_short => mended,
        None => match points[..] {
            [.., from, to] => Mended::Shut { from, to },
            _ => mended,
        },
    }
}

/// Does some stretch make little way, toward the goal or for the boat's
/// speed through the water? A stretch is legs of [`SLOW_LEAST_MS`] or more:
/// a route has many short ones.
fn slow(motion: &Motion, proved: &Proved, target: LatLon) -> bool {
    let points = proved.points();
    // from this point: ms, nm over the ground, nm through the water
    let (mut from, mut ms, mut over_nm, mut through_nm) = (0, 0, 0.0, 0.0);
    for (i, (w, l)) in points.windows(2).zip(proved.legs()).enumerate() {
        let took_ms = l.sailed.arrival_ms - l.depart_ms;
        let (course, nm) = gc_inverse(w[0], w[1]);
        let stw_kn = motion
            .look(w[0], l.depart_ms)
            .and_then(|sea| motion.hold(&sea, course, l.helm))
            .map_or(0.0, |made| made.stw_kn);
        ms += took_ms;
        over_nm += nm;
        through_nm += stw_kn * took_ms as f64 / 3.6e6;
        if ms < SLOW_LEAST_MS {
            continue;
        }
        let gained_nm = gc_distance_nm(points[from], target) - gc_distance_nm(w[1], target);
        if gained_nm / (ms as f64 / 3.6e6) < SLOW_KN || over_nm < SLOW_SHARE * through_nm {
            return true;
        }
        (from, ms, over_nm, through_nm) = (i + 1, 0, 0.0, 0.0);
    }
    false
}

/// The share of a route's length in the outer 15 % of the strip.
fn along_edge(strip: &Strip, points: &[LatLon]) -> f64 {
    let (mut edge, mut all) = (0.0, 0.0);
    for w in points.windows(2) {
        let length = gc_distance_nm(w[0], w[1]);
        all += length;
        if strip.edge(w[1]) > 0.85 {
            edge += length;
        }
    }
    if all > 0.0 { edge / all } else { 0.0 }
}

/// The fastest current near the trip while it lasts, as far as 36 places
/// at 12 times show it, kn.
fn strong_current(motion: &Motion, a: LatLon, b: LatLon, depart_ms: i64) -> f64 {
    let east = (b.lon_deg - a.lon_deg + 180.0).rem_euclid(360.0) - 180.0;
    let margin = (0.2 * (b.lat_deg - a.lat_deg).abs().max(east.abs())).max(0.1);
    let span = |from: f64, to: f64, k: u32| {
        let (lo, hi) = (from.min(to) - margin, from.max(to) + margin);
        lo + (hi - lo) * f64::from(k) / 5.0
    };
    // twice as long as at half the top speed, hours
    let hours = (4.0 * gc_distance_nm(a, b) / motion.top_speed_kn().max(1.0)).clamp(12.0, 480.0);
    let mut most = 0.0f64;
    for t in 0..12u32 {
        let t_ms = depart_ms.saturating_add((hours * f64::from(t) / 11.0 * 3.6e6) as i64);
        for k in 0..36u32 {
            let p = LatLon {
                lat_deg: span(a.lat_deg, b.lat_deg, k / 6).clamp(-89.0, 89.0),
                lon_deg: (span(a.lon_deg, a.lon_deg + east, k % 6) + 180.0).rem_euclid(360.0)
                    - 180.0,
            };
            if let Ok(s) = motion.look(p, t_ms) {
                most = most.max(s.current_kn);
            }
        }
    }
    most
}

/// The fastest current on the sketch, at the times round when the boat is
/// there, kn.
fn current_along(motion: &Motion, sketch: &Track) -> f64 {
    let took_ms = sketch.arrival_ms.saturating_sub(sketch.depart_ms);
    let length: f64 = sketch
        .points
        .windows(2)
        .map(|w| gc_distance_nm(w[0], w[1]))
        .sum();
    let mut most = 0.0f64;
    let mut done = 0.0;
    for w in sketch.points.windows(2) {
        let (bearing, nm) = gc_inverse(w[0], w[1]);
        let parts = (nm / 2.0).ceil().clamp(1.0, 500.0) as u32;
        for k in 0..parts {
            let f = f64::from(k) / f64::from(parts);
            let at = gc_destination(w[0], bearing, nm * f);
            let share = (done + nm * f) / length.max(1e-9);
            let t_ms = sketch.depart_ms + (took_ms as f64 * share) as i64;
            for off_h in [-3, 0, 3] {
                if let Ok(s) = motion.look(at, t_ms.saturating_add(off_h * 3_600_000)) {
                    most = most.max(s.current_kn);
                }
            }
        }
        done += nm;
    }
    most
}

/// Is a wind or wave limit what stops the leg, looked at mile by mile?
fn over_limit(motion: &Motion, from: LatLon, to: LatLon, arrival_ms: i64, depart_ms: i64) -> bool {
    let (bearing, nm) = gc_inverse(from, to);
    let parts = nm.ceil().clamp(1.0, 2000.0) as u32;
    let span_ms = arrival_ms.saturating_sub(depart_ms);
    (0..=parts).any(|k| {
        let at = gc_destination(from, bearing, nm * f64::from(k) / f64::from(parts));
        (0..=8)
            .any(|t| motion.look(at, depart_ms + span_ms / 8 * t).err() == Some(Refusal::OverLimit))
    })
}

/// The first time from `from_ms` on with no forecast, to the quarter hour.
fn forecast_end(motion: &Motion, from_ms: i64) -> i64 {
    let mut t = from_ms;
    for _ in 0..4 * 24 * 60 {
        if motion.covers(t) != Coverage::Covered {
            break;
        }
        t = t.saturating_add(900_000);
    }
    t
}

#[allow(clippy::too_many_arguments)]
fn run(
    req: &Request,
    weather: &dyn Weather,
    hazards: &dyn Hazards,
    kept: &BlockCache,
    ctl: &mut dyn Control,
    tally: &mut Tally,
    allow_over: bool,
    limited: &mut Limited,
) -> Result<Outcome, Error> {
    let place = |p: LatLon| p.lat_deg.abs() <= 90.0 && p.lon_deg.abs() <= 360.0;
    let wrap = |p: LatLon| LatLon {
        lat_deg: p.lat_deg,
        lon_deg: if p.lon_deg.abs() <= 180.0 {
            p.lon_deg
        } else {
            (p.lon_deg + 180.0).rem_euclid(360.0) - 180.0
        },
    };
    let bad = |what: &str| Err(Error::Unsupported(what.to_string()));
    if !place(req.start) {
        return bad("the start point is not a place");
    }
    let start = wrap(req.start);
    let (goal, target) = match req.end {
        End::Point(p) if place(p) => (End::Point(wrap(p)), wrap(p)),
        End::Point(_) => return bad("the end point is not a place"),
        End::Line { a, b, forward_deg } => match LineGeom::new(a, b, forward_deg) {
            Some(line) if place(a) && place(b) => (req.end, wrap(line.nearest_point(start))),
            _ => return bad("the end line is not a line"),
        },
    };
    let mut cfg: Config = req.config.clone();
    cfg.set_route(start, target);
    // the depth the route needs, as `isochrone::run` has it
    if hazards.active() {
        let chart = hazards
            .safety_depth_m()
            .filter(|d| d.is_finite() && *d > 0.0)
            .unwrap_or(0.0);
        let set = if cfg.hazard.min_depth_m.is_nan() {
            MAX_DEPTH_M
        } else {
            cfg.hazard.min_depth_m.min(MAX_DEPTH_M)
        };
        cfg.hazard.min_depth_m = chart.max(set).min(MAX_DEPTH_M);
    }
    let options = CheckOptions {
        min_depth_m: cfg.hazard.min_depth_m,
        clearance_m: cfg.hazard.clearance_m,
    };
    let motion = Motion::new(&cfg, weather, Limits::Walls);
    let trip_nm = gc_distance_nm(start, target);

    let caller: Caller = RefCell::new(ctl);
    let charts_stopped = Cell::new(false);
    let hazards = Stoppable {
        inner: hazards,
        ctl: &caller,
        stopped: &charts_stopped,
    };
    let mut chart = Chart::new(&hazards, options, cfg.hazard.avoid_unknown);
    chart.ends(start, target);
    let held = Cell::new(0);
    let mut seen = Seen {
        ctl: &caller,
        charts_stopped: &charts_stopped,
        kept,
        fixed: 0,
        outer: 0,
        chart: &held,
        limit: Budget::new(req.budget_bytes).limit(),
        departure_ms: req.departure_ms,
        start,
        trip_nm,
        taken: 0,
        peak: 0,
        fraction: 0.0,
        nm_to_go: f64::INFINITY,
        water_nm: None,
        base: 0.0,
        span: 0.0,
        first_nm: None,
        near_nm: f64::INFINITY,
        nearer: false,
        best: None,
        told_at: 0,
        arrivals: None,
        painting: false,
        lines: Vec::new(),
        stopped: None,
        left: u64::MAX,
        purse: u64::MAX,
        over: false,
        boat_refused: false,
        walled_in: false,
        limit_refused: false,
        grow: GROW[0],
        harbours_nm: 0.0,
    };
    let coverage = motion.covers(req.departure_ms);
    let counted = Motion::new(&cfg, weather, Limits::Counted);
    // a sailing boat keeps inside its angles to the wind, but a channel may
    // leave no room to tack or gybe: there it motors
    let mut past_cfg = cfg.clone();
    past_cfg.motor_past_range = true;
    let mut motor_cfg = cfg.clone();
    motor_cfg.boat = BoatModel::Power(PowerProfile {
        cruise_kn: cfg.motor_speed_kn,
        burn_l_h: 0.0,
        wave_table: None,
        wind_table: None,
        max_hs_m: None,
        max_hs_head_m: None,
        max_hs_beam_m: None,
        max_tws_kn: None,
        tank_l: 0.0,
        reserve_l: 0.0,
    });
    let sails = matches!(cfg.boat, BoatModel::Sail(_));
    let both = |limits| {
        let of = |cfg| Motion::new(cfg, weather, limits);
        (of(&motor_cfg), of(&past_cfg))
    };
    let (walls, over) = (both(Limits::Walls), both(Limits::Counted));
    let aid_walls = sails.then_some(Aid {
        motor: &walls.0,
        past: &walls.1,
        may: cfg.use_motor,
    });
    let aid_over = sails.then_some(Aid {
        motor: &over.0,
        past: &over.1,
        may: cfg.use_motor,
    });
    let end = if coverage == Coverage::Covered {
        let mut job = Job {
            motion: &motion,
            goal,
            start,
            target,
            departure_ms: req.departure_ms,
            trip_nm,
            current_kn: strong_current(&motion, start, target, req.departure_ms),
            anchor_deepest_m: cfg.anchor_deepest_m.filter(|&m| {
                matches!(cfg.boat, BoatModel::Sail(_))
                    && hazards.active()
                    && m.is_finite()
                    && m > options.min_depth_m
            }),
            aid: aid_walls,
        };
        // an end the charts have shut in is told at once, not after a
        // search of all the water there is
        let ends_at_point = matches!(goal, End::Point(_));
        let shut_in = enclosed(&mut chart, start, target)
            || (ends_at_point && enclosed(&mut chart, target, start));
        held.set(chart.bytes());
        let starts_over =
            allow_over && motion.look(start, req.departure_ms).err() == Some(Refusal::OverLimit);
        let mut end = if charts_stopped.get() {
            Err(Stop::Cancelled)
        } else if shut_in || starts_over {
            // (over a limit before it starts: no way stays under them)
            Ok(NONE)
        } else {
            job.rounds(&mut chart, &mut seen, tally)
        };
        let none = |end: &Result<End_, Stop>| end.as_ref().is_ok_and(End_::none);
        // did a limit stop it anywhere? If not, the same would come of it
        let limited = |seen: &Seen, tally: &Tally| {
            allow_over
                && !shut_in
                && (starts_over || seen.limit_refused || tally.not_sailable + tally.unheld > 0)
        };
        // no way under the limits: once more, counting the time over them
        if none(&end) && limited(&seen, tally) {
            (job.motion, job.aid) = (&counted, aid_over);
            // limits no longer stop it: what does is said afresh
            seen.boat_refused = false;
            end = job.rounds(&mut chart, &mut seen, tally);
        } else if allow_over && !shut_in && seen.limit_refused {
            // the forecast ended first, but a limit was in the way: a
            // short forecast must not hide what going over it would do
            end = match end {
                Ok(first) if first.unfinished() => {
                    (job.motion, job.aid) = (&counted, aid_over);
                    job.rounds(&mut chart, &mut seen, tally)
                        .map(|again| if again.beats(&first) { again } else { first })
                }
                end => end,
            };
        }
        end
    } else {
        Ok(NONE)
    };
    let mut work = Work {
        candidates: seen.taken,
        peak_bytes: seen.peak,
        ..Work::default()
    };
    // whatever came of it, a stop is a stop
    let end = if charts_stopped.get() {
        Err(Stop::Cancelled)
    } else {
        end
    };
    let lines = std::mem::take(&mut seen.lines);
    work.isochrones = lines.len() as u32;
    let end = match end {
        Ok(end) => end,
        // the charts did not answer: no route, and say so
        Err(Stop::NoAnswer) => End_::No {
            nearest_nm: trip_nm,
            forecast_ended: false,
            no_answer: true,
        },
        Err(Stop::Cancelled) => {
            return Err(Error::Cancelled(Box::new(Partial {
                isochrones: lines,
                work,
            })));
        }
        Err(Stop::TooBig {
            needed_bytes,
            limit_bytes,
        }) => {
            return Err(Error::TooBig {
                step: 0,
                needed_bytes,
                limit_bytes,
                partial: Box::new(Partial {
                    isochrones: lines,
                    work,
                }),
            });
        }
    };

    let mut out = Outcome {
        finish: Finish::Reached,
        isochrones: lines,
        route: Vec::new(),
        arrival_ms: None,
        warnings: Vec::new(),
        counts: Counts::default(),
        work,
        route_check: None,
    };
    // the end of a route, and how far short of the goal it stops
    let (end, short) = match end {
        End_::Part(proved, short_by_nm) => (End_::Proved(proved), Some(short_by_nm)),
        end => (end, None),
    };
    match end {
        End_::Part(..) => {}
        End_::Proved(proved) => {
            let legs = proved.legs().len() as u32;
            work.segments_asked = if proved.checked() { u64::from(legs) } else { 0 };
            out.work = work;
            match short {
                Some(short_by_nm) => {
                    out.finish = Finish::ForecastEnded {
                        short_by_nm,
                        at_ms: proved.arrival_ms(),
                    };
                }
                None => out.arrival_ms = Some(proved.arrival_ms()),
            }
            out.route_check = proved.checked().then(|| RouteCheck {
                min_depth_m: options.min_depth_m,
                // (a wait is a leg between two route points too)
                legs: legs + proved.waits().len() as u32,
                unchecked_legs: proved.legs().iter().filter(|l| l.depth_unchecked).count() as u32,
                first_failure: None,
                complete: true,
            });
            // (`motion` would refuse to say how a leg over a limit is sailed)
            if proved.legs().iter().any(|l| l.sailed.motor_needed_s > 0.0) {
                written(&past_cfg, weather, &over.1, &proved, &mut out);
            } else {
                written(&cfg, weather, &counted, &proved, &mut out);
            }
            *limited = limits_of(&proved);
            seen.fraction = 1.0;
            seen.say(proved.arrival_ms());
        }
        End_::No {
            nearest_nm,
            forecast_ended,
            no_answer,
        } => {
            // (a chart that gives no mask may still check: only an
            // unanswered check is no answer)
            if no_answer {
                out.warnings
                    .push(Warning::HazardAnswerWrongLength { step: 0 });
            }
            out.finish = if forecast_ended && !no_answer {
                Finish::ForecastEnded {
                    short_by_nm: nearest_nm.min(trip_nm),
                    at_ms: forecast_end(&motion, req.departure_ms),
                }
            } else {
                // what stopped it, as far as the search saw: the charts
                // (land or depth), or the wind and the boat's limits
                out.counts = Counts {
                    land: u32::from(seen.walled_in || chart.refused() || tally.chart_failures > 0),
                    wind_data_missing: u32::from(seen.boat_refused),
                    ..Counts::default()
                };
                Finish::Blocked {
                    step: 0,
                    reasons: out.counts.clone(),
                    reason: if coverage == Coverage::Before {
                        BlockReason::DepartureBeforeForecast
                    } else {
                        BlockReason::NoPointCouldMove
                    },
                }
            };
        }
    }
    Ok(out)
}

/// What the proved legs say of the limits.
fn limits_of(proved: &Proved) -> Limited {
    let mut limited = Limited::default();
    let mut max_hs_m = None::<f64>;
    for (i, leg) in proved.legs().iter().enumerate() {
        let s = &leg.sailed;
        limited.waves_unchecked |= s.waves_missing;
        // (route points before this leg: a wait has two)
        let waited = proved.waits().iter().filter(|w| w.point <= i).count();
        if limited.top_wind.is_none_or(|(kn, _)| s.max_tws_kn > kn) {
            limited.top_wind = Some((s.max_tws_kn, s.max_tws_ms));
        }
        if let Some(h) = s.max_hs_m {
            max_hs_m = Some(max_hs_m.map_or(h, |m| m.max(h)));
        }
        let Some((at, at_ms)) = s.over_at else {
            continue;
        };
        let over = limited.over.get_or_insert_with(|| OverLimits {
            hours: 0.0,
            max_tws_kn: 0.0,
            max_hs_m: None,
            at,
            at_ms,
            legs: Vec::new(),
        });
        over.hours += s.over_s / 3600.0;
        over.legs.push((i + waited) as u32);
    }
    let at_anchor = proved.wait_seas();
    limited.waves_unchecked |= at_anchor.waves_missing;
    if let Some((kn, ms)) = at_anchor.top_wind
        && limited.top_wind.is_none_or(|(most, _)| kn > most)
    {
        limited.top_wind = Some((kn, ms));
    }
    if let Some(h) = at_anchor.max_hs_m {
        max_hs_m = Some(max_hs_m.map_or(h, |m| m.max(h)));
    }
    if let Some(over) = &mut limited.over {
        over.max_tws_kn = limited.top_wind.map_or(0.0, |(kn, _)| kn);
        over.max_hs_m = max_hs_m;
    }
    limited
}

/// The route points of a proved route, with what `isochrone::run` says of
/// each.
fn written(
    cfg: &Config,
    weather: &dyn Weather,
    motion: &Motion,
    proved: &Proved,
    out: &mut Outcome,
) {
    let points = proved.points();
    let legs = proved.legs();
    let burns =
        matches!(&cfg.boat, BoatModel::Power(p) if p.burn_l_h.is_finite() && p.burn_l_h >= 0.0);
    let mut fuel = 0.0;
    // a leg over a limit has its wind too
    let mut open = cfg.clone();
    open.max_true_wind_kn = f64::INFINITY;
    open.max_swell_m = f64::INFINITY;
    let mut estimated = Vec::new();
    let mut waves_missing = false;
    for (j, &at) in points.iter().enumerate() {
        let into = j.checked_sub(1).map(|i| &legs[i]);
        let time_ms = into.map_or_else(|| proved.depart_ms(), |l| l.sailed.arrival_ms);
        let wait = proved.waits().iter().find(|w| w.point == j);
        // the number of the route point the leg leaves
        let number = (out.route.len() + usize::from(wait.is_some())) as u32;
        // what the boat makes as the leg starts
        let made = |i: usize| {
            let sea = motion.look(points[i], legs[i].depart_ms).ok()?;
            let (course, _) = gc_inverse(points[i], points[i + 1]);
            motion.hold(&sea, course, legs[i].helm).ok()
        };
        let mut leg = None;
        let mut data = DataMask::NONE;
        let fuel_here = fuel;
        if let Some(next) = legs.get(j) {
            let dt_s = (next.sailed.arrival_ms - next.depart_ms) as f64 / 1000.0;
            let heading = made(j).map(|m| m.heading_deg);
            leg = leg_data(
                &open,
                weather,
                at,
                points[j + 1],
                next.depart_ms,
                dt_s,
                heading,
            );
            if let Some((litres, guess)) = leg_fuel(cfg, leg.as_ref(), dt_s) {
                fuel += litres;
                if guess {
                    estimated.push(number);
                }
            }
            waves_missing |= next.sailed.max_hs_m.is_none();
        }
        let turned = into.is_some_and(|l| l.sailed.turns > 0);
        let upwind = into.is_some_and(|l| l.sailed.end.twa_deg.is_some_and(is_tack));
        if into.is_some_and(|l| l.sailed.motor_s > 0.0) {
            data = DataMask::MOTOR_USED;
        }
        if into.is_some_and(|l| l.sailed.motor_needed_s > 0.0) {
            data |= DataMask::MOTOR_NEEDED;
        }
        let mut point = RoutePoint {
            node: None,
            depth: out.route.len() as u32,
            time_ms,
            at,
            leg,
            fuel_used_l: burns.then_some(fuel_here),
            tacked: turned && upwind,
            jibed: turned && !upwind,
            sail_plan_changed: into
                .is_some_and(|l| l.helm.polar.is_some() && l.sailed.end.polar != l.helm.polar),
            depth_unchecked: into.is_some_and(|l| l.depth_unchecked),
            anchored: false,
            data_mask: data.0,
        };
        let Some(wait) = wait else {
            out.route.push(point);
            continue;
        };
        out.route.push(RoutePoint {
            leg: None,
            ..point.clone()
        });
        point.depth += 1;
        point.time_ms = wait.leave_ms;
        point.anchored = true;
        (point.tacked, point.jibed, point.sail_plan_changed) = (false, false, false);
        (point.depth_unchecked, point.data_mask) = (false, DataMask::NONE.0);
        out.route.push(point);
    }
    if let BoatModel::Power(p) = &cfg.boat {
        if p.uses_waves() && waves_missing {
            out.warnings.push(Warning::WavesMissing);
        }
        out.warnings.extend(fuel_input_warnings(p));
        out.warnings.extend(fuel_warning(p, &out.route));
        out.warnings
            .extend(estimated.iter().map(|&leg| Warning::FuelEstimated { leg }));
    }
    let unchecked = out.route.iter().filter(|p| p.depth_unchecked).count() as u32;
    if unchecked > 0 {
        out.warnings
            .push(Warning::DepthNotChecked { legs: unchecked });
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::prove;

    #[test]
    fn a_shut_stretch_is_shut_in_the_middle_and_wider_again() {
        let ll = |lon_deg| LatLon {
            lat_deg: 15.0,
            lon_deg,
        };
        let (a, b) = (ll(65.0), ll(65.5));
        let mut shut = Vec::new();
        for _ in 0..6 {
            shut_middle(&mut shut, ll(65.2), ll(65.24), [a, b]);
        }
        let radii: Vec<f64> = shut.iter().map(|s| s.nm).collect();
        assert!(radii[0] < 0.4 && radii.windows(2).all(|w| w[1] >= w[0]));
        assert!(radii[5] > 2.0 * radii[0]);
        // the ends stay free
        for s in &shut {
            assert!(gc_distance_nm(s.at, a) > s.nm && gc_distance_nm(s.at, b) > s.nm);
        }
    }

    /// A steady wind from the north.
    struct North;

    impl Weather for North {
        fn wind(&self, _: LatLon, _: i64) -> Option<(f64, f64)> {
            Some((0.0, -7.0))
        }
        fn current(&self, _: LatLon, _: i64) -> Option<(f64, f64)> {
            None
        }
        fn waves(&self, _: LatLon, _: i64) -> Option<isochrone::weather::Waves> {
            None
        }
        fn covers(&self, _: i64, _: bool) -> Coverage {
            Coverage::Covered
        }
    }

    /// A route east that arrives the later the longer it is, all of it over
    /// the limit or none.
    fn proved(lon_deg: f64, over: bool) -> End_ {
        let bytes = include_bytes!("../../../testdata/polars/cruiser-35ft.pol");
        let mut cfg = Config::new_route_defaults(BoatModel::Sail(polar::Boat {
            polars: vec![polar::Polar::open_bytes("cruiser-35ft.pol", bytes).unwrap()],
        }));
        cfg.max_true_wind_kn = if over { 10.0 } else { 30.0 };
        let motion = Motion::new(&cfg, &North, Limits::Counted);
        let options = CheckOptions {
            min_depth_m: 0.0,
            clearance_m: 0.0,
        };
        let mut chart = Chart::new(&isochrone::hazards::NoHazards, options, false);
        let ll = |lon_deg| LatLon {
            lat_deg: 15.0,
            lon_deg,
        };
        let way = prove(&[ll(65.0), ll(lon_deg)], 0, &motion, &mut chart);
        End_::Proved(Box::new(way.expect("a beam reach")))
    }

    fn arrival(end: Result<End_, Stop>) -> i64 {
        match end {
            Ok(End_::Proved(p)) => p.arrival_ms(),
            _ => panic!("no route"),
        }
    }

    #[test]
    fn a_proved_route_outlives_the_search_for_a_better_one() {
        let was = arrival(Ok(proved(65.5, false)));
        let big = Stop::TooBig {
            needed_bytes: 2,
            limit_bytes: 1,
        };
        for stop in [big, Stop::NoAnswer] {
            assert_eq!(arrival(settled(Err(stop), Some(proved(65.5, false)))), was);
        }
        assert_eq!(arrival(settled(Ok(NONE), Some(proved(65.5, false)))), was);
        // but a stop is a stop
        let stopped = settled(Err(Stop::Cancelled), Some(proved(65.5, false)));
        assert!(matches!(stopped, Err(Stop::Cancelled)));
        // the sooner is taken, unless it is long over a limit
        let sooner = proved(65.4, false);
        assert!(arrival(settled(Ok(sooner), Some(proved(65.5, false)))) < was);
        let over = proved(65.4, true);
        assert_eq!(arrival(settled(Ok(over), Some(proved(65.5, false)))), was);
    }
}
