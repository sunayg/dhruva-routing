// SPDX-License-Identifier: GPL-3.0-or-later
//! Best-first search over place and time (design
//! `2026-12-31-routing-method-design.md` §4).
//!
//! The most promising point is taken next: time so far plus the least time
//! still needed. From it the boat sails each heading it can hold. One best
//! point is kept for each small cell (and each hour, in strong current).
//! What may be sailed is the [`Judge`]'s to say; the search knows the
//! [`HintGrid`] only as a guide.

use crate::Stop;
use crate::anchor::Wait;
use crate::hint::{Hint, HintGrid};
use crate::proof::sail;
use isochrone::end_line::{End, LineGeom};
use isochrone::geo::{LatLon, gc_destination, gc_distance_nm, gc_inverse};
use isochrone::hazards::Segment;
use isochrone::motion::{Helm, Made, Motion, Refusal, Sea};
use isochrone::weather::Coverage;
use std::cmp::Reverse;
use std::collections::BinaryHeap;

/// A way found: from the start to the goal.
#[derive(Clone, Debug, PartialEq)]
pub struct Track {
    pub points: Vec<LatLon>,
    pub depart_ms: i64,
    pub arrival_ms: i64,
    /// Time so far, with the penalty for hours over a limit.
    pub cost_s: f64,
    /// Where it lies at anchor on the way, in order.
    pub waits: Vec<Wait>,
}

/// What may be sailed.
pub trait Judge {
    /// Cheap; asked when a point is made.
    fn maybe(&mut self, from: LatLon, to: LatLon) -> bool;
    /// Asked only when the point is taken.
    fn sure(&mut self, from: LatLon, to: LatLon) -> Verdict;
    /// Would [`Judge::sure`] have to ask for this leg alone? With `read`
    /// false nothing is read to find out.
    fn asks(&mut self, _from: LatLon, _to: LatLon, _read: bool) -> bool {
        false
    }
    /// Ask for many such legs at once, ahead of [`Judge::sure`].
    fn ask_all(&mut self, _legs: &[Segment]) {}
    /// Cheap and exact: a shape forbids the leg
    /// ([`isochrone::hazards::Hazards::keeps_out`]), so a shorter step may
    /// do where this one does not.
    fn keeps_out(&mut self, _from: LatLon, _to: LatLon) -> bool {
        false
    }
    /// Is this water that only the exact check can open, as in a narrow
    /// channel? Nothing is read to find out.
    fn tight(&mut self, _at: LatLon) -> bool {
        false
    }
    /// May the boat be tried at anchor here? Asked only where
    /// [`Steps::anchor_deepest_m`] is set.
    fn may_anchor(&mut self, _at: LatLon) -> bool {
        false
    }
}

/// A [`Judge`]'s answer for one leg.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Verdict {
    Open,
    Shut { at: LatLon, land: bool },
    Stop(Stop),
}

/// How a search ended.
#[derive(Clone, Debug, PartialEq)]
pub enum Found {
    Track(Track),
    None {
        /// The way left over water from the nearest point taken.
        nearest_nm: f64,
        /// The hint cells of the points taken, in order.
        reached: Vec<u32>,
        /// Steps were refused because the forecast does not reach them.
        forecast_ended: bool,
        /// Then the way as far as it got: to the point nearest the goal
        /// over water of those near the forecast's end, and that distance,
        /// nm.
        cut: Option<(Track, f64)>,
    },
    Stopped(Stop),
}

/// How the search steps.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Steps {
    pub longest_nm: f64,
    /// The shortest step, near the start and the end.
    pub shortest_nm: f64,
    /// The shortest step near land and closed cells.
    pub near_land_nm: f64,
    pub heading_step_deg: f64,
    /// The fastest current expected, kn. From 1 kn on, a point is kept
    /// for each part of an hour, and not only for each place.
    pub current_kn: f64,
    /// The weather is looked at no farther apart than this along a step,
    /// and no more than an hour's sailing, so that no narrow gale is
    /// jumped over.
    pub look_nm: f64,
    /// Within this far of the start and the goal the steps stay as short as
    /// a harbour mouth asks, nm; 0 for no such care.
    pub harbour_nm: f64,
    /// The step where the charts leave the water in doubt ([`Judge::tight`]),
    /// nm, for a channel narrower than the other steps' cells; 0 for none.
    pub tight_nm: f64,
    /// In those steps try long straight legs on many courses too, for a gap
    /// narrower than their cells.
    pub through: bool,
    /// Strict steps are sailed just as the proof will sail them, in weak
    /// current too: slower, but where the wind turns a lot the way found is
    /// sooner in truth.
    pub exact: bool,
    /// The boat may wait at anchor, in water no deeper than this, m.
    pub anchor_deepest_m: Option<f64>,
    /// Only a way whose score is under this is wanted, s.
    pub before_s: f64,
}

/// [`Steps::look_nm`], and what it is cut to once a limit has refused a leg
/// that a search let pass.
pub(crate) const LOOK_NM: f64 = 10.0;
pub(crate) const LOOK_CLOSE_NM: f64 = 2.0;
/// From this much current on, arriving sooner is not always better, kn.
pub(crate) const STRONG_KN: f64 = 1.0;

impl Steps {
    /// The sketch of a trip of `trip_nm` on a grid of `cell_nm` cells.
    pub fn sketch(trip_nm: f64, cell_nm: f64, current_kn: f64) -> Steps {
        // never much finer than the map it is drawn on
        let longest_nm = (trip_nm / 40.0).max(cell_nm * 0.5);
        let shortest_nm = longest_nm.min(cell_nm * 0.5).max(0.05);
        Steps {
            longest_nm,
            shortest_nm,
            near_land_nm: shortest_nm,
            heading_step_deg: 10.0,
            current_kn,
            look_nm: LOOK_NM,
            harbour_nm: 0.0,
            tight_nm: 0.0,
            through: false,
            exact: false,
            anchor_deepest_m: None,
            before_s: f64::INFINITY,
        }
    }

    /// Steps twice as long for each `times`, for a search that took too
    /// many points: about a quarter as many each time.
    pub(crate) fn coarser(&self, times: u32) -> Steps {
        let by = f64::from(1u32 << times.min(8));
        Steps {
            longest_nm: self.longest_nm * by,
            shortest_nm: self.shortest_nm,
            near_land_nm: self.near_land_nm * by,
            heading_step_deg: if times > 0 {
                self.heading_step_deg.max(10.0)
            } else {
                self.heading_step_deg
            },
            ..*self
        }
    }

