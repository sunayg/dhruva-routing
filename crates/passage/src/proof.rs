// SPDX-License-Identifier: GPL-3.0-or-later
//! The last pass, and the only way to a found route: the very legs that will
//! be shown are sailed in 5-minute slices and then checked by the charts.

use crate::anchor::{Wait, leaves};
use crate::tacks::SinceTurn;
use crate::{Chart, Stop};
use isochrone::geo::{LatLon, gc_destination, gc_distance_nm, gc_inverse};
use isochrone::hazards::{Segment, SegmentClass};
use isochrone::motion::{Helm, LegEnd, Motion, Refusal, Sailed};
use isochrone::weather::Coverage;

/// No two points of a route are farther apart in time than this, ms.
const LONGEST_MS: i64 = 3_600_000;
const SLICE_S: f64 = 300.0;
/// The weather of a wait is looked at this often, ms.
const LOOK_MS: i64 = 900_000;
/// Legs in one call of the charts.
const BATCH: usize = 10_000;
/// No route has more legs than this.
const MOST_LEGS: usize = 50_000;

/// A route whose every leg was sailed and checked. Only [`prove`] makes one.
#[derive(Debug)]
pub struct Proved {
    points: Vec<LatLon>,
    legs: Vec<ProvedLeg>,
    checked: bool,
    depart_ms: i64,
    waits: Vec<Wait>,
    wait_seas: WaitSeas,
}

/// The weather of the waits.
#[derive(Clone, Copy, Debug, Default)]
pub(crate) struct WaitSeas {
    /// The most wind, kn, and when.
    pub top_wind: Option<(f64, i64)>,
    pub max_hs_m: Option<f64>,
    pub waves_missing: bool,
}

/// One leg of a [`Proved`] route.
#[derive(Clone, Copy, Debug)]
pub struct ProvedLeg {
    pub depart_ms: i64,
    pub sailed: Sailed,
    /// What the boat was sailing on when the leg began.
    pub helm: Helm,
    /// Kept although its depth could not be checked.
    pub depth_unchecked: bool,
}

impl Proved {
    /// The points as they were checked, longitudes −180…180.
    pub fn points(&self) -> &[LatLon] {
        &self.points
    }

    /// One for each pair of [`Proved::points`].
    pub fn legs(&self) -> &[ProvedLeg] {
        &self.legs
    }

    pub fn arrival_ms(&self) -> i64 {
        // `prove` gives no route without a leg
        self.legs.last().map_or(0, |l| l.sailed.arrival_ms)
    }

    /// Where it lies at anchor: at a point of [`Proved::points`], until the
    /// leg from it starts.
    pub fn waits(&self) -> &[Wait] {
        &self.waits
    }

    pub(crate) fn depart_ms(&self) -> i64 {
        self.depart_ms
    }

    pub(crate) fn wait_seas(&self) -> WaitSeas {
        self.wait_seas
    }

    /// Did the charts check it? `false` only where they check nothing.
    pub fn checked(&self) -> bool {
        self.checked
    }
}

/// Why a route is not [`Proved`].
#[derive(Clone, Debug, PartialEq)]
pub enum Unproved {
    /// The charts do not call the leg `from → to` clear.
    Chart {
        at: LatLon,
        class: SegmentClass,
        leg: usize,
        from: LatLon,
        to: LatLon,
        /// Where every other leg the charts refuse fails.
        others: Vec<LatLon>,
    },
    /// The boat cannot sail it: the wind, a limit or the forecast.
    NotSailable {
        at: LatLon,
        leg: usize,
    },
    /// No wait here: the water, or the weather of that time.
    NoAnchor {
        at: LatLon,
    },
    Stop(Stop),
}

/// A short board between two turns is left here and there where tacks meet
/// the next leg, and the sailor leaves it out. Two within this, nm, are a
/// zigzag round the limits on the angle to the wind.
const ODD_NM: f64 = 1.0;

pub(crate) fn wrapped(p: LatLon) -> LatLon {
    let mut lon = p.lon_deg;
    if !(-180.0..=180.0).contains(&lon) {
        lon = (lon + 180.0).rem_euclid(360.0) - 180.0;
    }
    LatLon {
        lat_deg: p.lat_deg,
        lon_deg: lon,
    }
}

pub(crate) const NO_HELM: Helm = Helm {
    twa_deg: None,
    polar: None,
};

/// One drawn leg as it is sailed: in parts of an hour at most.
pub(crate) struct Leg {
    /// Where each part ends, and how it is sailed.
    pub parts: Vec<(LatLon, ProvedLeg)>,
    pub time_ms: i64,
    pub helm: Helm,
}

