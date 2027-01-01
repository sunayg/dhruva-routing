// SPDX-License-Identifier: GPL-3.0-or-later
//! The Compute job (design §7.4, §4.1, §6.2), written against small traits
//! so it runs natively in tests; the real ones are in `plugin.rs`.
//!
//! What a run does, in order, each stage said in the progress row:
//!
//! 1. "Loading weather…": reads the polar from the plugin's storage and
//!    copies the wind (and current, waves) from the field store, once.
//! 2. "Checking charts…": asks `chart-query` for the safety depth, then the
//!    engine asks for a mask and for legs as it goes.
//! 3. Runs the trip (`trip::plan`, one leg when there are no via points),
//!    saying "<time> · <n> nm to go" after each step, and asking whether to
//!    stop at every step.
//!
//! Chart calls are made here, in the job, and nowhere else.

use crate::boat_limits;
use crate::chart::{ChartCalls, ChartHazards, Policy};
use crate::digest::{self, Digest};
use crate::fields::{Choice, FieldSource, FieldWeather, Limits, Want, WeatherProblem};
use crate::fronts::Front;
use crate::limits::run_min_depth_m;
use crate::panel::trip_min;
use crate::progress::{CHECKING_CHARTS, LOADING_WEATHER, Reporter};
use crate::text;
use crate::typical;
use crate::way::{Way, way_of};
use dhruva_plugin_sdk::dhruva::plugin::chart_query::{
    CheckOptions, MaskArea, SafetyGrid, Segment, SegmentResult,
};
use dhruva_plugin_sdk::dhruva::plugin::fields::{Bbox, FieldInfo, GridSet};
use dhruva_plugin_sdk::dhruva::plugin::types::HostError;
use dhruva_plugin_sdk::prelude::Feature;
use isochrone::config::{BoatModel, Config};
use isochrone::geo::{LatLon, gc_distance_nm};
use isochrone::hazards::Hazards;
use isochrone::hazards::SegmentClass;
use isochrone::position::DataMask;
use isochrone::propagate::Counts;
use isochrone::result::{BlockReason, Finish, FuelField, RoutePoint, Warning};
use isochrone::weather::Weather;
use polar::{Boat, Polar, PowerProfile};
use serde::{Deserialize, Serialize};
use std::cell::{Cell, RefCell};
use trip::{
    BlockCache, CALM_MPS, Leave, PointKind, Settings, Side, Trip, TripStatus, TripWarning, Waypoint,
};

/// What a running job can do: say how it is going, ask whether to stop,
/// tell the time, wait.
pub trait JobIo {
    /// Has the person (or the engine) cancelled the job? Asked at every
    /// step, so it must be cheap.
    fn cancelled(&self) -> bool;
    /// `jobs.progress`: a fraction (or none, for a stage line) and a line
    /// of text. A refusal is ignored.
    fn report(&self, fraction: Option<f32>, text: &str);
    /// Seconds since the job started (a monotonic clock).
    fn elapsed_s(&self) -> f64;
    /// Waits. The real one checks for cancel in slices.
    fn sleep_ms(&self, ms: u64);
    /// Replaces the search lines on the chart. Called at most once a
    /// second; empty takes them off. The default shows nothing.
    fn show_isochrones(&self, _features: Vec<Feature>) {}
}

/// Everything the job needs from the host.
pub trait Host: ChartCalls + FieldSource + JobIo {
    /// A whole file of the plugin's storage.
    fn read_file(&self, name: &str) -> Result<Vec<u8>, String>;
}

/// What the engine may hold: the run keeps 80% of this. Below the 256 MiB
/// the plugin has, with room for the copied weather, the mask and the
/// component itself.
pub const BUDGET_BYTES: u64 = 160 * 1024 * 1024;

/// What the person is told when the run does not fit the device.
pub const TOO_BIG_TEXT: &str = text::TOO_BIG;

#[derive(Clone, Copy, Debug, Deserialize, Serialize, PartialEq)]
pub struct Pos {
    pub lat_deg: f64,
    pub lon_deg: f64,
}

impl Pos {
    fn ll(self) -> LatLon {
        LatLon {
            lat_deg: self.lat_deg,
            lon_deg: self.lon_deg,
        }
    }
}

/// Which side of a mark the boat passes.
#[derive(Clone, Copy, Debug, Deserialize, Serialize, PartialEq)]
#[serde(rename_all = "snake_case")]
pub enum SideSpec {
    /// The mark is left to port.
    Port,
    Starboard,
}

fn default_clearance_nm() -> f64 {
    0.2
}

/// A place between the start and the end, as the person set it.
#[derive(Clone, Debug, Deserialize, Serialize, PartialEq)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum WaypointSpec {
    /// Pass through a point.
    Via {
        at: Pos,
        #[serde(default)]
        name: Option<String>,
    },
    /// Arrive, stay, leave.
    Stop {
        at: Pos,
        #[serde(default)]
        name: Option<String>,
        stay_h: f64,
    },
    /// Leave a mark to port or starboard, at least `clearance_nm` off.
    Round {
        at: Pos,
        side: SideSpec,
        #[serde(default = "default_clearance_nm")]
        clearance_nm: f64,
        #[serde(default)]
        name: Option<String>,
    },
    /// Pass between two points.
    Between {
        a: Pos,
        b: Pos,
        #[serde(default = "default_clearance_nm")]
        clearance_nm: f64,
        #[serde(default)]
        name: Option<String>,
    },
}

impl WaypointSpec {
    fn name(&self) -> Option<String> {
        match self {
            WaypointSpec::Via { name, .. }
            | WaypointSpec::Stop { name, .. }
            | WaypointSpec::Round { name, .. }
            | WaypointSpec::Between { name, .. } => name.clone().filter(|n| !n.is_empty()),
        }
    }

    /// Where the leg to it is aimed.
    fn reference(&self) -> LatLon {
        match self {
            WaypointSpec::Via { at, .. }
            | WaypointSpec::Stop { at, .. }
            | WaypointSpec::Round { at, .. } => at.ll(),
            WaypointSpec::Between { a, b, .. } => trip::gate::mid_point(a.ll(), b.ll()),
        }
    }

    fn waypoint(&self) -> Waypoint {
        match self {
            WaypointSpec::Via { at, .. } => Waypoint::PassThrough(at.ll()),
            WaypointSpec::Stop { at, stay_h, .. } => Waypoint::Stop {
                at: at.ll(),
                leave: Leave::After {
                    stay_s: (stay_h.max(0.0) * 3600.0).round() as i64,
                },
            },
            WaypointSpec::Round {
                at,
                side,
                clearance_nm,
                ..
            } => Waypoint::Round {
                mark: at.ll(),
                side: match side {
                    SideSpec::Port => Side::Port,
                    SideSpec::Starboard => Side::Starboard,
                },
                clearance_nm: *clearance_nm,
            },
            WaypointSpec::Between {
                a, b, clearance_nm, ..
            } => Waypoint::Between {
                a: a.ll(),
                b: b.ll(),
                clearance_nm: *clearance_nm,
            },
        }
    }
}

/// Where a run's wind comes from.
#[derive(Clone, Debug, Default, Deserialize, Serialize, PartialEq)]
#[serde(rename_all = "snake_case", deny_unknown_fields)]
pub enum WindSpec {
    /// The first of the forecasts that cover the start.
    #[default]
    Best,
    /// The forecast the person chose, by field id.
    Field(String),
    /// The same wind everywhere, set by hand; `from_deg` is true.
    Hand { tws_kn: f64, from_deg: f64 },
    /// Wind is not looked at (a motor boat).
    None,
}

