// SPDX-License-Identifier: GPL-3.0-or-later
//
// Ported from weather_routing_pi v1.15.45.7 (commit
// ed07e567c22e5c65d1711f7a4ded654101912043):
//   src/RoutePoint.cpp (`WeatherData::ReadWeatherDataAndCheckConstraints`,
//     `BoatData::GetBoatSpeedForPolar`, `BoatData::GetBestPolarAndBoatSpeed`):
//     Copyright (C) 2016 by OpenCPN development team (GPL-3.0-or-later);
//   src/WeatherDataProvider.cpp (`ReadWindAndCurrents`, `GetGribWind`,
//     `GribCurrent`, `GroundToWaterFrame`, `TransformToGroundFrame`):
//     Copyright (C) 2016 by Sean D'Epagnier (GPL-3.0-or-later);
//   src/ConstraintChecker.cpp (swell, latitude, true wind, apparent wind,
//     wind against current): Copyright (C) 2016 by OpenCPN development
//     team (GPL-3.0-or-later).
//
//! Weather at a point and the boat's speed in it.
//!
//! Units follow the classic code here, not the rest of Dhruva: speeds in
//! knots, and directions in the classic's convention, where a vector's
//! direction `d` has components `(cos d, sin d)` (north, east), so a
//! compass bearing works as it stands.

use crate::config::{BoatModel, Config};
use crate::geo::{LatLon, gc_destination, gc_inverse};
use crate::position::{DataMask, PropagationError};
use crate::sun;
use crate::weather::{Waves, Weather};
use libm::{atan2, ceil, cos, pow, sin, sqrt};
use polar::{Polar, PowerProfile, SpeedStatus};

use core::f64::consts::PI;

/// `3.6 / 1.852`: m/s to knots, as `GetGribWind` writes it.
const MS_TO_KN: f64 = 3.6 / 1.852;

pub(crate) fn deg2rad(d: f64) -> f64 {
    PI * d / 180.0
}
pub(crate) fn rad2deg(r: f64) -> f64 {
    180.0 * r / PI
}

/// `heading_resolve`: −180 ≤ result < 180. NaN and infinity stay NaN (the
/// classic loops would never end); huge values are cut down with `fmod`.
pub(crate) fn heading_resolve(degrees: f64) -> f64 {
    if !degrees.is_finite() {
        return f64::NAN;
    }
    let mut d = degrees;
    if d.abs() >= 1.0e6 {
        d = libm::fmod(d, 360.0);
    }
    while d < -180.0 {
        d += 360.0;
    }
    while d >= 180.0 {
        d -= 360.0;
    }
    d
}

/// What `propagate` needs to ask the weather.
pub(crate) struct Ctx<'a> {
    pub cfg: &'a Config,
    pub weather: &'a dyn Weather,
    /// UTC ms: the time of the isochrone being stepped from. The classic
    /// uses this one time for the whole step, also inside `rk_step`.
    pub t_ms: i64,
}

/// `WeatherData`: wind and current at a point. Wind directions are where
/// the wind comes from; the current direction is where it flows to.
#[derive(Clone, Copy, Debug)]
pub(crate) struct WeatherData {
    /// Where the constraints on swell and latitude are checked, and the
    /// night is looked up (the point being stepped from, also in `rk_step`).
    pub origin: LatLon,
    pub tws_over_water_kn: f64,
    pub twd_over_water_deg: f64,
    pub current_dir_deg: f64,
    pub current_speed_kn: f64,
    /// False for a power boat whose profile does not use the wind, when
    /// there is none: `tws_over_water_kn` and `twd_over_water_deg` are then
    /// 0 and must not be used.
    pub wind_known: bool,
    /// Waves at `origin`, for power boats.
    pub waves: Option<Waves>,
}

/// `GroundToWaterFrame`.
pub(crate) fn ground_to_water_frame(
    ground_dir: f64,
    ground_mag: f64,
    current_dir: f64,
    current_mag: f64,
) -> (f64, f64) {
    if current_mag == 0.0 {
        return (ground_dir, ground_mag);
    }
    let cx = current_mag * cos(deg2rad(current_dir));
    let cy = current_mag * sin(deg2rad(current_dir));
    let wx = ground_mag * cos(deg2rad(ground_dir)) - cx;
    let wy = ground_mag * sin(deg2rad(ground_dir)) - cy;
    (rad2deg(atan2(wy, wx)), sqrt(wx * wx + wy * wy))
}

