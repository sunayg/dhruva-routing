// SPDX-License-Identifier: GPL-3.0-or-later
//! The boat model, asked one heading or one leg at a time.
//!
//! This is a way in for a search that is not the isochrone one. It holds no
//! copy of the boat: the weather is read by the code `propagate` reads it
//! with, and the speeds are the ones `propagate` gets.
//!
//! Angles to the wind here are **signed, + when the wind is on starboard**.
//! (`propagate` and the polar code count the other way.)
//!
//! [`Motion::look`], [`Motion::head`] and [`Motion::hold`] do not allocate.

use crate::boat_speed::{
    Ctx, WeatherData, apparent_wind_ok, best_polar_and_boat_speed, deg2rad, heading_resolve,
    power_boat_speed, rad2deg, read_weather, transform_to_ground_frame,
};
use crate::config::{BoatModel, Config, positive_degrees};
use crate::geo::{LatLon, gc_destination, gc_inverse};
use crate::position::{DataMask, PropagationError};
use crate::weather::{Coverage, Weather};
use libm::{asin, cos, round, sin};

/// The grace a leg gives the polar's range, degrees: the wind moves a
/// little while a leg is sailed.
const GRACE_DEG: f64 = 2.0;
/// Rounding in an angle to the wind, degrees.
const ANGLE_EPS_DEG: f64 = 1e-6;
/// The slice of a leg when the one asked for is not a time, s.
const SLICE_S: f64 = 300.0;
/// The most slices in one leg; a longer leg is refused.
const SLICES_MAX: u32 = 100_000;

/// What to do over a wind or wave limit of the settings.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Limits {
    /// Refuse.
    Walls,
    /// Go on, and say so ([`Sea::over`], [`Sailed::over_s`]). A power
    /// boat's own limits still refuse, and so does the apparent wind limit
    /// where neither the wind nor the sea is over its limit.
    Counted,
}

/// The boat in the weather.
pub struct Motion<'a> {
    cfg: &'a Config,
    weather: &'a dyn Weather,
    /// [`Limits::Counted`]: the settings with no wind or wave limit, to
    /// read the weather with.
    open: Option<Config>,
    top_speed_kn: f64,
    /// [`light_winds`]: below these the boat uses its motor.
    light_kn: Vec<f64>,
    /// The settings with no motor, for a boat that has one and sails.
    sails: Option<Config>,
}

/// The weather at a place and time.
#[derive(Clone, Copy, Debug)]
pub struct Sea {
    /// True wind over the water; 0 if a power boat needs none and there is
    /// none.
    pub tws_kn: f64,
    /// Where it comes from, 0…360.
    pub twd_deg: f64,
    pub hs_m: Option<f64>,
    pub current_kn: f64,
    /// Over the wind or wave limit of the settings.
    pub over: bool,
    wd: WeatherData,
    t_ms: i64,
}

/// What the boat makes on one heading.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Made {
    pub heading_deg: f64,
    /// Course over the ground, 0…360.
    pub cog_deg: f64,
    pub sog_kn: f64,
    pub stw_kn: f64,
    /// Angle to the wind, −180…180, + when the wind is on starboard.
    pub twa_deg: f64,
    pub polar: Option<usize>,
    /// A sailing boat under its motor. Never set for a power boat.
    pub motor: bool,
    /// ... for the course lies outside its angles to the wind
    /// ([`Config::motor_past_range`]).
    pub motor_needed: bool,
}

/// Why the boat cannot go.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Refusal {
    NoWind,
    OverLimit,
    /// The angle to the wind is outside the range of the settings.
    OutsideRange,
    NoSpeed,
    Latitude,
    PowerLimit,
}

/// A leg, or the part of it that was sailed.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Sailed {
    pub arrival_ms: i64,
    /// Tacks and gybes, each [`Motion::turn_s`] long.
    pub turns: u32,
    /// Time over a wind or wave limit ([`Limits::Counted`]).
    pub over_s: f64,
    pub max_tws_kn: f64,
    /// When that was.
    pub max_tws_ms: i64,
    pub max_hs_m: Option<f64>,
    /// Some of it was sailed with no wave height known.
    pub waves_missing: bool,
    /// Where and when a limit was first passed.
    pub over_at: Option<(LatLon, i64)>,
    pub end: Helm,
    pub motor_s: f64,
    /// Of that, where [`Made::motor_needed`].
    pub motor_needed_s: f64,
}