    /// The fine search.
    pub fn fine(trip_nm: f64, current_kn: f64) -> Steps {
        Steps {
            longest_nm: trip_nm / 120.0,
            shortest_nm: 0.05,
            near_land_nm: 0.25,
            heading_step_deg: 5.0,
            current_kn,
            look_nm: LOOK_NM,
            harbour_nm: 0.0,
            tight_nm: 0.0,
            through: false,
            exact: false,
            anchor_deepest_m: None,
            before_s: f64::INFINITY,
        }
    }
}

/// What the caller watches while a search runs.
pub trait Watch {
    /// A point was taken. `true` stops the search.
    fn taken(&mut self, at: LatLon, time_ms: i64, to_go_nm: f64) -> bool;
    /// The search is about to hold `held` bytes. `Some(limit)` if that is
    /// too many: the search stops before it takes them.
    fn bytes(&mut self, held: u64) -> Option<u64>;
    /// The leg sailed to the point just taken.
    fn leg(&mut self, _from: LatLon, _from_ms: i64, _to: LatLon, _to_ms: i64) {}
    /// After [`Watch::taken`]: `way(m)` is the way to the point numbered
    /// `m`, this one (`n`) or one given before in the same search.
    fn way(&mut self, _n: u32, _way: &dyn Fn(u32) -> Vec<LatLon>) {}
    /// The search found no way: did the wind or a limit stop the boat
    /// anywhere on it?
    fn refused(&mut self, _by_the_boat: bool) {}
    /// Then too: did a wind or wave limit, in particular?
    fn limit_refused(&mut self, _by_a_limit: bool) {}
}

/// The sketch's [`Judge`]: a leg is open if it crosses no land and no closed
/// cell of the hint (the cells round the two ends count as water).
pub struct HintClear<'a> {
    pub hint: &'a HintGrid,
    pub start: LatLon,
    pub end: LatLon,
}

impl HintClear<'_> {
    /// A point the sketch may be at.
    fn open_at(&self, p: LatLon) -> bool {
        let radius_nm = 1.5 * self.hint.cell_nm();
        self.hint.cell(p).is_some_and(|c| {
            self.hint.hint(c) == Hint::Water
                || gc_distance_nm(p, self.start) < radius_nm
                || gc_distance_nm(p, self.end) < radius_nm
        })
    }

    /// Is an end walled in close by, so that no search can join the two? A
    /// search would find that out only by trying all the water there is.
    pub(crate) fn shut_in(&self) -> bool {
        self.walled(self.start, self.end) || self.walled(self.end, self.start)
    }

    /// No way leads from `at` to `other` or out of three cells round `at`:
    /// looked at every quarter cell, with jumps of up to half a cell, as a
    /// leg's samples may make them.
    fn walled(&self, at: LatLon, other: LatLon) -> bool {
        const R: i32 = 12;
        const W: usize = 2 * R as usize + 1;
        let cell_nm = self.hint.cell_nm();
        let north = cell_nm / 4.0 / 60.0;
        let east = north / libm::cos(at.lat_deg.to_radians()).max(0.05);
        let mut seen = [false; W * W];
        seen[W * W / 2] = true;
        let mut todo = vec![(0i32, 0i32)];
        while let Some((y, x)) = todo.pop() {
            for (dy, dx) in (-2..=2).flat_map(|dy| (-2..=2).map(move |dx| (dy, dx))) {
                let (y, x) = (y + dy, x + dx);
                if y.abs() > R || x.abs() > R {
                    continue;
                }
                let i = (y + R) as usize * W + (x + R) as usize;
                if seen[i] {
                    continue;
                }
                seen[i] = true;
                let p = LatLon {
                    lat_deg: at.lat_deg + north * f64::from(y),
                    lon_deg: wrap_180(at.lon_deg + east * f64::from(x)),
                };
                if !self.open_at(p) {
                    continue;
                }
                if y.abs() == R || x.abs() == R || gc_distance_nm(p, other) < 1.5 * cell_nm {
                    return false;
                }
                todo.push((y, x));
            }
        }
        true
    }

    fn clear(&self, from: LatLon, to: LatLon) -> bool {
        let cell_nm = self.hint.cell_nm();
        let n = (gc_distance_nm(from, to) / (cell_nm * 0.5)).ceil();
        if !n.is_finite() {
            return false;
        }
        let n = n.clamp(1.0, 100_000.0) as u32;
        let dlon = wrap_180(to.lon_deg - from.lon_deg);
        (0..=n).all(|k| {
            let f = f64::from(k) / f64::from(n);
            let p = LatLon {
                lat_deg: from.lat_deg + (to.lat_deg - from.lat_deg) * f,
                lon_deg: wrap_180(from.lon_deg + dlon * f),
            };
            self.open_at(p)
        })
    }
}

impl Judge for HintClear<'_> {
    fn maybe(&mut self, from: LatLon, to: LatLon) -> bool {
        self.clear(from, to)
    }
    fn sure(&mut self, _from: LatLon, _to: LatLon) -> Verdict {
        Verdict::Open
    }
}

fn wrap_180(deg: f64) -> f64 {
    if (-180.0..=180.0).contains(&deg) {
        deg
    } else {
        (deg + 180.0).rem_euclid(360.0) - 180.0
    }
}

/// Under less wind than this a boat does not sail, kn. (The polar's speeds
/// run on below its lightest wind and give way in a flat calm.)
const CALM_KN: f64 = 1.0;
/// The part of an hour a point is kept for in strong current, s.
const BUCKET_S: f32 = 3600.0;
/// How long one wait at anchor is in the search, s; more follow each other.
const WAIT_S: f64 = 3600.0;
/// The step in and round a harbour, nm: its cells are half as wide, about
/// 60 m, which a mouth with a clearance kept off both sides still holds.
const HARBOUR_STEP_NM: f64 = 0.08;
/// The legs tried through a gap, nm, and the degrees between their courses.
const THROUGH_NM: [f64; 2] = [0.1, 0.2];
const THROUGH_DEG: f64 = 2.5;
/// A point this near the forecast's end in time is late, s.
const LATE_S: f64 = 3600.0;
/// A slower step than this is no step, kn.
const LEAST_KN: f64 = 0.3;
/// A step takes no longer than this, unless that cuts it by over a quarter.
const LONGEST_STEP_H: f64 = 3.0;
/// Each second over a limit, or motored for want of another way, costs this
/// many more.
pub(crate) const OVER_COST: f64 = 5.0;
/// The grid's distances run up to this much long.
pub(crate) const GRID_TRUE: f64 = 0.97;
/// A shape near by cuts the cells no smaller than for a step of this, nm.
const SHAPE_NM: f64 = 0.1;
/// Places this near are the same place, nm.
const SAME_NM: f64 = 1e-3;