/// `TransformToGroundFrame`: (direction, magnitude) over ground.
pub(crate) fn transform_to_ground_frame(
    dir_water: f64,
    mag_water: f64,
    current_dir: f64,
    current_speed: f64,
) -> (f64, f64) {
    if current_speed == 0.0 {
        return (dir_water, mag_water);
    }
    let cx = current_speed * cos(deg2rad(current_dir));
    let cy = current_speed * sin(deg2rad(current_dir));
    let bgx = mag_water * cos(deg2rad(dir_water)) + cx;
    let bgy = mag_water * sin(deg2rad(dir_water)) + cy;
    (rad2deg(atan2(bgy, bgx)), sqrt(bgx * bgx + bgy * bgy))
}

/// The wave height the classic asks for (`GetSwell`): negative is 0, no
/// data (or not a number) is NaN.
fn swell_at(w: &Option<Waves>) -> f64 {
    match w {
        Some(w) if w.hs_m.is_finite() => {
            if w.hs_m < 0.0 {
                0.0
            } else {
                w.hs_m
            }
        }
        _ => f64::NAN,
    }
}

/// `WeatherData::ReadWeatherDataAndCheckConstraints`: swell and latitude at
/// `origin`; wind and current at `at`; then the true wind and wind against
/// current limits. `Err` names the constraint.
///
/// A wind that is NaN or infinite counts as no data: the step fails, it is
/// never read as a calm.
pub(crate) fn read_weather(
    ctx: &Ctx,
    origin: LatLon,
    at: LatLon,
    mask: &mut DataMask,
) -> Result<WeatherData, PropagationError> {
    let cfg = ctx.cfg;
    // CheckSwellConstraint
    let waves = ctx.weather.waves(origin, ctx.t_ms);
    let swell = swell_at(&waves);
    if swell > cfg.max_swell_m {
        return Err(PropagationError::ExceededMaxSwell);
    }
    // CheckMaxLatitudeConstraint
    if origin.lat_deg.abs() > cfg.max_latitude_deg {
        return Err(PropagationError::ExceededMaxLatitude);
    }

    // ReadWindAndCurrents (GRIB only; no climatology, no data-deficient
    // fallback to the parent's weather)
    let (mut current_dir, mut current_speed) = (0.0, 0.0);
    if cfg.currents
        && let Some((s_ms, from_deg)) = ctx.weather.current_polar(at, ctx.t_ms)
        && s_ms.is_finite()
        && from_deg.is_finite()
    {
        current_speed = s_ms * MS_TO_KN;
        current_dir = from_deg + 180.0;
        if current_dir > 360.0 {
            current_dir -= 360.0;
        }
        *mask |= DataMask::GRIB_CURRENT;
    }
    let wind = ctx.weather.wind_polar(at, ctx.t_ms);
    // A power boat needs the wind only for its wind limit and wind table
    // (design §4.1); without either, no wind is not a failure.
    let wind_needed = !matches!(&cfg.boat, BoatModel::Power(p) if !p.uses_wind());
    let known = match wind {
        Some((s_ms, from_deg)) if s_ms.is_finite() && from_deg.is_finite() => {
            let tws = s_ms * MS_TO_KN * cfg.wind_strength;
            tws.is_finite().then_some((tws, from_deg))
        }
        _ => None,
    };
    let Some((tws_ground, twd_ground)) = known else {
        if wind_needed {
            return Err(PropagationError::WindDataFailed);
        }
        return Ok(WeatherData {
            origin,
            tws_over_water_kn: 0.0,
            twd_over_water_deg: 0.0,
            current_dir_deg: current_dir,
            current_speed_kn: current_speed,
            wind_known: false,
            waves,
        });
    };
    *mask |= DataMask::GRIB_WIND;
    let (twd_water, tws_water) =
        ground_to_water_frame(twd_ground, tws_ground, current_dir, -current_speed);

    // CheckMaxTrueWindConstraint
    if tws_water > cfg.max_true_wind_kn {
        return Err(PropagationError::ExceededMaxWind);
    }
    // CheckWindVsCurrentConstraint
    if cfg.wind_vs_current != 0.0 {
        let wx = tws_water * cos(deg2rad(twd_water));
        let wy = tws_water * sin(deg2rad(twd_water));
        let cx = current_speed * cos(deg2rad(current_dir) + PI);
        let cy = current_speed * sin(deg2rad(current_dir) + PI);
        if wx * cx + wy * cy + cfg.wind_vs_current < 0.0 {
            return Err(PropagationError::ExceededWindVsCurrent);
        }
    }
    Ok(WeatherData {
        origin,
        tws_over_water_kn: tws_water,
        twd_over_water_deg: twd_water,
        current_dir_deg: current_dir,
        current_speed_kn: current_speed,
        wind_known: true,
        waves,
    })
}