/// How a leg ended.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum LegEnd {
    Done(Sailed),
    /// The wind no longer lets the boat hold the course, from here on.
    Turned {
        at: LatLon,
        time_ms: i64,
        so_far: Sailed,
    },
    Refused(Refusal),
}

/// What the boat was last sailing on.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Helm {
    /// As [`Made::twa_deg`]; `None` before any sailing.
    pub twa_deg: Option<f64>,
    pub polar: Option<usize>,
}

/// A turn that ends with the wind forward of the beam went through the
/// wind: a tack. Any other is a gybe.
pub fn is_tack(twa_deg: f64) -> bool {
    twa_deg.abs() < 90.0
}

/// The side the wind is on: 1 starboard, −1 port, `None` for neither (head
/// to wind, dead before it, or not a number).
fn side(twa_deg: f64) -> Option<i8> {
    let a = twa_deg.abs();
    if !(a > ANGLE_EPS_DEG && a < 180.0 - ANGLE_EPS_DEG) {
        return None;
    }
    Some(if twa_deg > 0.0 { 1 } else { -1 })
}

fn refusal(e: PropagationError) -> Refusal {
    match e {
        PropagationError::WindDataFailed => Refusal::NoWind,
        PropagationError::ExceededMaxSwell
        | PropagationError::ExceededMaxWind
        | PropagationError::ExceededWindVsCurrent => Refusal::OverLimit,
        PropagationError::ExceededMaxLatitude => Refusal::Latitude,
        PropagationError::PowerLimit => Refusal::PowerLimit,
        _ => Refusal::NoSpeed,
    }
}

/// The polar range, held to 0…180 as [`Config::degree_steps`] does.
fn range(cfg: &Config) -> (f64, f64) {
    let to = if cfg.to_deg.is_nan() {
        180.0
    } else {
        cfg.to_deg.clamp(0.0, 180.0)
    };
    let from = if cfg.from_deg.is_nan() {
        0.0
    } else {
        cfg.from_deg.clamp(0.0, 180.0)
    };
    (from.min(to), to)
}

fn top_speed(cfg: &Config) -> f64 {
    match &cfg.boat {
        BoatModel::Power(p) => p.cruise_kn.max(0.0),
        BoatModel::Sail(boat) => {
            let mut top = 0.0f64;
            for p in &boat.polars {
                for col in 0..p.tws_steps().len() {
                    for row in 0..p.twa_steps().len() {
                        // `max` passes over NaN
                        top = top.max(p.table_speed_kn(row, col));
                    }
                }
            }
            top *= cfg.upwind_efficiency.max(cfg.downwind_efficiency).max(1.0);
            if cfg.use_motor || cfg.motor_past_range {
                top = top.max(cfg.motor_speed_kn);
            }
            top
        }
    }
}

/// For each whole degree off the wind, the true wind below which the boat's
/// speed is under [`Config::motor_speed_threshold_kn`], kn. Nearer the wind
/// (or dead before it) than the boat gets along best, the speed is that of
/// its best tack or gybe: a boat tacks upwind in a good wind, motor or not.
/// Empty for a boat that uses no motor.
fn light_winds(cfg: &Config) -> Vec<f64> {
    let BoatModel::Sail(boat) = &cfg.boat else {
        return Vec::new();
    };
    if !cfg.use_motor {
        return Vec::new();
    }
    let (from, to) = range(cfg);
    let speed = |deg: usize, tws: f64| {
        let off = deg as f64;
        if off < from - 0.5 || off > to + 0.5 {
            return 0.0;
        }
        let off = off.max(from).min(to);
        let part = if off <= 90.0 {
            cfg.upwind_efficiency
        } else {
            cfg.downwind_efficiency
        };
        let best = boat
            .polars
            .iter()
            .filter_map(|p| p.speed(off, tws, false, false).ok())
            .filter(|v| v.is_finite())
            .fold(0.0, f64::max);
        best * part
    };
    let mut light = vec![f64::INFINITY; 181];
    // (the lightest wind that is enough: some tables slow down in a gale)
    for step in 0..=240u32 {
        if light.iter().all(|l| l.is_finite()) {
            break;
        }
        let tws = f64::from(step) * 0.25;
        let speeds: Vec<f64> = (0..=180).map(|deg| speed(deg, tws)).collect();
        // where the boat makes the most toward the wind, and away from it
        let gain = |deg: &usize| speeds[*deg] * cos(deg2rad(*deg as f64));
        let most = |a: &usize, b: &usize| gain(a).abs().total_cmp(&gain(b).abs());
        let up = (0..=90).max_by(most).unwrap_or(0);
        let down = (90..=180).max_by(most).unwrap_or(180);
        for (deg, light) in light.iter_mut().enumerate() {
            if light.is_infinite() && speeds[deg.clamp(up, down)] >= cfg.motor_speed_threshold_kn {
                *light = tws;
            }
        }
    }
    light
}

