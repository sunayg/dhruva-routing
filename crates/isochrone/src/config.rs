// SPDX-License-Identifier: GPL-3.0-or-later
//
// Ported from weather_routing_pi v1.15.45.7 (commit
// ed07e567c22e5c65d1711f7a4ded654101912043):
//   include/RouteMap.h (RouteMapConfiguration), src/RouteMap.cpp
//   (RouteMapConfiguration::Update: DegreeSteps, longitudes, bearing),
//   src/WeatherRouting.cpp (DefaultConfiguration), src/Utilities.cpp
//   (average_longitude):
//     Copyright (C) 2015 by OpenCPN development team;
//     Copyright (C) 2016 by Sean D'Epagnier (GPL-3.0-or-later).
//
//! The settings of one routing run, as the classic plugin has them.

use crate::geo::{LatLon, gc_inverse};
use libm::{atan2, cos, sin};
use polar::{Boat, PowerProfile};

use core::f64::consts::PI;

fn deg2rad(d: f64) -> f64 {
    PI * d / 180.0
}
fn rad2deg(r: f64) -> f64 {
    180.0 * r / PI
}

/// `positive_degrees`: 0…360 (bounded for any finite input).
pub(crate) fn positive_degrees(degrees: f64) -> f64 {
    if !degrees.is_finite() {
        return f64::NAN;
    }
    let mut d = degrees;
    if d.abs() >= 1.0e6 {
        d = libm::fmod(d, 360.0);
    }
    while d < 0.0 {
        d += 360.0;
    }
    while d >= 360.0 {
        d -= 360.0;
    }
    d
}

/// `average_longitude`.
fn average_longitude(lon1: f64, lon2: f64) -> f64 {
    let (r1, r2) = (deg2rad(lon1), deg2rad(lon2));
    let (x1, x2) = (cos(r1), cos(r2));
    let (y1, y2) = (sin(r1), sin(r2));
    rad2deg(atan2((y1 + y2) / 2.0, (x1 + x2) / 2.0))
}

/// How a step moves the boat: `RouteMapConfiguration::Integrator`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Integrator {
    /// One great-circle leg on the course and speed at the start point.
    Newton,
    /// Four-point Runge-Kutta (`Position::rk_step`).
    RungeKutta,
}

/// How long one isochrone step is (design §3.3).
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Step {
    /// The classic: one length for the whole run (`DeltaTime`); the caller
    /// shortens it near the start and end as `RouteMap::DetermineDeltaTime`.
    Fixed(f64),
    /// New in Dhruva: the length follows the distance to the nearest
    /// hazard, held between `min_s` and `max_s`. `propagate` takes the
    /// step length it is given; the caller picks it by this rule.
    FollowWater { min_s: f64, max_s: f64 },
}

/// The boat's speed model.
#[derive(Clone, Debug)]
#[allow(clippy::large_enum_variant)] // one per run; boxing would change the interface
pub enum BoatModel {
    /// Sail: polars and cross-over contours, tacks and jibes.
    Sail(Boat),
    /// Power: cruise speed with optional wave and wind tables and limits.
    Power(PowerProfile),
}

/// Classic `RouteMapConfiguration`, the part that bears on one step.
///
/// Defaults ([`Config::new`]) are the ones the classic plugin starts with
/// (`WeatherRouting::DefaultConfiguration` and the XML loader). Design
/// §3.2 asks for a few different ones (max diverted course 120°, true wind
/// angles 40…160 by 10, and the exact last leg): [`Config::new_route_defaults`]
/// has those; they are not the classic's, and the golden tests use the
/// classic's.
#[derive(Clone, Debug)]
pub struct Config {
    /// Start of the passage (`StartLat`, `StartLon`). Set with
    /// [`Config::set_route`].
    pub start: LatLon,
    /// End of the passage (`EndLat`, `EndLon`).
    pub end: LatLon,
    /// Initial great-circle bearing start → end, degrees true
    /// (`StartEndBearing`). Set with [`Config::set_route`].
    pub start_end_bearing_deg: f64,
    /// Longitudes are 0…360 (`positive_longitudes`): set when the passage
    /// is near 180°. Set with [`Config::set_route`].
    pub positive_longitudes: bool,

    pub step: Step,
    pub boat: BoatModel,
    pub integrator: Integrator,