/// `CheckMaxApparentWindConstraint`: true if the step is allowed.
pub(crate) fn apparent_wind_ok(cfg: &Config, stw: f64, twa: f64, tws_over_water: f64) -> bool {
    !(stw + tws_over_water > cfg.max_apparent_wind_kn
        && Polar::velocity_apparent_wind(stw, twa, tws_over_water) > cfg.max_apparent_wind_kn)
}

/// `CheckMaxCourseAngleConstraint`: true if the step is allowed.
pub(crate) fn course_angle_ok(cfg: &Config, dlat: f64, dlon: f64) -> bool {
    if cfg.max_course_angle_deg < 180.0 {
        // an end line: toward its nearest point from the place, not toward
        // the one nearest the start
        let start_end_bearing_deg = match &cfg.end_line {
            Some(l) => {
                let to = l.nearest_point(LatLon {
                    lat_deg: dlat,
                    lon_deg: dlon,
                });
                gc_inverse(cfg.start, to).0
            }
            None => cfg.start_end_bearing_deg,
        };
        // this is faster than gc distance, and actually works better in
        // higher latitudes
        let d1 = dlat - cfg.start.lat_deg;
        let mut d2 = dlon - cfg.start.lon_deg;
        d2 *= cos(deg2rad(dlat)) / 2.0; // correct for latitude
        let bearing = rad2deg(atan2(d2, d1));
        if heading_resolve(start_end_bearing_deg - bearing).abs() > cfg.max_course_angle_deg {
            return false;
        }
    }
    true
}

/// `CheckMaxDivertedCourse`: true if the step is allowed.
pub(crate) fn diverted_course_ok(cfg: &Config, dlat: f64, dlon: f64) -> bool {
    if cfg.max_diverted_course_deg < 180.0 {
        // an end line: the end is its nearest point to the place
        let end = match &cfg.end_line {
            Some(l) => l.nearest_point(LatLon {
                lat_deg: dlat,
                lon_deg: dlon,
            }),
            None => cfg.end,
        };
        let mut d1 = dlat - end.lat_deg;
        let mut d2 = dlon - end.lon_deg;
        d2 *= cos(deg2rad(dlat)) / 2.0; // correct for latitude
        let bearing = rad2deg(atan2(d2, d1));
        let dist = sqrt(pow(d1, 2.0) + pow(d2, 2.0));

        d1 = cfg.start.lat_deg - dlat;
        d2 = cfg.start.lon_deg - dlon;
        let bearing1 = rad2deg(atan2(d2, d1));
        let dist1 = sqrt(pow(d1, 2.0) + pow(d2, 2.0));

        let mut term = (dist1 + dist) / dist;
        term = pow(term / 16.0, 4.0) + 1.0; // make 1 until the end, then make big

        if heading_resolve(bearing1 - bearing).abs() > cfg.max_diverted_course_deg * term {
            return false;
        }
    }
    true
}

/// `BoatData`: speed and course for one heading.
#[derive(Clone, Copy, Debug, Default)]
pub(crate) struct BoatData {
    /// Speed through water, kn.
    pub stw: f64,
    /// Course over ground, degrees.
    pub cog: f64,
    /// Speed over ground, kn.
    pub sog: f64,
    /// Distance over ground in the step, nm.
    pub dist: f64,
    pub tacked: bool,
    pub jibed: bool,
    pub sail_plan_changed: bool,
}

/// What the speed code needs from the sail boat or the power boat.
fn finish(mut b: BoatData, wd: &WeatherData, ctw: f64, stw: f64, timeseconds: f64) -> BoatData {
    b.stw = stw;
    let (cog, sog) = transform_to_ground_frame(ctw, stw, wd.current_dir_deg, wd.current_speed_kn);
    b.cog = cog;
    b.sog = sog;
    b.dist = sog * timeseconds / 3600.0;
    b
}