/// What the boat is.
#[derive(Clone, Debug, Deserialize, Serialize, PartialEq)]
#[serde(rename_all = "snake_case", deny_unknown_fields)]
pub enum BoatSpec {
    /// A polar file in the plugin's storage.
    File(String),
    /// One of the typical boats, by id.
    Typical(String),
    /// Goes at one speed.
    Motor { cruise_kn: f64 },
}

/// Strongest wind and fastest motor boat a request may name, knots.
const MAX_HAND_KN: f64 = 100.0;
const MAX_CRUISE_KN: f64 = 100.0;

/// The request, as the job's `spec` argument (JSON).
#[derive(Clone, Debug, Deserialize, Serialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct RunSpec {
    pub start: Pos,
    pub end: Pos,
    pub departure_ms: i64,
    /// It left "Now", so Change offers Now again and not that moment.
    #[serde(default)]
    pub left_now: bool,
    /// It started at the boat, so Change offers "The boat" again and not
    /// that position.
    #[serde(default)]
    pub from_boat: bool,
    /// The name of the start, as the person picked it (a mark's name).
    #[serde(default)]
    pub from_name: Option<String>,
    pub boat: BoatSpec,
    /// Places to pass through, in order.
    #[serde(default)]
    pub via: Vec<Pos>,
    /// Stops, via marks and gates, in order, after any `via` points.
    #[serde(default)]
    pub waypoints: Vec<WaypointSpec>,
    /// Read by nothing: the search picks its own steps. Kept so that a
    /// plan saved before still loads.
    #[serde(default)]
    pub delta_time_s: Option<f64>,
    #[serde(default)]
    pub currents: bool,
    #[serde(default)]
    pub waves: bool,
    #[serde(default)]
    pub wind: WindSpec,
    #[serde(default)]
    pub min_depth_m: Option<f64>,
    #[serde(default)]
    pub clearance_m: Option<f64>,
    #[serde(default)]
    pub avoid_unknown: bool,
    /// The name of the end, as the person picked it (a mark's name): the
    /// draft's name says "to <name>" instead of "to End".
    #[serde(default)]
    pub end_name: Option<String>,
    /// The boat's most wind, true, knots, as it was when the run was made.
    /// None in plans from before there was one.
    #[serde(default)]
    pub max_wind_kn: Option<f64>,
    /// The boat's highest waves, metres; as `max_wind_kn`.
    #[serde(default)]
    pub max_waves_m: Option<f64>,
    /// The boat's time for a tack, seconds; as `max_wind_kn`. None: 60 s.
    #[serde(default)]
    pub tack_s: Option<f64>,
    /// The boat's time for a gybe, seconds; as `tack_s`.
    #[serde(default)]
    pub gybe_s: Option<f64>,
    /// A sailing boat is steered no farther off the wind than this, degrees.
    /// None: 160.
    #[serde(default)]
    pub downwind_deg: Option<f64>,
    /// Its speed under motor where no way stays inside its angles to the
    /// wind, knots. None: 5.
    #[serde(default)]
    pub needed_motor_kn: Option<f64>,
    /// A sailing boat's motor for light wind. None: it only sails (and so
    /// did every plan from before there was one).
    #[serde(default)]
    pub motor: Option<MotorSpec>,
    /// A sailing boat may wait at anchor in water no deeper than this,
    /// metres. None: it never anchors.
    #[serde(default)]
    pub anchor: Option<f64>,
}

/// When a sailing boat motors, and how fast, knots.
#[derive(Clone, Copy, Debug, Deserialize, Serialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct MotorSpec {
    pub below_kn: f64,
    pub kn: f64,
}

/// One forecast, for the panel's "Wind: …" line and its choice.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct ForecastInfo {
    pub field_id: String,
    pub publisher: String,
    pub dataset: String,
    pub model: String,
    pub run_time_ms: i64,
    pub last_valid_ms: i64,
}

impl From<&Choice> for ForecastInfo {
    fn from(c: &Choice) -> ForecastInfo {
        ForecastInfo {
            field_id: c.field_id.clone(),
            publisher: c.publisher.clone(),
            dataset: c.dataset.clone(),
            model: c.source.clone(),
            run_time_ms: c.run_time_ms,
            last_valid_ms: c.last_valid_ms,
        }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct RoutePt {
    pub lat_deg: f64,
    pub lon_deg: f64,
    pub time_ms: i64,
    /// The leg into this point was kept although its depth could not be
    /// checked (drawn dashed).
    #[serde(default)]
    pub depth_unchecked: bool,
    /// The leg into this point is over the boat's wind or wave limit.
    #[serde(default)]
    pub over: bool,
    /// The leg into this point was under motor, or part of it.
    #[serde(default)]
    pub motor: bool,
    /// The leg into this point is motored, all or part, for it lies outside
    /// the boat's angles to the wind and there is no other way.
    #[serde(default)]
    pub motor_needed: bool,
    /// The boat waited at anchor here: the point before is when it arrived,
    /// this one when it leaves, and between them is no leg (see [`legs`]).
    #[serde(default)]
    pub anchored: bool,
    /// The leg that leaves this point: true wind and the boat's speed.
    /// `None` at the last point.
    #[serde(default)]
    pub tws_kn: Option<f64>,
    #[serde(default)]
    pub twd_deg: Option<f64>,
    /// Angle of the wind to the course through the water.
    #[serde(default)]
    pub twa_deg: Option<f64>,
    #[serde(default)]
    pub sog_kn: Option<f64>,
}

/// The legs of a route, each with the index of the point it ends at. A wait
/// at anchor is no leg.
pub fn legs(route: &[RoutePt]) -> impl Iterator<Item = (usize, &RoutePt, &RoutePt)> {
    let pairs = route.windows(2).enumerate();
    let pairs = pairs.filter(|(_, w)| !w[1].anchored);
    pairs.map(|(i, w)| (i + 1, &w[0], &w[1]))
}

/// One wait at anchor.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Wait {
    pub at: Pos,
    pub from_ms: i64,
    pub to_ms: i64,
}

/// The waits of a route, in order.
pub fn waits(route: &[RoutePt]) -> Vec<Wait> {
    route
        .windows(2)
        .filter(|w| w[1].anchored)
        .map(|w| Wait {
            at: Pos {
                lat_deg: w[1].lat_deg,
                lon_deg: w[1].lon_deg,
            },
            from_ms: w[0].time_ms,
            to_ms: w[1].time_ms,
        })
        .collect()
}

/// Where and when each stretch that needs the motor starts.
pub fn motor_needed(route: &[RoutePt]) -> Vec<(Pos, i64)> {
    let first = |i: usize| route[i].motor_needed && !route[i - 1].motor_needed;
    (1..route.len())
        .filter(|&i| first(i))
        .map(|i| &route[i - 1])
        .map(|p| {
            let (lat_deg, lon_deg) = (p.lat_deg, p.lon_deg);
            (Pos { lat_deg, lon_deg }, p.time_ms)
        })
        .collect()
}

/// How far a route goes over the boat's limits.
#[derive(Clone, Copy, Debug, Serialize, Deserialize, PartialEq)]
pub struct Over {
    pub hours: f64,
    pub max_wind_kn: f64,
    pub max_waves_m: Option<f64>,
    /// Where and when a limit is first passed.
    pub at: Pos,
    pub at_ms: i64,
}

impl Over {
    /// The line said wherever the route is: what is over, by the limits the
    /// run was asked with.
    pub fn line(&self, spec: &RunSpec) -> String {
        let past = |most: f64, limit: Option<f64>| limit.is_some_and(|l| most > l + 1e-6);
        let mut wind = past(self.max_wind_kn, spec.max_wind_kn).then_some(self.max_wind_kn);
        let waves = self.max_waves_m.filter(|m| past(*m, spec.max_waves_m));
        if wind.is_none() && waves.is_none() {
            wind = Some(self.max_wind_kn);
        }
        let min = (self.hours * 60.0).round().max(1.0) as i64;
        text::over_line(min, wind, waves)
    }
}

/// The legs' shares over the limits, added up.
fn over_of(legs: &[trip::LegResult]) -> Option<Over> {
    let overs = || legs.iter().filter_map(|l| l.over.as_ref());
    let first = overs().next()?;
    Some(Over {
        hours: overs().map(|o| o.hours).sum(),
        max_wind_kn: overs().map(|o| o.max_tws_kn).fold(0.0, f64::max),
        max_waves_m: overs().filter_map(|o| o.max_hs_m).reduce(f64::max),
        at: Pos {
            lat_deg: first.at.lat_deg,
            lon_deg: first.at.lon_deg,
        },
        at_ms: first.at_ms,
    })
}

/// A line to be crossed (a leave-to-port mark's gate, or the line between
/// two points), for the chart.
#[derive(Clone, Copy, Debug, Serialize, Deserialize, PartialEq)]
pub struct GateOut {
    pub a_lat_deg: f64,
    pub a_lon_deg: f64,
    pub b_lat_deg: f64,
    pub b_lon_deg: f64,
}

/// A point of the draft route.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct DraftPt {
    pub lat_deg: f64,
    pub lon_deg: f64,
    pub time_ms: i64,
    /// `start`, `stop`, `via`, `end` or `turn`.
    pub kind: String,
    pub name: Option<String>,
    /// How long the boat stays, for a stop or a wait at anchor.
    #[serde(default)]
    pub stay_s: Option<i64>,
    /// The boat waits here at anchor: no stop of the trip's own.
    #[serde(default)]
    pub anchor: bool,
}

