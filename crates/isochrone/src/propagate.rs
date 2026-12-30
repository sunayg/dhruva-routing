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
    course_angle_ok, diverted_course_ok, heading_resolve, power_boat_speed,
    power_boat_speed_capped, power_leg_check, power_leg_speed, read_weather,
};
use crate::config::{BoatModel, Config, Integrator};
use crate::geo::{LatLon, gc_destination, gc_inverse};
use crate::hazards::{CheckOptions, Hazards, NoHazards, Segment, SegmentCheck, SegmentClass};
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
    /// The leg touches land (the safety check). New; see `hazards`.
    pub land: u32,
    /// The leg is shallower than asked or crosses a danger.
    pub shallow: u32,
    /// The depth of the leg could not be checked and the setting says to
    /// avoid such legs.
    pub unknown_depth: u32,
    /// The safety check gave no answer for the leg, so it was refused.
    pub hazard_no_answer: u32,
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
            + self.land
            + self.shallow
            + self.unknown_depth
            + self.hazard_no_answer
            + self.fewer_than_three
    }

    /// Add another set of counts to this one (saturating).
    pub fn add(&mut self, o: &Counts) {
        macro_rules! sum {
            ($($f:ident),*) => { $( self.$f = self.$f.saturating_add(o.$f); )* };
        }
        sum!(
            already_propagated,
            max_swell,
            max_latitude,
            wind_data_missing,
            max_true_wind,
            wind_vs_current,
            outside_search_angle,
            polar_constraints,
            boat_speed,
            power_limit,
            rk_step,
            max_course_angle,
            max_diverted_course,
            max_apparent_wind,
            land,
            shallow,
            unknown_depth,
            hazard_no_answer,
            fewer_than_three
        );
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
    /// The safety check answered with a different number of results than
    /// segments; the whole batch was refused (counted as `hazard_no_answer`).
    pub hazard_answer_wrong_length: bool,
    /// How many headings were tried (the length of the fan, or 0 for a
    /// point that was refused as a whole). The run counts these as its
    /// work.
    pub headings_tried: u32,
    /// What the classic leaves in `propagation_error`: `NoError` on
    /// success, else the reason the point gave up (for a dropped point,
    /// `NoValidAngles`).
    pub error: PropagationError,
    /// A run to an end line: the children of a point dropped for having
    /// fewer than three, which would be lost with it. The run keeps the
    /// point after all if one of them crosses the line (a crossing is an
    /// arrival, whatever the classic's rule says). Empty otherwise.
    pub held_back: Vec<Position>,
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
        hazard_answer_wrong_length: false,
        headings_tried: 0,
        error,
        held_back: Vec::new(),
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
    propagate_with_hazards(point, index, dt_s, t_ms, cfg, weather, &NoHazards)
}

/// What a power boat makes through the water on `twa` at the start of the
/// leg, before any slowing along it.
fn wd_stw(p: &polar::PowerProfile, wd: &WeatherData, twa: f64) -> f64 {
    power_boat_speed(p, wd, twa, 0.0).map_or(f64::INFINITY, |b| b.stw)
}

/// A leg from `from` to `to` for the safety check, longitudes −180…180.
pub(crate) fn wrapped_segment(from: LatLon, to: LatLon) -> Segment {
    let wrap = |p: LatLon| LatLon {
        lat_deg: p.lat_deg,
        lon_deg: heading_resolve(p.lon_deg),
    };
    Segment {
        from: wrap(from),
        to: wrap(to),
    }
}

/// What the safety check says about a leg, for the setting in `cfg`:
/// `Ok(true)` keep it but note the depth was not checked, `Ok(false)` keep
/// it, `Err(class)` refuse it.
pub(crate) fn verdict(cfg: &Config, check: &SegmentCheck) -> Result<bool, SegmentClass> {
    match check.class {
        SegmentClass::Clear => Ok(false),
        SegmentClass::Unknown if cfg.hazard.avoid_unknown => Err(SegmentClass::Unknown),
        SegmentClass::Unknown => Ok(true),
        other => Err(other),
    }
}