    /// True wind angles tried, relative to the wind (not true, not
    /// magnetic): `from_deg` … `to_deg` by `by_deg`, on both tacks
    /// (`FromDegree`, `ToDegree`, `ByDegrees`). Sail only.
    pub from_deg: f64,
    pub to_deg: f64,
    pub by_deg: f64,
    /// Classic `OptimizeTacking`: between the best upwind and downwind
    /// VMG angles the polar sails the VMG angle and gives the speed made
    /// good on the asked course (the "optimal angles" of the panel).
    pub optimize_tacking: bool,
    /// How the last leg to the end point is solved. `false` (the classic,
    /// [`Config::new`]): `RoutePoint::PropagateToPoint` never updates its
    /// course over ground, so it only finds the heading when the end is
    /// within 180° counter-clockwise of the wind-from direction; for any
    /// other end the arrival falls back to the end of the step (up to a
    /// step too late, `Warning::ArrivalEstimated`). `true`
    /// ([`Config::new_route_defaults`]): the heading is solved properly,
    /// course over ground and current included.
    pub exact_arrival: bool,
    /// The run goes to an end line, not a point (set by `run::route`). The
    /// classic's "it is not an error if there is land after we reach the
    /// end" then does not apply: a leg is checked all the way, so a barrier
    /// on the line sees every leg that goes through it.
    pub end_is_line: bool,
    /// The end line (set by `run::route`). The course-angle and
    /// diverted-course limits then measure toward the nearest point of the
    /// line from each place, not toward `end`.
    pub(crate) end_line: Option<crate::end_line::LineGeom>,
    /// The classic drops a point with fewer than 3 children. With this set
    /// the **start point of the run** goes on with whatever children
    /// survive, even one (each is still checked against the hazards). Not
    /// classic; `false` keeps the classic rule (the golden runs).
    pub keep_start_with_any_child: bool,
    /// Power boats try true headings all round (0°, step, 2·step …) instead
    /// of angles to the wind (design §5.2: every 10°; 5° near hazards).
    pub power_heading_step_deg: f64,

    pub max_diverted_course_deg: f64,
    pub max_course_angle_deg: f64,
    pub max_search_angle_deg: f64,
    pub max_true_wind_kn: f64,
    pub max_apparent_wind_kn: f64,
    pub max_swell_m: f64,
    pub max_latitude_deg: f64,
    /// Seconds lost in a tack, a jibe and a change of sail plan.
    pub tacking_time_s: f64,
    pub jibing_time_s: f64,
    pub sail_plan_change_time_s: f64,
    /// `WindVSCurrent`: 0 = off. Otherwise a step is refused where
    /// `wind · current + wind_vs_current < 0` (wind against current).
    pub wind_vs_current: f64,
    /// `WindStrength`: factor on the wind speed.
    pub wind_strength: f64,
    pub upwind_efficiency: f64,
    pub downwind_efficiency: f64,
    pub night_efficiency: f64,
    /// Use the current in the weather (`Currents`).
    pub currents: bool,
    /// `InvertedRegions`; used by the merge, kept here with the rest.
    pub inverted_regions: bool,
    /// Sail with an engine: below `motor_speed_threshold_kn` the boat
    /// motors at `motor_speed_kn`.
    pub use_motor: bool,
    pub motor_speed_threshold_kn: f64,
    pub motor_speed_kn: f64,
    /// Outside `from_deg` … `to_deg` the boat motors at `motor_speed_kn`,
    /// whatever `use_motor` says. Only `passage` sets it, where there is no
    /// other way.
    pub motor_past_range: bool,
    /// A sailing boat may wait at anchor where the charts show no more than
    /// this, m; `None`: it never anchors. Only `passage` reads it.
    pub anchor_deepest_m: Option<f64>,
    /// What the safety check is asked for (design §6.2). Only used when a
    /// [`Hazards`](crate::hazards::Hazards) other than `NoHazards` is given.
    pub hazard: HazardSettings,
}

/// How the land and depth check is asked (design §6.2, G17).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct HazardSettings {
    /// Chart depth the boat needs, metres (`min-depth-m`).
    pub min_depth_m: f64,
    /// Clearance from point dangers, metres (`clearance-m`).
    pub clearance_m: f64,
    /// "Avoid areas with unknown depth": reject a leg whose depth could
    /// not be checked instead of keeping it and listing it.
    pub avoid_unknown: bool,
}

impl Default for HazardSettings {
    fn default() -> Self {
        HazardSettings {
            min_depth_m: 0.0,
            clearance_m: 0.0,
            avoid_unknown: false,
        }
    }
}

/// Near hazards the fan of headings goes by at most this many degrees
/// (design §3.3).
pub const FINE_HEADING_STEP_DEG: f64 = 5.0;

impl Config {
    /// The headings step near hazards: the setting, or
    /// [`FINE_HEADING_STEP_DEG`] if that is finer.
    pub fn fine_step_deg(&self, step_deg: f64) -> f64 {
        if step_deg.is_nan() {
            FINE_HEADING_STEP_DEG
        } else {
            step_deg.min(FINE_HEADING_STEP_DEG)
        }
    }

