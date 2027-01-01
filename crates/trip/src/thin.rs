// SPDX-License-Identifier: GPL-3.0-or-later
// Written for Dhruva (design routing-plugin §8.4, §8.5); no upstream code.

//! Thinning: the isochrones of finished legs, and the draft route.

use crate::gate::{Frame, norm};
use crate::sun::day_of;
use crate::{Draft, DraftKind, DraftPoint, LegResult, PointKind, Trip, TripPoint};
use isochrone::geo::{LatLon, gc_bearing_deg, gc_distance_nm};
use isochrone::hazards::{CheckOptions, Hazards, Segment, SegmentClass};
use isochrone::result::{Isochrone, Ring};
use std::collections::BTreeSet;

/// Points kept in each isochrone of a finished leg.
pub const MAX_ISOCHRONE_POINTS: usize = 500;
/// The draft keeps a point at least this often.
pub const MAX_GAP_MS: i64 = 6 * 3_600_000;
/// …and at every course change over this many degrees.
pub const COURSE_CHANGE_DEG: f64 = 10.0;
/// The most the plugin's note may hold, characters.
pub const NOTE_MAX_CHARS: usize = 300;

fn thin_ring(r: &Ring, keep: usize) -> Ring {
    let n = r.points.len();
    if n <= keep || keep == 0 {
        return r.clone();
    }
    let idx: Vec<usize> = (0..keep).map(|j| j * n / keep).collect();
    Ring {
        inverted: r.inverted,
        parent: r.parent,
        points: idx.iter().map(|&i| r.points[i]).collect(),
        nodes: idx
            .iter()
            .map(|&i| r.nodes.get(i).copied().unwrap_or(0))
            .collect(),
    }
}

/// An isochrone with at most `max_points` points in all its rings. Rings
/// keep their order, flags and parents; each keeps its share (at least 3
/// points, or all it had if fewer), taken evenly along the ring. If there
/// are so many rings that the minimum alone is over the cap, the last rings
/// (holes after their ring, so parents stay valid) are dropped.
pub fn thin_isochrone(iso: &Isochrone, max_points: usize) -> Isochrone {
    let total: usize = iso.rings.iter().map(|r| r.points.len()).sum();
    if total <= max_points {
        return iso.clone();
    }
    // every ring keeps up to 3 points; the rest of the cap is shared by
    // how many more points each ring has
    let mins: Vec<usize> = iso.rings.iter().map(|r| r.points.len().min(3)).collect();
    let min_sum: usize = mins.iter().sum();
    let spare = max_points.saturating_sub(min_sum) as u128;
    let extra_total: u128 = (total - min_sum) as u128;
    let mut rings: Vec<Ring> = iso
        .rings
        .iter()
        .zip(&mins)
        .map(|(r, &m)| {
            let extra = (r.points.len() - m) as u128;
            let share = m + (spare * extra / extra_total.max(1)) as usize;
            thin_ring(r, share)
        })
        .collect();
    let mut sum: usize = rings.iter().map(|r| r.points.len()).sum();
    while sum > max_points {
        match rings.pop() {
            Some(r) => sum -= r.points.len(),
            None => break,
        }
    }
    Isochrone {
        time_ms: iso.time_ms,
        delta_s: iso.delta_s,
        rings,
    }
}

/// What the held figures of an isochrone cost, bytes, by fixed constants
/// (so host and wasm agree): a point and its node number, and a ring.
pub fn isochrone_bytes(iso: &Isochrone) -> u64 {
    iso.rings
        .iter()
        .map(|r| 64 + r.points.len() as u64 * 24)
        .sum::<u64>()
        + 32
}

/// One point of a route to thin.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ThinPoint {
    pub at: LatLon,
    pub time_ms: i64,
    /// Always kept (the first and last points, stops, via points).
    pub forced: bool,
}

fn angle_diff_deg(a: f64, b: f64) -> f64 {
    ((a - b + 540.0).rem_euclid(360.0) - 180.0).abs()
}

