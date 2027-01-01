// SPDX-License-Identifier: GPL-3.0-or-later
//! Tacks and gybes (design `2026-12-31-routing-method-design.md` §5): where
//! the wind does not let the boat hold a drawn leg, boards that it can, as
//! legs of their own, each passed by the charts' exact check.

use crate::proof::{NO_HELM, sail, wrapped};
use crate::search::last_covered_ms;
use crate::{Chart, LegSays, Stop, Track};
use isochrone::geo::{LatLon, gc_destination, gc_distance_nm, gc_inverse};
use isochrone::hazards::{Segment, SegmentClass};
use isochrone::motion::{Helm, Made, Motion, Refusal};
use libm::{cos, sin};

/// The equal boards tried; `None`: each goes on until the chart or the other
/// tack ends it.
const SCHEMES: [Option<u32>; 5] = [Some(2), Some(4), Some(8), Some(16), None];
/// No set has more boards than this.
const MOST_BOARDS: usize = 150;
/// No board is shorter than this, nm: about four lengths of a 35 ft boat.
const LEAST_NM: f64 = 0.025;
/// ... nor than the boat sails in this part of the time a turn takes: it
/// gets its speed back before it turns again.
const TURN_PART: f64 = 0.5;
/// The shortest board where the chart ends them, and how far short of
/// closed it stops, nm.
const LEAST_REACH_NM: f64 = 0.05;
const MARGIN_NM: f64 = 0.02;
/// A board ending this near the goal ends on it, nm.
const THERE_NM: f64 = 0.02;
/// A part of a leg shorter than this is not kept by itself, nm.
const SLIVER_NM: f64 = 0.05;
/// Candidates in the first call of the exact check.
const FIRST_ASKED: usize = 3;

/// The least a boat sails between two tacks or gybes, nm.
pub(crate) fn least_board_nm(motion: &Motion, made: &Made) -> f64 {
    let turn_s = motion.turn_s(made.twa_deg);
    LEAST_NM.max(TURN_PART * made.stw_kn * turn_s / 3600.0)
}

/// How far the boat has sailed since its last tack or gybe.
#[derive(Clone, Copy)]
pub(crate) struct SinceTurn(f64);

impl SinceTurn {
    /// Before the first turn, and after a stretch under motor or at anchor.
    pub const NONE: SinceTurn = SinceTurn(f64::INFINITY);

    /// Sail on from `from` to `to`, on `was` before and `now` after. False:
    /// it turns sooner after the last turn than a boat can.
    pub fn sail(
        &mut self,
        motion: &Motion,
        (from, to): (LatLon, LatLon),
        depart_ms: i64,
        was: Helm,
        now: Helm,
    ) -> bool {
        let side = |h: Helm| h.twa_deg.map_or(0.0, f64::signum);
        let mut apart = true;
        if side(was) * side(now) < 0.0 {
            let least_nm = motion
                .look(from, depart_ms)
                .and_then(|sea| motion.hold(&sea, gc_inverse(from, to).0, was))
                .map_or(LEAST_NM, |made| least_board_nm(motion, &made));
            // (the wind is not the same at both ends of a board)
            apart = self.0 >= 0.9 * least_nm;
            self.0 = 0.0;
        }
        self.0 += gc_distance_nm(from, to);
        apart
    }
}

/// A route made sailable, or the stretch that cannot be.
#[derive(Clone, Debug, PartialEq)]
pub enum Mended {
    Route(Vec<LatLon>),
    /// Sailable this far, and then the forecast ends. (The last leg may need
    /// to be cut.)
    Cut(Vec<LatLon>),
    Shut {
        from: LatLon,
        to: LatLon,
    },
}

/// One set of boards.
pub(crate) struct Boards {
    /// Where each board ends; the last is the goal.
    pub points: Vec<LatLon>,
    /// The parts the proof will check.
    pub legs: Vec<Segment>,
    pub time_ms: i64,
    pub helm: Helm,
}

/// Where the boards have got to.
struct Way<'a, 'm, 'c> {
    motion: &'a Motion<'m>,
    chart: &'a mut Chart<'c>,
    at: LatLon,
    out: Boards,
}