/// A point of the search. Positions are `f32` (a metre or two), and the
/// search works from the rounded ones, so the legs it was judged on are the
/// legs it hands back.
#[derive(Clone, Copy)]
struct Point {
    lat: f32,
    lon: f32,
    /// Seconds since leaving.
    t_s: f32,
    /// Penalty seconds for time over a limit.
    pen_s: f32,
    parent: u32,
    /// The step length from here.
    step_nm: f32,
    /// The side the wind was last on: 1 starboard, −1 port, 0 not sailed.
    side: i8,
    /// The sail plan, [`NO_POLAR`] if none.
    polar: u8,
    at_goal: bool,
    /// [`STRONG`], [`WAIT`] and [`WAITED`]: one byte, as there are many points.
    marks: u8,
}

/// The current here is [`STRONG_KN`] or more.
const STRONG: u8 = 1;
/// This point is a wait at anchor at its parent's place.
const WAIT: u8 = 2;
/// It, or a point before it, waited.
const WAITED: u8 = 4;

fn strong(current_kn: f64) -> u8 {
    if current_kn >= STRONG_KN { STRONG } else { 0 }
}

const NO_POLAR: u8 = u8::MAX;
const NO_PARENT: u32 = u32::MAX;
const POINT_BYTES: u64 = size_of::<Point>() as u64;
const _: () = assert!(size_of::<Point>() <= 28);

impl Point {
    fn at(&self) -> LatLon {
        LatLon {
            lat_deg: f64::from(self.lat),
            lon_deg: f64::from(self.lon),
        }
    }

    fn is(&self, marks: u8) -> bool {
        self.marks & marks != 0
    }

    fn helm(&self) -> Helm {
        Helm {
            twa_deg: (self.side != 0).then(|| 90.0 * f64::from(self.side)),
            polar: (self.polar != NO_POLAR).then_some(usize::from(self.polar)),
        }
    }
}

fn rounded(p: LatLon) -> LatLon {
    LatLon {
        lat_deg: f64::from(p.lat_deg as f32),
        lon_deg: f64::from(wrap_180(p.lon_deg) as f32),
    }
}

/// A small cell: the scores of the best two arrivals waiting for it. Two, so
/// that one the judge shuts does not leave the cell without a slower one.
#[derive(Clone, Copy)]
struct Slot {
    /// [`EMPTY`] if unused.
    key: u64,
    /// [`TAKEN`] once a point here was taken.
    best: f32,
    next: f32,
}

const EMPTY: u64 = u64::MAX;
const TAKEN: f32 = -1.0;
const SLOT_BYTES: u64 = size_of::<Slot>() as u64;

/// The cells, by open addressing: the same size and order everywhere.
struct Cells {
    slots: Vec<Slot>,
    used: usize,
}

impl Cells {
    const FREE: Slot = Slot {
        key: EMPTY,
        best: f32::INFINITY,
        next: f32::INFINITY,
    };

    fn new(len: usize) -> Cells {
        Cells {
            slots: vec![Cells::FREE; len],
            used: 0,
        }
    }

    fn find(slots: &[Slot], key: u64) -> usize {
        let mask = slots.len() - 1;
        let mut i = (key.wrapping_mul(0x9E37_79B9_7F4A_7C15) >> 32) as usize & mask;
        while slots[i].key != key && slots[i].key != EMPTY {
            i = (i + 1) & mask;
        }
        i
    }

    fn full(&self) -> bool {
        (self.used + 1) * 10 > self.slots.len() * 7
    }

    fn grow(&mut self) {
        let mut slots = vec![Cells::FREE; self.slots.len() * 2];
        for s in self.slots.iter().filter(|s| s.key != EMPTY) {
            let i = Cells::find(&slots, s.key);
            slots[i] = *s;
        }
        self.slots = slots;
    }

    /// The cell's slot, made if need be. Call [`Cells::grow`] first if
    /// [`Cells::full`].
    fn slot(&mut self, key: u64) -> &mut Slot {
        let i = Cells::find(&self.slots, key);
        if self.slots[i].key == EMPTY {
            self.slots[i].key = key;
            self.used += 1;
        }
        &mut self.slots[i]
    }

    fn get(&self, key: u64) -> Option<Slot> {
        let s = self.slots[Cells::find(&self.slots, key)];
        (s.key != EMPTY).then_some(s)
    }
}

/// Points, the queue and the cells, with the memory they hold.
struct Store {
    points: Vec<Point>,
    /// (score, point), least first; equal scores by the number of the point.
    queue: BinaryHeap<Reverse<(u32, u32)>>,
    cells: Cells,
    /// Bytes of the hint cells' bitmap.
    other: u64,
}

impl Store {
    fn held(&self) -> u64 {
        self.points.capacity() as u64 * POINT_BYTES
            + self.queue.capacity() as u64 * 8
            + self.cells.slots.len() as u64 * SLOT_BYTES
            + self.other
    }

    /// Ask before taking `more` bytes. The old block is still there while
    /// the new one is filled, so `more` is the whole new block.
    fn room(&self, more: u64, watch: &mut dyn Watch) -> Result<(), Stop> {
        let needed = self.held() + more;
        match watch.bytes(needed) {
            Some(limit_bytes) => Err(Stop::TooBig {
                needed_bytes: needed,
                limit_bytes,
            }),
            None => Ok(()),
        }
    }

    /// Put a point in the queue with score `f`.
    fn push(&mut self, point: Point, f: f32, watch: &mut dyn Watch) -> Result<(), Stop> {
        if self.points.len() == self.points.capacity() {
            let cap = (self.points.capacity() * 2).max(256);
            self.room(cap as u64 * POINT_BYTES, watch)?;
            self.points.reserve_exact(cap - self.points.len());
        }
        if self.queue.len() == self.queue.capacity() {
            let cap = (self.queue.capacity() * 2).max(256);
            self.room(cap as u64 * 8, watch)?;
            self.queue.reserve_exact(cap - self.queue.len());
        }
        let n = u32::try_from(self.points.len()).map_err(|_| Stop::TooBig {
            needed_bytes: u64::MAX,
            limit_bytes: self.held(),
        })?;
        self.points.push(point);
        // non-negative floats order as their bits do
        self.queue.push(Reverse((f.to_bits(), n)));
        Ok(())
    }

    /// Is a point with score `f` worth keeping in the cell? If so it is
    /// noted as waiting there.
    fn claim(&mut self, key: u64, f: f32, watch: &mut dyn Watch) -> Result<bool, Stop> {
        if self.cells.full() {
            self.room(self.cells.slots.len() as u64 * 2 * SLOT_BYTES, watch)?;
            self.cells.grow();
        }
        let slot = self.cells.slot(key);
        if slot.best == TAKEN {
            return Ok(false);
        }
        if f < slot.best {
            slot.next = slot.best;
            slot.best = f;
        } else if f < slot.next {
            slot.next = f;
        } else {
            return Ok(false);
        }
        Ok(true)
    }
}