/// `BoatData::GetBoatSpeedForPolar` (no climatology). `bound = false`
/// stretches a polar's edge columns for a wind outside the table.
/// `b` carries the tack flags in; it is returned with the speeds set.
#[allow(clippy::too_many_arguments)]
pub(crate) fn boat_speed_for_polar(
    ctx: &Ctx,
    wd: &WeatherData,
    timeseconds: f64,
    newpolar: Option<usize>,
    twa: f64,
    ctw: f64,
    mask: &mut DataMask,
    bound: bool,
    b: BoatData,
) -> Result<BoatData, PropagationError> {
    let cfg = ctx.cfg;
    let BoatModel::Sail(boat) = &cfg.boat else {
        return Err(PropagationError::BoatSpeedComputationFailed);
    };
    let Some(polar) = newpolar.and_then(|i| boat.polars.get(i)) else {
        // sanity check: invalid polar index
        return Err(PropagationError::BoatSpeedComputationFailed);
    };
    let mut stw = polar
        .speed(twa, wd.tws_over_water_kn, bound, cfg.optimize_tacking)
        .unwrap_or(f64::NAN);
    // failed to determine speed
    if ctw.is_nan() || stw.is_nan() {
        return Err(PropagationError::BoatSpeedComputationFailed);
    }

    let mut using_motor = false;
    if cfg.use_motor && stw < cfg.motor_speed_threshold_kn {
        stw = cfg.motor_speed_kn;
        using_motor = true;
        *mask |= DataMask::MOTOR_USED;
    }

    // upwind and downwind efficiency do not apply to the engine
    if !using_motor {
        let abs_twa = twa.abs();
        if abs_twa <= 90.0 {
            stw *= cfg.upwind_efficiency;
        } else {
            stw *= cfg.downwind_efficiency;
        }
    }

    if cfg.night_efficiency != 1.0 && sun::is_night(wd.origin.lat_deg, wd.origin.lon_deg, ctx.t_ms)
    {
        if !using_motor {
            stw *= cfg.night_efficiency;
        }
        *mask |= DataMask::NIGHT_TIME;
    }

    Ok(finish(b, wd, ctw, stw, timeseconds))
}

/// `BoatData::GetBestPolarAndBoatSpeed`: pick the polar for these
/// conditions, take the sail-change, tack and jibe time off
/// `timeseconds`, and work out the speed. Returns the speeds and the
/// polar chosen.
///
/// `twa` is passed to the polar choice as it is (signed, −180…180), as
/// the classic does; the polar code folds it where it needs to.
#[allow(clippy::too_many_arguments)]
pub(crate) fn best_polar_and_boat_speed(
    ctx: &Ctx,
    wd: &WeatherData,
    twa: f64,
    ctw: f64,
    parent_heading: f64,
    mask: &mut DataMask,
    polar: Option<usize>,
    timeseconds: &mut f64,
) -> Result<(BoatData, Option<usize>), PropagationError> {
    let cfg = ctx.cfg;
    let BoatModel::Sail(boat) = &cfg.boat else {
        return Err(PropagationError::PolarConstraints);
    };
    let mut b = BoatData::default();
    let (found, status) =
        boat.find_best_polar_status(polar, twa, wd.tws_over_water_kn, cfg.optimize_tacking);
    let mut newpolar = found;
    let mut inside_polar_bounds = true;
    if newpolar.is_none() || status != SpeedStatus::Success {
        if newpolar.is_none() && polar.is_some() {
            newpolar = polar;
        }
        if status == SpeedStatus::WindTooLight || status == SpeedStatus::WindTooStrong {
            // in light winds the polar found may not cover the heading;
            // that is not an error, the boat just does not move that way.
            // In strong wind we use the polar's top wind speed.
            inside_polar_bounds = false;
        } else {
            return Err(PropagationError::PolarConstraints); // failed to switch polar
        }
    }
    if matches!(polar, Some(p) if p > 0) && newpolar != polar {
        // penalty for changing sail plan
        *timeseconds -= cfg.sail_plan_change_time_s;
        b.sail_plan_changed = true;
    }
    // did we tack through the wind? apply penalty
    if parent_heading * twa < 0.0 && (parent_heading - twa).abs() < 180.0 {
        *timeseconds -= cfg.tacking_time_s;
        b.tacked = true;
    }
    // did we jibe through the wind? apply penalty
    if parent_heading * twa < 0.0 && (parent_heading - twa).abs() >= 180.0 {
        *timeseconds -= cfg.jibing_time_s;
        b.jibed = true;
    }
    // when using an out-of-bounds sail plan, bound = false
    let b = boat_speed_for_polar(
        ctx,
        wd,
        *timeseconds,
        newpolar,
        twa,
        ctw,
        mask,
        inside_polar_bounds,
        b,
    )?;
    Ok((b, newpolar))
}

