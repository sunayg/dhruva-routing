// SPDX-License-Identifier: GPL-3.0-or-later
// Written for Dhruva (design routing-plugin §3.3, §6.2); no upstream code.

//! The step that follows the water, and the mask filter.
//!
//! **The step** (design §3.3): before each step the run finds *d*, the
//! smallest distance from the newest isochrone's points to a hazard, and
//! *v*, the fastest the boat can go in this step's wind and current. The
//! step is `0.5 · d / v`, held between the shortest and longest step, and
//! never longer than the classic start-and-end rule allows (the classic
//! `DetermineDeltaTime`, taking the longest step as its set step). So no
//! boat can cover more than half the gap to the nearest hazard in a step.
//!
//! **The filter** ([`Masked`]): a leg whose cells in the safety mask are
//! all open needs no question to the chart engine.

use crate::config::{BoatModel, Config};
use crate::geo::LatLon;
use crate::hazards::{CheckOptions, Hazards, Segment, SegmentCheck};
use crate::mask::{DistanceGrid, Mask};
use crate::result::Isochrone;
use crate::weather::Weather;
use libm::floor;
use std::cell::Cell;

/// At most this many segments go to the chart engine in one call (G17).
pub const MAX_BATCH: usize = 10_000;

/// A front of this many points or fewer has its weather asked at every
/// point; a bigger one at no fewer than [`MIN_SAMPLES`], evenly spaced.
const ALL_POINTS: usize = 200;
const MIN_SAMPLES: usize = 64;
/// The shortest step the classic rule ever gives, seconds.
const MIN_STEP_S: f64 = 10.0;
/// A speed to assume when a boat has no number to give, knots.
const UNKNOWN_SPEED_KN: f64 = 30.0;

/// The part of the boat's fastest speed that a whole passage is taken to
/// average, for [`passage_floor_s`].
const AVERAGE_OF_BOUND: f64 = 0.6;

/// The shortest step a passage of `total_nm` may be held to, whatever the
/// setting says: the passage's estimated time (at 0.6 of the fastest speed
/// `v_kn`) over `isochrones`, whole seconds. A step this short makes more
/// isochrones than that, each one denser, so the work grows with the cube
/// of the count (design §7.2, `docs/perf-notes.md`); 0 if there is no
/// estimate or no limit.
pub(crate) fn passage_floor_s(total_nm: f64, v_kn: f64, isochrones: f64) -> f64 {
    if !(total_nm.is_finite() && total_nm > 0.0 && v_kn.is_finite() && v_kn > 0.0) {
        return 0.0;
    }
    if !(isochrones.is_finite() && isochrones >= 1.0) {
        return 0.0;
    }
    floor(total_nm / (AVERAGE_OF_BOUND * v_kn) * 3600.0 / isochrones)
}

/// The settings and the distance grid of a run on `Step::FollowWater`.
pub(crate) struct FollowWater {
    pub min_s: f64,
    pub max_s: f64,
    /// Do the hazards check anything? If not, no point is near one.
    pub active: bool,
    /// From the mask. `None` with active hazards: the distance is not
    /// known, so it is taken as 0 (the shortest step, the finest fan).
    pub grid: Option<DistanceGrid>,
}

impl FollowWater {
    /// The distance from a place to the nearest hazard, nm (a lower
    /// bound).
    ///
    /// Never more than the distance to the edge of the mask: the grid knows
    /// nothing of what lies outside it.
    pub fn distance_nm(&self, at: LatLon) -> f64 {
        if !self.active {
            return f64::INFINITY;
        }
        self.grid
            .as_ref()
            .map_or(0.0, |g| g.distance_nm(at).min(g.edge_distance_nm(at)))
    }

    /// The smallest [`FollowWater::distance_nm`] over the points of an
    /// isochrone.
    pub fn nearest_nm(&self, iso: &Isochrone) -> f64 {
        let mut d = f64::INFINITY;
        for p in iso.rings.iter().flat_map(|r| r.points.iter()) {
            let x = self.distance_nm(*p);
            if x < d {
                d = x;
            }
        }
        d
    }