/// A drawn leg that cannot be sailed.
pub(crate) struct Stuck {
    /// From here on.
    pub at: LatLon,
    /// The wind is on the nose or dead astern: tacks or gybes may do it.
    pub tackable: bool,
    /// Parts sailed before it.
    pub done: usize,
    /// What refused it; `None`: the forecast ends, or it is too long.
    pub why: Option<Refusal>,
}

/// Sail the leg `from → to` as [`prove`] does.
pub(crate) fn sail(
    motion: &Motion,
    from: LatLon,
    to: LatLon,
    depart_ms: i64,
    helm: Helm,
) -> Result<Leg, Stuck> {
    let mut leg = Leg {
        parts: Vec::new(),
        time_ms: depart_ms,
        helm,
    };
    let mut from = from;
    // the points still to sail to, the next one last
    let mut ahead = vec![to];
    while let Some(&to) = ahead.last() {
        let done = leg.parts.len();
        let stuck = |at, tackable, why| Stuck {
            at,
            tackable,
            done,
            why,
        };
        let time_ms = leg.time_ms;
        if done + ahead.len() > MOST_LEGS || motion.covers(time_ms) != Coverage::Covered {
            return Err(stuck(from, false, None));
        }
        let sailed = match motion.leg(from, to, time_ms, SLICE_S, leg.helm) {
            LegEnd::Done(sailed) => sailed,
            LegEnd::Turned { at, .. } => return Err(stuck(at, true, None)),
            LegEnd::Refused(why) => {
                let tackable = matches!(why, Refusal::OutsideRange | Refusal::NoSpeed);
                return Err(stuck(from, tackable, Some(why)));
            }
        };
        let took_ms = sailed.arrival_ms.saturating_sub(time_ms);
        if took_ms > LONGEST_MS {
            // equal parts of the same great circle, sailed afresh
            let (bearing, distance) = gc_inverse(from, to);
            let parts = (took_ms / LONGEST_MS + 1).min(MOST_LEGS as i64) as u32;
            let first = wrapped(gc_destination(from, bearing, distance / f64::from(parts)));
            if first == from || first == to {
                return Err(stuck(from, false, None));
            }
            ahead.push(first);
            continue;
        }
        if motion.covers(sailed.arrival_ms) != Coverage::Covered {
            return Err(stuck(from, false, None));
        }
        ahead.pop();
        let proved = ProvedLeg {
            depart_ms: time_ms,
            sailed,
            helm: leg.helm,
            depth_unchecked: false,
        };
        leg.parts.push((to, proved));
        (leg.time_ms, leg.helm) = (sailed.arrival_ms, sailed.end);
        from = to;
    }
    Ok(leg)
}

/// When `route` arrives, sailed as the proof sails it; `None` if it can't.
/// Asks `go_on` before each leg.
pub(crate) fn arrival_watched(
    motion: &Motion,
    route: &[LatLon],
    depart_ms: i64,
    go_on: &mut dyn FnMut() -> Result<(), Stop>,
) -> Result<Option<i64>, Stop> {
    let (mut time_ms, mut helm) = (depart_ms, NO_HELM);
    for w in route.windows(2) {
        go_on()?;
        let Ok(leg) = sail(motion, wrapped(w[0]), wrapped(w[1]), time_ms, helm) else {
            return Ok(None);
        };
        (time_ms, helm) = (leg.time_ms, leg.helm);
    }
    Ok(Some(time_ms))
}

/// May the boat lie at `at` from `from_ms` to `to_ms`, as far as the weather
/// goes?
fn lie(
    motion: &Motion,
    at: LatLon,
    (from_ms, to_ms): (i64, i64),
    seas: &mut WaitSeas,
) -> Result<(), Unproved> {
    let mut t = from_ms;
    loop {
        if motion.covers(t) != Coverage::Covered {
            return Err(Unproved::NoAnchor { at });
        }
        let sea = match motion.look(at, t) {
            Ok(sea) if !sea.over => sea,
            _ => return Err(Unproved::NoAnchor { at }),
        };
        if seas.top_wind.is_none_or(|(kn, _)| sea.tws_kn > kn) {
            seas.top_wind = Some((sea.tws_kn, t));
        }
        match sea.hs_m {
            Some(h) => seas.max_hs_m = Some(seas.max_hs_m.map_or(h, |m| m.max(h))),
            None => seas.waves_missing = true,
        }
        if t >= to_ms {
            return Ok(());
        }
        t = t.saturating_add(LOOK_MS).min(to_ms);
    }
}