/// [`propagate`] with the land and depth check: every candidate leg goes
/// to `hazards` (one batch for the point), and a leg that is refused is not
/// a child. The classic does the land test at the same place: after the
/// course and apparent wind tests, before a child is made, so a refused leg
/// counts against "fewer than three children". A leg that would pass the
/// end point is checked only as far as the end (the classic does the same).
/// The point behind the parent (search angle rule) is not checked.
pub fn propagate_with_hazards(
    point: &Position,
    index: usize,
    dt_s: f64,
    t_ms: i64,
    cfg: &Config,
    weather: &dyn Weather,
    hazards: &dyn Hazards,
) -> PropagateOutcome {
    propagate_fan(point, index, dt_s, t_ms, cfg, weather, hazards, false)
}

/// [`propagate_with_hazards`], with the fan of headings made finer when
/// `fine` is set: by at most [`crate::config::FINE_HEADING_STEP_DEG`], near
/// hazards (design §3.3).
#[allow(clippy::too_many_arguments)]
pub fn propagate_fan(
    point: &Position,
    index: usize,
    dt_s: f64,
    t_ms: i64,
    cfg: &Config,
    weather: &dyn Weather,
    hazards: &dyn Hazards,
    fine: bool,
) -> PropagateOutcome {
    let fan = make_fan(
        point,
        index,
        dt_s,
        t_ms,
        cfg,
        weather,
        hazards.active(),
        fine,
    );
    let answers = if fan.segments.is_empty() {
        Vec::new()
    } else {
        hazards.check_segments(&fan.segments, &check_options(cfg))
    };
    // an answer of the wrong length cannot be matched to the segments
    let matched = (answers.len() == fan.segments.len()).then_some(answers.as_slice());
    finish_fan(fan, point, cfg, matched)
}

/// What the legs of a run are checked for.
pub(crate) fn check_options(cfg: &Config) -> CheckOptions {
    CheckOptions {
        min_depth_m: cfg.hazard.min_depth_m,
        clearance_m: cfg.hazard.clearance_m,
    }
}

/// A point's fan before the charts have answered: its candidates and the
/// legs to ask about.
pub(crate) struct Fan {
    points: Vec<Position>,
    /// The legs to check, in heading order, and for each the index in
    /// `points` it belongs to.
    pub segments: Vec<Segment>,
    of: Vec<usize>,
    counts: Counts,
    waves_missing: bool,
    headings_tried: u32,
    /// The point was refused as a whole: there is nothing to check.
    refused: Option<PropagationError>,
}

fn refused_fan(error: PropagationError) -> Fan {
    Fan {
        points: Vec::new(),
        segments: Vec::new(),
        of: Vec::new(),
        counts: Counts::default(),
        waves_missing: false,
        headings_tried: 0,
        refused: Some(error),
    }
}