    /// The step, whole seconds: `0.5 · d / v` held to the shortest and
    /// longest, then to `classic_cap_s`, never under 10 s.
    pub fn step_s(&self, d_nm: f64, v_kn: f64, classic_cap_s: f64) -> f64 {
        let water = if d_nm.is_infinite() {
            self.max_s
        } else if v_kn > 0.0 && v_kn.is_finite() && d_nm.is_finite() {
            0.5 * d_nm / v_kn * 3600.0
        } else {
            // no speed to go by: the shortest
            self.min_s
        };
        let held = water.clamp(self.min_s, self.max_s);
        let dt = if held < classic_cap_s {
            held
        } else {
            classic_cap_s
        };
        floor(dt.max(MIN_STEP_S))
    }

    /// Is a place near enough to a hazard for the finer fan: less than
    /// `near_steps` of the step being sailed, at `v_kn`? Never wider than
    /// two longest steps' sailing (the design's outer limit, which a
    /// `near_steps` of infinity gives).
    pub fn is_near(&self, at: LatLon, v_kn: f64, step_s: f64, near_steps: f64) -> bool {
        let reach_s = (near_steps * step_s).min(2.0 * self.max_s);
        // a step or a count that is not a number: the widest, never none
        let reach_s = if reach_s.is_nan() {
            2.0 * self.max_s
        } else {
            reach_s
        };
        self.active && self.distance_nm(at) < reach_s / 3600.0 * v_kn
    }
}

/// An upper bound on the boat's speed over the water plus the current, in
/// the wind and current from `iso.time_ms` to `horizon_s` later (the step
/// can be that long), knots. The weather is asked at both ends of the step,
/// at every point of the front if it has 200 or fewer, else at 64 to 128
/// evenly spaced ones. If the wind is missing at any of them, the fastest
/// the boat can ever go.
pub(crate) fn speed_bound_kn(
    cfg: &Config,
    weather: &dyn Weather,
    iso: &Isochrone,
    horizon_s: f64,
) -> f64 {
    let pts: Vec<LatLon> = iso
        .rings
        .iter()
        .flat_map(|r| r.points.iter().copied())
        .collect();
    let stride = if pts.len() <= ALL_POINTS {
        1
    } else {
        (pts.len() / MIN_SAMPLES).max(1)
    };
    let mut times = vec![iso.time_ms];
    if horizon_s.is_finite() && horizon_s >= 1.0 {
        times.push(iso.time_ms.saturating_add((horizon_s * 1000.0) as i64));
    }
    let mut tws_kn = 0.0f64;
    let mut wind_known = true;
    let mut current_kn = 0.0f64;
    for t in times {
        for p in pts.iter().step_by(stride) {
            match weather.wind_polar(*p, t) {
                Some((ms, _)) if ms.is_finite() => {
                    tws_kn = tws_kn.max(ms * (3600.0 / 1852.0) * cfg.wind_strength.max(1.0));
                }
                _ => wind_known = false,
            }
            if cfg.currents
                && let Some((ms, _)) = weather.current_polar(*p, t)
                && ms.is_finite()
            {
                current_kn = current_kn.max(ms * (3600.0 / 1852.0));
            }
        }
    }
    let wind_limit = if wind_known { Some(tws_kn) } else { None };
    let mut boat = boat_bound_kn(cfg, wind_limit);
    if !(boat.is_finite() && boat > 0.0) {
        boat = UNKNOWN_SPEED_KN;
    }
    boat + current_kn
}

/// The boat's fastest speed in a wind of up to `tws_kn` (`None`: any).
fn boat_bound_kn(cfg: &Config, tws_kn: Option<f64>) -> f64 {
    let efficiency = cfg
        .upwind_efficiency
        .max(cfg.downwind_efficiency)
        .max(cfg.night_efficiency)
        .max(1.0);
    match &cfg.boat {
        BoatModel::Sail(boat) => {
            let mut best = 0.0f64;
            for polar in &boat.polars {
                let cols = polar.tws_steps();
                let rows = polar.twa_steps().len();
                // the columns up to the wind, and the next one: between two
                // columns the speed is interpolated
                let mut last = cols.len();
                if let Some(t) = tws_kn
                    && let Some(i) = cols.iter().position(|&c| c > t)
                {
                    last = i + 1;
                }
                for c in 0..last.min(cols.len()) {
                    for r in 0..rows {
                        let v = polar.table_speed_kn(r, c);
                        if v.is_finite() {
                            best = best.max(v * (1.0 + polar.cross_over_percentage.max(0.0)));
                        }
                    }
                }
            }
            if cfg.use_motor && cfg.motor_speed_kn.is_finite() {
                best = best.max(cfg.motor_speed_kn);
            }
            best * efficiency
        }
        BoatModel::Power(p) => p.cruise_kn,
    }
}

