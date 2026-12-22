// SPDX-License-Identifier: GPL-3.0-or-later
//
// Ported from weather_routing_pi v1.15.45.7 (commit
// ed07e567c22e5c65d1711f7a4ded654101912043), src/Position.cpp
// (`Position::Propagate`, `Position::rk_step`):
//   Copyright (C) 2015 by OpenCPN development team (GPL-3.0-or-later).
//
//! One step from one point: the classic `Position::Propagate`.
//!
//! From a point, try a fan of headings; for each work out the boat's speed
//! (polar, efficiencies, penalties, motor, current), where it gets to in
//! `dt_s` (Newton or Runge-Kutta), and whether the place is allowed. The
//! places that are allowed are the point's children, in heading order,
//! forming a ring that the merge step joins to its neighbours' rings.
//!
//! The headings are:
//!
//! * **Sail:** angles to the true wind, `from_deg`…`to_deg` by `by_deg`,
//!   both tacks (the classic `DegreeSteps`), added to the direction the
//!   wind comes from over the water.
//! * **Power:** true headings all round, `0°, s, 2s…` with `s` =
//!   `power_heading_step_deg` (default 10°, so 36 a point). A power boat
//!   has no side of the wind to be on, so no tack or jibe is ever counted
//!   and the angle-to-wind fan would only be a roundabout way to get the
//!   same set of headings (design §5.2). For a golden comparison with the
//!   classic, a wind that blows from a multiple of `s` makes the two sets
//!   the same.

use crate::boat_speed::{
    BoatData, Ctx, WeatherData, apparent_wind_ok, best_polar_and_boat_speed, boat_speed_for_polar,
    course_angle_ok, diverted_course_ok, heading_resolve, power_boat_speed, read_weather,
};
use crate::config::{BoatModel, Config, Integrator};
use crate::geo::{LatLon, gc_destination};
use crate::position::{DataMask, Position, PropagationError};
use crate::weather::Weather;

/// How many headings and points were refused, and why. Every heading that
/// does not become a child adds one to exactly one of the heading counts;
/// a point that is refused as a whole adds one to exactly one of the point
/// counts.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Counts {
    // the whole point
    /// The point was stepped from before.
    pub already_propagated: u32,
    /// Wave height at the point is over the limit.
    pub max_swell: u32,
    /// The point is beyond the maximum latitude.
    pub max_latitude: u32,
    /// No wind at the point, or it is not a number.
    pub wind_data_missing: u32,
    /// True wind over water is over the limit.
    pub max_true_wind: u32,
    /// Wind against current (the `wind_vs_current` rule).
    pub wind_vs_current: u32,
    // one heading
    /// Heading is outside the search angle round the parent's course.
    pub outside_search_angle: u32,
    /// No polar fits this angle and wind (sail).
    pub polar_constraints: u32,
    /// The speed could not be worked out (sail).
    pub boat_speed: u32,
    /// A power boat's limit forbids the heading.
    pub power_limit: u32,
    /// A Runge-Kutta sub-step failed (weather, limits or speed).
    pub rk_step: u32,
    /// The place is outside the maximum course angle.
    pub max_course_angle: u32,
    /// The place is outside the maximum diverted course.
    pub max_diverted_course: u32,
    /// Apparent wind is over the limit (sail).
    pub max_apparent_wind: u32,
    /// Fewer than three children: the point was dropped.
    pub fewer_than_three: u32,
}

impl Counts {
    /// Sum of every count.
    pub fn total(&self) -> u32 {
        self.already_propagated
            + self.max_swell
            + self.max_latitude
            + self.wind_data_missing
            + self.max_true_wind
            + self.wind_vs_current
            + self.outside_search_angle
            + self.polar_constraints
            + self.boat_speed
            + self.power_limit
            + self.rk_step
            + self.max_course_angle
            + self.max_diverted_course
            + self.max_apparent_wind
            + self.fewer_than_three
    }
}

/// The result of one step from one point.
#[derive(Clone, Debug)]
pub struct PropagateOutcome {
    /// The children, in heading order: a ring. Empty if the point was
    /// refused or dropped. The point that the search-angle rule puts
    /// behind the parent (so rings overlap and merge) is among them, with
    /// `propagated = true`.
    pub candidates: Vec<Position>,
    pub rejections: Counts,
    /// Power boat whose profile has a wave table or wave limits, with no
    /// wave height in the weather at the point: the speed was not reduced
    /// for waves and wave limits were not checked. The result says "No wave
    /// forecast: speed not reduced for waves, wave limits not checked".
    pub waves_missing: bool,
    /// What the classic leaves in `propagation_error`: `NoError` on
    /// success, else the reason the point gave up (for a dropped point,
    /// `NoValidAngles`).
    pub error: PropagationError,
}