fn course(a: LatLon, b: LatLon) -> Option<f64> {
    if gc_distance_nm(a, b) < 1e-6 {
        None
    } else {
        Some(gc_bearing_deg(a, b))
    }
}

/// The indexes to keep: forced points, the first and last, and a point
/// wherever the course out of it differs by more than 10° from the course
/// of the stretch since the last kept point, or 6 h have passed since it.
/// Comparing with the stretch (not the last leg) adds up slow curves.
pub fn thin_route(p: &[ThinPoint]) -> Vec<usize> {
    let n = p.len();
    if n == 0 {
        return Vec::new();
    }
    let mut keep = vec![0usize];
    let mut last = 0usize;
    let mut reference: Option<f64> = None;
    for i in 1..n {
        if i == n - 1 || p[i].forced {
            keep.push(i);
            last = i;
            reference = None;
            continue;
        }
        let out = course(p[i].at, p[i + 1].at);
        if reference.is_none() {
            reference = course(p[last].at, p[last + 1].at);
        }
        let turn = match (out, reference) {
            (Some(o), Some(r)) => angle_diff_deg(o, r) > COURSE_CHANGE_DEG,
            _ => false,
        };
        if turn || p[i].time_ms - p[last].time_ms >= MAX_GAP_MS {
            keep.push(i);
            last = i;
            reference = None;
        }
    }
    keep
}

/// How far, nm, the points between `a` and `b` stray from the chord `a → b`
/// (flat plane at `a`), and the index of the one that strays most.
fn stray(p: &[ThinPoint], a: usize, b: usize) -> (f64, usize) {
    let f = Frame::new(p[a].at);
    let (cx, cy) = f.xy(p[b].at);
    let len = norm(cx, cy);
    let mut best = (0.0f64, (a + b) / 2);
    for (k, q) in p.iter().enumerate().take(b).skip(a + 1) {
        let (x, y) = f.xy(q.at);
        let along = if len > 0.0 {
            (x * cx + y * cy) / len
        } else {
            0.0
        };
        let d = if len <= 0.0 || along < 0.0 {
            norm(x, y)
        } else if along > len {
            norm(x - cx, y - cy)
        } else {
            ((x * cy - y * cx) / len).abs()
        };
        if d > best.0 {
            best = (d, k);
        }
    }
    best
}

/// [`thin_route`], made safe: a point is also kept wherever the chord
/// between the kept points strays more than `tolerance_nm` from the points
/// dropped (so a slow drift cannot cut a corner), and every chord is then
/// checked with the hazards (circles included); one that touches land or
/// shallows, or is worse than the worst of the legs it replaces (uncharted
/// over charted), gets the dropped point that strays most added back, until
/// it passes or has no points left to add. Never gives a chord the hazards
/// refuse unless the route's own segment was refused.
pub fn thin_route_checked(
    p: &[ThinPoint],
    hazards: &dyn Hazards,
    options: &CheckOptions,
    tolerance_nm: f64,
) -> Vec<usize> {
    let mut set: BTreeSet<usize> = thin_route(p).into_iter().collect();
    let mut work: Vec<(usize, usize)> = {
        let v: Vec<usize> = set.iter().copied().collect();
        v.windows(2).map(|w| (w[0], w[1])).collect()
    };
    let active = hazards.active();
    // each pass either adds a point or finishes a chord: at most p.len()
    // additions
    while let Some((a, b)) = work.pop() {
        if b <= a + 1 {
            continue;
        }
        let (d, k) = stray(p, a, b);
        let mut split = d > tolerance_nm;
        if !split && active {
            let r = hazards.check_segments(
                &[Segment {
                    from: p[a].at,
                    to: p[b].at,
                }],
                options,
            );
            // a wrong-length answer is not trusted: keep the points
            split = r.len() != 1 || r[0].class.rank() >= SegmentClass::Shallow.rank();
            // nor a chord worse than every leg it replaces
            if !split && r[0].class.rank() > 0 {
                let legs: Vec<Segment> = p[a..=b]
                    .windows(2)
                    .map(|w| Segment {
                        from: w[0].at,
                        to: w[1].at,
                    })
                    .collect();
                let had = hazards.check_segments(&legs, options);
                let worst = had.iter().map(|c| c.class.rank()).max();
                split = had.len() != legs.len() || worst < Some(r[0].class.rank());
            }
        }
        if split {
            set.insert(k);
            work.push((a, k));
            work.push((k, b));
        }
    }
    set.into_iter().collect()
}