/// The route as it would be saved: thinned, named, with times.
#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq)]
pub struct DraftOut {
    pub name: String,
    pub note: String,
    pub points: Vec<DraftPt>,
}

/// One thing to tell the person, as data the panel can show.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct WarningOut {
    pub code: String,
    pub text: String,
    pub leg: Option<u32>,
    pub lat_deg: Option<f64>,
    pub lon_deg: Option<f64>,
    /// When, for the dark arrivals and departures.
    #[serde(default)]
    pub time_ms: Option<i64>,
}

fn out_warning(code: &str, text: String) -> WarningOut {
    WarningOut {
        code: code.to_string(),
        text,
        leg: None,
        lat_deg: None,
        lon_deg: None,
        time_ms: None,
    }
}

/// "50.12°N 4.30°W".
pub fn pos_text(at: LatLon) -> String {
    format!(
        "{:.2}°{} {:.2}°{}",
        at.lat_deg.abs(),
        if at.lat_deg < 0.0 { 'S' } else { 'N' },
        at.lon_deg.abs(),
        if at.lon_deg < 0.0 { 'W' } else { 'E' },
    )
}

/// The words and the data of one warning of the engine.
pub fn describe_warning(w: &Warning) -> WarningOut {
    match w {
        Warning::MergeTruncated { step } => {
            out_warning("merge-truncated", text::merge_truncated(*step))
        }
        Warning::ShortestStepRaised { set_s, used_s } => out_warning(
            "shortest-step-raised",
            text::shortest_step_raised(*set_s, *used_s),
        ),
        Warning::Thinned {
            step,
            before: _,
            after,
        } => out_warning("thinned", text::thinned(*step, *after)),
        Warning::DepthNotChecked { legs } => {
            out_warning("depth-not-checked", text::depth_not_checked(*legs))
        }
        Warning::NonFinitePositions { step, dropped } => out_warning(
            "non-finite-positions",
            text::dropped(*dropped as usize, *step),
        ),
        Warning::WavesMissing => out_warning("waves-missing", text::NO_WAVES.into()),
        Warning::FuelBelowReserve {
            needed_l,
            usable_l,
            leg,
            at,
            ..
        } => WarningOut {
            leg: Some(*leg),
            lat_deg: Some(at.lat_deg),
            lon_deg: Some(at.lon_deg),
            ..out_warning("fuel-below-reserve", text::fuel_short(*needed_l, *usable_l))
        },
        Warning::FuelInputInvalid { field } => out_warning(
            "fuel-input-invalid",
            text::setting_invalid(match field {
                FuelField::Burn => "Fuel burn",
                FuelField::Tank => "Tank",
                FuelField::Reserve => "Fuel reserve",
            }),
        ),
        Warning::FuelEstimated { leg } => WarningOut {
            leg: Some(*leg),
            ..out_warning("fuel-estimated", text::fuel_estimated(*leg))
        },
        Warning::PowerLimitOnLeg { leg } => WarningOut {
            leg: Some(*leg),
            ..out_warning("power-limit-on-leg", text::limit_broken(*leg))
        },
        Warning::ArrivalEstimated => {
            out_warning("arrival-estimated", text::ARRIVAL_ESTIMATED.into())
        }
        Warning::HazardAnswerWrongLength { step } => {
            out_warning("hazard-answer-wrong-length", text::chart_check_wrong(*step))
        }
        Warning::RouteHitsHazard { leg, class, at } => WarningOut {
            leg: Some(*leg),
            lat_deg: Some(at.lat_deg),
            lon_deg: Some(at.lon_deg),
            ..out_warning(
                "route-hits-hazard",
                text::hazard_near(
                    match class {
                        SegmentClass::Land => "Land",
                        SegmentClass::Shallow => "Shallows",
                        _ => "Depth unchecked",
                    },
                    &pos_text(*at),
                ),
            )
        },
    }
}

/// The words and the data of one warning of the trip.
pub fn describe_trip_warning(w: &TripWarning) -> WarningOut {
    match w {
        TripWarning::LeftAfterPlanned { name, .. } => {
            out_warning("left-after-planned", text::left_late(name))
        }
        TripWarning::NightArrival { name, time_ms } => WarningOut {
            time_ms: Some(*time_ms),
            ..out_warning("night-arrival", text::night_arrival(name))
        },
        TripWarning::NightDeparture { name, time_ms } => WarningOut {
            time_ms: Some(*time_ms),
            ..out_warning("night-departure", text::night_departure(name))
        },
        TripWarning::FuelBelowReserve {
            leg,
            needed_l,
            usable_l,
            at,
            ..
        } => WarningOut {
            leg: Some(*leg as u32),
            lat_deg: Some(at.lat_deg),
            lon_deg: Some(at.lon_deg),
            ..out_warning("fuel-below-reserve", text::fuel_short(*needed_l, *usable_l))
        },
        TripWarning::NoWaveForecast { leg } => WarningOut {
            leg: Some(*leg as u32),
            ..out_warning("no-wave-forecast", text::NO_WAVES.into())
        },
        TripWarning::LegsPastForecast {
            first_leg,
            last_leg,
            ..
        } => out_warning("legs-past-forecast", text::legs_past(*first_leg, *last_leg)),
    }
}

/// What the engine may hold: the run's budget less the weather copies.
pub fn engine_budget_bytes(weather_bytes: u64) -> u64 {
    BUDGET_BYTES.saturating_sub(weather_bytes)
}

/// How far ahead the wind is read for each leg, never past the forecast's
/// end: 125 days.
const LONGEST_LEG_MS: i64 = 1000 * 3 * 3_600_000;

/// How far ahead the wind is read for a trip of `legs` legs.
pub fn read_ahead_ms(legs: usize) -> i64 {
    LONGEST_LEG_MS.saturating_mul(legs.max(1) as i64)
}