/// Where the search is going.
enum Aim {
    Point(LatLon),
    Line {
        geom: LineGeom,
        /// Its length, nm.
        length_nm: f64,
    },
}

/// Where one step got.
struct Reached {
    to: LatLon,
    t_s: f64,
    length_nm: f64,
    pen_s: f64,
    current_kn: f64,
    /// How the boat is sailing at the end, where the step was sailed.
    end: Option<Helm>,
}

enum Step {
    To(Reached),
    /// The wind stops allowing the heading before the end: try shorter.
    Turned,
    No,
}

/// One step to be sailed.
#[derive(Clone, Copy)]
struct Order {
    /// A heading, or a course over the ground.
    aim_deg: f64,
    course: bool,
    length_nm: f64,
    /// The length may not be cut.
    whole: bool,
    strict: bool,
    /// See [`Steps::look_nm`].
    look_nm: f64,
}

struct Sailor<'a, 'm> {
    motion: &'a Motion<'m>,
    depart_ms: i64,
    /// The fastest current met, kn.
    current_kn: f64,
    forecast_ended: bool,
    /// Seconds after leaving that the forecast ends.
    until_s: f64,
    /// See [`Steps::exact`].
    exact: bool,
    /// No wind, or over a limit, somewhere.
    refused: bool,
    /// Over a wind or wave limit, somewhere.
    over_limit: bool,
}

/// Is this the wind, the sea or the boat's limits, not how it is steered?
fn of_the_boat(why: Refusal) -> bool {
    matches!(
        why,
        Refusal::NoWind | Refusal::OverLimit | Refusal::PowerLimit
    )
}

impl Sailor<'_, '_> {
    fn refuse(&mut self, why: Refusal) {
        crate::trace::count(|| format!("boat {why:?}"));
        self.refused |= of_the_boat(why);
        self.over_limit |= why == Refusal::OverLimit;
    }

    fn time_ms(&self, t_s: f64) -> i64 {
        // (`as` holds a huge or NaN time to a number)
        self.depart_ms.saturating_add((t_s * 1000.0).round() as i64)
    }

    fn look(&mut self, at: LatLon, t_s: f64) -> Option<Sea> {
        let t_ms = self.time_ms(t_s);
        if self.motion.covers(t_ms) != Coverage::Covered {
            self.forecast_ended = true;
            return None;
        }
        match self.motion.look(at, t_ms) {
            Ok(sea) => {
                self.current_kn = self.current_kn.max(sea.current_kn);
                Some(sea)
            }
            Err(e) => {
                // no wind where it leaves from
                self.forecast_ended |= e == Refusal::NoWind && t_s == 0.0;
                self.refuse(e);
                None
            }
        }
    }

    fn make(&self, sea: &Sea, order: Order, helm: Helm) -> Result<Made, Refusal> {
        let made = if order.course {
            self.motion.hold(sea, order.aim_deg, helm)
        } else {
            self.motion.head(sea, order.aim_deg, helm)
        }?;
        let sailing = made.polar.is_some() && !made.motor;
        if made.sog_kn >= LEAST_KN && !(sailing && sea.tws_kn < CALM_KN) {
            Ok(made)
        } else {
            Err(Refusal::NoSpeed)
        }
    }

    /// Is the weather within the limits at a place for the wait from `t_s`?
    fn may_lie(&mut self, at: LatLon, t_s: f64) -> bool {
        [0.0, WAIT_S / 2.0, WAIT_S].iter().all(|&later| {
            let t_ms = self.time_ms(t_s + later);
            if self.motion.covers(t_ms) != Coverage::Covered {
                self.forecast_ended = true;
                return false;
            }
            match self.motion.look(at, t_ms) {
                Ok(sea) => !sea.over,
                Err(e) => {
                    self.refuse(e);
                    false
                }
            }
        })
    }

    /// Sail one step from `from`, where `here` is the weather, `first` what
    /// the boat makes in it, and `leave_s` the time after any turn. The wind
    /// at the middle of the step gives its speed and direction.
    fn step(
        &mut self,
        from: LatLon,
        here: &Sea,
        first: Made,
        // before and after any turn
        (before_s, leave_s): (f64, f64),
        order: Order,
        helm: Helm,
    ) -> Step {
        let mut length = order.length_nm;
        if !order.whole {
            length = length.min((LONGEST_STEP_H * first.sog_kn).max(0.75 * length));
        }
        // a step that would pass the forecast's end stops just short of it
        let left_s = self.until_s - leave_s;
        let until = |length: f64, sog_kn: f64| {
            if order.whole {
                length
            } else {
                length.min(sog_kn * left_s / 3600.0)
            }
        };
        length = until(length, first.sog_kn);
        if length < SAME_NM {
            self.forecast_ended = true;
            return Step::No;
        }
        let half_s = length / 2.0 / first.sog_kn * 3600.0;
        let middle = gc_destination(from, first.cog_deg, length / 2.0);
        let Some(mid) = self.look(middle, leave_s + half_s) else {
            return Step::No;
        };
        let made = match self.make(&mid, order, helm) {
            Ok(made) => made,
            Err(Refusal::OutsideRange | Refusal::NoSpeed) if order.strict => return Step::Turned,
            // the wind moved a little: keep the speed of the start
            Err(Refusal::OutsideRange) => first,
            Err(e) => {
                self.refuse(e);
                return Step::No;
            }
        };
        if !order.whole {
            length = length.min((LONGEST_STEP_H * made.sog_kn).max(0.75 * length));
        }
        let cut = until(length, made.sog_kn);
        self.forecast_ended |= cut < length;
        length = cut;
        let to = rounded(gc_destination(from, made.cog_deg, length));
        let t_s = leave_s + length / made.sog_kn * 3600.0;
        let Some(end) = self.look(to, t_s) else {
            return Step::No;
        };
        if order.strict
            && matches!(
                self.make(&end, order, helm),
                Err(Refusal::OutsideRange | Refusal::NoSpeed)
            )
        {
            return Step::Turned;
        }
        // In strong current, sail it just as the proof will: a few minutes'
        // error there is another tide farther on, and a leg that cannot be
        // held. Where the trip meets such a current, every step is sailed so.
        let mut t_s = t_s;
        let mut sailed_end = None;
        let strongest = self
            .current_kn
            .max(here.current_kn)
            .max(mid.current_kn)
            .max(end.current_kn);
        if order.strict && (self.exact || strongest >= STRONG_KN) {
            let leave_ms = self.time_ms(before_s);
            match sail(self.motion, from, to, leave_ms, helm) {
                Ok(s) => {
                    t_s = before_s + s.time_ms.saturating_sub(leave_ms) as f64 / 1000.0;
                    sailed_end = Some(s.helm);
                }
                Err(stuck) if stuck.tackable => return Step::Turned,
                // the wind, a limit or the forecast's end
                Err(stuck) => {
                    self.forecast_ended |= stuck.why.is_none();
                    if let Some(e) = stuck.why {
                        self.refuse(e);
                    }
                    return Step::No;
                }
            }
        }
        // a long step: the wind and the sea between those three places too
        let apart_nm = order.look_nm.min(made.sog_kn).max(0.5);
        let parts = (length / apart_nm).ceil().min(64.0) as u32;
        if parts > 2 {
            for k in 1..parts {
                let f = f64::from(k) / f64::from(parts);
                let at = gc_destination(from, made.cog_deg, length * f);
                if self.look(at, leave_s + (t_s - leave_s) * f).is_none() {
                    return Step::No;
                }
            }
        }
        // motored only where there is no other way
        let motored = [first.motor_needed, made.motor_needed]
            .iter()
            .map(|&m| f64::from(u8::from(m)) / 2.0)
            .sum::<f64>();
        let over = [here.over, mid.over, end.over]
            .iter()
            .filter(|&&o| o)
            .count();
        Step::To(Reached {
            to,
            t_s,
            length_nm: length,
            pen_s: OVER_COST * (t_s - leave_s) * (over as f64 / 3.0).max(motored),
            current_kn: end.current_kn,
            end: sailed_end,
        })
    }
}