impl<'a> Motion<'a> {
    pub fn new(cfg: &'a Config, weather: &'a dyn Weather, limits: Limits) -> Motion<'a> {
        let open = (limits == Limits::Counted).then(|| {
            let mut open = cfg.clone();
            open.max_true_wind_kn = f64::INFINITY;
            open.max_swell_m = f64::INFINITY;
            open
        });
        Motion {
            cfg,
            weather,
            open,
            top_speed_kn: top_speed(cfg),
            light_kn: light_winds(cfg),
            sails: cfg.use_motor.then(|| Config {
                use_motor: false,
                ..cfg.clone()
            }),
        }
    }

    /// The weather at a place and time.
    pub fn look(&self, at: LatLon, t_ms: i64) -> Result<Sea, Refusal> {
        if !(at.lat_deg.is_finite() && at.lon_deg.is_finite()) {
            return Err(Refusal::NoWind);
        }
        let ctx = Ctx {
            cfg: self.open.as_ref().unwrap_or(self.cfg),
            weather: self.weather,
            t_ms,
        };
        let mut mask = DataMask::NONE;
        let wd = read_weather(&ctx, at, at, &mut mask).map_err(refusal)?;
        let hs_m = wd
            .waves
            .and_then(|w| w.hs_m.is_finite().then(|| w.hs_m.max(0.0)));
        let over = self.open.is_some()
            && ((wd.wind_known && wd.tws_over_water_kn > self.cfg.max_true_wind_kn)
                || hs_m.is_some_and(|h| h > self.cfg.max_swell_m));
        Ok(Sea {
            tws_kn: wd.tws_over_water_kn,
            twd_deg: positive_degrees(wd.twd_over_water_deg),
            hs_m,
            current_kn: wd.current_speed_kn,
            over,
            wd,
            t_ms,
        })
    }

    /// What the boat makes steering `heading_deg`.
    pub fn head(&self, sea: &Sea, heading_deg: f64, helm: Helm) -> Result<Made, Refusal> {
        self.head_with(sea, heading_deg, helm, 0.0)
    }

    /// What the boat makes holding `course_deg` over the ground: it steers
    /// into the current. [`Refusal::NoSpeed`] if the current is too strong.
    pub fn hold(&self, sea: &Sea, course_deg: f64, helm: Helm) -> Result<Made, Refusal> {
        self.hold_with(sea, course_deg, helm, 0.0)
    }

    /// [`Motion::head`] with the polar's range widened by `grace_deg` each
    /// way. The speed in the widened part is the speed at the range's edge.
    fn head_with(
        &self,
        sea: &Sea,
        heading_deg: f64,
        helm: Helm,
        grace_deg: f64,
    ) -> Result<Made, Refusal> {
        if !heading_deg.is_finite() {
            return Err(Refusal::NoSpeed);
        }
        let cfg = self.cfg;
        let wd = &sea.wd;
        let heading = positive_degrees(heading_deg);
        let twa = if wd.wind_known {
            heading_resolve(wd.twd_over_water_deg - heading)
        } else {
            0.0
        };
        let ground = |stw: f64| {
            transform_to_ground_frame(heading, stw, wd.current_dir_deg, wd.current_speed_kn)
        };
        let mut motor_needed = false;
        let (stw, cog, sog, polar, motor) = match &cfg.boat {
            BoatModel::Power(p) => {
                let b = power_boat_speed(p, wd, heading, 0.0).map_err(refusal)?;
                (b.stw, b.cog, b.sog, None, false)
            }
            BoatModel::Sail(boat) => {
                let motoring = || {
                    let (cog, sog) = ground(cfg.motor_speed_kn);
                    (cfg.motor_speed_kn, cog, sog, helm.polar, true)
                };
                let off = twa.abs();
                let (from, to) = range(cfg);
                let slack = grace_deg + ANGLE_EPS_DEG;
                if self.light(sea, off) {
                    motoring()
                } else if off >= from - slack && off <= to + slack {
                    // the classic's angle has the other sign
                    let asked = (-twa).signum() * off.max(from).min(to);
                    let ctx = Ctx {
                        cfg: self.sails.as_ref().unwrap_or(cfg),
                        weather: self.weather,
                        t_ms: sea.t_ms,
                    };
                    let with = |polar| {
                        let mut mask = DataMask::NONE;
                        best_polar_and_boat_speed(
                            &ctx,
                            wd,
                            asked,
                            heading,
                            f64::NAN, // turns are counted by `leg`
                            &mut mask,
                            polar,
                            &mut 0.0,
                        )
                    };
                    let mut made = with(helm.polar);
                    // Below the lightest wind of its table a boat already on
                    // a polar sails on, slower; so does one not yet on any.
                    if made.is_err() && helm.polar.is_none() {
                        for i in 0..boat.polars.len() {
                            if let Ok(slow) = with(Some(i))
                                && !made.as_ref().is_ok_and(|(b, _)| b.stw >= slow.0.stw)
                            {
                                made = Ok(slow);
                            }
                        }
                    }
                    match made {
                        Ok((b, polar)) => (b.stw, b.cog, b.sog, polar, false),
                        // a polar that says nothing here is slower than any
                        // motor threshold
                        Err(_) if cfg.use_motor => motoring(),
                        Err(e) => return Err(refusal(e)),
                    }
                } else if cfg.motor_past_range {
                    motor_needed = true;
                    motoring()
                } else {
                    return Err(Refusal::OutsideRange);
                }
            }
        };
        // Counted, with the wind or the sea over its limit: the apparent
        // wind is over with it, and is not a wall of its own then
        if matches!(cfg.boat, BoatModel::Sail(_))
            && !sea.over
            && !apparent_wind_ok(cfg, stw, twa, wd.tws_over_water_kn)
        {
            return Err(Refusal::OverLimit);
        }
        if !(sog.is_finite() && sog > 1e-3 && cog.is_finite()) {
            return Err(Refusal::NoSpeed);
        }
        Ok(Made {
            heading_deg: heading,
            cog_deg: positive_degrees(cog),
            sog_kn: sog,
            stw_kn: stw,
            twa_deg: twa,
            polar,
            motor,
            motor_needed,
        })
    }

    fn hold_with(
        &self,
        sea: &Sea,
        course_deg: f64,
        helm: Helm,
        grace_deg: f64,
    ) -> Result<Made, Refusal> {
        if !course_deg.is_finite() || sea.current_kn == 0.0 {
            return self.head_with(sea, course_deg, helm, grace_deg);
        }
        // Find the heading as if every angle could be sailed, then ask
        // whether that one can: the course itself may be outside the range
        // when the heading is not.
        // (with the motor for those outside the range, every angle can)
        let probe_deg = if self.cfg.motor_past_range {
            grace_deg
        } else {
            f64::INFINITY
        };
        // the current across the course, + to the right
        let across_kn = sea.current_kn * sin(deg2rad(sea.wd.current_dir_deg - course_deg));
        let mut heading = course_deg;
        for pass in 0..30 {
            let made = self.head_with(sea, heading, helm, probe_deg)?;
            let s = -across_kn / made.stw_kn;
            if !(-1.0..=1.0).contains(&s) {
                return Err(Refusal::NoSpeed);
            }
            let step = heading_resolve(course_deg + rad2deg(asin(s)) - heading);
            if step.abs() < 0.01 {
                heading += step;
                break;
            }
            // halve the steps if whole ones go to and fro
            heading += if pass < 15 { step } else { step / 2.0 };
        }
        let made = self.head_with(sea, heading, helm, grace_deg)?;
        if heading_resolve(made.cog_deg - course_deg).abs() > 0.1 {
            return Err(Refusal::NoSpeed);
        }
        Ok(made)
    }

    /// The heading with the wind on the given side that gets the boat toward
    /// `toward_deg` fastest; `None` if none gets it any nearer.
    pub fn best_vmg(&self, sea: &Sea, toward_deg: f64, starboard: bool) -> Option<Made> {
        if !toward_deg.is_finite() {
            return None;
        }
        let (from, to) = match &self.cfg.boat {
            BoatModel::Sail(_) if !self.cfg.use_motor || self.cfg.motor_past_range => {
                range(self.cfg)
            }
            _ => (0.0, 180.0),
        };
        let sign = if starboard { -1.0 } else { 1.0 };
        let helm = Helm {
            twa_deg: None,
            polar: None,
        };
        let mut best: Option<(f64, f64, Made)> = None; // (gain, angle, made)
        let try_angle = |angle: f64, best: &mut Option<(f64, f64, Made)>| {
            let Ok(made) = self.head(sea, sea.twd_deg + sign * angle, helm) else {
                return;
            };
            let gain = made.sog_kn * cos(deg2rad(made.cog_deg - toward_deg));
            if gain > best.map_or(0.0, |b| b.0) {
                *best = Some((gain, angle, made));
            }
        };
        // every 5°, then every 1° round the best
        for k in 0..=36 {
            let angle = (from + 5.0 * f64::from(k)).min(to);
            try_angle(angle, &mut best);
            if angle >= to {
                break;
            }
        }
        let coarse = best?.1;
        for k in -4..=4 {
            let angle = coarse + f64::from(k);
            if k != 0 && angle >= from && angle <= to {
                try_angle(angle, &mut best);
            }
        }
        best.map(|b| b.2)
    }

    /// Sails the great circle from `from` to `to` in slices of `slice_s`,
    /// with the weather read at the start of each.
    ///
    /// A course the boat cannot hold refuses the leg in its first slice and
    /// ends it ([`LegEnd::Turned`]) in a later one. No wind or a limit
    /// refuses the leg in any slice.
    pub fn leg(
        &self,
        from: LatLon,
        to: LatLon,
        depart_ms: i64,
        slice_s: f64,
        helm: Helm,
    ) -> LegEnd {
        let finite = |p: LatLon| p.lat_deg.is_finite() && p.lon_deg.is_finite();
        if !(finite(from) && finite(to)) {
            return LegEnd::Refused(Refusal::NoSpeed);
        }
        let slice_s = if slice_s.is_finite() && slice_s >= 1.0 {
            slice_s
        } else {
            SLICE_S
        };
        let mut sailed = Sailed {
            arrival_ms: depart_ms,
            turns: 0,
            over_s: 0.0,
            max_tws_kn: 0.0,
            max_tws_ms: depart_ms,
            max_hs_m: None,
            waves_missing: false,
            over_at: None,
            end: helm,
            motor_s: 0.0,
            motor_needed_s: 0.0,
        };
        let (bearing, distance_nm) = gc_inverse(from, to);
        if !(bearing.is_finite() && distance_nm.is_finite()) {
            return LegEnd::Refused(Refusal::NoSpeed);
        }
        if distance_nm < 1e-6 {
            return LegEnd::Done(sailed);
        }
        let (mut elapsed_s, mut done_nm) = (0.0f64, 0.0f64);
        for slice in 0..SLICES_MAX {
            let mut at = LatLon {
                lat_deg: from.lat_deg,
                lon_deg: heading_resolve(from.lon_deg),
            };
            let mut course = bearing;
            if slice > 0 {
                at = gc_destination(from, bearing, done_nm);
                let (c, left_nm) = gc_inverse(at, to);
                // nearer than this the course to `to` is mostly rounding
                if left_nm > 0.1 {
                    course = c;
                }
            }
            let time_ms = sailed.arrival_ms;
            let sea = match self.look(at, time_ms) {
                Ok(sea) => sea,
                Err(e) => return LegEnd::Refused(e),
            };
            let made = match self.hold_with(&sea, course, sailed.end, GRACE_DEG) {
                Ok(made) => made,
                Err(Refusal::OutsideRange | Refusal::NoSpeed) if slice > 0 => {
                    return LegEnd::Turned {
                        at,
                        time_ms,
                        so_far: sailed,
                    };
                }
                Err(e) => return LegEnd::Refused(e),
            };

            let mut lost_s = 0.0;
            if !made.motor && matches!(self.cfg.boat, BoatModel::Sail(_)) {
                if let Some(now) = side(made.twa_deg) {
                    if sailed.end.twa_deg.and_then(side).is_some_and(|w| w != now) {
                        sailed.turns += 1;
                        lost_s += self.turn_s(made.twa_deg);
                    }
                    sailed.end.twa_deg = Some(made.twa_deg);
                }
                // as `propagate`: no charge for leaving the first sail plan
                if sailed.end.polar.is_some_and(|p| p > 0) && made.polar != sailed.end.polar {
                    lost_s += self.cfg.sail_plan_change_time_s.max(0.0);
                }
                sailed.end.polar = made.polar;
            }

            let left_nm = distance_nm - done_nm;
            let mut run_s = slice_s;
            let mut step_nm = made.sog_kn * slice_s / 3600.0;
            let last = step_nm >= left_nm - 1e-9;
            if last {
                run_s = left_nm.max(0.0) / made.sog_kn * 3600.0;
                step_nm = left_nm;
            }
            let spent_s = lost_s + run_s;

            if sea.tws_kn > sailed.max_tws_kn {
                (sailed.max_tws_kn, sailed.max_tws_ms) = (sea.tws_kn, time_ms);
            }
            if let Some(h) = sea.hs_m {
                sailed.max_hs_m = Some(sailed.max_hs_m.map_or(h, |m| m.max(h)));
            } else {
                sailed.waves_missing = true;
            }
            if sea.over {
                sailed.over_s += spent_s;
                sailed.over_at.get_or_insert((at, time_ms));
            }
            if made.motor {
                sailed.motor_s += spent_s;
                if made.motor_needed {
                    sailed.motor_needed_s += spent_s;
                }
            }
            elapsed_s += spent_s;
            done_nm += step_nm;
            // (`as` holds a huge or NaN time to a number)
            sailed.arrival_ms = depart_ms.saturating_add(round(elapsed_s * 1000.0) as i64);
            if last {
                return LegEnd::Done(sailed);
            }
        }
        LegEnd::Refused(Refusal::NoSpeed)
    }

    /// No boat speed through the water is over this: the polars' fastest
    /// (or the motor's, or a power boat's cruise speed). The current is not
    /// counted.
    pub fn top_speed_kn(&self) -> f64 {
        self.top_speed_kn
    }

    /// The angles to the wind the boat may be steered at, from and to: the
    /// polar's range, or 0–180 for a boat with a motor.
    pub fn range_deg(&self) -> (f64, f64) {
        match &self.cfg.boat {
            BoatModel::Sail(_) if !(self.cfg.use_motor || self.cfg.motor_past_range) => {
                range(self.cfg)
            }
            _ => (0.0, 180.0),
        }
    }

    /// Does the forecast reach this time? [`Motion::look`] does not ask:
    /// a boat that needs no wind would go on for ever.
    pub fn covers(&self, t_ms: i64) -> Coverage {
        self.weather.covers(t_ms, self.cfg.currents)
    }

    /// A power boat: it never tacks.
    pub fn motors(&self) -> bool {
        matches!(self.cfg.boat, BoatModel::Power(_))
    }

    /// Is the wind so light that the boat uses its motor, `off_deg` off it?
    fn light(&self, sea: &Sea, off_deg: f64) -> bool {
        // (`as` holds an angle that is no number to 0)
        let light_kn = self.light_kn.get(off_deg.round() as usize);
        light_kn.is_some_and(|&l| !(sea.wd.wind_known && sea.tws_kn >= l))
    }

    /// Time lost changing sides: `twa_deg` is the angle to the wind after
    /// the turn, which says if it was a tack or a gybe ([`is_tack`]).
    pub fn turn_s(&self, twa_deg: f64) -> f64 {
        let set = if is_tack(twa_deg) {
            self.cfg.tacking_time_s
        } else {
            self.cfg.jibing_time_s
        };
        if set.is_finite() && set > 0.0 {
            set
        } else {
            60.0
        }
    }
}