/// What a run came to: the panel's data, kept as JSON. The job itself
/// answers with [`Summary::answer`].
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct Summary {
    /// `reached`, `forecast-ended`, `blocked` (by land or depth), `no-way`,
    /// `needs-wind`, `needs-motor`, `gate-failed`,
    /// `cancelled`, `too-big`, `charts-failed`, `before-forecast`,
    /// `route-unsafe` (the last check found land or shallow water), or
    /// `bad-start`, `bad-stop-<n>` (the waypoint's number from 0),
    /// `bad-via`, `bad-end`: that place is by land or in shallow water.
    pub status: String,
    /// A line for the person.
    pub message: String,
    pub arrival_ms: Option<i64>,
    pub route: Vec<RoutePt>,
    /// The leave time and the distances the panel shows.
    #[serde(default)]
    pub departure_ms: i64,
    /// Along the route as far as it goes, nm.
    #[serde(default)]
    pub distance_nm: f64,
    /// From the start to the end by way of the marks, nm.
    #[serde(default)]
    pub total_nm: f64,
    /// How far short of the end a route stops when the forecast ends, nm.
    #[serde(default)]
    pub short_nm: Option<f64>,
    /// `needs-motor`: where the first stretch is that cannot be sailed.
    #[serde(default)]
    pub needs_motor_at: Option<Pos>,
    #[serde(default)]
    pub gates: Vec<GateOut>,
    #[serde(default)]
    pub draft: DraftOut,
    pub isochrones: u32,
    pub candidates: u64,
    pub points_merged: u64,
    /// Legs kept although their depth could not be checked.
    pub unchecked_legs: u32,
    /// What the last look at the charts can say about the route.
    #[serde(default)]
    pub way: Way,
    /// Where the route is over the boat's limits; the legs are marked in
    /// [`RoutePt::over`]. None: within them.
    #[serde(default)]
    pub over: Option<Over>,
    /// Some of the route has no wave height: the wave limit was not
    /// checked there.
    #[serde(default)]
    pub waves_unchecked: bool,
    /// The most wind on the way, kn, and when: between the points too.
    /// `None` for a route from before this was kept.
    #[serde(default)]
    pub top_wind: Option<(f64, i64)>,
    /// The chart's safety depth the run used, metres.
    pub safety_depth_m: f64,
    /// Fingerprint of everything the run made (for tests and bug reports).
    pub digest: String,
    pub wind: ForecastInfo,
    /// False when the run went without looking at wind.
    #[serde(default = "yes")]
    pub wind_looked_at: bool,
    /// Every wind forecast that covered the start at the leaving time.
    pub forecasts: Vec<ForecastInfo>,
    pub notes: Vec<String>,
    /// Everything the engine and the trip said, as data.
    pub warnings: Vec<WarningOut>,
}

impl Summary {
    /// A run with a route is a result; one without leaves the last state
    /// and panel as they were.
    pub fn is_result(&self) -> bool {
        !self.route.is_empty()
    }

    /// A result the panel offers (and keeps as the last): one that
    /// reached the end, or the forecast's end. Any other run with a route
    /// is shown as a problem.
    pub fn is_offered(&self) -> bool {
        self.is_result() && matches!(self.status.as_str(), "reached" | "forecast-ended")
    }

    /// What the job answers: one short line for the person, which the app
    /// shows on the job's chip while the panel is closed. No route to offer
    /// is an error, so the chip shows the reason in the caution colour.
    pub fn answer(&self) -> Result<String, String> {
        if self.is_offered() || self.status == "cancelled" {
            Ok(self.message.clone())
        } else {
            Err(self.message.clone())
        }
    }
}

/// A finished job.
#[derive(Clone, Debug)]
pub struct Done {
    pub summary: Summary,
    /// The fields the run read (its result goes stale if one changes).
    pub used: Vec<String>,
    /// The search's isochrones, to keep with the route.
    pub lines: Vec<Front>,
    /// The most memory the search counted as held, bytes (for the timing
    /// tool).
    pub peak_bytes: u64,
}

fn yes() -> bool {
    true
}

/// Refuses numbers no boat or wind has (a NaN passes no range).
fn check_numbers(spec: &RunSpec) -> Result<(), Failure> {
    if let WindSpec::Hand { tws_kn, from_deg } = spec.wind
        && !((0.0..=MAX_HAND_KN).contains(&tws_kn) && (0.0..=360.0).contains(&from_deg))
    {
        return Err(Failure::internal(text::bad_request("wind")));
    }
    if let BoatSpec::Motor { cruise_kn } = spec.boat
        && !(cruise_kn > 0.0 && cruise_kn <= MAX_CRUISE_KN)
    {
        return Err(Failure::internal(text::bad_request("speed")));
    }
    Ok(())
}

fn boat_from(host: &dyn Host, boat: &BoatSpec) -> Result<BoatModel, String> {
    let sail = |polar| {
        Ok(BoatModel::Sail(Boat {
            polars: vec![polar],
        }))
    };
    let name = match boat {
        BoatSpec::File(name) => name,
        BoatSpec::Typical(id) => {
            let t = typical::by_id(id).ok_or_else(|| text::UNKNOWN_BOAT.to_string())?;
            let name = format!("{id}.pol");
            return sail(
                Polar::open_bytes(&name, t.pol.as_bytes())
                    .map_err(|_| text::polar_unusable(t.name))?,
            );
        }
        BoatSpec::Motor { cruise_kn } => {
            return Ok(BoatModel::Power(PowerProfile {
                cruise_kn: *cruise_kn,
                burn_l_h: 0.0,
                wave_table: None,
                wind_table: None,
                max_hs_m: None,
                max_hs_head_m: None,
                max_hs_beam_m: None,
                max_tws_kn: None,
                tank_l: 0.0,
                reserve_l: 0.0,
            }));
        }
    };
    let bytes = host
        .read_file(name)
        .map_err(|e| text::polar_unreadable(name, &e))?;
    let polar = Polar::open_bytes(name, &bytes).map_err(|_| text::polar_unusable(name))?;
    sail(polar)
}

/// The settings of a run: Dhruva's own new-route defaults, then what the
/// request says.
pub fn config_for(spec: &RunSpec, boat: BoatModel) -> Config {
    let mut cfg = Config::new_route_defaults(boat);
    cfg.currents = spec.currents;
    if let Some(d) = spec.min_depth_m {
        cfg.hazard.min_depth_m = d;
    }
    if let Some(c) = spec.clearance_m {
        cfg.hazard.clearance_m = c;
    }
    cfg.hazard.avoid_unknown = spec.avoid_unknown;
    cfg
}

/// The legs' routes joined, as the summary has them.
pub fn route_points(legs: &[trip::LegResult]) -> Vec<RoutePt> {
    let mut out: Vec<RoutePt> = Vec::new();
    for (leg, i, p) in legs
        .iter()
        .flat_map(|l| l.route.iter().enumerate().map(move |(i, p)| (l, i, p)))
    {
        // nothing is sailed into the leaving end of a wait
        let sailed = !p.anchored;
        let over = leg.over.as_ref().is_some_and(|o| {
            i.checked_sub(1)
                .is_some_and(|into| o.legs.contains(&(into as u32)))
        });
        let pt = RoutePt {
            lat_deg: p.at.lat_deg,
            lon_deg: p.at.lon_deg,
            time_ms: p.time_ms,
            depth_unchecked: sailed && p.depth_unchecked,
            over: sailed && over,
            motor: sailed && DataMask(p.data_mask).contains(DataMask::MOTOR_USED),
            motor_needed: sailed && DataMask(p.data_mask).contains(DataMask::MOTOR_NEEDED),
            anchored: p.anchored,
            tws_kn: p.leg.map(|l| l.tws_kn),
            twd_deg: p.leg.map(|l| l.twd_deg),
            twa_deg: p.leg.map(|l| l.twa_deg),
            sog_kn: p.leg.map(|l| l.sog_kn),
        };
        // where two legs join, the next leg's first point is the same
        // place and time as the last of the one before: keep the one
        // that has a leg leaving it
        match out.last_mut() {
            Some(last)
                if (last.lat_deg, last.lon_deg, last.time_ms)
                    == (pt.lat_deg, pt.lon_deg, pt.time_ms) =>
            {
                last.tws_kn = pt.tws_kn;
                last.twd_deg = pt.twd_deg;
                last.twa_deg = pt.twa_deg;
                last.sog_kn = pt.sog_kn;
            }
            _ => out.push(pt),
        }
    }
    out
}

