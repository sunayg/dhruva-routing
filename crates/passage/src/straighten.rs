// SPDX-License-Identifier: GPL-3.0-or-later
//! Cut the corners that gain nothing, and move the rest sideways (design
//! `2026-12-31-routing-method-design.md` §4). A changed route arrives no
//! later, and every new leg can be held and is open on the chart's blocks.
//! The exact check is the proof's.

use crate::proof::{Leg, NO_HELM, sail, wrapped};
use crate::search::OVER_COST;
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

struct Cut<'a, 'm, 'c, 'g> {
    /// Asked before every leg sailed.
    go_on: &'g mut dyn FnMut() -> Result<(), Stop>,
    motion: &'a Motion<'m>,
    chart: &'a mut Chart<'c>,
    open: &'a mut Open<'a, 'c>,
    depart_ms: i64,
}

impl Cut<'_, '_, '_, '_> {
    /// The arrival at each point, and how long it was motored for want of
    /// another way, s; `None` from the first leg that can't be held on.
    fn times(&mut self, route: &[LatLon]) -> Result<Vec<Option<(i64, f64)>>, Stop> {
        let (mut t, mut helm) = (self.depart_ms, NO_HELM);
        let mut motored_s = 0.0;
        let mut out = vec![Some((t, motored_s))];
        let mut held = true;
        for w in route.windows(2) {
            if held {
                (self.go_on)()?;
                match sail(self.motion, w[0], w[1], t, helm) {
                    Ok(leg) => {
                        (t, helm) = (leg.time_ms, leg.helm);
                        motored_s += leg.motor_needed_s();
                    }
                    Err(_) => held = false,
                }
            }
            out.push(held.then_some((t, motored_s)));
        }
        Ok(out)
    }

    /// The arrival, with the time motored for want of another way counted as
    /// the search counts it.
    fn arrival(&mut self, route: &[LatLon]) -> Result<Option<i64>, Stop> {
        let end = self.times(route)?.pop().flatten();
        Ok(end.map(|(t, s)| t.saturating_add((OVER_COST * s * 1000.0) as i64)))
    }

    /// A new leg, if it can be held, is open, is there by `by_ms` and is
    /// motored no longer than `most_s` for want of another way.
    fn join(
        &mut self,
        a: LatLon,
        b: LatLon,
        t: i64,
        helm: Helm,
        (by_ms, most_s): (i64, f64),
    ) -> Result<Option<Leg>, Stop> {
        (self.go_on)()?;
        let Ok(leg) = sail(self.motion, a, b, t, helm) else {
            return Ok(None);
        };
        let sooner = leg.time_ms <= by_ms && leg.motor_needed_s() <= most_s + 1.0;
        Ok((sooner && (self.open)(self.chart, a, b)).then_some(leg))
    }

    /// From each point kept, jump to the farthest that can be joined to it.
    fn shortcut(&mut self, route: &[LatLon]) -> Result<Vec<LatLon>, Stop> {
        let orig = self.times(route)?;
        let (mut t, mut helm) = (self.depart_ms, NO_HELM);
        let mut out = vec![route[0]];
        let mut i = 0;
        let last = route.len() - 1;
        while i < last {
            let to = |cut: &mut Self, j: usize| match orig[j] {
                Some((by, s)) => {
                    let most_s = s - orig[i].map_or(0.0, |o| o.1);
                    cut.join(route[i], route[j], t, helm, (by, most_s))
                }
                None => Ok(None),
            };
            let mut best = None;
            let (mut low, mut high) = (i + 1, last);
            if high > low {
                match to(self, high)? {
                    Some(leg) => (low, best) = (high, Some(leg)),
                    None => {
                        while high - low > 1 {
                            let mid = low + (high - low) / 2;
                            match to(self, mid)? {
                                Some(leg) => (low, best) = (mid, Some(leg)),
                                None => high = mid,
                            }
                        }
                    }
                }
            }
            // the leg as it was, if nothing longer will do
            let best = match best {
                Some(leg) => Some(leg),
                None => {
                    (self.go_on)()?;
                    sail(self.motion, route[i], route[low], t, helm).ok()
                }
            };
            match best {
                Some(leg) => (t, helm) = (leg.time_ms, leg.helm),
                // not to be held at this time: the caller's mend will see
                None => t = orig[low].map_or(t, |o| o.0),
            }
            out.push(route[low]);
            i = low;
        }
        Ok(out)
    }