/// The filter: asks the chart engine only about legs the mask does not
/// clear, in batches of at most [`MAX_BATCH`], and counts both.
///
/// An answer of the wrong length from the engine is passed on as a wrong
/// length (an empty list), never made up with clear answers: the caller
/// refuses the whole batch (fail safe).
pub(crate) struct Masked<'a> {
    pub inner: &'a dyn Hazards,
    pub mask: Option<&'a Mask>,
    /// What the mask was asked for. A check with other options (a deeper
    /// draft, more clearance) is not cleared by it: everything is asked.
    pub mask_options: CheckOptions,
    /// Legs the engine was asked about.
    pub asked: Cell<u64>,
    /// Legs the mask cleared.
    pub cleared: Cell<u64>,
}

impl<'a> Masked<'a> {
    pub fn new(
        inner: &'a dyn Hazards,
        mask: Option<&'a Mask>,
        mask_options: CheckOptions,
    ) -> Masked<'a> {
        Masked {
            inner,
            mask,
            mask_options,
            asked: Cell::new(0),
            cleared: Cell::new(0),
        }
    }

    /// Does the mask clear this leg, so the engine is not asked?
    pub fn clears(&self, s: &Segment, options: &CheckOptions) -> bool {
        // an `==` that is false for a number that is not one: then no mask
        self.mask
            .filter(|_| *options == self.mask_options)
            .is_some_and(|m| m.segment_is_open(s.from, s.to))
    }
}