fn kind_text(k: trip::DraftKind) -> &'static str {
    match k {
        trip::DraftKind::Turn => "turn",
        trip::DraftKind::Start => "start",
        trip::DraftKind::Stop => "stop",
        trip::DraftKind::Via => "via",
        trip::DraftKind::End => "end",
    }
}

/// The trip's draft as data.
pub fn draft_of(out: &trip::TripOutcome) -> DraftOut {
    let stay_of = |at: LatLon| {
        out.points
            .iter()
            .find(|p| p.kind == PointKind::Stop && p.at == at)
            .map(|p| (p.departure_ms - p.arrival_ms) / 1000)
    };
    DraftOut {
        name: out.draft.name.clone(),
        note: out.draft.note.clone(),
        points: out
            .draft
            .points
            .iter()
            .map(|p| {
                let stop_s = (p.kind == trip::DraftKind::Stop)
                    .then(|| stay_of(p.at))
                    .flatten();
                DraftPt {
                    lat_deg: p.at.lat_deg,
                    lon_deg: p.at.lon_deg,
                    time_ms: p.time_ms,
                    kind: kind_text(p.kind).to_string(),
                    name: p.name.clone(),
                    // a wait at a stop of the trip has the stop's stay in it
                    stay_s: p.anchor_s.or(stop_s),
                    anchor: stop_s.is_none() && p.anchor_s.is_some(),
                }
            })
            .collect(),
    }
}

/// The first of the start, the places the boat goes through and the end
/// that is closer to land than the clearance, or in water too shallow: its
/// status (`bad-start`, `bad-stop-<n>`, `bad-end`) and what to say. Marks to
/// round and gates are not places the boat goes to. Each is asked as a leg
/// of no length, with the run's own limits. Unknown depth is not bad, and
/// with no full answer nothing is said here: the run then fails as it does
/// for any chart that does not answer.
fn bad_end(
    spec: &RunSpec,
    hazards: &ChartHazards,
    settings: &Settings,
) -> Option<(String, String)> {
    let mut places = Vec::new();
    let start = if spec.from_boat {
        text::THE_BOAT
    } else {
        text::THE_START
    };
    places.push(("bad-start".to_string(), start.to_string(), spec.start.ll()));
    for (i, p) in spec.via.iter().enumerate() {
        // no row of the panel: nothing to move but the plan
        places.push(("bad-via".to_string(), text::default_via(i + 1), p.ll()));
    }
    for (i, w) in spec.waypoints.iter().enumerate() {
        let (at, unnamed) = match w {
            WaypointSpec::Via { at, .. } => (at, text::default_via(i + 1)),
            WaypointSpec::Stop { at, .. } => (at, text::default_stop(i + 1)),
            WaypointSpec::Round { .. } | WaypointSpec::Between { .. } => continue,
        };
        let name = w.name().unwrap_or(unnamed);
        places.push((format!("bad-stop-{i}"), name, at.ll()));
    }
    let end = spec.end_name.clone().filter(|n| !n.trim().is_empty());
    let end = end.unwrap_or_else(|| text::THE_DESTINATION.to_string());
    places.push(("bad-end".to_string(), end, spec.end.ll()));

    let points: Vec<isochrone::hazards::Segment> = places
        .iter()
        .map(|(_, _, at)| isochrone::hazards::Segment { from: *at, to: *at })
        .collect();
    let options = isochrone::hazards::CheckOptions {
        min_depth_m: settings.config.hazard.min_depth_m,
        clearance_m: settings.config.hazard.clearance_m,
    };
    let answers = hazards.check_segments(&points, &options);
    if answers.len() != points.len() {
        return None;
    }
    let (status, name, at) = places
        .into_iter()
        .zip(answers)
        .find(|(_, a)| matches!(a.class, SegmentClass::Land | SegmentClass::Shallow))?
        .0;
    let ends = [(at.lat_deg, at.lon_deg); 2];
    let message = if hazards.base_map_only_on(&ends) {
        // the world map's coast is kept further off than the setting
        text::end_by_world_map(&name)
    } else {
        text::end_bad(&name, options.clearance_m / 1852.0)
    };
    Some((status, message))
}

/// Were the legs refused by the charts, and nothing about wind, waves or
/// the boat's limits?
fn blocked_by_charts(c: &Counts) -> bool {
    let charts = [c.land, c.shallow, c.unknown_depth];
    let other = [
        c.max_swell,
        c.wind_data_missing,
        c.max_true_wind,
        c.wind_vs_current,
        c.max_apparent_wind,
        c.power_limit,
    ];
    charts.iter().any(|n| *n > 0) && other.iter().all(|n| *n == 0)
}

/// How far short of the destination a trip stops that the forecast ends
/// for, nm. `leg_nm`: the straight length of each leg of the plan.
fn short_of_end(legs: &[trip::LegResult], leg_nm: &[f64]) -> Option<f64> {
    let here = match &legs.last()?.finish {
        Finish::ForecastEnded { short_by_nm, .. } => *short_by_nm,
        // it ended during the stay there
        Finish::Reached => 0.0,
        _ => return None,
    };
    Some(here + leg_nm.iter().skip(legs.len()).sum::<f64>())
}

fn status_of(
    status: &TripStatus,
    legs: &[trip::LegResult],
    short_nm: Option<f64>,
) -> (&'static str, String) {
    let last = legs.last();
    match status {
        // the message says how long and how far once the route is known
        TripStatus::Complete => ("reached", text::ROUTE_FOUND.to_string()),
        TripStatus::ForecastEnded { .. } => (
            "forecast-ended",
            short_nm.map_or_else(
                || text::FORECAST_ENDS_SHORT.to_string(),
                text::forecast_ends_short,
            ),
        ),
        TripStatus::Cancelled { .. } => ("cancelled", text::CANCELLED.to_string()),
        TripStatus::TooBig { .. } => ("too-big", TOO_BIG_TEXT.to_string()),
        TripStatus::Blocked { finish, .. } => match finish {
            // only then is land or depth to blame: by what was refused in
            // the whole leg, as the last step may have had no point left
            Finish::Blocked {
                reason: BlockReason::NoPointCouldMove,
                ..
            } if !last.is_some_and(|l| blocked_by_charts(&l.counts)) => {
                ("no-way", text::NO_WAY.to_string())
            }
            Finish::Blocked {
                reason: BlockReason::DepartureBeforeForecast,
                ..
            } => ("before-forecast", text::NO_WIND_THEN.to_string()),
            _ => ("blocked", text::NO_WAY.to_string()),
        },
        TripStatus::GateFailed { .. } => ("gate-failed", text::GATE_FAILED.to_string()),
        // Invalid and Unsupported are errors of the request, handled before.
        TripStatus::Invalid(t) | TripStatus::Unsupported(t) => ("invalid", t.clone()),
    }
}