/// The most legs asked for in one call, and the most queued points looked at
/// to gather them.
const MOST_AHEAD: usize = 64;
const MOST_LOOKED: usize = 256;

/// The leg `first` needs the exact check: ask with it for the legs of the
/// points next in the queue that need it too. The queue is left as it was
/// (its order is total), so the search takes the same points.
fn ask_ahead(cx: &Search, store: &mut Store, judge: &mut dyn Judge, first: Segment) {
    let mut legs = vec![first];
    let mut looked = Vec::new();
    while legs.len() < MOST_AHEAD && looked.len() < MOST_LOOKED {
        let Some(next) = store.queue.pop() else {
            break;
        };
        looked.push(next);
        let Reverse((_, n)) = next;
        let point = store.points[n as usize];
        if point.parent == NO_PARENT || point.is(WAIT) {
            continue;
        }
        let taken = !point.at_goal
            && store
                .cells
                .get(cx.key(&point))
                .is_some_and(|s| s.best == TAKEN);
        if taken {
            continue;
        }
        let from = cx.place(&store.points, point.parent);
        let to = cx.place(&store.points, n);
        if judge.asks(from, to, false) {
            legs.push(Segment { from, to });
        }
    }
    store.queue.extend(looked);
    judge.ask_all(&legs);
}

/// [`Steps`] made fit to use.
fn sound(s: &Steps) -> Steps {
    let or = |v: f64, d: f64| if v.is_finite() && v > 0.0 { v } else { d };
    let longest_nm = or(s.longest_nm, 1.0).clamp(0.01, 600.0);
    Steps {
        longest_nm,
        shortest_nm: or(s.shortest_nm, 0.05).clamp(0.01, longest_nm),
        near_land_nm: or(s.near_land_nm, 0.25).clamp(0.01, longest_nm),
        heading_step_deg: or(s.heading_step_deg, 5.0).clamp(1.0, 45.0),
        current_kn: if s.current_kn.is_finite() {
            s.current_kn.clamp(0.0, 30.0)
        } else {
            0.0
        },
        look_nm: or(s.look_nm, LOOK_NM),
        harbour_nm: or(s.harbour_nm, 0.0).min(20.0),
        tight_nm: or(s.tight_nm, 0.0),
        through: s.through,
        exact: s.exact,
        anchor_deepest_m: s.anchor_deepest_m,
        before_s: if s.before_s.is_nan() {
            f64::INFINITY
        } else {
            s.before_s
        },
    }
}

struct Search<'a> {
    hint: &'a HintGrid,
    aim: Aim,
    start: LatLon,
    steps: Steps,
}

impl Search<'_> {
    /// Where point `n` is: the two ends as given, the rest as stored. Legs
    /// are judged and handed back between these places.
    fn place(&self, points: &[Point], n: u32) -> LatLon {
        match (&self.aim, points[n as usize]) {
            _ if n == 0 => self.start,
            (Aim::Point(end), p) if p.at_goal => *end,
            (_, p) => p.at(),
        }
    }

    /// The straight distance to the goal, nm.
    fn straight_nm(&self, p: LatLon) -> f64 {
        match &self.aim {
            Aim::Point(end) => gc_distance_nm(p, *end),
            Aim::Line { geom, .. } => geom.distance_nm(p),
        }
    }

    /// The step length from a place.
    fn step_nm(&self, p: LatLon, judge: &mut dyn Judge) -> f64 {
        let step = self.usual_step_nm(p);
        let tight_nm = self.steps.tight_nm;
        if tight_nm > 0.0 && tight_nm < step && judge.tight(p) {
            tight_nm
        } else {
            step
        }
    }

    fn usual_step_nm(&self, p: LatLon) -> f64 {
        let s = &self.steps;
        let open = (0.5 * self.hint.to_closed_nm(p)).clamp(s.near_land_nm, s.longest_nm);
        let near = |d: f64| (0.5 * d).max(s.shortest_nm);
        let (a, b) = (gc_distance_nm(p, self.start), self.straight_nm(p));
        let step = open.min(near(a)).min(near(b));
        if s.harbour_nm > 0.0 {
            step.min((0.5 * (a.min(b) - s.harbour_nm)).max(HARBOUR_STEP_NM))
        } else {
            step
        }
    }

    /// The cell of a point: about half a step wide, at a power of two.
    fn key(&self, p: &Point) -> u64 {
        let level = libm::round(libm::log2(f64::from(p.step_nm))).clamp(-20.0, 20.0) as i32;
        let side_nm = libm::scalbn(0.5, level);
        let row = (f64::from(p.lat) * 60.0 / side_nm).floor();
        let middle_deg = (row + 0.5) * side_nm / 60.0;
        let wide = libm::cos(middle_deg.to_radians());
        let col = (f64::from(p.lon) * 60.0 * wide / side_nm).floor();
        // where the water hardly moves, sooner is better there too; not so
        // for a boat that waited, which is there to be later
        let hour = if p.is(STRONG | WAITED) {
            1 + (p.t_s / BUCKET_S) as u64
        } else {
            0
        };
        let part = |v: f64| (v as i64 + (1 << 21)) as u64 & 0x3f_ffff;
        ((level + 32) as u64) << 58 | part(row) << 36 | part(col) << 14 | (hour & 0x3fff)
    }

    /// The distance still to go over water, never much more than it is;
    /// `None` if there is no way from here.
    fn to_go_nm(&self, p: LatLon) -> Option<f64> {
        let straight = self.straight_nm(p);
        let cell_nm = self.hint.cell_nm();
        let near_goal = straight < 2.0 * cell_nm + self.steps.shortest_nm;
        let water = self.hint.to_end_nm(p);
        if !water.is_finite() {
            let near_start = gc_distance_nm(p, self.start) < 2.0 * cell_nm;
            return (near_goal || near_start).then_some(straight);
        }
        let less = match &self.aim {
            Aim::Point(_) if near_goal => return Some(straight),
            Aim::Point(_) => 0.0,
            // the grid was measured to one point of the line
            Aim::Line { length_nm, .. } => *length_nm,
        };
        Some((GRID_TRUE * water - less).max(straight))
    }

    /// The bearing that leads to the goal over water.
    fn way_deg(&self, p: LatLon, step_nm: f64) -> f64 {
        let (straight_deg, straight) = match &self.aim {
            Aim::Point(end) => gc_inverse(p, *end),
            Aim::Line { geom, .. } => gc_inverse(p, geom.nearest_point(p)),
        };
        let cell_nm = self.hint.cell_nm();
        if self.hint.to_end_nm(p) <= 1.03 * straight + cell_nm {
            return straight_deg;
        }
        let reach = step_nm.max(2.0 * cell_nm);
        let mut best = (f64::INFINITY, straight_deg);
        for k in 0..16 {
            let bearing = 22.5 * f64::from(k);
            let there = self.hint.to_end_nm(gc_destination(p, bearing, reach));
            if there < best.0 {
                best = (there, bearing);
            }
        }
        best.1
    }

    /// Where the leg `from → to` crosses the goal line: how far along.
    fn crosses(&self, from: LatLon, to: LatLon) -> Option<(LatLon, f64)> {
        match &self.aim {
            Aim::Point(_) => None,
            Aim::Line { geom, .. } => geom.crossing(from, to).map(|c| {
                let at = LatLon {
                    lat_deg: c.at.lat_deg,
                    lon_deg: wrap_180(c.at.lon_deg),
                };
                (at, c.frac)
            }),
        }
    }
}