/// A power boat's speed on a true heading (design §5.2): the profile's
/// speed in this wind and sea, the current added. No polars, tacks,
/// efficiencies or motor. `Err` when the profile says the boat may not go.
pub(crate) fn power_boat_speed(
    profile: &PowerProfile,
    wd: &WeatherData,
    heading_deg: f64,
    timeseconds: f64,
) -> Result<BoatData, PropagationError> {
    power_boat_speed_capped(profile, wd, heading_deg, timeseconds, f64::INFINITY)
}

/// [`power_boat_speed`] with the speed through the water held to at most
/// `cap_kn`: the worst speed met along a leg (see [`power_leg_speed`]).
pub(crate) fn power_boat_speed_capped(
    profile: &PowerProfile,
    wd: &WeatherData,
    heading_deg: f64,
    timeseconds: f64,
    cap_kn: f64,
) -> Result<BoatData, PropagationError> {
    let wind = wd
        .wind_known
        .then_some((wd.tws_over_water_kn, wd.twd_over_water_deg));
    // A height with no direction (NaN) goes on: the profile takes the worst
    // case, so a limit is never dropped. A height that is NaN is no data;
    // one that is infinite is refused by the profile.
    let waves = wd.waves.and_then(|w| {
        (!w.hs_m.is_nan()).then_some((if w.hs_m < 0.0 { 0.0 } else { w.hs_m }, w.dir_from_deg))
    });
    let Some(stw) = profile.speed_kn(heading_deg, wind, waves) else {
        return Err(PropagationError::PowerLimit);
    };
    Ok(finish(
        BoatData::default(),
        wd,
        heading_deg,
        stw.min(cap_kn),
        timeseconds,
    ))
}

/// The most samples along one leg.
const LEG_SAMPLES_MAX: f64 = 64.0;
/// The distance between samples along a leg, nm.
const LEG_SAMPLE_NM: f64 = 2.0;

/// A power boat's speed through the water at one sample of a leg: the sea
/// and wind there and then. `Err` when a limit forbids the heading. No
/// wind where the profile needs it is not a failure here (the start of the
/// leg had it); no sea is no data.
fn sample_power_stw(
    ctx: &Ctx,
    profile: &PowerProfile,
    at: LatLon,
    heading_deg: f64,
) -> Result<f64, PropagationError> {
    let mut scratch = DataMask::NONE;
    let wd = match read_weather(ctx, at, at, &mut scratch) {
        Ok(w) => w,
        Err(PropagationError::WindDataFailed) => WeatherData {
            origin: at,
            tws_over_water_kn: 0.0,
            twd_over_water_deg: 0.0,
            current_dir_deg: 0.0,
            current_speed_kn: 0.0,
            wind_known: false,
            waves: ctx.weather.waves(at, ctx.t_ms),
        },
        Err(e) => return Err(e),
    };
    power_boat_speed(profile, &wd, heading_deg, 0.0).map(|b| b.stw)
}