fn refused(error: PropagationError) -> PropagateOutcome {
    let mut c = Counts::default();
    match error {
        PropagationError::AlreadyPropagated => c.already_propagated = 1,
        PropagationError::ExceededMaxSwell => c.max_swell = 1,
        PropagationError::ExceededMaxLatitude => c.max_latitude = 1,
        PropagationError::WindDataFailed => c.wind_data_missing = 1,
        PropagationError::ExceededMaxWind => c.max_true_wind = 1,
        PropagationError::ExceededWindVsCurrent => c.wind_vs_current = 1,
        _ => {}
    }
    PropagateOutcome {
        candidates: Vec::new(),
        rejections: c,
        waves_missing: false,
        error,
    }
}

/// `Position::rk_step`: one Runge-Kutta sample. Goes `dist` nm on `cog`
/// from `point`, reads the weather there, and returns the course and
/// distance the boat would make from there. Swell and latitude are checked
/// at `point`, not at the sample (the classic builds its `WeatherData` from
/// `this`); wind and current are read at the sample, at the same time as
/// the step (the classic does not advance the time).
#[allow(clippy::too_many_arguments)]
fn rk_step(
    ctx: &Ctx,
    point: &Position,
    timeseconds: f64,
    cog: f64,
    dist: f64,
    twa: f64,
    newpolar: Option<usize>,
    mask: &mut DataMask,
) -> Option<(f64, f64)> {
    let k1 = Position::snap(gc_destination(point.at, cog, dist));
    let wd = read_weather(ctx, point.at, k1, mask).ok()?;
    let b: BoatData = match &ctx.cfg.boat {
        BoatModel::Sail(_) => {
            let ctw = wd.twd_over_water_deg + twa; // rotated relative to true wind
            boat_speed_for_polar(
                ctx,
                &wd,
                timeseconds,
                newpolar,
                twa,
                ctw,
                mask,
                true,
                BoatData::default(),
            )
            .ok()?
        }
        // For a power boat `twa` is the true heading: no wind to rotate by.
        BoatModel::Power(p) => power_boat_speed(p, &wd, twa, timeseconds).ok()?,
    };
    Some((b.cog, b.dist))
}