impl Way<'_, '_, '_> {
    fn open(&mut self, to: LatLon) -> bool {
        !matches!(self.chart.leg(self.at, to, true), LegSays::Shut { .. })
    }

    /// Sail on to `to`, if the wind lets the boat.
    fn go(&mut self, to: LatLon) -> bool {
        let Ok(leg) = sail(self.motion, self.at, to, self.out.time_ms, self.out.helm) else {
            return false;
        };
        let mut from = self.at;
        for &(end, _) in &leg.parts {
            self.out.legs.push(Segment { from, to: end });
            from = end;
        }
        (self.out.time_ms, self.out.helm) = (leg.time_ms, leg.helm);
        self.out.points.push(to);
        self.at = to;
        true
    }

    /// How far on `course` the chart lets a board of `len` go.
    fn reach(&mut self, course: f64, len: f64) -> f64 {
        let at = self.at;
        if self.open(gc_destination(at, course, len)) {
            return len;
        }
        let (mut low, mut high) = (0.0, len);
        while high - low > 0.01 {
            let mid = (low + high) / 2.0;
            if self.open(gc_destination(at, course, mid)) {
                low = mid;
            } else {
                high = mid;
            }
        }
        low - MARGIN_NM
    }
}

/// A little before `at`, where the wind turned: a leg right up to it may be
/// left, by rounding, with a last few metres that can't be held. (Not by
/// bearing and distance: to and fro they differ by 0.3 %.)
fn just_short(from: LatLon, at: LatLon) -> LatLon {
    const PART: f64 = 0.98;
    let east = (at.lon_deg - from.lon_deg + 180.0).rem_euclid(360.0) - 180.0;
    wrapped(LatLon {
        lat_deg: from.lat_deg + PART * (at.lat_deg - from.lat_deg),
        lon_deg: from.lon_deg + PART * east,
    })
}

/// Boards from `from` to `to`, the first with the wind on starboard or not.
#[allow(clippy::too_many_arguments)]
fn boards(
    from: LatLon,
    to: LatLon,
    depart_ms: i64,
    helm: Helm,
    motion: &Motion,
    chart: &mut Chart,
    equal: Option<u32>,
    mut starboard: bool,
) -> Option<Boards> {
    let mut left = equal.unwrap_or(1);
    let mut way = Way {
        motion,
        chart,
        at: from,
        out: Boards {
            points: Vec::new(),
            legs: Vec::new(),
            time_ms: depart_ms,
            helm,
        },
    };
    let most = equal.map_or(MOST_BOARDS, |n| 2 * n as usize + 6);
    let mut flips = 0;
    for _ in 0..most {
        // the goal itself, but never as the first board: that is the line
        // that was given
        if !way.out.points.is_empty() && way.open(to) && way.go(to) {
            return Some(way.out);
        }
        let (bearing, distance) = gc_inverse(way.at, to);
        let sea = motion.look(way.at, way.out.time_ms).ok()?;
        let off = (bearing - sea.twd_deg + 180.0).rem_euclid(360.0) - 180.0;
        let toward = if off.abs() < 90.0 {
            sea.twd_deg
        } else {
            sea.twd_deg + 180.0
        };
        // in light wind a boat with a motor goes straight on, until the wind
        // is good again
        let motored = motion
            .hold(&sea, bearing, way.out.helm)
            .is_ok_and(|m| m.motor);
        let mut least_nm = LEAST_NM;
        let (u, x) = if motored {
            (bearing, distance)
        } else {
            let made = motion.best_vmg(&sea, toward, starboard)?;
            least_nm = least_board_nm(motion, &made);
            let u = made.cog_deg;
            let v = motion.best_vmg(&sea, toward, !starboard)?.cog_deg;
            // the way left is x along this board and y along the other
            let (b, ur, vr) = (bearing.to_radians(), u.to_radians(), v.to_radians());
            let det = sin(ur) * cos(vr) - sin(vr) * cos(ur);
            if det.is_nan() || det.abs() < 1e-3 {
                return None;
            }
            (u, distance * (sin(b) * cos(vr) - sin(vr) * cos(b)) / det)
        };
        let (len, least) = match equal {
            _ if motored => (x, least_nm),
            Some(_) => (x / f64::from(left.div_ceil(2).max(1)), least_nm),
            None if x >= LEAST_REACH_NM => (way.reach(u, x), least_nm.max(LEAST_REACH_NM)),
            None => (x, least_nm.max(LEAST_REACH_NM)),
        };
        if len.is_nan() || len < least {
            // nothing to gain on this tack: take the other
            flips += 1;
            if flips > 1 {
                return None;
            }
        } else {
            flips = 0;
            let mut end = wrapped(gc_destination(way.at, u, len));
            // (a shorter leg is cut into other slices, and may end sooner yet)
            for _ in 0..8 {
                let Err(stuck) = sail(motion, way.at, end, way.out.time_ms, way.out.helm) else {
                    break;
                };
                // the wind moved: the board ends where it can't be held
                if !stuck.tackable || gc_distance_nm(way.at, stuck.at) < least_nm {
                    return None;
                }
                end = just_short(way.at, stuck.at);
            }
            let there =
                end != to && gc_distance_nm(end, to) < THERE_NM && way.open(to) && way.go(to);
            if there {
                return Some(way.out);
            }
            if !way.open(end) || !way.go(end) {
                return None;
            }
            if end == to {
                return Some(way.out);
            }
            if motored {
                continue;
            }
        }
        starboard = !starboard;
        left = left.saturating_sub(1).max(1);
    }
    None
}

