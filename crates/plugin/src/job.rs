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

use crate::chart::{ChartCalls, ChartHazards, Policy};
use crate::digest::{self, Digest};
use crate::fields::{Choice, FieldSource, FieldWeather, Want};
use crate::progress::{CHECKING_CHARTS, LOADING_WEATHER, Reporter, clock_text};
use isochrone::config::{BoatModel, Config, Step};
use isochrone::geo::{LatLon, gc_distance_nm};
use isochrone::hazards::Hazards;
use isochrone::result::{Finish, RoutePoint};
use polar::{Boat, Polar};
use serde::{Deserialize, Serialize};
use trip::{Settings, Trip, TripStatus, Waypoint};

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

#[derive(Clone, Copy, Debug, Deserialize)]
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

/// The request, as the job's `spec` argument (JSON).
#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RunSpec {
    pub start: Pos,
    pub end: Pos,
    pub departure_ms: i64,
    /// A polar file in the plugin's storage.
    pub polar: String,
    /// Places to pass through, in order.
    #[serde(default)]
    pub via: Vec<Pos>,
    /// A fixed step; without it the step follows the water.
    #[serde(default)]
    pub delta_time_s: Option<f64>,
    #[serde(default)]
    pub currents: bool,
    #[serde(default)]
    pub waves: bool,
    /// The id of the wind field the person chose; none: the newest run.
    #[serde(default)]
    pub wind_field: Option<String>,
    #[serde(default)]
    pub min_depth_m: Option<f64>,
    #[serde(default)]
    pub clearance_m: Option<f64>,
    #[serde(default)]
    pub avoid_unknown: bool,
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
}

/// What the job answers (JSON text).
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct Summary {
    /// `reached`, `forecast-ended`, `blocked`, `step-limit`, `gate-failed`,
    /// `cancelled`, `too-big` or `charts-failed`.
    pub status: String,
    /// A line for the person.
    pub message: String,
    pub arrival_ms: Option<i64>,
    pub route: Vec<RoutePt>,
    pub isochrones: u32,
    pub candidates: u64,
    pub points_merged: u64,
    /// Legs kept although their depth could not be checked.
    pub unchecked_legs: u32,
    /// The chart's safety depth the run used, metres.
    pub safety_depth_m: f64,
    /// Fingerprint of everything the run made (for tests and bug reports).
    pub digest: String,
    pub wind: ForecastInfo,
    /// Every wind forecast that covered the start, newest first.
    pub forecasts: Vec<ForecastInfo>,
    pub notes: Vec<String>,
}

/// A finished job.
#[derive(Clone, Debug)]
pub struct Done {
    pub summary: Summary,
    /// The summary as JSON: the job's answer.
    pub text: String,
    /// The fields the run read (its result goes stale if one changes).
    pub used: Vec<String>,
}

fn boat_from(host: &dyn Host, name: &str) -> Result<BoatModel, String> {
    let bytes = host
        .read_file(name)
        .map_err(|e| format!("The polar {name} cannot be read: {e}"))?;
    let polar = Polar::open_bytes(name, &bytes)
        .map_err(|e| format!("The polar {name} cannot be used: {e:?}"))?;
    Ok(BoatModel::Sail(Boat {
        polars: vec![polar],
    }))
}