/// `Position::Propagate`.
///
/// * `point`: where to step from; `index` is its place in its isochrone,
///   which the children keep as their `parent`.
/// * `dt_s`: the step length, seconds (the classic `UsedDeltaTime`).
/// * `t_ms`: UTC milliseconds of the isochrone `point` is on: the time the
///   weather is read at.
///
/// Never panics: odd numbers (NaN, infinity, empty polars) end in a
/// refused heading or point, counted.
pub fn propagate(
    point: &Position,
    index: usize,
    dt_s: f64,
    t_ms: i64,
    cfg: &Config,
    weather: &dyn Weather,
) -> PropagateOutcome {
    // already propagated from this position, don't need to again
    if point.propagated {
        return refused(PropagationError::AlreadyPropagated);
    }
    let ctx = Ctx { cfg, weather, t_ms };
    let mut mask = DataMask::NONE;
    let wd: WeatherData = match read_weather(&ctx, point.at, point.at, &mut mask) {
        Ok(w) => w,
        Err(e) => return refused(e),
    };

    let mut counts = Counts::default();
    let mut points: Vec<Position> = Vec::new();
    let mut first_avoid = true;

    let (mut bearing1, mut bearing2) = (f64::NAN, f64::NAN);
    if point.parent_at.is_some() && cfg.max_search_angle_deg < 180.0 {
        bearing1 = heading_resolve(point.parent_bearing_deg - cfg.max_search_angle_deg);
        bearing2 = heading_resolve(point.parent_bearing_deg + cfg.max_search_angle_deg);
    }

    let power = matches!(cfg.boat, BoatModel::Power(_));
    // power boat whose profile uses waves, with no wave height here
    let waves_missing = match &cfg.boat {
        BoatModel::Power(p) => p.uses_waves() && wd.waves.is_none_or(|w| w.hs_m.is_nan()),
        BoatModel::Sail(_) => false,
    };
    if waves_missing {
        mask |= DataMask::WAVES_MISSING;
    }
    // through all angles relative to the wind (sail), or all round (power)
    let angles = if power {
        cfg.power_headings()
    } else {
        cfg.degree_steps()
    };

    for &twa in &angles {
        let mut timeseconds = dt_s;
        // the course through water: rotated relative to true wind (sail),
        // or the heading itself (power)
        let ctw = if power {
            twa
        } else {
            wd.twd_over_water_deg + twa
        };

        // Do not waste time exploring directions outside the configured
        // search angle.
        if !bearing1.is_nan() {
            let bearing3 = heading_resolve(ctw);
            if (bearing1 > bearing2 && bearing3 > bearing2 && bearing3 < bearing1)
                || (bearing1 < bearing2 && (bearing3 > bearing2 || bearing3 < bearing1))
            {
                if first_avoid {
                    // add a position behind the lines to ensure our route
                    // intersects with the previous one to nicely merge the
                    // resulting graph
                    first_avoid = false;
                    let mut rp = point.clone();
                    let dp = 0.95;
                    if let Some(pa) = point.parent_at {
                        rp.at = LatLon {
                            lat_deg: (1.0 - dp) * point.at.lat_deg + dp * pa.lat_deg,
                            lon_deg: (1.0 - dp) * point.at.lon_deg + dp * pa.lon_deg,
                        };
                    }
                    // not a "real" position so we don't propagate it either
                    rp.propagated = true;
                    points.push(rp);
                } else {
                    counts.outside_search_angle += 1;
                }
                continue;
            }
        }

        let (boat, newpolar) = if power {
            let BoatModel::Power(p) = &cfg.boat else {
                unreachable!("power is true only for BoatModel::Power")
            };
            match power_boat_speed(p, &wd, twa, timeseconds) {
                Ok(b) => (b, None),
                Err(_) => {
                    counts.power_limit += 1;
                    continue;
                }
            }
        } else {
            match best_polar_and_boat_speed(
                &ctx,
                &wd,
                twa,
                ctw,
                point.parent_heading_deg,
                &mut mask,
                point.polar,
                &mut timeseconds,
            ) {
                Ok(r) => r,
                Err(PropagationError::PolarConstraints) => {
                    counts.polar_constraints += 1;
                    continue;
                }
                Err(_) => {
                    counts.boat_speed += 1;
                    continue;
                }
            }
        };

        // {dlat, dlon}: where the boat is after the step
        let dest: LatLon = if cfg.integrator == Integrator::RungeKutta {
            // a lot more experimentation is needed here, maybe use grib for
            // the right time??  (the classic reads the weather at the same
            // time for all four samples; so do we)
            let mut step = |c: f64, d: f64, a: f64| {
                rk_step(&ctx, point, timeseconds, c, d, a, newpolar, &mut mask)
            };
            let rk = (|| {
                let (k2_bg, k2_dist) = step(boat.cog, boat.dist / 2.0, twa)?;
                let (k3_bg, k3_dist) = step(boat.cog, k2_dist / 2.0, twa + k2_bg - boat.cog)?;
                let (_, k4_dist) = step(boat.cog, k3_dist, twa + k3_bg - boat.cog)?;
                Some((k2_dist, k3_dist, k4_dist))
            })();
            let Some((k2_dist, k3_dist, k4_dist)) = rk else {
                counts.rk_step += 1;
                continue;
            };
            gc_destination(
                point.at,
                boat.cog,
                boat.dist / 6.0 + k2_dist / 3.0 + k3_dist / 3.0 + k4_dist / 6.0,
            )
        } else {
            // Newton's method
            gc_destination(point.at, heading_resolve(boat.cog), boat.dist)
        };
        let dlat = dest.lat_deg;
        let mut dlon = dest.lon_deg;

        if cfg.positive_longitudes && dlon < 0.0 {
            dlon += 360.0;
        }
        if !course_angle_ok(cfg, dlat, dlon) {
            counts.max_course_angle += 1;
            continue;
        }
        if !diverted_course_ok(cfg, dlat, dlon) {
            counts.max_diverted_course += 1;
            continue;
        }
        // quick test first to avoid slower calculation
        if !power && !apparent_wind_ok(cfg, boat.stw, twa, wd.tws_over_water_kn) {
            counts.max_apparent_wind += 1;
            continue;
        }

        let mut rp = Position::new(
            LatLon {
                lat_deg: dlat,
                lon_deg: dlon,
            },
            Some((index, point.at)),
            twa,
            ctw,
            newpolar,
            point.tacks + u32::from(boat.tacked),
            point.jibes + u32::from(boat.jibed),
            point.sail_plan_changes + u32::from(boat.sail_plan_changed),
            mask,
            false,
        );
        rp.tacked = boat.tacked;
        rp.jibed = boat.jibed;
        rp.sail_plan_changed = boat.sail_plan_changed;
        points.push(rp);
    }

    if points.len() < 3 {
        // would get eliminated anyway, but save the extra steps
        counts.fewer_than_three = 1;
        return PropagateOutcome {
            candidates: Vec::new(),
            rejections: counts,
            waves_missing,
            error: PropagationError::NoValidAngles,
        };
    }
    PropagateOutcome {
        candidates: points,
        rejections: counts,
        waves_missing,
        error: PropagationError::NoError,
    }
}