/// A summary with no route.
#[allow(clippy::too_many_arguments)]
fn no_route(
    status: &str,
    message: String,
    wind: &Choice,
    choices: &[Choice],
    notes: Vec<String>,
    warnings: Vec<WarningOut>,
    safety_depth_m: f64,
) -> Summary {
    Summary {
        status: status.to_string(),
        message,
        arrival_ms: None,
        route: Vec::new(),
        departure_ms: 0,
        distance_nm: 0.0,
        total_nm: 0.0,
        short_nm: None,
        needs_motor_at: None,
        gates: Vec::new(),
        draft: DraftOut::default(),
        isochrones: 0,
        candidates: 0,
        points_merged: 0,
        unchecked_legs: 0,
        way: Way::NotChecked,
        over: None,
        waves_unchecked: false,
        top_wind: None,
        safety_depth_m,
        digest: Digest::new().hex(),
        wind: wind.into(),
        wind_looked_at: true,
        forecasts: choices.iter().map(ForecastInfo::from).collect(),
        notes,
        warnings,
    }
}

fn push_unique(v: &mut Vec<WarningOut>, w: WarningOut) {
    if !v.contains(&w) {
        v.push(w);
    }
}

/// The most routes one job makes.
pub const MAX_RUNS: usize = 6;

/// Why a run has no route.
#[derive(Clone, Debug, PartialEq)]
pub struct Failure {
    /// What the person is told.
    pub message: String,
    /// The technical reason, where the message does not say it.
    pub detail: Option<String>,
}

impl Failure {
    /// An error inside the plugin, not something the person can put right.
    fn internal(reason: String) -> Failure {
        Failure {
            message: text::NO_ROUTE_TRY_AGAIN.to_string(),
            detail: Some(reason),
        }
    }
}

impl From<String> for Failure {
    fn from(message: String) -> Failure {
        Failure {
            message,
            detail: None,
        }
    }
}

/// One plain line, for where there is no panel: the reason in brackets.
impl core::fmt::Display for Failure {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.write_str(&self.message)?;
        match &self.detail {
            Some(reason) => write!(f, " ({reason})"),
            None => Ok(()),
        }
    }
}

/// The job's `spec` argument: the routes to make, one after the other.
#[derive(Clone, Debug, Deserialize, Serialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct BatchSpec {
    pub runs: Vec<RunSpec>,
}

/// What a job of several routes came to. A route's place in the request is
/// with it.
#[derive(Clone, Debug, Default)]
pub struct BatchDone {
    /// The routes that can be offered.
    pub done: Vec<(usize, Done)>,
    /// Why each of the others has none.
    pub failed: Vec<(usize, Failure)>,
    /// The person stopped the job: the routes made before stay.
    pub cancelled: bool,
}

/// One run's share of a job: its progress is a part of the whole bar, and
/// its clock starts with it.
struct Part<'a, H: Host> {
    host: &'a H,
    index: usize,
    of: usize,
    started_s: f64,
    /// The last thing the search itself said.
    searched: RefCell<Option<(Option<f32>, String)>>,
    /// This run has search lines on the chart.
    drawn: Cell<bool>,
}

impl<H: Host> Part<'_, H> {
    /// A report of this run as a part of the job's.
    fn say(&self, fraction: Option<f32>, line: &str) {
        if self.of == 1 {
            return self.host.report(fraction, line);
        }
        let done = self.index as f32 + fraction.unwrap_or(0.0).clamp(0.0, 1.0);
        self.host.report(
            Some(done / self.of as f32),
            &text::finding_route(self.index + 1, self.of),
        );
    }
}

impl<H: Host> JobIo for Part<'_, H> {
    fn cancelled(&self) -> bool {
        self.host.cancelled()
    }
    fn report(&self, fraction: Option<f32>, line: &str) {
        if line == CHECKING_CHARTS {
            // Busy charts in the middle of a search: the row still gets a
            // word, but the bar keeps its place.
            let searched = self.searched.borrow();
            if let Some((f, l)) = searched.as_ref() {
                return self.say(*f, l);
            }
        } else if line != LOADING_WEATHER {
            *self.searched.borrow_mut() = Some((fraction, line.to_string()));
        }
        self.say(fraction, line);
    }
    fn elapsed_s(&self) -> f64 {
        self.host.elapsed_s() - self.started_s
    }
    fn sleep_ms(&self, ms: u64) {
        self.host.sleep_ms(ms);
    }
    fn show_isochrones(&self, features: Vec<Feature>) {
        self.drawn.set(!features.is_empty());
        self.host.show_isochrones(features);
    }
}

impl<H: Host> ChartCalls for Part<'_, H> {
    fn check_segments(
        &self,
        segments: &[Segment],
        options: &CheckOptions,
    ) -> Result<Vec<SegmentResult>, HostError> {
        self.host.check_segments(segments, options)
    }
    fn safety_mask(
        &self,
        area: MaskArea,
        cell_deg: f64,
        options: &CheckOptions,
    ) -> Result<SafetyGrid, HostError> {
        self.host.safety_mask(area, cell_deg, options)
    }
    fn safety_depth_m(&self) -> Result<f64, HostError> {
        self.host.safety_depth_m()
    }
}

impl<H: Host> FieldSource for Part<'_, H> {
    fn list_fields(&self) -> Result<Vec<FieldInfo>, HostError> {
        self.host.list_fields()
    }
    fn read_grid(
        &self,
        field_id: &str,
        area: Bbox,
        from_ms: i64,
        to_ms: i64,
    ) -> Result<GridSet, HostError> {
        self.host.read_grid(field_id, area, from_ms, to_ms)
    }
}

impl<H: Host> Host for Part<'_, H> {
    fn read_file(&self, name: &str) -> Result<Vec<u8>, String> {
        self.host.read_file(name)
    }
}

/// Runs the routes of a job one after the other. `each` is told of every run
/// that ends, offered or not, as soon as it ends, so it can be kept at once.
/// `Err` is a request that cannot be read.
pub fn run_batch<H: Host>(
    host: &H,
    spec_json: &str,
    each: &mut dyn FnMut(usize, &Done),
) -> Result<BatchDone, Failure> {
    let batch: BatchSpec = serde_json::from_str(spec_json)
        .map_err(|e| Failure::internal(text::bad_request(&e.to_string())))?;
    let of = batch.runs.len();
    if !(1..=MAX_RUNS).contains(&of) {
        return Err(Failure::internal(text::bad_request(&format!(
            "{of} routes"
        ))));
    }
    let mut out = BatchDone::default();
    // the leaving times read each block of the charts once
    let kept = BlockCache::new();
    for (index, spec) in batch.runs.iter().enumerate() {
        if index > 0 && host.cancelled() {
            out.cancelled = true;
            break;
        }
        let part = Part {
            host,
            index,
            of,
            started_s: host.elapsed_s(),
            searched: RefCell::new(None),
            drawn: Cell::new(false),
        };
        let ran = run_one(&part, spec, &kept);
        // The search is over, however it ended: its lines go now, before
        // the route is shown beside them or the next run's first lines,
        // which can be long in coming. Not after the last run: the job's
        // end draws the chart again at once, and the engine takes a layer
        // off at once but draws it at most once a second, so taking it off
        // here would leave the chart bare for that long.
        if part.drawn.get() && index + 1 < of {
            host.show_isochrones(Vec::new());
        }
        match ran {
            Ok(done) => {
                each(index, &done);
                if done.summary.status == "cancelled" {
                    out.cancelled = true;
                    break;
                }
                if done.summary.is_offered() {
                    out.done.push((index, done));
                } else {
                    out.failed.push((index, done.summary.message.into()));
                }
            }
            Err(why) => out.failed.push((index, why)),
        }
    }
    Ok(out)
}