    /// The classic's defaults for this boat. Start and end are the same
    /// point (0°, 0°) until [`Config::set_route`].
    pub fn new(boat: BoatModel) -> Config {
        let origin = LatLon {
            lat_deg: 0.0,
            lon_deg: 0.0,
        };
        Config {
            start: origin,
            end: origin,
            start_end_bearing_deg: 0.0,
            positive_longitudes: false,
            step: Step::Fixed(3600.0),
            boat,
            integrator: Integrator::Newton,
            from_deg: 0.0,
            to_deg: 180.0,
            by_deg: 5.0,
            optimize_tacking: false,
            exact_arrival: false,
            end_is_line: false,
            end_line: None,
            keep_start_with_any_child: false,
            power_heading_step_deg: 10.0,
            max_diverted_course_deg: 90.0,
            max_course_angle_deg: 180.0,
            max_search_angle_deg: 120.0,
            max_true_wind_kn: 50.0,
            max_apparent_wind_kn: 50.0,
            max_swell_m: 20.0,
            max_latitude_deg: 90.0,
            tacking_time_s: 0.0,
            jibing_time_s: 0.0,
            sail_plan_change_time_s: 0.0,
            wind_vs_current: 0.0,
            wind_strength: 1.0,
            upwind_efficiency: 1.0,
            downwind_efficiency: 1.0,
            night_efficiency: 1.0,
            currents: false,
            inverted_regions: false,
            use_motor: false,
            motor_speed_threshold_kn: 2.0,
            motor_speed_kn: 5.0,
            motor_past_range: false,
            anchor_deepest_m: None,
            hazard: HazardSettings::default(),
        }
    }

    /// What a new route starts with in Dhruva (design §3.2): the classic
    /// values of [`Config::new`] except true wind angles 40…160 by 10 and
    /// a maximum diverted course of 120°. **These two are not the classic's**
    /// (`WeatherRouting::DefaultConfiguration` has 0…180 by 5 and 90°); the
    /// design chose them. Everything else is the same as [`Config::new`].
    pub fn new_route_defaults(boat: BoatModel) -> Config {
        Config {
            from_deg: 40.0,
            to_deg: 160.0,
            by_deg: 10.0,
            max_diverted_course_deg: 120.0,
            exact_arrival: true,
            ..Config::new(boat)
        }
    }

    /// The part of `RouteMapConfiguration::Update` that does not read
    /// OpenCPN: longitudes become 0…360 when the passage is within 90° of
    /// the antimeridian, and the start → end bearing is worked out.
    pub fn set_route(&mut self, start: LatLon, end: LatLon) {
        self.start = start;
        self.end = end;
        self.positive_longitudes = average_longitude(start.lon_deg, end.lon_deg).abs() > 90.0;
        if self.positive_longitudes {
            self.start.lon_deg = positive_degrees(start.lon_deg);
            self.end.lon_deg = positive_degrees(end.lon_deg);
        }
        self.start_end_bearing_deg = gc_inverse(self.start, self.end).0;
    }

    /// `DegreeSteps`: the angles to the wind tried, sorted, both tacks.
    /// `from` and `to` are held to 0…180 and `by` to 0.1…60, as the
    /// classic does, so the list is at most 3,602 long.
    pub fn degree_steps(&self) -> Vec<f64> {
        self.degree_steps_by(self.by_deg)
    }

    /// [`Config::degree_steps`] with `by_deg` in place of the setting.
    pub fn degree_steps_by(&self, by_deg: f64) -> Vec<f64> {
        fn clamp(x: f64, lo: f64, hi: f64, if_nan: f64) -> f64 {
            if x.is_nan() {
                if_nan
            } else if x > hi {
                hi
            } else if x < lo {
                lo
            } else {
                x
            }
        }
        let mut from = clamp(self.from_deg, 0.0, 180.0, 0.0);
        let to = clamp(self.to_deg, 0.0, 180.0, 180.0);
        if from > to {
            from = to;
        }
        let by = clamp(by_deg, 0.1, 60.0, 5.0);
        let mut steps = Vec::new();
        let mut step = from;
        while step <= to + 1e-3 && steps.len() < 4000 {
            steps.push(step);
            if step > 0.0 && step < 180.0 {
                steps.push(-step);
            }
            step += by;
        }
        steps.sort_by(|a, b| a.total_cmp(b));
        steps
    }

    /// The headings a power boat tries: `0, s, 2s, …` under 360, true.
    /// `s` is held to 1°…90° (a NaN step becomes 10°).
    pub fn power_headings(&self) -> Vec<f64> {
        self.power_headings_by(self.power_heading_step_deg)
    }

    /// [`Config::power_headings`] with `step_deg` in place of the setting.
    pub fn power_headings_by(&self, step_deg: f64) -> Vec<f64> {
        let s = if step_deg.is_nan() {
            10.0
        } else {
            step_deg.clamp(1.0, 90.0)
        };
        let mut out = Vec::new();
        let mut k = 0u32;
        loop {
            let h = f64::from(k) * s;
            if h >= 360.0 {
                break;
            }
            out.push(h);
            k += 1;
        }
        out
    }
}