/// Sail `points` leaving at `depart_ms`, cutting legs longer than an hour,
/// and have the charts check the legs that come of it. Tacks or gybes
/// closer together than a boat can make them are refused, but for one pair
/// in [`ODD_NM`].
pub fn prove(
    points: &[LatLon],
    depart_ms: i64,
    motion: &Motion,
    chart: &mut Chart,
) -> Result<Proved, Unproved> {
    prove_with(points, &[], None, depart_ms, motion, chart)
}

/// [`prove`], with waits at anchor at some of `points`, in water no deeper
/// than `deepest_m`. A wait under half an hour, or at the last point, is none.
pub fn prove_with(
    points: &[LatLon],
    waits: &[Wait],
    deepest_m: Option<f64>,
    depart_ms: i64,
    motion: &Motion,
    chart: &mut Chart,
) -> Result<Proved, Unproved> {
    let nowhere = LatLon {
        lat_deg: f64::NAN,
        lon_deg: f64::NAN,
    };
    let bad = |at, leg| Unproved::NotSailable { at, leg };
    if points.len() < 2
        || points
            .iter()
            .any(|p| !(p.lat_deg.abs() <= 90.0 && p.lon_deg.is_finite()))
    {
        return Err(bad(points.first().copied().unwrap_or(nowhere), 0));
    }
    let mut out = vec![wrapped(points[0])];
    let mut legs: Vec<ProvedLeg> = Vec::new();
    let mut time_ms = depart_ms;
    let mut helm = NO_HELM;
    let mut since = SinceTurn::NONE;
    let mut odd_nm = f64::INFINITY;
    let mut stays = Vec::new();
    let mut wait_seas = WaitSeas::default();
    for (i, &to) in points.iter().enumerate().skip(1) {
        let from = out[out.len() - 1];
        if let Some(leave_ms) = leaves(waits, i - 1, time_ms) {
            lie(motion, from, (time_ms, leave_ms), &mut wait_seas)?;
            let held = match deepest_m {
                Some(m) => chart.anchorage(from, m).map_err(Unproved::Stop)?,
                None => false,
            };
            if !held {
                return Err(Unproved::NoAnchor { at: from });
            }
            stays.push(Wait {
                point: out.len() - 1,
                leave_ms,
            });
            (time_ms, helm) = (leave_ms, NO_HELM);
            since = SinceTurn::NONE;
        }
        let sailed = sail(motion, from, wrapped(to), time_ms, helm)
            .map_err(|stuck| bad(stuck.at, legs.len() + stuck.done))?;
        if legs.len() + sailed.parts.len() > MOST_LEGS {
            return Err(bad(from, legs.len()));
        }
        for (end, leg) in sailed.parts {
            let at = out[out.len() - 1];
            if leg.sailed.motor_s > 0.0 {
                since = SinceTurn::NONE;
            } else if !since.sail(motion, (at, end), leg.depart_ms, leg.helm, leg.sailed.end) {
                if odd_nm < ODD_NM {
                    return Err(bad(at, legs.len()));
                }
                odd_nm = 0.0;
            }
            odd_nm += gc_distance_nm(at, end);
            out.push(end);
            legs.push(leg);
        }
        (time_ms, helm) = (sailed.time_ms, sailed.helm);
    }

    let checked = chart.active();
    if checked {
        let segments: Vec<Segment> = out
            .windows(2)
            .map(|w| Segment {
                from: w[0],
                to: w[1],
            })
            .collect();
        let mut failed: Option<Unproved> = None;
        for (n, batch) in segments.chunks(BATCH).enumerate() {
            let answers = chart.exact(batch).map_err(Unproved::Stop)?;
            for (k, (answer, segment)) in answers.iter().zip(batch).enumerate() {
                let leg = n * BATCH + k;
                match answer.class {
                    SegmentClass::Clear => {}
                    SegmentClass::Unknown if !chart.avoid_unknown() => {
                        legs[leg].depth_unchecked = true;
                    }
                    class => {
                        let at = answer.first_failure.unwrap_or(segment.from);
                        match &mut failed {
                            Some(Unproved::Chart { others, .. }) => others.push(at),
                            _ => {
                                failed = Some(Unproved::Chart {
                                    at,
                                    class,
                                    leg,
                                    from: segment.from,
                                    to: segment.to,
                                    others: Vec::new(),
                                });
                            }
                        }
                    }
                }
            }
        }
        if let Some(failed) = failed {
            return Err(failed);
        }
    }
    Ok(Proved {
        points: out,
        legs,
        checked,
        depart_ms,
        waits: stays,
        wait_seas,
    })
}