impl Hazards for Masked<'_> {
    fn active(&self) -> bool {
        self.inner.active()
    }

    fn check_segments(&self, segments: &[Segment], options: &CheckOptions) -> Vec<SegmentCheck> {
        // one call here is one point's worth of asking
        self.check_points(segments, 1, options)
    }

    fn check_points(
        &self,
        segments: &[Segment],
        points: u32,
        options: &CheckOptions,
    ) -> Vec<SegmentCheck> {
        let mut out = vec![SegmentCheck::CLEAR; segments.len()];
        let ask: Vec<usize> = (0..segments.len())
            .filter(|&i| !self.clears(&segments[i], options))
            .collect();
        self.cleared
            .set(self.cleared.get() + (segments.len() - ask.len()) as u64);
        self.asked.set(self.asked.get() + ask.len() as u64);
        for (n, chunk) in ask.chunks(MAX_BATCH).enumerate() {
            let batch: Vec<Segment> = chunk.iter().map(|&i| segments[i]).collect();
            // the points are counted once, with the first part
            let points = if n == 0 { points } else { 0 };
            let answers = self.inner.check_points(&batch, points, options);
            if answers.len() != batch.len() {
                return Vec::new();
            }
            for (&i, a) in chunk.iter().zip(answers) {
                out[i] = a;
            }
        }
        out
    }

    fn points_left(&self) -> u32 {
        self.inner.points_left()
    }

    fn mask(&self, request: &crate::hazards::MaskRequest) -> Option<Mask> {
        self.inner.mask(request)
    }

    fn safety_depth_m(&self) -> Option<f64> {
        self.inner.safety_depth_m()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::Config;
    use crate::result::Ring;
    use crate::weather::{Coverage, Waves};
    use polar::{Boat, Polar};

    const T0: i64 = 1_798_761_600_000;

    fn ll(lat_deg: f64, lon_deg: f64) -> LatLon {
        LatLon { lat_deg, lon_deg }
    }

    fn cfg() -> Config {
        let name = "cruiser-35ft.pol";
        let path = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("../../testdata/polars")
            .join(name);
        let bytes = std::fs::read(path).expect("polar file");
        Config::new(BoatModel::Sail(Boat {
            polars: vec![Polar::open_bytes(name, &bytes).expect("polar")],
        }))
    }

    /// Wind speed (m/s) as a function of the place and the time.
    struct Wind<F: Fn(LatLon, i64) -> f64>(F);
    impl<F: Fn(LatLon, i64) -> f64> Weather for Wind<F> {
        fn wind(&self, at: LatLon, t_ms: i64) -> Option<(f64, f64)> {
            Some((-(self.0)(at, t_ms), 0.0))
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

    fn front(points: Vec<LatLon>) -> Isochrone {
        let nodes = (0..points.len() as u32).collect();
        Isochrone {
            time_ms: T0,
            delta_s: 0.0,
            rings: vec![Ring {
                inverted: false,
                parent: None,
                points,
                nodes,
            }],
        }
    }

    #[test]
    fn a_stronger_wind_later_in_the_step_shortens_the_step() {
        // 3 m/s now, 15 m/s two hours on
        let w = Wind(|_, t| if t >= T0 + 2 * 3_600_000 { 15.0 } else { 3.0 });
        let iso = front(vec![ll(50.0, -5.0), ll(50.1, -5.0)]);
        let c = cfg();
        let max_s = 10_800.0;
        let now = speed_bound_kn(&c, &w, &iso, 0.0);
        let later = speed_bound_kn(&c, &w, &iso, max_s);
        assert!(later > now + 1.0, "{later} kn against {now} kn");
        let fw = FollowWater {
            min_s: 300.0,
            max_s,
            active: true,
            grid: None,
        };
        let (d_nm, cap) = (20.0, 1e9);
        assert!(fw.step_s(d_nm, later, cap) < fw.step_s(d_nm, now, cap));
    }

    #[test]
    fn a_gust_at_one_of_a_hundred_and_fifty_points_is_seen() {
        let gust_at = ll(50.0, -5.0 + 0.001 * 101.0);
        let w = Wind(move |p, _| {
            if (p.lon_deg - gust_at.lon_deg).abs() < 1e-9 {
                20.0
            } else {
                3.0
            }
        });
        let pts: Vec<LatLon> = (0..150)
            .map(|i| ll(50.0, -5.0 + 0.001 * f64::from(i)))
            .collect();
        let iso = front(pts);
        let c = cfg();
        let calm = speed_bound_kn(&c, &Wind(|_, _| 3.0), &iso, 0.0);
        let with = speed_bound_kn(&c, &w, &iso, 0.0);
        assert!(with > calm + 1.0, "{with} kn against {calm} kn");
        // a front over 200 points: at least 64 evenly spaced are asked
        let many = front(
            (0..1000)
                .map(|i| ll(50.0, -5.0 + 0.0001 * f64::from(i)))
                .collect(),
        );
        let asked = std::cell::Cell::new(0usize);
        struct Count<'a>(&'a std::cell::Cell<usize>);
        impl Weather for Count<'_> {
            fn wind(&self, _: LatLon, _: i64) -> Option<(f64, f64)> {
                self.0.set(self.0.get() + 1);
                Some((-3.0, 0.0))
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
        speed_bound_kn(&c, &Count(&asked), &many, 0.0);
        assert!(asked.get() >= 64, "only {} points asked", asked.get());
    }

    #[test]
    fn the_distance_is_bounded_by_the_edge_of_the_mask() {
        // an all-open mask 10 × 10 cells of 0.05° (30 nm wide): nothing in
        // it, but there may be land just outside
        let mut m = Mask::new(50.0, -5.0, 0.05, 10, 10).unwrap();
        for r in 0..10 {
            for c in 0..10 {
                m.set(c, r, crate::hazards::Cell::Open);
            }
        }
        let fw = FollowWater {
            min_s: 300.0,
            max_s: 10_800.0,
            active: true,
            grid: Some(DistanceGrid::from_mask(&m)),
        };
        // 0.1° (6 nm) from the south edge
        let near = fw.distance_nm(ll(50.1, -4.75));
        assert!(near.is_finite() && near <= 6.0 + 1e-9, "{near}");
        // and from the west edge, in true nm (at 50°N a degree is 38 nm)
        let west = fw.distance_nm(ll(50.25, -4.9));
        assert!(west.is_finite() && west <= 0.1 * 60.0 * 0.65, "{west}");
        // the middle is farther than the near ones
        assert!(fw.distance_nm(ll(50.25, -4.75)) > near);
    }

    #[test]
    fn the_finer_fan_reaches_a_few_steps_not_two_longest_steps() {
        // land in the west column only: a place `x` degrees east of it is
        // about x · 38 nm from it at 50°N
        let mut m = Mask::new(50.0, -5.0, 0.05, 120, 60).unwrap();
        for r in 0..60 {
            for c in 0..120 {
                m.set(
                    c,
                    r,
                    if c == 0 {
                        crate::hazards::Cell::Land
                    } else {
                        crate::hazards::Cell::Open
                    },
                );
            }
        }
        let fw = FollowWater {
            min_s: 300.0,
            max_s: 10_800.0,
            active: true,
            grid: Some(DistanceGrid::from_mask(&m)),
        };
        let at = ll(50.25, -4.5);
        let d = fw.distance_nm(at);
        assert!(d > 10.0 && d < 30.0, "{d} nm");
        let v = 10.0;
        // 5 min steps, 4 of them at 10 kn is 3.3 nm: not near
        assert!(!fw.is_near(at, v, 300.0, 4.0));
        // an hour's step: 40 nm: near
        assert!(fw.is_near(at, v, 3600.0, 4.0));
        // never wider than two longest steps (60 nm at 10 kn): infinity
        // gives exactly that, as does a step that is not a number
        assert!(fw.is_near(at, v, 300.0, f64::INFINITY));
        assert!(fw.is_near(at, v, f64::NAN, 4.0));
        // and a huge step is held to it
        assert!(!fw.is_near(ll(51.5, -2.0), v, 1e9, 4.0));
        // no active hazards: never near
        let off = FollowWater {
            active: false,
            ..fw
        };
        assert!(!off.is_near(at, v, 3600.0, f64::INFINITY));
    }

    #[test]
    fn the_shortest_step_floor_follows_the_passage_not_the_setting() {
        // 40 nm at 7.3 kn: 9 h at 0.6 of the bound, over 200: 4.5 min,
        // under the 5 min setting
        let f = passage_floor_s(40.0, 7.3, 200.0);
        assert!((f - 164.0).abs() < 60.0 || f < 300.0, "{f}");
        // 300 nm: 68 h, over 200: 20 min
        let f = passage_floor_s(300.0, 7.3, 200.0);
        assert!((f - 1232.0).abs() < 2.0, "{f}");
        assert_eq!(f, floor(f), "whole seconds");
        // no estimate, no limit, nothing to go by: no floor
        for (n, v, c) in [
            (0.0, 7.3, 200.0),
            (f64::NAN, 7.3, 200.0),
            (300.0, 0.0, 200.0),
            (300.0, f64::NAN, 200.0),
            (300.0, f64::INFINITY, 200.0),
            (300.0, 7.3, f64::INFINITY),
            (300.0, 7.3, f64::NAN),
            (300.0, 7.3, 0.0),
        ] {
            assert_eq!(passage_floor_s(n, v, c), 0.0, "{n} {v} {c}");
        }
    }

    /// Counts what reaches it.
    struct Asked(Cell<usize>);
    impl Hazards for Asked {
        fn check_segments(&self, s: &[Segment], _: &CheckOptions) -> Vec<SegmentCheck> {
            self.0.set(self.0.get() + s.len());
            vec![SegmentCheck::CLEAR; s.len()]
        }
    }

    #[test]
    fn the_mask_is_used_only_for_the_options_it_was_asked_with() {
        let mut m = Mask::new(50.0, -5.0, 0.05, 10, 10).unwrap();
        for r in 0..10 {
            for c in 0..10 {
                m.set(c, r, crate::hazards::Cell::Open);
            }
        }
        let asked_with = CheckOptions {
            min_depth_m: 3.0,
            clearance_m: 185.2,
        };
        let seg = [Segment {
            from: ll(50.1, -4.9),
            to: ll(50.2, -4.7),
        }];
        let inner = Asked(Cell::new(0));
        let masked = Masked::new(&inner, Some(&m), asked_with);
        masked.check_segments(&seg, &asked_with);
        assert_eq!(inner.0.get(), 0, "the same options: the mask clears it");
        // every one of the three differs in turn
        for other in [
            CheckOptions {
                min_depth_m: 4.0,
                ..asked_with
            },
            CheckOptions {
                clearance_m: 0.0,
                ..asked_with
            },
            CheckOptions {
                min_depth_m: f64::NAN,
                ..asked_with
            },
        ] {
            let before = inner.0.get();
            masked.check_segments(&seg, &other);
            assert_eq!(
                inner.0.get(),
                before + 1,
                "{other:?}: everything is checked"
            );
        }
    }
}