/// Samples a power boat's leg along its length (design §5.2): `from`, on
/// `cog_deg` for `dist_nm`, taking `dt_s` from `ctx.t_ms`. There are
/// `clamp(ceil(dist / 2 nm), 2, 64)` samples, the last at the end of the
/// leg, each at the time the boat is there if it keeps its speed. Returns
/// the lowest speed through the water met; `Err` if any sample breaks a
/// limit (wave height, head or beam sea, wind) or is not a number.
pub(crate) fn power_leg_check(
    ctx: &Ctx,
    profile: &PowerProfile,
    from: LatLon,
    cog_deg: f64,
    dist_nm: f64,
    dt_s: f64,
    heading_deg: f64,
) -> Result<f64, PropagationError> {
    if !(dist_nm.is_finite() && dt_s.is_finite() && cog_deg.is_finite()) {
        return Err(PropagationError::PowerLimit);
    }
    let n = ceil(dist_nm.max(0.0) / LEG_SAMPLE_NM).clamp(2.0, LEG_SAMPLES_MAX) as u32;
    let mut worst = f64::INFINITY;
    for k in 1..=n {
        let f = f64::from(k) / f64::from(n);
        let at = gc_destination(from, cog_deg, dist_nm * f);
        let t_ms = ctx.t_ms.saturating_add((dt_s * 1000.0 * f) as i64);
        let c = Ctx {
            cfg: ctx.cfg,
            weather: ctx.weather,
            t_ms,
        };
        worst = worst.min(sample_power_stw(&c, profile, at, heading_deg)?);
    }
    Ok(worst)
}

/// The leg of a power boat that starts with `start` (its speed and course
/// at the leg's start): the profile's limits are checked along the whole
/// leg (design §5.2), and the leg is slowed to the worst speed met on it.
/// `Err` if a limit is broken anywhere on it.
///
/// The speed is worked out once more: with the start speed the leg is
/// sampled; if a sample is slower, the leg is made again with that speed
/// (shorter, perhaps another course in a current) and sampled again, and
/// the lower of the two speeds is kept. A profile with no wave or wind
/// table or limit has nothing to check.
pub(crate) fn power_leg_speed(
    ctx: &Ctx,
    profile: &PowerProfile,
    wd: &WeatherData,
    from: LatLon,
    heading_deg: f64,
    dt_s: f64,
    start: BoatData,
) -> Result<BoatData, PropagationError> {
    if !(profile.uses_waves() || profile.uses_wind()) {
        return Ok(start);
    }
    let mut b = start;
    for _ in 0..2 {
        let worst = power_leg_check(ctx, profile, from, b.cog, b.dist, dt_s, heading_deg)?;
        if worst >= b.stw - 1e-9 {
            break;
        }
        b = finish(BoatData::default(), wd, heading_deg, worst, dt_s);
    }
    Ok(b)
}

#[cfg(test)]
mod end_line_tests {
    use super::*;
    use crate::end_line::LineGeom;
    use polar::Boat;

    fn ll(lat_deg: f64, lon_deg: f64) -> LatLon {
        LatLon { lat_deg, lon_deg }
    }

    /// A long gate east of the start: its nearest point to the start is
    /// due north, its far end 8° of longitude away.
    fn cfg_with_line(line: bool) -> Config {
        let start = ll(50.0, -5.0);
        let g = LineGeom::new(ll(51.0, -5.0), ll(51.0, 3.0), 0.0).expect("line");
        let mut cfg = Config::new(BoatModel::Sail(Boat { polars: vec![] }));
        cfg.set_route(start, g.nearest_point(start));
        cfg.max_course_angle_deg = 20.0;
        cfg.end_is_line = line;
        cfg.end_line = line.then_some(g);
        cfg
    }

    #[test]
    fn course_angle_looks_toward_the_nearest_point_of_the_line() {
        // a place far along the gate: toward the line from there is nearly
        // the way the boat went, not 70° off the start's nearest point
        let (lat, lon) = (50.5, 0.0);
        assert!(course_angle_ok(&cfg_with_line(true), lat, lon));
        assert!(!course_angle_ok(&cfg_with_line(false), lat, lon));
        // going away from the line is still refused
        assert!(!course_angle_ok(&cfg_with_line(true), 49.0, 0.0));
        // straight at the line passes either way
        assert!(course_angle_ok(&cfg_with_line(true), 50.5, -5.0));
    }

    #[test]
    fn diverted_course_looks_toward_the_nearest_point_of_the_line() {
        let mut with = cfg_with_line(true);
        let mut without = cfg_with_line(false);
        for c in [&mut with, &mut without] {
            c.max_course_angle_deg = 180.0;
            c.max_diverted_course_deg = 60.0;
        }
        // straight at the line passes
        assert!(diverted_course_ok(&with, 50.5, -5.0));
        // a place far along the gate, level with the start: the end is the
        // nearest point of the gate (to the north), not the start's
        // nearest point (60 nm west of it)
        assert_ne!(
            diverted_course_ok(&with, 50.9, 2.0),
            diverted_course_ok(&without, 50.9, 2.0)
        );
    }
}