/// Search from `start` to `goal`, leaving at `depart_ms`.
///
/// `hint` must be measured ([`HintGrid::measure`]) to the goal, or to a
/// point on a goal line. With `strict` a step the wind does not allow all
/// the way is cut shorter or dropped. The memory told to `watch` is the
/// search's own: not the hint's or the judge's.
#[allow(clippy::too_many_arguments)]
pub fn search(
    motion: &Motion,
    hint: &HintGrid,
    goal: &End,
    start: LatLon,
    depart_ms: i64,
    helm: Helm,
    steps: &Steps,
    strict: bool,
    judge: &mut dyn Judge,
    watch: &mut dyn Watch,
) -> Found {
    let nothing = Found::None {
        nearest_nm: f64::INFINITY,
        reached: Vec::new(),
        forecast_ended: false,
        cut: None,
    };
    let finite = |p: LatLon| p.lat_deg.is_finite() && p.lon_deg.is_finite();
    let aim = match *goal {
        End::Point(end) if finite(end) => Aim::Point(end),
        End::Point(_) => return nothing,
        End::Line { a, b, forward_deg } => match LineGeom::new(a, b, forward_deg) {
            Some(geom) => Aim::Line {
                geom,
                length_nm: gc_distance_nm(a, b),
            },
            None => return nothing,
        },
    };
    if !finite(start) {
        return nothing;
    }
    if let Aim::Point(end) = aim
        && gc_distance_nm(start, end) < SAME_NM
        && judge.sure(start, end) == Verdict::Open
    {
        return Found::Track(Track {
            points: vec![start, end],
            depart_ms,
            arrival_ms: depart_ms,
            cost_s: 0.0,
            waits: Vec::new(),
        });
    }
    let cx = Search {
        hint,
        aim,
        start,
        steps: sound(steps),
    };
    match run(&cx, motion, depart_ms, helm, strict, judge, watch) {
        Ok(found) => found,
        Err(stop) => Found::Stopped(stop),
    }
}