/// The settings of a run: Dhruva's own new-route defaults, then what the
/// request says.
pub fn config_for(spec: &RunSpec, boat: BoatModel) -> Config {
    let mut cfg = Config::new_route_defaults(boat);
    if let Some(s) = spec.delta_time_s {
        cfg.step = Step::Fixed(s);
    }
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

fn route_points(legs: &[trip::LegResult]) -> Vec<RoutePt> {
    let mut out: Vec<RoutePt> = Vec::new();
    for p in legs.iter().flat_map(|l| l.route.iter()) {
        let pt = RoutePt {
            lat_deg: p.at.lat_deg,
            lon_deg: p.at.lon_deg,
            time_ms: p.time_ms,
        };
        if out.last() != Some(&pt) {
            out.push(pt);
        }
    }
    out
}

fn status_of(status: &TripStatus, legs: &[trip::LegResult]) -> (&'static str, String) {
    let last = legs.last();
    match status {
        TripStatus::Complete => {
            let at = last.and_then(|l| l.arrival_ms);
            (
                "reached",
                match at {
                    Some(t) => format!("Arrives {}.", clock_text(t)),
                    None => "Route found.".to_string(),
                },
            )
        }
        TripStatus::ForecastEnded {
            forecast_ends_ms, ..
        } => {
            let short = match last.map(|l| &l.finish) {
                Some(Finish::ForecastEnded { short_by_nm, .. }) => {
                    format!(", {} nm short of the end", short_by_nm.round() as i64)
                }
                _ => String::new(),
            };
            (
                "forecast-ended",
                format!("Forecast ends {}{short}.", clock_text(*forecast_ends_ms)),
            )
        }
        TripStatus::Cancelled { .. } => ("cancelled", "Cancelled.".to_string()),
        TripStatus::TooBig { .. } => (
            "too-big",
            "Route too big for this device: use a larger time step or a smaller area.".to_string(),
        ),
        TripStatus::Blocked { finish, .. } => match finish {
            Finish::StepLimit { max_steps } => (
                "step-limit",
                format!("Stopped after {max_steps} steps, still short of the end."),
            ),
            Finish::Blocked { step, .. } => (
                "blocked",
                format!("No route found: every heading is blocked at step {step}."),
            ),
            _ => ("blocked", "No route found.".to_string()),
        },
        TripStatus::GateFailed { .. } => (
            "gate-failed",
            "The route did not pass a via mark the right way.".to_string(),
        ),
        // Invalid and Unsupported are errors of the request, handled before.
        TripStatus::Invalid(t) | TripStatus::Unsupported(t) => ("invalid", t.clone()),
    }
}

/// Runs one Compute job. `Err` is a plain sentence for the person: a bad
/// request, no wind, no charts, a polar that cannot be read.
pub fn run_compute<H: Host>(host: &H, spec_json: &str) -> Result<Done, String> {
    let spec: RunSpec =
        serde_json::from_str(spec_json).map_err(|e| format!("The request is not usable: {e}"))?;
    let (start, end) = (spec.start.ll(), spec.end.ll());
    let via: Vec<LatLon> = spec.via.iter().map(|p| p.ll()).collect();

    // The distance the progress fraction and the time left are measured by.
    let mut leg_nm = Vec::new();
    let mut at = start;
    for p in via.iter().copied().chain(std::iter::once(end)) {
        leg_nm.push(gc_distance_nm(at, p));
        at = p;
    }
    let mut reporter = Reporter::with_legs(host, &leg_nm);

    // 1. weather
    reporter.stage(LOADING_WEATHER);
    let boat = boat_from(host, &spec.polar)?;
    let weather = FieldWeather::load(
        host,
        start,
        end,
        spec.departure_ms,
        Want {
            currents: spec.currents,
            waves: spec.waves,
        },
        spec.wind_field.as_deref(),
    )
    .map_err(|p| p.to_string())?;

    // 2. charts
    reporter.stage(CHECKING_CHARTS);
    let hazards = ChartHazards::open(host, host, Policy::default()).map_err(|e| e.0)?;

    // 3. the run
    let waypoints = via.iter().map(|p| Waypoint::PassThrough(*p)).collect();
    let trip = Trip::new(start, spec.departure_ms, waypoints, end);
    let mut settings = Settings::new(config_for(&spec, boat));
    settings.budget_bytes = BUDGET_BYTES;
    let out = trip::plan(&trip, &settings, &weather, &hazards, &mut reporter);

    if let TripStatus::Invalid(t) | TripStatus::Unsupported(t) = &out.status {
        return Err(format!("The request cannot be run: {t}"));
    }
    let (mut status, mut message) = status_of(&out.status, &out.legs);
    // Fail safe: if the charts could not be asked, whatever route there is
    // was not checked, and it is not shown as a route.
    if let Some(why) = hazards.failure() {
        status = "charts-failed";
        message = format!("The charts could not be checked: {why}. No route.");
    } else if hazards.was_cancelled() && status != "cancelled" {
        status = "cancelled";
        message = "Cancelled.".to_string();
    }

    let mut d = Digest::new();
    digest::trip_outcome(&mut d, &out);
    let work = out.legs.iter().fold((0u32, 0u64, 0u64), |a, l| {
        (
            a.0 + l.work.isochrones,
            a.1 + l.work.candidates,
            a.2 + l.work.points_merged,
        )
    });
    let route = if status == "charts-failed" {
        Vec::new()
    } else {
        route_points(&out.legs)
    };
    let unchecked: u32 = out
        .legs
        .iter()
        .flat_map(|l| l.route.iter())
        .filter(|p: &&RoutePoint| p.depth_unchecked)
        .count() as u32;
    let arrival_ms = out.legs.last().and_then(|l| l.arrival_ms);
    let summary = Summary {
        status: status.to_string(),
        message,
        arrival_ms: if status == "reached" {
            arrival_ms
        } else {
            None
        },
        route,
        isochrones: work.0,
        candidates: work.1,
        points_merged: work.2,
        unchecked_legs: unchecked,
        safety_depth_m: hazards.safety_depth_m().unwrap_or(0.0),
        digest: d.hex(),
        wind: (&weather.wind).into(),
        forecasts: weather.choices.iter().map(ForecastInfo::from).collect(),
        notes: weather.notes.clone(),
    };
    let text = serde_json::to_string(&summary).map_err(|e| e.to_string())?;
    Ok(Done {
        summary,
        text,
        used: weather.used.clone(),
    })
}
