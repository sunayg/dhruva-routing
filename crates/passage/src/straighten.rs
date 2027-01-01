// SPDX-License-Identifier: GPL-3.0-or-later
//! Cut the corners that gain nothing, and move the rest sideways (design
//! `2026-12-31-routing-method-design.md` §4). A changed route arrives no
//! later, and every new leg can be held and is open on the chart's blocks.
//! The exact check is the proof's.

use crate::proof::{Leg, NO_HELM, arrival, sail, wrapped};
use crate::{Chart, LegSays, Stop};
use isochrone::geo::{LatLon, gc_destination, gc_distance_nm, gc_inverse};
use isochrone::motion::{Helm, Motion};

/// Times over the route, each cutting corners.
const PASSES: u32 = 3;
/// Points are moved only on a route with no more than this.
const MOST_MOVED: usize = 64;
/// The shortest move sideways, nm.
const LEAST_MOVE_NM: f64 = 0.05;

/// May this new leg be drawn?
pub(crate) type Open<'a, 'c> = dyn FnMut(&mut Chart<'c>, LatLon, LatLon) -> bool + 'a;

struct Cut<'a, 'm, 'c> {
    motion: &'a Motion<'m>,
    chart: &'a mut Chart<'c>,
    open: &'a mut Open<'a, 'c>,
    depart_ms: i64,
}

impl Cut<'_, '_, '_> {
    /// The arrival at each point; `None` from the first leg that can't be
    /// held on.
    fn times(&self, route: &[LatLon]) -> Vec<Option<i64>> {
        let (mut t, mut helm) = (self.depart_ms, NO_HELM);
        let mut out = vec![Some(t)];
        let mut held = true;
        for w in route.windows(2) {
            if held {
                match sail(self.motion, w[0], w[1], t, helm) {
                    Ok(leg) => (t, helm) = (leg.time_ms, leg.helm),
                    Err(_) => held = false,
                }
            }
            out.push(held.then_some(t));
        }
        out
    }

    fn arrival(&self, route: &[LatLon]) -> Option<i64> {
        arrival(self.motion, route, self.depart_ms)
    }

    /// A new leg, if it can be held, is open, and is there by `by_ms`.
    fn join(&mut self, a: LatLon, b: LatLon, t: i64, helm: Helm, by_ms: i64) -> Option<Leg> {
        let leg = sail(self.motion, a, b, t, helm).ok()?;
        (leg.time_ms <= by_ms && (self.open)(self.chart, a, b)).then_some(leg)
    }

    /// From each point kept, jump to the farthest that can be joined to it.
    fn shortcut(
        &mut self,
        route: &[LatLon],
        go_on: &mut dyn FnMut() -> Result<(), Stop>,
    ) -> Result<Vec<LatLon>, Stop> {
        let orig = self.times(route);
        let (mut t, mut helm) = (self.depart_ms, NO_HELM);
        let mut out = vec![route[0]];
        let mut i = 0;
        let last = route.len() - 1;
        while i < last {
            go_on()?;
            let to = |cut: &mut Self, j: usize| {
                orig[j].and_then(|by| cut.join(route[i], route[j], t, helm, by))
            };
            let mut best = None;
            let (mut low, mut high) = (i + 1, last);
            if high > low {
                match to(self, high) {
                    Some(leg) => (low, best) = (high, Some(leg)),
                    None => {
                        while high - low > 1 {
                            let mid = low + (high - low) / 2;
                            match to(self, mid) {
                                Some(leg) => (low, best) = (mid, Some(leg)),
                                None => high = mid,
                            }
                        }
                    }
                }
            }
            // the leg as it was, if nothing longer will do
            let best = best.or_else(|| sail(self.motion, route[i], route[low], t, helm).ok());
            match best {
                Some(leg) => (t, helm) = (leg.time_ms, leg.helm),
                // not to be held at this time: the caller's mend will see
                None => t = orig[low].unwrap_or(t),
            }
            out.push(route[low]);
            i = low;
        }
        Ok(out)
    }

    /// Move corners sideways where the boat then arrives sooner.
    fn nudge(
        &mut self,
        route: &mut [LatLon],
        go_on: &mut dyn FnMut() -> Result<(), Stop>,
    ) -> Result<(), Stop> {
        if route.len() < 3 || route.len() > MOST_MOVED {
            return Ok(());
        }
        let Some(mut best) = self.arrival(route) else {
            return Ok(());
        };
        for _ in 0..2 {
            for k in 1..route.len() - 1 {
                go_on()?;
                let (a, b) = (route[k - 1], route[k + 1]);
                let was = route[k];
                let across = gc_inverse(a, b).0 + 90.0;
                let mut d = gc_distance_nm(a, was).min(gc_distance_nm(was, b)) / 4.0;
                'moved: while d >= LEAST_MOVE_NM {
                    for side in [0.0, 180.0] {
                        route[k] = wrapped(gc_destination(was, across + side, d));
                        if let Some(there) = self.arrival(route)
                            && there < best
                            && (self.open)(self.chart, a, route[k])
                            && (self.open)(self.chart, route[k], b)
                        {
                            best = there;
                            break 'moved;
                        }
                        route[k] = was;
                    }
                    d /= 2.0;
                }
            }
        }
        Ok(())
    }
}

/// `route` with the corners cut that gain nothing. It arrives no later; a
/// leg may still need [`crate::mend`], as it did before.
pub fn straighten(
    route: &[LatLon],
    depart_ms: i64,
    motion: &Motion,
    chart: &mut Chart,
) -> Result<Vec<LatLon>, Stop> {
    let mut open = |chart: &mut Chart, a, b| !matches!(chart.leg(a, b, true), LegSays::Shut { .. });
    straighten_watched(route, depart_ms, motion, chart, &mut open, &mut || Ok(()))
}

/// [`straighten`] with the caller's say on new legs, asking `go_on` between
/// them.
pub(crate) fn straighten_watched<'a, 'm, 'c>(
    route: &[LatLon],
    depart_ms: i64,
    motion: &'a Motion<'m>,
    chart: &'a mut Chart<'c>,
    open: &'a mut Open<'a, 'c>,
    go_on: &mut dyn FnMut() -> Result<(), Stop>,
) -> Result<Vec<LatLon>, Stop> {
    let route: Vec<LatLon> = route.iter().map(|&p| wrapped(p)).collect();
    if route.len() < 3 {
        return Ok(route);
    }
    let mut cut = Cut {
        motion,
        chart,
        open,
        depart_ms,
    };
    let was = cut.arrival(&route);
    let mut out = route.clone();
    for _ in 0..PASSES {
        let next = cut.shortcut(&out, go_on)?;
        if next.len() == out.len() {
            break;
        }
        out = next;
    }
    cut.nudge(&mut out, go_on)?;
    // never later than before, and held wherever it was
    match (was, cut.arrival(&out)) {
        (Some(was), Some(now)) if now <= was => Ok(out),
        (None, _) => Ok(out),
        _ => Ok(route),
    }
}