/// The first half of [`propagate_fan`]: every candidate, and the legs the
/// charts must be asked about (none if the charts are not `active`). No
/// candidate is good until [`finish_fan`] has had the answers.
#[allow(clippy::too_many_arguments)]
pub(crate) fn make_fan(
    point: &Position,
    index: usize,
    dt_s: f64,
    t_ms: i64,
    cfg: &Config,
    weather: &dyn Weather,
    active: bool,
    fine: bool,
) -> Fan {
    // already propagated from this position, don't need to again
    if point.propagated {
        return refused_fan(PropagationError::AlreadyPropagated);
    }
    let ctx = Ctx { cfg, weather, t_ms };
    let mut mask = DataMask::NONE;
    let wd: WeatherData = match read_weather(&ctx, point.at, point.at, &mut mask) {
        Ok(w) => w,
        Err(e) => return refused_fan(e),
    };

    let mut counts = Counts::default();
    let mut points: Vec<Position> = Vec::new();
    // the legs for the safety check, and whose they are
    let mut segments: Vec<Segment> = Vec::new();
    let mut of: Vec<usize> = Vec::new();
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
    let angles = match (power, fine) {
        (true, false) => cfg.power_headings(),
        (true, true) => cfg.power_headings_by(cfg.fine_step_deg(cfg.power_heading_step_deg)),
        (false, false) => cfg.degree_steps(),
        (false, true) => cfg.degree_steps_by(cfg.fine_step_deg(cfg.by_deg)),
    };

    for &twa in &angles {
        let mut power_slowed = false;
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
            let start = power_boat_speed(p, &wd, twa, timeseconds)
                .and_then(|b| power_leg_speed(&ctx, p, &wd, point.at, twa, timeseconds, b));
            match start {
                Ok(b) => {
                    // a leg slowed along the way is not made again by the
                    // Runge-Kutta samples (they would read the speed at the
                    // start of it again)
                    power_slowed = b.stw < wd_stw(p, &wd, twa);
                    (b, None)
                }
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
        let dest: LatLon = if cfg.integrator == Integrator::RungeKutta && !power_slowed {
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

        if active {
            // it is not an error if there is land after we reach the end
            let (_, dist2end) = gc_inverse(point.at, cfg.end);
            let to = if dist2end < boat.dist && !cfg.end_is_line {
                gc_destination(point.at, heading_resolve(boat.cog), dist2end)
            } else {
                LatLon {
                    lat_deg: dlat,
                    lon_deg: dlon,
                }
            };
            of.push(points.len());
            segments.push(wrapped_segment(point.at, to));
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

    let headings_tried = u32::try_from(angles.len()).unwrap_or(u32::MAX);
    Fan {
        points,
        segments,
        of,
        counts,
        waves_missing,
        headings_tried,
        refused: None,
    }
}

/// The second half of [`propagate_fan`]: `answers` are those for
/// `fan.segments`, one each and in order, or `None` if the charts did not
/// answer them like that, and then every one of the legs is refused.
pub(crate) fn finish_fan(
    fan: Fan,
    point: &Position,
    cfg: &Config,
    answers: Option<&[SegmentCheck]>,
) -> PropagateOutcome {
    if let Some(error) = fan.refused {
        return refused(error);
    }
    let Fan {
        mut points,
        segments,
        of,
        mut counts,
        waves_missing,
        headings_tried,
        refused: _,
    } = fan;
    let answers = answers.filter(|a| a.len() == segments.len());

    // the land and depth check
    let mut hazard_answer_wrong_length = false;
    if !segments.is_empty() {
        // none of a wrong-length answer is trusted (fail safe)
        hazard_answer_wrong_length = answers.is_none();
        let mut drop = vec![false; points.len()];
        for (k, &at) in of.iter().enumerate() {
            match answers.and_then(|a| a.get(k)).map(|a| verdict(cfg, a)) {
                None => {
                    // no answer: not clear (fail safe)
                    counts.hazard_no_answer += 1;
                    drop[at] = true;
                }
                Some(Ok(unchecked)) => points[at].depth_unchecked = unchecked,
                Some(Err(class)) => {
                    match class {
                        SegmentClass::Land => counts.land += 1,
                        SegmentClass::Shallow => counts.shallow += 1,
                        _ => counts.unknown_depth += 1,
                    }
                    drop[at] = true;
                }
            }
        }
        let mut k = 0;
        points.retain(|_| {
            k += 1;
            !drop[k - 1]
        });
    }

    let keep_start = cfg.keep_start_with_any_child && point.parent.is_none() && !points.is_empty();
    if points.len() < 3 && !keep_start {
        // would get eliminated anyway, but save the extra steps
        counts.fewer_than_three = 1;
        return PropagateOutcome {
            candidates: Vec::new(),
            rejections: counts,
            waves_missing,
            hazard_answer_wrong_length,
            headings_tried,
            error: PropagationError::NoValidAngles,
            held_back: if cfg.end_is_line { points } else { Vec::new() },
        };
    }
    PropagateOutcome {
        candidates: points,
        rejections: counts,
        waves_missing,
        hazard_answer_wrong_length,
        headings_tried,
        error: PropagationError::NoError,
        held_back: Vec::new(),
    }
}

/// `exact_arrival`: passes of the heading solver, and how close the course
/// over the ground must get to the bearing, degrees.
const EXACT_ARRIVAL_PASSES: usize = 20;
const EXACT_ARRIVAL_TOL_DEG: f64 = 1e-3;

/// How a point gets to the end point (`RoutePoint::PropagateToPoint` with
/// `end = true`).
#[derive(Clone, Copy, Debug)]
pub(crate) struct ToEnd {
    /// Distance from the point to the end point, nm. The caller checks the
    /// leg against the hazards when this is under 60 nm (the classic
    /// `RoutePoint::PropagateToPoint` does the land test only then).
    pub dist_nm: f64,
    /// Seconds from the point to the end point.
    pub dt_s: f64,
    /// The angle to the wind sailed (sail) or the true heading (power): the
    /// classic `heading`.
    pub heading: f64,
    pub mask: DataMask,
    /// The polar in use at the end of the leg (the classic stores it in the
    /// point).
    pub polar: Option<usize>,
}

/// `RoutePoint::PropagateToPoint(EndLat, EndLon, ..., end = true)`: the
/// time `point` needs to sail to `dest`, or `None` (the classic's NaN).
///
/// `cfg` must be the run's settings with `optimize_tacking` on (the classic
/// forces it for the end). `t_ms` and `used_delta_s` are the time and the
/// step of the isochrone the point is on: a leg that takes longer than the
/// step is refused.
///
/// **Classic quirk, kept unless `cfg.exact_arrival`:** the loop that works
/// out the heading never changes `cog`, so it can only end when
/// `bearing − cog ≤ 0.001` after `bearing` is brought within ±180 of `cog`.
/// For an end point clockwise of the direction the wind comes from, the
/// loop goes round ten times and the answer is `None`; only an end point on
/// the other side (or straight into the wind) can be sailed to. The arrival
/// time of such a run falls back to the end of the step. With
/// `exact_arrival` the course over the ground is updated on every pass
/// (the current included) and the answer is `None` only when no heading
/// makes good the bearing.
pub(crate) fn propagate_to_end(
    point: &Position,
    dest: LatLon,
    cfg: &Config,
    weather: &dyn Weather,
    t_ms: i64,
    used_delta_s: f64,
) -> Option<ToEnd> {
    let ctx = Ctx { cfg, weather, t_ms };
    let mut mask = DataMask::NONE;
    let wd = read_weather(&ctx, point.at, point.at, &mut mask).ok()?;
    let (mut bearing, dist) = gc_inverse(point.at, dest);

    let (boat, heading, newpolar) = match &cfg.boat {
        BoatModel::Sail(_) if cfg.exact_arrival => {
            // Solve the heading properly: steer so that the course over the
            // ground (the current included) is the bearing. The first guess
            // is the bearing with no current; each pass corrects by what
            // the boat actually made.
            let mut heading = 0.0;
            let mut diff = heading_resolve(bearing - wd.twd_over_water_deg);
            let mut found = None;
            for _ in 0..EXACT_ARRIVAL_PASSES {
                if !diff.is_finite() {
                    return None;
                }
                heading = heading_resolve(heading + diff);
                let ctw = wd.twd_over_water_deg + heading;
                let mut timeseconds = 0.0;
                let Ok((b, np)) = best_polar_and_boat_speed(
                    &ctx,
                    &wd,
                    heading,
                    ctw,
                    f64::NAN, // parent_heading
                    &mut mask,
                    point.polar,
                    &mut timeseconds,
                ) else {
                    return None;
                };
                diff = heading_resolve(bearing - b.cog);
                if diff.abs() <= EXACT_ARRIVAL_TOL_DEG {
                    found = Some((b, np));
                    break;
                }
            }
            let (b, np) = found?;
            if b.sog.is_nan() || b.sog <= 0.0 {
                return None;
            }
            (b, heading, np)
        }
        BoatModel::Sail(_) => {
            let cog = wd.twd_over_water_deg;
            let mut heading = 0.0;
            let mut iters = 0;
            let mut newpolar;
            let boat;
            loop {
                // (bounded: a bearing and a cog that are numbers are a
                // few laps apart at most)
                let mut laps = 0;
                while bearing - cog > 180.0 {
                    bearing -= 360.0;
                    laps += 1;
                    if laps > 1000 {
                        return None;
                    }
                }
                while cog - bearing > 180.0 {
                    bearing += 360.0;
                    laps += 1;
                    if laps > 1000 {
                        return None;
                    }
                }
                heading += bearing - cog;
                let ctw = wd.twd_over_water_deg + heading; // rotated relative to true wind
                let mut timeseconds = 0.0;
                match best_polar_and_boat_speed(
                    &ctx,
                    &wd,
                    heading,
                    ctw,
                    f64::NAN, // parent_heading
                    &mut mask,
                    point.polar,
                    &mut timeseconds,
                ) {
                    Ok((b, np)) => {
                        // the classic's `newpolar` is only the last answer
                        newpolar = np;
                        iters += 1;
                        if iters == 10 {
                            return None; // give up
                        }
                        if (bearing - cog).partial_cmp(&1e-3) != Some(core::cmp::Ordering::Greater)
                        {
                            boat = b;
                            break;
                        }
                    }
                    Err(_) => return None,
                }
            }
            (boat, heading, newpolar)
        }
        BoatModel::Power(p) => {
            // no polar and no wind angle: steer so that the course over the
            // ground is the bearing (ten tries; none without a current),
            // with the speed held to `cap_kn`
            let solve = |cap_kn: f64| {
                let mut ctw = bearing;
                for _ in 0..10 {
                    let b =
                        power_boat_speed_capped(p, &wd, heading_resolve(ctw), 0.0, cap_kn).ok()?;
                    let err = heading_resolve(bearing - b.cog);
                    if err.is_nan() {
                        return None;
                    }
                    if err.abs() < 1e-3 {
                        return Some((b, heading_resolve(ctw)));
                    }
                    ctw += err;
                }
                None
            };
            let (mut b, mut h) = solve(f64::INFINITY)?;
            // the limits along the whole leg, as for any step: the leg is
            // sampled, and made again at the worst speed met (once more)
            if p.uses_waves() || p.uses_wind() {
                for _ in 0..2 {
                    if !(b.sog.is_finite() && b.sog > 0.0) {
                        return None;
                    }
                    let leg_s = 3600.0 * dist / b.sog;
                    let worst = power_leg_check(&ctx, p, point.at, bearing, dist, leg_s, h).ok()?;
                    if worst >= b.stw - 1e-9 {
                        break;
                    }
                    (b, h) = solve(worst)?;
                }
            }
            (b, h, None)
        }
    };

    // only allow if we fit in the isochrone time
    if dist / boat.sog > used_delta_s / 3600.0 {
        return None;
    }
    // quick test first to avoid slower calculation
    if matches!(cfg.boat, BoatModel::Sail(_))
        && !apparent_wind_ok(cfg, boat.stw, heading, wd.tws_over_water_kn)
    {
        return None;
    }
    Some(ToEnd {
        dist_nm: dist,
        dt_s: 3600.0 * dist / boat.sog,
        heading,
        mask,
        polar: newpolar.or(point.polar),
    })
}