/// Runs one Compute job. `Err` is a plain sentence for the person: a bad
/// request, no wind, no charts, a polar that cannot be read.
pub fn run_compute<H: Host>(host: &H, spec_json: &str) -> Result<Done, Failure> {
    let spec: RunSpec = serde_json::from_str(spec_json)
        .map_err(|e| Failure::internal(text::bad_request(&e.to_string())))?;
    run_one(host, &spec, &BlockCache::new())
}

fn run_one<H: Host>(host: &H, spec: &RunSpec, kept: &BlockCache) -> Result<Done, Failure> {
    let (start, end) = (spec.start.ll(), spec.end.ll());
    let via: Vec<LatLon> = spec.via.iter().map(|p| p.ll()).collect();
    let aims: Vec<LatLon> = via
        .iter()
        .copied()
        .chain(spec.waypoints.iter().map(|w| w.reference()))
        .collect();

    // The distance the progress fraction and the time left are measured by.
    let mut leg_nm = Vec::new();
    let mut at = start;
    for p in aims.iter().copied().chain(std::iter::once(end)) {
        leg_nm.push(gc_distance_nm(at, p));
        at = p;
    }
    let mut reporter = Reporter::with_legs(host, &leg_nm);

    // 1. weather: read no further than the longest passage the settings
    // allow, and never past the budget
    reporter.stage(LOADING_WEATHER);
    check_numbers(spec)?;
    let boat = boat_from(host, &spec.boat)?;
    if spec.wind == WindSpec::None && matches!(boat, BoatModel::Sail(_)) {
        return Err(text::NEEDS_WIND.to_string().into());
    }
    let mut cfg = config_for(spec, boat);
    boat_limits::set_walls(spec, &mut cfg);
    let mut settings = Settings::new(cfg);
    // a plan from before there were limits keeps the walls it had
    settings.allow_over = spec.max_wind_kn.is_some() || spec.max_waves_m.is_some();
    let passage_ms = read_ahead_ms(leg_nm.len());
    let want = Want {
        currents: spec.currents,
        // a wave limit is held whenever the forecast has waves, whether
        // or not they slow the boat
        waves: spec.waves || spec.max_waves_m.is_some(),
    };
    let limits = Limits {
        until_ms: spec.departure_ms.saturating_add(passage_ms),
        budget_bytes: BUDGET_BYTES,
    };
    let (from, to, at) = (start, end, spec.departure_ms);
    let loaded = match &spec.wind {
        WindSpec::Best => FieldWeather::load_within(host, from, to, at, want, None, limits),
        WindSpec::Field(id) => {
            FieldWeather::load_within(host, from, to, at, want, Some(id), limits)
        }
        WindSpec::Hand { tws_kn, from_deg } => {
            FieldWeather::load_uniform(host, from, to, at, want, *tws_kn, *from_deg, limits)
        }
        // no wind reads as none blowing, and is said
        WindSpec::None => FieldWeather::load_uniform(host, from, to, at, want, 0.0, 0.0, limits),
    };
    let mut weather = match loaded {
        Ok(w) => w,
        Err(WeatherProblem::TooBig { wind, choices, .. }) => {
            let (status, message) = ("too-big", TOO_BIG_TEXT.to_string());
            let s = no_route(
                status,
                message,
                &wind,
                &choices,
                Vec::new(),
                Vec::new(),
                0.0,
            );
            return Ok(Done {
                summary: s,
                used: Vec::new(),
                lines: Vec::new(),
                peak_bytes: 0,
            });
        }
        Err(p @ WeatherProblem::Grid(_)) => return Err(Failure::internal(p.to_string())),
        Err(p) => return Err(p.to_string().into()),
    };
    // waves read only to hold the limit are not spoken of: the result says
    // if the limit could not be checked
    if !spec.waves {
        let of_waves = [text::NO_WAVES, text::NO_WAVES_DIR, text::NO_WAVES_TIME];
        weather.notes.retain(|n| !of_waves.contains(&n.as_str()));
    }
    let wind_looked_at = spec.wind != WindSpec::None;
    if !wind_looked_at {
        weather.wind.source = text::NO_WIND_USED.to_string();
    }

    // 2. charts
    reporter.stage(CHECKING_CHARTS);
    let hazards = match ChartHazards::open(host, host, Policy::default()) {
        Ok(h) => h,
        Err(e) if e.is_cancelled() => {
            let s = no_route(
                "cancelled",
                text::CANCELLED.to_string(),
                &weather.wind,
                &weather.choices,
                weather.notes.clone(),
                Vec::new(),
                0.0,
            );
            return Ok(Done {
                summary: s,
                used: weather.used.clone(),
                lines: Vec::new(),
                peak_bytes: 0,
            });
        }
        Err(e) => return Err(e.0.into()),
    };
    // never under the chart's safety depth, for the whole trip: the search
    // raises its own copy of the settings, but the draft's chords are
    // checked with these
    let set = &mut settings.config.hazard.min_depth_m;
    *set = run_min_depth_m(*set, hazards.safety_depth_m());

    // an end the run could never leave or reach is said by name, before
    // any search
    if let Some((status, message)) = bad_end(spec, &hazards, &settings) {
        let s = no_route(
            &status,
            message,
            &weather.wind,
            &weather.choices,
            weather.notes.clone(),
            Vec::new(),
            hazards.safety_depth_m().unwrap_or(0.0),
        );
        return Ok(Done {
            summary: s,
            used: weather.used.clone(),
            lines: Vec::new(),
            peak_bytes: 0,
        });
    }

    // 3. the run, with the weather counted against the budget
    let waypoints = via
        .iter()
        .map(|p| Waypoint::PassThrough(*p))
        .chain(spec.waypoints.iter().map(|w| w.waypoint()))
        .collect();
    let mut trip = Trip::new(start, spec.departure_ms, waypoints, end);
    trip.end_name = spec.end_name.clone().filter(|n| !n.trim().is_empty());
    trip.names = via
        .iter()
        .map(|_| None)
        .chain(spec.waypoints.iter().map(|w| w.name()))
        .collect();
    settings.budget_bytes = engine_budget_bytes(weather.bytes);
    let out = trip::plan_with(&trip, &settings, &weather, &hazards, kept, &mut reporter);

    if let TripStatus::Invalid(t) | TripStatus::Unsupported(t) = &out.status {
        return Err(text::cannot_run(t).into());
    }
    let short_nm = short_of_end(&out.legs, &leg_nm);
    let (mut status, mut message) = status_of(&out.status, &out.legs, short_nm);
    // a sailing boat goes nowhere with no wind: that is what to say
    let calm = |(u, v): (f64, f64)| libm::hypot(u, v) < CALM_MPS;
    if matches!(status, "blocked" | "no-way")
        && wind_looked_at
        && !matches!(spec.boat, BoatSpec::Motor { .. })
        && spec.motor.is_none()
        && weather.wind(start, spec.departure_ms).is_some_and(calm)
    {
        status = "needs-wind";
        message = text::NEEDS_WIND.to_string();
    }

    // everything the engine and the trip said, as data
    let mut warnings: Vec<WarningOut> = Vec::new();
    for w in out.legs.iter().flat_map(|l| l.warnings.iter()) {
        push_unique(&mut warnings, describe_warning(w));
    }
    for w in &out.warnings {
        push_unique(&mut warnings, describe_trip_warning(w));
    }
    if !spec.waves {
        warnings.retain(|w| !matches!(w.code.as_str(), "waves-missing" | "no-wave-forecast"));
    }
    if weather.no_currents {
        push_unique(
            &mut warnings,
            out_warning("no-currents", text::NO_CURRENT.into()),
        );
    }
    let mut route = route_points(&out.legs);
    // a boat that is not to use its motor does not go where only that gets
    // it through
    if spec.motor.is_none()
        && let Some(&(at, _)) = motor_needed(&route).first()
    {
        let s = no_route(
            "needs-motor",
            text::MOTOR_NEEDED.to_string(),
            &weather.wind,
            &weather.choices,
            weather.notes.clone(),
            warnings,
            hazards.safety_depth_m().unwrap_or(0.0),
        );
        return Ok(Done {
            summary: Summary {
                needs_motor_at: Some(at),
                ..s
            },
            used: weather.used.clone(),
            lines: Vec::new(),
            peak_bytes: 0,
        });
    }
    if let (Some(end), Some(last)) = (weather.currents_end_ms, route.last())
        && last.time_ms > end
    {
        warnings.push(WarningOut {
            time_ms: Some(end),
            ..out_warning("currents-end", text::NO_CURRENTS_AFTER.into())
        });
    }
    let waves_unchecked = out.legs.iter().any(|l| l.waves_unchecked);

    // what can be said about each leg is asked again of the route itself,
    // straight to the charts: land or shallow water on it is no route
    let (ends, sailed): (Vec<usize>, Vec<isochrone::hazards::Segment>) = legs(&route)
        .map(|(i, a, b)| {
            let at = |p: &RoutePt| LatLon {
                lat_deg: p.lat_deg,
                lon_deg: p.lon_deg,
            };
            let segment = isochrone::hazards::Segment {
                from: at(a),
                to: at(b),
            };
            (i, segment)
        })
        .unzip();
    let options = isochrone::hazards::CheckOptions {
        min_depth_m: settings.config.hazard.min_depth_m,
        clearance_m: settings.config.hazard.clearance_m,
    };
    let mut on_base_map = 0;
    let answers = hazards.look_again(&sailed, &options);
    for ((&i, leg), (class, base)) in ends.iter().zip(&sailed).zip(answers) {
        if matches!(class, SegmentClass::Land | SegmentClass::Shallow) {
            status = "route-unsafe";
            message = text::land_or_shallows_near(&pos_text(leg.from));
        }
        // a leg with no known depth is dashed
        route[i].depth_unchecked |= base || class != SegmentClass::Clear;
        on_base_map += usize::from(base);
    }
    // The draft joins points that are not neighbours on the route, and puts
    // a named place where the route stopped near it: its own legs are asked
    // too, before a route is said or a draft offered.
    if matches!(status, "reached" | "forecast-ended") {
        let chords: Vec<isochrone::hazards::Segment> = draft_of(&out)
            .points
            .windows(2)
            .map(|w| {
                let at = |p: &DraftPt| LatLon {
                    lat_deg: p.lat_deg,
                    lon_deg: p.lon_deg,
                };
                isochrone::hazards::Segment {
                    from: at(&w[0]),
                    to: at(&w[1]),
                }
            })
            .collect();
        let answers = hazards.check_segments(&chords, &options);
        if answers.len() != chords.len() {
            status = "charts-failed";
            message = text::charts_unchecked(text::CHARTS_BUSY);
        } else if let Some((chord, a)) = chords
            .iter()
            .zip(&answers)
            .find(|(_, a)| matches!(a.class, SegmentClass::Land | SegmentClass::Shallow))
        {
            status = "route-unsafe";
            let at = a.first_failure.unwrap_or(chord.from);
            message = text::land_or_shallows_near(&pos_text(at));
        }
    }
    // Fail safe: if the charts could not be asked, whatever route there is
    // was not checked, and it is not shown as a route.
    if let Some(why) = hazards.failure() {
        status = "charts-failed";
        message = text::charts_unchecked(&why);
    } else if (hazards.was_cancelled() || host.cancelled()) && status != "cancelled" {
        // a cancel that came after the search: still no route
        status = "cancelled";
        message = text::CANCELLED.to_string();
    }
    // A run that did not give a route is no result, whatever legs it had.
    if matches!(
        status,
        "charts-failed" | "cancelled" | "route-unsafe" | "before-forecast"
    ) {
        route.clear();
    }
    if on_base_map > 0 && !route.is_empty() {
        push_unique(
            &mut warnings,
            out_warning("base-map-only", text::WORLD_MAP_COAST.to_string()),
        );
    }
    let over = if route.is_empty() {
        None
    } else {
        over_of(&out.legs)
    };
    let waves_unchecked = waves_unchecked && !route.is_empty();
    let way = way_of(&route, on_base_map > 0 && on_base_map == sailed.len());

    let mut d = Digest::new();
    digest::trip_outcome(&mut d, &out);
    let work = out.legs.iter().fold((0u32, 0u64, 0u64), |a, l| {
        (
            a.0 + l.work.isochrones,
            a.1 + l.work.candidates,
            a.2 + l.work.points_merged,
        )
    });
    let unchecked: u32 = out
        .legs
        .iter()
        .flat_map(|l| l.route.iter())
        .filter(|p: &&RoutePoint| p.depth_unchecked && !p.anchored)
        .count() as u32;
    let arrival_ms = out.legs.last().and_then(|l| l.arrival_ms);
    let distance_nm = if route.is_empty() {
        0.0
    } else {
        out.legs.iter().map(|l| l.distance_nm).sum()
    };
    if let (true, Some(at)) = (status == "reached", arrival_ms) {
        message = text::found_in(trip_min(spec.departure_ms, at), distance_nm);
    }
    // over the limits: never the line of an ordinary route
    if let Some(over) = &over {
        match status {
            "reached" => message = over.line(spec),
            "forecast-ended" => message = format!("{} · {message}", over.line(spec)),
            _ => {}
        }
    }
    let summary = Summary {
        needs_motor_at: None,
        status: status.to_string(),
        message,
        arrival_ms: if status == "reached" {
            arrival_ms
        } else {
            None
        },
        departure_ms: spec.departure_ms,
        distance_nm,
        total_nm: leg_nm.iter().sum(),
        short_nm: short_nm.filter(|_| status == "forecast-ended"),
        gates: if route.is_empty() {
            Vec::new()
        } else {
            out.gates
                .iter()
                .flatten()
                .map(|g| GateOut {
                    a_lat_deg: g.a.lat_deg,
                    a_lon_deg: g.a.lon_deg,
                    b_lat_deg: g.b.lat_deg,
                    b_lon_deg: g.b.lon_deg,
                })
                .collect()
        },
        draft: if route.is_empty() {
            DraftOut::default()
        } else {
            draft_of(&out)
        },
        route,
        isochrones: work.0,
        candidates: work.1,
        points_merged: work.2,
        unchecked_legs: unchecked,
        way,
        over,
        waves_unchecked,
        top_wind: out
            .legs
            .iter()
            .filter_map(|l| l.top_wind)
            .max_by(|a, b| a.0.total_cmp(&b.0)),
        safety_depth_m: hazards.safety_depth_m().unwrap_or(0.0),
        digest: d.hex(),
        wind: (&weather.wind).into(),
        wind_looked_at,
        forecasts: weather.choices.iter().map(ForecastInfo::from).collect(),
        notes: weather.notes.clone(),
        warnings,
    };
    Ok(Done {
        summary,
        used: weather.used.clone(),
        lines: reporter.kept_lines(),
        peak_bytes: out
            .legs
            .iter()
            .map(|l| l.work.peak_bytes)
            .max()
            .unwrap_or(0),
    })
}
