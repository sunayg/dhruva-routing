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

/// How many points of an isochrone are sampled for the wind and current.
const SAMPLES: usize = 32;
/// The shortest step the classic rule ever gives, seconds.
const MIN_STEP_S: f64 = 10.0;
/// A speed to assume when a boat has no number to give, knots.
const UNKNOWN_SPEED_KN: f64 = 30.0;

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
    pub fn distance_nm(&self, at: LatLon) -> f64 {
        if !self.active {
            return f64::INFINITY;
        }
        self.grid.as_ref().map_or(0.0, |g| g.distance_nm(at))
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

    /// Is a place near enough to a hazard for the finer fan: less than two
    /// longest steps' sailing at `v_kn`?
    pub fn is_near(&self, at: LatLon, v_kn: f64) -> bool {
        self.active && self.distance_nm(at) < 2.0 * self.max_s / 3600.0 * v_kn
    }
}

/// An upper bound on the boat's speed over the water plus the current, in
/// the wind and current at up to 32 points of `iso`, knots. If the wind is
/// missing at any of them, the fastest the boat can ever go.
pub(crate) fn speed_bound_kn(cfg: &Config, weather: &dyn Weather, iso: &Isochrone) -> f64 {
    let pts: Vec<LatLon> = iso
        .rings
        .iter()
        .flat_map(|r| r.points.iter().copied())
        .collect();
    let stride = pts.len().div_ceil(SAMPLES).max(1);
    let mut tws_kn = 0.0f64;
    let mut wind_known = true;
    let mut current_kn = 0.0f64;
    for p in pts.iter().step_by(stride) {
        match weather.wind_polar(*p, iso.time_ms) {
            Some((ms, _)) if ms.is_finite() => {
                tws_kn = tws_kn.max(ms * (3600.0 / 1852.0) * cfg.wind_strength.max(1.0));
            }
            _ => wind_known = false,
        }
        if cfg.currents
            && let Some((ms, _)) = weather.current_polar(*p, iso.time_ms)
            && ms.is_finite()
        {
            current_kn = current_kn.max(ms * (3600.0 / 1852.0));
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
    /// Legs the engine was asked about.
    pub asked: Cell<u64>,
    /// Legs the mask cleared.
    pub cleared: Cell<u64>,
}

impl<'a> Masked<'a> {
    pub fn new(inner: &'a dyn Hazards, mask: Option<&'a Mask>) -> Masked<'a> {
        Masked {
            inner,
            mask,
            asked: Cell::new(0),
            cleared: Cell::new(0),
        }
    }
}

impl Hazards for Masked<'_> {
    fn active(&self) -> bool {
        self.inner.active()
    }

    fn check_segments(&self, segments: &[Segment], options: &CheckOptions) -> Vec<SegmentCheck> {
        let mut out = vec![SegmentCheck::CLEAR; segments.len()];
        let ask: Vec<usize> = (0..segments.len())
            .filter(|&i| {
                let s = segments[i];
                !self.mask.is_some_and(|m| m.segment_is_open(s.from, s.to))
            })
            .collect();
        self.cleared
            .set(self.cleared.get() + (segments.len() - ask.len()) as u64);
        self.asked.set(self.asked.get() + ask.len() as u64);
        for chunk in ask.chunks(MAX_BATCH) {
            let batch: Vec<Segment> = chunk.iter().map(|&i| segments[i]).collect();
            let answers = self.inner.check_segments(&batch, options);
            if answers.len() != batch.len() {
                return Vec::new();
            }
            for (&i, a) in chunk.iter().zip(answers) {
                out[i] = a;
            }
        }
        out
    }

    fn mask(&self, request: &crate::hazards::MaskRequest) -> Option<Mask> {
        self.inner.mask(request)
    }

    fn safety_depth_m(&self) -> Option<f64> {
        self.inner.safety_depth_m()
    }
}