// ---------------------------------------------------------------- text ----

const WEEKDAYS: [&str; 7] = ["Sun", "Mon", "Tue", "Wed", "Thu", "Fri", "Sat"];

/// "Wed 07:00 UTC".
pub fn format_time(t_ms: i64) -> String {
    let day = day_of(t_ms);
    let minutes = t_ms.rem_euclid(86_400_000) / 60_000;
    format!(
        "{} {:02}:{:02} UTC",
        WEEKDAYS[(day + 4).rem_euclid(7) as usize],
        minutes / 60,
        minutes % 60
    )
}

/// "12 h", "1 h 30 min", "45 min".
pub fn format_stay(seconds: i64) -> String {
    let m = (seconds.max(0) + 30) / 60;
    match (m / 60, m % 60) {
        (0, mm) => format!("{mm} min"),
        (h, 0) => format!("{h} h"),
        (h, mm) => format!("{h} h {mm} min"),
    }
}

/// Cuts at a character count.
fn limit_chars(s: &str, max: usize) -> String {
    s.chars().take(max).collect()
}

// --------------------------------------------------------------- draft ----

/// What the draft calls a place the boat waits at.
pub const ANCHOR_NAME: &str = "Anchor";

/// The draft of a trip: the legs' routes joined, thinned, with every named
/// point kept. `points` are the named points reached, in order.
pub fn build_draft(
    trip: &Trip,
    legs: &[LegResult],
    points: &[TripPoint],
    total_legs: usize,
    hazards: &dyn Hazards,
    options: &CheckOptions,
    tolerance_nm: f64,
) -> Draft {
    let end_name = trip.end_name.clone().unwrap_or_else(|| "End".to_string());
    // no date: a plugin does not know the person's day
    let name = if total_legs <= 1 {
        format!("Weather route to {end_name}")
    } else {
        format!("Weather route to {end_name}, {total_legs} legs")
    };

    // the joined route; each leg's first point is the last of the one before
    let mut pts: Vec<ThinPoint> = Vec::new();
    let mut info: Vec<Option<(DraftKind, String, Option<String>)>> = Vec::new();
    // how long the boat lies at anchor at a point, seconds
    let mut anchored: Vec<Option<i64>> = Vec::new();
    for (k, leg) in legs.iter().enumerate() {
        let skip = usize::from(k > 0);
        let last = leg.route.len().saturating_sub(1);
        for (j, rp) in leg.route.iter().enumerate().skip(skip) {
            let named = if j == last {
                named_point(leg, points)
            } else {
                None
            };
            // the leaving end of a wait is no point of its own: the point
            // the boat arrived at says how long it stays, and is kept
            if rp.anchored
                && let (Some(p), Some(a)) = (pts.last_mut(), anchored.last_mut())
            {
                p.forced = true;
                *a = Some((rp.time_ms - p.time_ms) / 1000);
                if named.is_some()
                    && let Some(i) = info.last_mut()
                {
                    *i = named;
                }
                continue;
            }
            anchored.push(None);
            let first = pts.is_empty();
            if first {
                info.push(Some((
                    DraftKind::Start,
                    points.first().map(|p| p.name.clone()).unwrap_or_default(),
                    None,
                )));
            } else {
                info.push(named.clone());
            }
            // a named point is the place itself, not the snapped route point
            let at = named_at(leg, points, j == last).unwrap_or(rp.at);
            pts.push(ThinPoint {
                at,
                time_ms: rp.time_ms,
                forced: first || named.is_some() || (j == last && k + 1 == legs.len()),
            });
        }
    }
    let keep = thin_route_checked(&pts, hazards, options, tolerance_nm);
    let draft_points = keep
        .iter()
        .map(|&i| {
            let (kind, name, note) = match &info[i] {
                Some((k, n, note)) => (*k, Some(n.clone()).filter(|n| !n.is_empty()), note.clone()),
                // saved as a stop is, with its stay
                None if anchored[i].is_some() => {
                    (DraftKind::Stop, Some(ANCHOR_NAME.to_string()), None)
                }
                None => (DraftKind::Turn, None, None),
            };
            DraftPoint {
                at: pts[i].at,
                time_ms: pts[i].time_ms,
                kind,
                name,
                note,
                anchor_s: anchored[i],
            }
        })
        .collect();

    Draft {
        name,
        note: draft_note(trip, points, None),
        points: draft_points,
    }
}