/// The soonest set of boards whose every leg the charts pass.
pub(crate) fn best_boards(
    from: LatLon,
    to: LatLon,
    depart_ms: i64,
    helm: Helm,
    motion: &Motion,
    chart: &mut Chart,
) -> Result<Option<Boards>, Stop> {
    let (from, to) = (wrapped(from), wrapped(to));
    // a power boat goes where it likes: it never tacks
    if motion.motors() || gc_distance_nm(from, to).is_nan() || gc_distance_nm(from, to) < THERE_NM {
        return Ok(None);
    }
    let mut found: Vec<Boards> = Vec::new();
    for equal in SCHEMES {
        for starboard in [true, false] {
            found.extend(boards(
                from, to, depart_ms, helm, motion, chart, equal, starboard,
            ));
        }
    }
    found.sort_by_key(|b| (b.time_ms, b.points.len()));
    if !chart.active() {
        return Ok(found.into_iter().next());
    }
    // many sets in one call: each call is dear
    while !found.is_empty() {
        let n = found.len().min(FIRST_ASKED);
        let asked: Vec<Boards> = found.drain(..n).collect();
        let legs: Vec<Segment> = asked.iter().flat_map(|b| b.legs.iter().copied()).collect();
        let answers = chart.exact(&legs)?;
        let mut answers = answers.iter();
        let unknown_ok = !chart.avoid_unknown();
        for set in asked {
            // (every answer of this set is taken, clear or not)
            let bad = answers
                .by_ref()
                .take(set.legs.len())
                .filter(|a| {
                    !(a.class == SegmentClass::Clear
                        || (a.class == SegmentClass::Unknown && unknown_ok))
                })
                .count();
            if bad == 0 {
                return Ok(Some(set));
            }
        }
    }
    Ok(None)
}

/// Tacks or gybes from `from` to `to`, leaving at `depart_ms` on `helm`: two
/// boards or more, each passed by the exact check. `None` when no set is;
/// never the line itself.
pub fn tack(
    from: LatLon,
    to: LatLon,
    depart_ms: i64,
    helm: Helm,
    motion: &Motion,
    chart: &mut Chart,
) -> Result<Option<Track>, Stop> {
    let set = best_boards(from, to, depart_ms, helm, motion, chart)?;
    Ok(set.map(|set| {
        let mut points = vec![wrapped(from)];
        points.extend(set.points);
        Track {
            waits: Vec::new(),
            points,
            depart_ms,
            arrival_ms: set.time_ms,
            cost_s: set.time_ms.saturating_sub(depart_ms) as f64 / 1000.0,
        }
    }))
}

/// `route` with every leg the boat cannot hold, sailed at its time, turned
/// into tacks or gybes.
pub fn mend(
    route: &[LatLon],
    depart_ms: i64,
    motion: &Motion,
    chart: &mut Chart,
) -> Result<Mended, Stop> {
    mend_watched(route, depart_ms, motion, chart, &mut || Ok(()))
}

/// [`mend`], asking `go_on` before each leg.
pub(crate) fn mend_watched(
    route: &[LatLon],
    depart_ms: i64,
    motion: &Motion,
    chart: &mut Chart,
    go_on: &mut dyn FnMut() -> Result<(), Stop>,
) -> Result<Mended, Stop> {
    Ok(match mended(route, depart_ms, motion, chart, go_on)? {
        Mended::Route(points) => Mended::Route(steady(points, depart_ms, motion, chart)?),
        Mended::Cut(points) => Mended::Cut(steady(points, depart_ms, motion, chart)?),
        shut => shut,
    })
}