    /// Move corners sideways where the boat then arrives sooner.
    fn nudge(&mut self, route: &mut [LatLon]) -> Result<(), Stop> {
        if route.len() < 3 || route.len() > MOST_MOVED {
            return Ok(());
        }
        let Some(mut best) = self.arrival(route)? else {
            return Ok(());
        };
        for _ in 0..2 {
            for k in 1..route.len() - 1 {
                let (a, b) = (route[k - 1], route[k + 1]);
                let was = route[k];
                let across = gc_inverse(a, b).0 + 90.0;
                let mut d = gc_distance_nm(a, was).min(gc_distance_nm(was, b)) / 4.0;
                'moved: while d >= LEAST_MOVE_NM {
                    for side in [0.0, 180.0] {
                        route[k] = wrapped(gc_destination(was, across + side, d));
                        if let Some(there) = self.arrival(route)?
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
        go_on,
        motion,
        chart,
        open,
        depart_ms,
    };
    let was = cut.arrival(&route)?;
    let mut out = route.clone();
    for _ in 0..PASSES {
        let next = cut.shortcut(&out)?;
        if next.len() == out.len() {
            break;
        }
        out = next;
    }
    cut.nudge(&mut out)?;
    // never later than before, and held wherever it was
    match (was, cut.arrival(&out)?) {
        (Some(was), Some(now)) if now <= was => Ok(out),
        (None, _) => Ok(out),
        _ => Ok(route),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use core::cell::Cell;
    use isochrone::config::{BoatModel, Config};
    use isochrone::hazards::{CheckOptions, NoHazards};
    use isochrone::motion::Limits;
    use isochrone::weather::{Coverage, Waves, Weather};
    use polar::{Boat, Polar};

    /// A steady north wind that counts how often it is asked.
    #[derive(Default)]
    struct Counted(Cell<u64>);

    impl Weather for Counted {
        fn wind(&self, _: LatLon, _: i64) -> Option<(f64, f64)> {
            self.0.set(self.0.get() + 1);
            Some((0.0, -7.0))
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

    #[test]
    fn go_on_is_asked_at_least_once_a_leg_sailed() {
        let bytes = include_bytes!("../../../testdata/polars/cruiser-35ft.pol");
        let cfg = Config::new_route_defaults(BoatModel::Sail(Boat {
            polars: vec![Polar::open_bytes("cruiser-35ft.pol", bytes).expect("polar")],
        }));
        let sky = Counted::default();
        let motion = Motion::new(&cfg, &sky, Limits::Walls);
        // 20 nm east, a mile to one side and the other
        let route: Vec<LatLon> = (0..=20)
            .map(|k| LatLon {
                lat_deg: 15.0 + f64::from(k % 2) / 60.0,
                lon_deg: 65.0 + f64::from(k) / 58.0,
            })
            .collect();
        // the most looks one drawn leg can take: the whole way at once
        let (a, b) = (route[0], route[route.len() - 1]);
        assert!(sail(&motion, a, b, 0, NO_HELM).is_ok());
        let one_leg = sky.0.replace(0);

        let options = CheckOptions {
            min_depth_m: 2.0,
            clearance_m: 50.0,
        };
        let mut chart = Chart::new(&NoHazards, options, false);
        let mut open = |_: &mut Chart, _, _| true;
        let (mut last, mut longest) = (0, 0);
        let mut go_on = || {
            longest = longest.max(sky.0.get() - last);
            last = sky.0.get();
            Ok(())
        };
        let out = straighten_watched(&route, 0, &motion, &mut chart, &mut open, &mut go_on);
        assert!(out.is_ok_and(|o| o.len() < route.len()));
        let longest = longest.max(sky.0.get() - last);
        assert!(longest <= one_leg, "{longest} looks, a leg takes {one_leg}");
    }
}