fn run(
    cx: &Search,
    motion: &Motion,
    depart_ms: i64,
    helm: Helm,
    strict: bool,
    judge: &mut dyn Judge,
    watch: &mut dyn Watch,
) -> Result<Found, Stop> {
    let mut sailor = Sailor {
        motion,
        depart_ms,
        // (from the first step on, or those before the tide is met would
        // arrive there at another time than the proof's)
        current_kn: cx.steps.current_kn,
        forecast_ended: false,
        until_s: (last_covered_ms(motion, depart_ms) - depart_ms) as f64 / 1000.0,
        exact: cx.steps.exact,
        refused: false,
        over_limit: false,
    };
    // the nearest point near the forecast's end, and the nearest of all
    let (mut late, mut near) = (None::<(f64, u32)>, None::<(f64, u32)>);
    // the hint cells of the points taken, one bit each
    let words = (cx.hint.cells() as usize).div_ceil(64);
    let mut taken_cells: Vec<u64> = Vec::new();
    let mut store = Store {
        points: Vec::new(),
        queue: BinaryHeap::new(),
        cells: Cells::new(1),
        other: words as u64 * 8,
    };
    store.room(1024 * SLOT_BYTES, watch)?;
    taken_cells.resize(words, 0);
    store.cells = Cells::new(1024);
    let top_kn = motion.top_speed_kn();
    let (from_deg, to_deg) = motion.range_deg();
    let mut nearest_nm = f64::INFINITY;

    let start = rounded(cx.start);
    let first = Point {
        lat: start.lat_deg as f32,
        lon: start.lon_deg as f32,
        t_s: 0.0,
        pen_s: 0.0,
        parent: NO_PARENT,
        step_nm: cx.step_nm(start, judge) as f32,
        side: match helm.twa_deg {
            Some(a) if a > 0.0 => 1,
            Some(a) if a < 0.0 => -1,
            _ => 0,
        },
        polar: helm
            .polar
            .and_then(|p| u8::try_from(p).ok())
            .unwrap_or(NO_POLAR),
        at_goal: false,
        marks: 0,
    };
    store.claim(cx.key(&first), 0.0, watch)?;
    store.push(first, 0.0, watch)?;

    let mut headings: Vec<(f64, bool)> = Vec::new();
    while let Some(Reverse((bits, n))) = store.queue.pop() {
        let point = store.points[n as usize];
        let p = cx.place(&store.points, n);
        let cell = (!point.at_goal).then(|| cx.key(&point));
        let slot = cell.and_then(|k| store.cells.get(k));
        if slot.is_some_and(|s| s.best == TAKEN) {
            continue;
        }
        if point.parent != NO_PARENT && !point.is(WAIT) {
            let from = cx.place(&store.points, point.parent);
            if judge.asks(from, p, true) {
                ask_ahead(cx, &mut store, judge, Segment { from, to: p });
            }
            match judge.sure(from, p) {
                Verdict::Open => {}
                Verdict::Stop(stop) => return Err(stop),
                Verdict::Shut { .. } => {
                    // leave the cell for another arrival
                    if let Some(key) = cell {
                        let slot = store.cells.slot(key);
                        let f = f32::from_bits(bits);
                        if f == slot.best {
                            slot.best = slot.next;
                            slot.next = f32::INFINITY;
                        } else if f == slot.next {
                            slot.next = f32::INFINITY;
                        }
                    }
                    continue;
                }
            }
        }
        if let Some(key) = cell {
            store.cells.slot(key).best = TAKEN;
        }

        if point.at_goal {
            return Ok(Found::Track(trace(cx, &store, n, depart_ms)));
        }

        let t_s = f64::from(point.t_s);
        let time_ms = sailor.time_ms(t_s);
        let to_go = cx.to_go_nm(p).unwrap_or_else(|| cx.straight_nm(p));
        nearest_nm = nearest_nm.min(to_go);
        if n != 0 {
            if near.is_none_or(|(d, _)| to_go < d) {
                near = Some((to_go, n));
            }
            if t_s >= sailor.until_s - LATE_S && late.is_none_or(|(d, _)| to_go < d) {
                late = Some((to_go, n));
            }
        }
        if let Some(c) = cx.hint.cell(p) {
            taken_cells[c as usize / 64] |= 1 << (c % 64);
        }
        if point.parent != NO_PARENT && !point.is(WAIT) {
            let from = cx.place(&store.points, point.parent);
            let left_ms = sailor.time_ms(f64::from(store.points[point.parent as usize].t_s));
            watch.leg(from, left_ms, p, time_ms);
        }
        if watch.taken(p, time_ms, to_go) {
            return Err(Stop::Cancelled);
        }
        watch.way(n, &|m| trace(cx, &store, m, depart_ms).points);
        // before the calm check: at anchor no wind is needed
        if cx.steps.anchor_deepest_m.is_some() && judge.may_anchor(p) && sailor.may_lie(p, t_s) {
            let t_s = t_s + WAIT_S;
            let speed = top_kn + sailor.current_kn.max(cx.steps.current_kn);
            let f = (t_s + f64::from(point.pen_s) + to_go / speed * 3600.0) as f32;
            let next = Point {
                t_s: t_s as f32,
                parent: n,
                side: 0,
                polar: NO_POLAR,
                marks: point.marks | WAIT | WAITED,
                ..point
            };
            if f.is_finite()
                && f >= 0.0
                && f64::from(f) < cx.steps.before_s
                && store.claim(cx.key(&next), f, watch)?
            {
                store.push(next, f, watch)?;
            }
        }
        let Some(here) = sailor.look(p, t_s) else {
            continue;
        };
        let helm = point.helm();
        let step_nm = f64::from(point.step_nm);
        // cut short to go round a shape, here or on the way here
        let cut = point.step_nm < cx.step_nm(p, judge) as f32;

        // one step from here, sailed and kept if it is the best for its cell
        let step_to = |sailor: &mut Sailor,
                       store: &mut Store,
                       order: Order,
                       hop: bool,
                       judge: &mut dyn Judge,
                       watch: &mut dyn Watch|
         -> Result<(), Stop> {
            let first = match sailor.make(&here, order, helm) {
                Ok(first) => first,
                Err(e) => {
                    sailor.refuse(e);
                    return Ok(());
                }
            };
            // a change of side costs time
            let mut side = point.side;
            if first.polar.is_some() && !first.motor && first.twa_deg.abs() > 1e-6 {
                side = if first.twa_deg > 0.0 { 1 } else { -1 };
            }
            let turned = point.side != 0 && side != point.side;
            // (a tack or a gybe, by the course sailed after it)
            let turn_s = if turned {
                sailor.motion.turn_s(first.twa_deg)
            } else {
                0.0
            };
            let leave_s = t_s + turn_s;
            // do not work out a step that will end in a cell already taken
            if !hop {
                let guess = gc_destination(p, first.cog_deg, order.length_nm);
                let guess_s = leave_s + order.length_nm / first.sog_kn * 3600.0;
                let there = Point {
                    lat: guess.lat_deg as f32,
                    lon: wrap_180(guess.lon_deg) as f32,
                    t_s: guess_s as f32,
                    step_nm: if cut {
                        cx.step_nm(guess, judge)
                            .min((2.0 * order.length_nm).max(SHAPE_NM))
                    } else {
                        cx.step_nm(guess, judge)
                    } as f32,
                    marks: (point.marks & WAITED) | strong(here.current_kn),
                    ..point
                };
                if cx.crosses(p, guess).is_none()
                    && store
                        .cells
                        .get(cx.key(&there))
                        .is_some_and(|s| s.best == TAKEN)
                {
                    return Ok(());
                }
            }
            let mut reached = None;
            let mut short = cut;
            for part in [1.0, 0.5, 0.25] {
                if hop && part < 1.0 {
                    break;
                }
                let order = Order {
                    length_nm: order.length_nm * part,
                    ..order
                };
                match sailor.step(p, &here, first, (t_s, leave_s), order, helm) {
                    Step::To(r) => {
                        // into a shape: try shorter, to go round it
                        let end = cx.crosses(p, r.to).map_or(r.to, |(at, _)| at);
                        if !hop && judge.keeps_out(p, end) {
                            short = true;
                            if order.length_nm < SHAPE_NM {
                                break;
                            }
                            continue;
                        }
                        reached = Some(r);
                        break;
                    }
                    Step::Turned => {}
                    Step::No => return Ok(()),
                }
            }
            let Some(mut r) = reached else {
                return Ok(());
            };
            let mut at_goal = false;
            if hop && let Aim::Point(end) = cx.aim {
                // it must get there
                if r.length_nm < order.length_nm - 1e-9 {
                    return Ok(());
                }
                r.to = end;
                at_goal = true;
            }
            if let Some((at, frac)) = cx.crosses(p, r.to) {
                r.to = at;
                r.t_s = leave_s + (r.t_s - leave_s) * frac;
                r.pen_s *= frac;
                at_goal = true;
            }
            let to_go = if at_goal {
                Some(0.0)
            } else {
                cx.to_go_nm(r.to)
            };
            let (Some(to_go), Some(_)) = (to_go, cx.hint.cell(r.to)) else {
                return Ok(());
            };
            if sailor.motion.covers(sailor.time_ms(r.t_s)) != Coverage::Covered {
                sailor.forecast_ended = true;
                return Ok(());
            }
            // the fastest current the caller saw, so that the best way
            // is not put off until the search has met it too
            let speed = top_kn + sailor.current_kn.max(cx.steps.current_kn);
            let to_go_s = if to_go == 0.0 {
                0.0
            } else {
                to_go / speed * 3600.0
            };
            let pen_s = f64::from(point.pen_s) + r.pen_s;
            let f = (r.t_s + pen_s + to_go_s) as f32;
            if !(f.is_finite() && f >= 0.0 && f64::from(f) < cx.steps.before_s) {
                return Ok(());
            }
            let next = Point {
                lat: r.to.lat_deg as f32,
                lon: r.to.lon_deg as f32,
                t_s: r.t_s as f32,
                pen_s: pen_s as f32,
                parent: n,
                step_nm: if at_goal {
                    0.0
                } else {
                    // short steps keep to small cells too, and grow again
                    let step = cx.step_nm(r.to, judge);
                    if short {
                        step.min((2.0 * r.length_nm).max(SHAPE_NM)) as f32
                    } else {
                        step as f32
                    }
                },
                side: match r.end.and_then(|h| h.twa_deg) {
                    Some(a) if a > 0.0 => 1,
                    Some(a) if a < 0.0 => -1,
                    _ => side,
                },
                polar: r
                    .end
                    .map_or(first.polar, |h| h.polar)
                    .and_then(|p| u8::try_from(p).ok())
                    .unwrap_or(point.polar),
                at_goal,
                marks: (point.marks & WAITED) | if r.current_kn >= STRONG_KN { STRONG } else { 0 },
            };
            if !at_goal {
                let key = cx.key(&next);
                // a cell that has nothing better: ask the judge after
                if store
                    .cells
                    .get(key)
                    .is_some_and(|s| s.best == TAKEN || f >= s.next)
                {
                    return Ok(());
                }
                if !judge.maybe(p, r.to) || !store.claim(key, f, watch)? {
                    return Ok(());
                }
            } else if !judge.maybe(p, r.to) {
                return Ok(());
            }
            store.push(next, f, watch)
        };

        // straight to the goal, when it is near
        let (goal_deg, goal_nm) = match &cx.aim {
            Aim::Point(end) => gc_inverse(p, *end),
            Aim::Line { geom, .. } => {
                let (deg, nm) = gc_inverse(p, geom.nearest_point(p));
                (deg, nm + 0.02)
            }
        };
        if goal_nm <= 2.02 * step_nm {
            let order = Order {
                aim_deg: goal_deg,
                course: true,
                length_nm: goal_nm,
                whole: true,
                strict,
                look_nm: cx.steps.look_nm,
            };
            let hop = matches!(cx.aim, Aim::Point(_));
            step_to(&mut sailor, &mut store, order, hop, judge, watch)?;
        }

        headings.clear();
        if here.tws_kn > 0.0 || from_deg == 0.0 {
            let mut k = 0u32;
            loop {
                let angle = (from_deg + cx.steps.heading_step_deg * f64::from(k)).min(to_deg);
                headings.push((here.twd_deg + angle, false));
                if angle > 0.0 && angle < 180.0 {
                    headings.push((here.twd_deg - angle, false));
                }
                if angle >= to_deg || k > 400 {
                    break;
                }
                k += 1;
            }
        }
        headings.push((cx.way_deg(p, step_nm), true));
        for &(aim_deg, course) in &headings {
            let order = Order {
                aim_deg: aim_deg.rem_euclid(360.0),
                course,
                length_nm: step_nm,
                whole: false,
                strict,
                look_nm: cx.steps.look_nm,
            };
            step_to(&mut sailor, &mut store, order, false, judge, watch)?;
        }
        // a gap of a few metres is narrower than the cells: long straight
        // legs from many places, on many courses, go through it
        if cx.steps.through && step_nm <= 1.5 * cx.steps.tight_nm {
            for length_nm in THROUGH_NM {
                let mut angle = from_deg;
                while angle <= to_deg {
                    for aim_deg in [here.twd_deg + angle, here.twd_deg - angle] {
                        let order = Order {
                            aim_deg: aim_deg.rem_euclid(360.0),
                            course: false,
                            length_nm,
                            whole: true,
                            strict,
                            look_nm: cx.steps.look_nm,
                        };
                        step_to(&mut sailor, &mut store, order, false, judge, watch)?;
                    }
                    angle += THROUGH_DEG;
                }
            }
        }
    }

    let mut reached = Vec::new();
    for (i, word) in taken_cells.iter().enumerate() {
        for bit in 0..64 {
            if word >> bit & 1 != 0 {
                reached.push((i * 64 + bit) as u32);
            }
        }
    }
    let cut = late
        .or(near)
        .filter(|_| sailor.forecast_ended)
        .map(|(nm, n)| (trace(cx, &store, n, depart_ms), nm));
    watch.refused(sailor.refused);
    watch.limit_refused(sailor.over_limit);
    Ok(Found::None {
        nearest_nm,
        reached,
        forecast_ended: sailor.forecast_ended,
        cut,
    })
}