/// `points` without the short boards between two turns that are left where
/// tacks meet the next leg: the leg starts a point or two sooner. One that
/// can't be left out stays, for the proof to refuse.
fn steady(
    points: Vec<LatLon>,
    depart_ms: i64,
    motion: &Motion,
    chart: &mut Chart,
) -> Result<Vec<LatLon>, Stop> {
    let Some(&first) = points.first() else {
        return Ok(points);
    };
    // each point kept, and how the boat leaves it
    let mut kept = vec![(first, depart_ms, NO_HELM, SinceTurn::NONE)];
    let on = |(at, time_ms, helm, mut since): (LatLon, i64, Helm, SinceTurn), to| {
        let leg = sail(motion, at, to, time_ms, helm).ok()?;
        let apart = since.sail(motion, (at, to), time_ms, helm, leg.helm);
        Some(((to, leg.time_ms, leg.helm, since), apart))
    };
    for (k, &to) in points.iter().enumerate().skip(1) {
        let Some((mut next, apart)) = on(kept[kept.len() - 1], to) else {
            // (as far as the forecast goes)
            return Ok(kept
                .iter()
                .map(|s| s.0)
                .chain(points[k..].iter().copied())
                .collect());
        };
        if !apart {
            for keep in (1..kept.len()).rev().take(2) {
                let from = kept[keep - 1];
                let Some((sooner, true)) = on(from, to) else {
                    continue;
                };
                let leg = Segment { from: from.0, to };
                let clear = !chart.active()
                    || chart.exact(&[leg])?.iter().all(|a| {
                        a.class == SegmentClass::Clear
                            || (a.class == SegmentClass::Unknown && !chart.avoid_unknown())
                    });
                if clear {
                    kept.truncate(keep);
                    next = sooner;
                    break;
                }
            }
        }
        kept.push(next);
    }
    Ok(kept.iter().map(|s| s.0).collect())
}

fn mended(
    route: &[LatLon],
    depart_ms: i64,
    motion: &Motion,
    chart: &mut Chart,
    go_on: &mut dyn FnMut() -> Result<(), Stop>,
) -> Result<Mended, Stop> {
    let Some(&first) = route.first() else {
        return Ok(Mended::Route(Vec::new()));
    };
    let mut out = vec![wrapped(first)];
    let (mut time_ms, mut helm) = (depart_ms, NO_HELM);
    let last = route.len() - 1;
    let covered_ms = last_covered_ms(motion, depart_ms);
    // upwind a boat makes good about half its speed
    let ms_per_nm = 3.6e6 / (0.5 * motion.top_speed_kn()).max(1.0);
    let later = |t: i64, a, b| t.saturating_add((gc_distance_nm(a, b) * ms_per_nm) as i64);
    let mut k = 1;
    while k <= last {
        go_on()?;
        let at = out[out.len() - 1];
        let to = wrapped(route[k]);
        let stuck = match sail(motion, at, to, time_ms, helm) {
            Ok(leg) => {
                out.push(to);
                (time_ms, helm) = (leg.time_ms, leg.helm);
                k += 1;
                continue;
            }
            Err(stuck) => stuck,
        };
        let shut = Mended::Shut { from: at, to };
        if !stuck.tackable {
            // (a limit is not the forecast's end, even close to it)
            let ends = matches!(stuck.why, None | Some(Refusal::NoWind));
            return Ok(if ends && later(time_ms, at, to) > covered_ms {
                out.push(to);
                Mended::Cut(out)
            } else {
                shut
            });
        }
        // keep the part before the wind turned
        let mut from = at;
        let turned = just_short(at, stuck.at);
        if gc_distance_nm(at, turned) > SLIVER_NM
            && gc_distance_nm(turned, to) > SLIVER_NM
            && let Ok(leg) = sail(motion, at, turned, time_ms, helm)
        {
            out.push(turned);
            from = turned;
            (time_ms, helm) = (leg.time_ms, leg.helm);
        }
        // the legs after it that can't be held either are one stretch
        let mut far = k;
        let mut when = later(time_ms, from, to);
        while far < last {
            let (a, b) = (wrapped(route[far]), wrapped(route[far + 1]));
            if sail(motion, a, b, when, helm).is_ok() {
                break;
            }
            when = later(when, a, b);
            far += 1;
        }
        // its far end, else half way and so on, else a little beyond
        let mut ends = vec![far];
        let mut end = far;
        while end > k {
            end = k + (end - k) / 2;
            ends.push(end);
        }
        ends.extend(far + 1..=last.min(far + 3));
        let mut tacked = None;
        for end in ends {
            go_on()?;
            let goal = wrapped(route[end]);
            if let Some(set) = best_boards(from, goal, time_ms, helm, motion, chart)? {
                tacked = Some((end, set));
                break;
            }
        }
        let Some((end, set)) = tacked else {
            return Ok(if later(time_ms, from, to) > covered_ms {
                Mended::Cut(out)
            } else {
                shut
            });
        };
        out.extend(set.points);
        (time_ms, helm) = (set.time_ms, set.helm);
        k = end + 1;
    }
    Ok(Mended::Route(out))
}
