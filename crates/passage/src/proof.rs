// SPDX-License-Identifier: GPL-3.0-or-later
//! The last pass, and the only way to a found route: the very legs that will
//! be shown are sailed in 5-minute slices and then checked by the charts.

use crate::{Chart, Stop};
use isochrone::geo::{LatLon, gc_destination, gc_inverse};
use isochrone::hazards::{Segment, SegmentClass};
use isochrone::motion::{Helm, LegEnd, Motion, Sailed};
use isochrone::weather::Coverage;

/// No two points of a route are farther apart in time than this, ms.
const LONGEST_MS: i64 = 3_600_000;
const SLICE_S: f64 = 300.0;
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

    /// Did the charts check it? `false` only where they check nothing.
    pub fn checked(&self) -> bool {
        self.checked
    }
}

/// Why a route is not [`Proved`].
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Unproved {
    /// The charts do not call the leg `from → to` clear.
    Chart {
        at: LatLon,
        class: SegmentClass,
        leg: usize,
        from: LatLon,
        to: LatLon,
    },
    /// The boat cannot sail it: the wind, a limit or the forecast.
    NotSailable {
        at: LatLon,
        leg: usize,
    },
    Stop(Stop),
}

fn wrapped(p: LatLon) -> LatLon {
    let mut lon = p.lon_deg;
    if !(-180.0..=180.0).contains(&lon) {
        lon = (lon + 180.0).rem_euclid(360.0) - 180.0;
    }
    LatLon {
        lat_deg: p.lat_deg,
        lon_deg: lon,
    }
}

/// Sail `points` leaving at `depart_ms`, cutting legs longer than an hour,
/// and have the charts check the legs that come of it.
pub fn prove(
    points: &[LatLon],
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
    let mut helm = Helm {
        twa_deg: None,
        polar: None,
    };
    // the points still to sail to, the next one last
    let mut ahead: Vec<LatLon> = points[1..].iter().rev().map(|&p| wrapped(p)).collect();
    while let Some(&to) = ahead.last() {
        let leg = legs.len();
        let from = out[leg];
        if leg + ahead.len() > MOST_LEGS || motion.covers(time_ms) != Coverage::Covered {
            return Err(bad(from, leg));
        }
        let sailed = match motion.leg(from, to, time_ms, SLICE_S, helm) {
            LegEnd::Done(sailed) => sailed,
            LegEnd::Turned { at, .. } => return Err(bad(at, leg)),
            LegEnd::Refused(_) => return Err(bad(from, leg)),
        };
        let took_ms = sailed.arrival_ms.saturating_sub(time_ms);
        if took_ms > LONGEST_MS {
            // equal parts of the same great circle, sailed afresh
            let (bearing, distance) = gc_inverse(from, to);
            let parts = (took_ms / LONGEST_MS + 1).min(MOST_LEGS as i64) as u32;
            let first = wrapped(gc_destination(from, bearing, distance / f64::from(parts)));
            if first == from || first == to {
                return Err(bad(from, leg));
            }
            ahead.push(first);
            continue;
        }
        if motion.covers(sailed.arrival_ms) != Coverage::Covered {
            return Err(bad(from, leg));
        }
        ahead.pop();
        out.push(to);
        legs.push(ProvedLeg {
            depart_ms: time_ms,
            sailed,
            helm,
            depth_unchecked: false,
        });
        time_ms = sailed.arrival_ms;
        helm = sailed.end;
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
                        return Err(Unproved::Chart {
                            at: answer.first_failure.unwrap_or(segment.from),
                            class,
                            leg,
                            from: segment.from,
                            to: segment.to,
                        });
                    }
                }
            }
        }
    }
    Ok(Proved {
        points: out,
        legs,
        checked,
    })
}