/// The last time the forecast covers, to the minute, from `from_ms` on.
pub(crate) fn last_covered_ms(motion: &Motion, from_ms: i64) -> i64 {
    let covered = |after: i64| motion.covers(from_ms.saturating_add(after)) == Coverage::Covered;
    // an hour, then twice as far each time: about seven years at the most
    let mut hi = 3_600_000i64;
    while covered(hi) && hi < 1 << 48 {
        hi *= 2;
    }
    let mut lo = 0i64;
    while hi - lo > 60_000 {
        let mid = lo + (hi - lo) / 2;
        if covered(mid) {
            lo = mid;
        } else {
            hi = mid;
        }
    }
    from_ms.saturating_add(lo)
}

/// The track that ends at point `n`.
fn trace(cx: &Search, store: &Store, n: u32, depart_ms: i64) -> Track {
    let last = store.points[n as usize];
    let time_ms = |t_s: f64| depart_ms.saturating_add((t_s * 1000.0).round() as i64);
    let mut way = Vec::new();
    let mut i = n;
    while i != NO_PARENT {
        way.push(i);
        i = store.points[i as usize].parent;
    }
    let mut points: Vec<LatLon> = Vec::new();
    let mut waits: Vec<Wait> = Vec::new();
    for &i in way.iter().rev() {
        let point = store.points[i as usize];
        if !point.is(WAIT) {
            points.push(cx.place(&store.points, i));
            continue;
        }
        // waits one after another are one
        let at = points.len() - 1;
        let leave_ms = time_ms(f64::from(point.t_s));
        match waits.last_mut() {
            Some(w) if w.point == at => w.leave_ms = leave_ms,
            _ => waits.push(Wait {
                point: at,
                leave_ms,
            }),
        }
    }
    let t_s = f64::from(last.t_s);
    Track {
        points,
        waits,
        depart_ms,
        arrival_ms: time_ms(t_s),
        cost_s: t_s + f64::from(last.pen_s),
    }
}