fn named_at(leg: &LegResult, points: &[TripPoint], is_last: bool) -> Option<LatLon> {
    if !is_last {
        return None;
    }
    let wp = leg.to_waypoint;
    points
        .iter()
        .find(|p| p.waypoint == wp && p.kind != PointKind::Start)
        .map(|p| p.at)
}

fn named_point(
    leg: &LegResult,
    points: &[TripPoint],
) -> Option<(DraftKind, String, Option<String>)> {
    let wp = leg.to_waypoint;
    let p = points
        .iter()
        .find(|p| p.waypoint == wp && p.kind != PointKind::Start)?;
    let kind = match p.kind {
        PointKind::Stop => DraftKind::Stop,
        PointKind::Via => DraftKind::Via,
        PointKind::End => DraftKind::End,
        PointKind::Start => DraftKind::Start,
    };
    let note = match p.kind {
        PointKind::Stop => Some(format!(
            "Arrive {}, stay {}, leave {}",
            format_time(p.arrival_ms),
            format_stay((p.departure_ms - p.arrival_ms) / 1000),
            format_time(p.departure_ms)
        )),
        PointKind::Via => Some(format!("Pass {}", format_time(p.arrival_ms))),
        PointKind::End => Some(format!("Arrive {}", format_time(p.arrival_ms))),
        PointKind::Start => None,
    };
    Some((kind, p.name.clone(), note))
}

/// The fuel entry of the note: the reserve warning (design §5.2) if there is
/// one, else the fuel used.
pub fn fuel_note_entry(total_l: f64, warned: Option<(f64, f64)>) -> String {
    match warned {
        Some((needed_l, usable_l)) => {
            format!(" {}", isochrone::result::fuel_text(needed_l, usable_l))
        }
        None => format!(" Fuel {total_l:.0} L."),
    }
}

/// The plugin's note: at most 300 characters, whole entries only.
///
/// The `fuel` entry (the reserve warning must never be dropped) comes right
/// after the times; it is the stops' text that is cut short.
pub fn draft_note(trip: &Trip, points: &[TripPoint], fuel: Option<&str>) -> String {
    let mut note = format!("Leaves {}.", format_time(trip.departure_ms));
    if let Some(end) = points.iter().find(|p| p.kind == PointKind::End) {
        note = format!("{note} Arrives {}.", format_time(end.arrival_ms));
    }
    if let Some(f) = fuel {
        note.push_str(f);
    }
    for p in points.iter().filter(|p| p.kind == PointKind::Stop) {
        let entry = format!(
            " {}: {}, stay {}.",
            p.name,
            format_time(p.arrival_ms),
            format_stay((p.departure_ms - p.arrival_ms) / 1000)
        );
        if note.chars().count() + entry.chars().count() > NOTE_MAX_CHARS {
            break;
        }
        note.push_str(&entry);
    }
    limit_chars(&note, NOTE_MAX_CHARS)
}
