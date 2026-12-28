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
use crate::fields::{Choice, FieldSource, FieldWeather, Limits, Want, WeatherProblem};
use crate::progress::{CHECKING_CHARTS, LOADING_WEATHER, Reporter, clock_text};
use isochrone::config::{BoatModel, Config, Step};
use isochrone::geo::{LatLon, gc_distance_nm};
use isochrone::hazards::Hazards;
use isochrone::hazards::SegmentClass;
use isochrone::result::{BlockReason, Finish, FuelField, RoutePoint, Warning};
use polar::{Boat, Polar};
use serde::{Deserialize, Serialize};
use trip::{Settings, Trip, TripStatus, TripWarning, Waypoint};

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

/// What the person is told when the run does not fit the device.
pub const TOO_BIG_TEXT: &str =
    "Route too big for this device: use a larger time step or a smaller area.";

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

/// One thing to tell the person, as data the panel can show.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct WarningOut {
    pub code: String,
    pub text: String,
    pub leg: Option<u32>,
    pub lat_deg: Option<f64>,
    pub lon_deg: Option<f64>,
}

fn out_warning(code: &str, text: String) -> WarningOut {
    WarningOut {
        code: code.to_string(),
        text,
        leg: None,
        lat_deg: None,
        lon_deg: None,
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
        Warning::MergeTruncated { step } => out_warning(
            "merge-truncated",
            format!("The front may be a little wrong at step {step}."),
        ),
        Warning::ShortestStepRaised { set_s, used_s } => out_warning(
            "shortest-step-raised",
            format!("The shortest step was raised from {set_s:.0} s to {used_s:.0} s."),
        ),
        Warning::Thinned {
            step,
            before,
            after,
        } => out_warning(
            "thinned",
            format!("Step {step} was thinned from {before} to {after} points."),
        ),
        Warning::DepthNotChecked { legs } => out_warning(
            "depth-not-checked",
            format!("Depths not checked on {legs} legs (no vector chart)"),
        ),
        Warning::NonFinitePositions { step, dropped } => out_warning(
            "non-finite-positions",
            format!("{dropped} headings at step {step} were dropped: not a place."),
        ),
        Warning::WavesMissing => out_warning(
            "waves-missing",
            isochrone::result::WAVES_MISSING_TEXT.into(),
        ),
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
            ..out_warning(
                "fuel-below-reserve",
                isochrone::result::fuel_text(*needed_l, *usable_l),
            )
        },
        Warning::FuelInputInvalid { field } => out_warning(
            "fuel-input-invalid",
            format!(
                "The {} setting is not usable.",
                match field {
                    FuelField::Burn => "fuel burn",
                    FuelField::Tank => "tank",
                    FuelField::Reserve => "fuel reserve",
                }
            ),
        ),
        Warning::FuelEstimated { leg } => WarningOut {
            leg: Some(*leg),
            ..out_warning(
                "fuel-estimated",
                format!("Fuel on leg {leg} is estimated: its weather could not be read again."),
            )
        },
        Warning::PowerLimitOnLeg { leg } => WarningOut {
            leg: Some(*leg),
            ..out_warning(
                "power-limit-on-leg",
                format!("A wave or wind limit is broken on leg {leg}: not within limits."),
            )
        },
        Warning::ArrivalEstimated => out_warning(
            "arrival-estimated",
            "The arrival time is estimated: the last leg could not be worked out.".into(),
        ),
        Warning::HazardAnswerWrongLength { step } => out_warning(
            "hazard-answer-wrong-length",
            format!("The chart check gave a wrong answer at step {step}: those legs were refused."),
        ),
        Warning::RouteHitsHazard { leg, class, at } => WarningOut {
            leg: Some(*leg),
            lat_deg: Some(at.lat_deg),
            lon_deg: Some(at.lon_deg),
            ..out_warning(
                "route-hits-hazard",
                match class {
                    SegmentClass::Land => format!("The route touches land near {}.", pos_text(*at)),
                    SegmentClass::Shallow => {
                        format!("The route crosses shallow water near {}.", pos_text(*at))
                    }
                    _ => format!("Depth not checked near {}.", pos_text(*at)),
                },
            )
        },
    }
}

/// The words and the data of one warning of the trip.
pub fn describe_trip_warning(w: &TripWarning) -> WarningOut {
    match w {
        TripWarning::LeftAfterPlanned { name, .. } => out_warning(
            "left-after-planned",
            format!("The boat reached {name} after the planned time: it leaves on arrival."),
        ),
        TripWarning::NightArrival { name, time_ms } => out_warning(
            "night-arrival",
            format!(
                "Arrival at {name} is after dark ({}).",
                clock_text(*time_ms)
            ),
        ),
        TripWarning::NightDeparture { name, time_ms } => out_warning(
            "night-departure",
            format!(
                "Departure from {name} is in the dark ({}).",
                clock_text(*time_ms)
            ),
        ),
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
            ..out_warning(
                "fuel-below-reserve",
                isochrone::result::fuel_text(*needed_l, *usable_l),
            )
        },
        TripWarning::NoWaveForecast { leg } => WarningOut {
            leg: Some(*leg as u32),
            ..out_warning(
                "no-wave-forecast",
                isochrone::result::WAVES_MISSING_TEXT.into(),
            )
        },
        TripWarning::LegsPastForecast {
            first_leg,
            last_leg,
            forecast_ends_ms,
        } => out_warning(
            "legs-past-forecast",
            format!(
                "Legs {first_leg} to {last_leg} are past the end of the forecast ({}).",
                clock_text(*forecast_ends_ms)
            ),
        ),
    }
}

/// What the engine may hold: the run's budget less the weather copies.
pub fn engine_budget_bytes(weather_bytes: u64) -> u64 {
    BUDGET_BYTES.saturating_sub(weather_bytes)
}

/// The longest a passage can take under the settings: the step limit times
/// the longest step, for each leg. The weather is read no further.
pub fn longest_passage_ms(step: &Step, max_steps: u32, legs: usize) -> i64 {
    const CAP_MS: f64 = 1e15;
    let step_s = match step {
        Step::Fixed(s) => *s,
        Step::FollowWater { max_s, .. } => *max_s,
    };
    let ms = f64::from(max_steps) * step_s * 1000.0 * legs.max(1) as f64;
    if ms.is_nan() {
        CAP_MS as i64
    } else {
        ms.clamp(1.0, CAP_MS) as i64
    }
}

/// What the job answers (JSON text).
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct Summary {
    /// `reached`, `forecast-ended`, `blocked`, `step-limit`, `gate-failed`,
    /// `cancelled`, `too-big`, `charts-failed`, `before-forecast` or
    /// `route-unsafe` (the last check found land or shallow water).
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
    /// Everything the engine and the trip said, as data.
    pub warnings: Vec<WarningOut>,
}

impl Summary {
    /// A run with a route is a result; one without leaves the last state
    /// and panel as they were.
    pub fn is_result(&self) -> bool {
        !self.route.is_empty()
    }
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

fn status_of(
    status: &TripStatus,
    legs: &[trip::LegResult],
    forecast_starts_ms: i64,
) -> (&'static str, String) {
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
        TripStatus::TooBig { .. } => ("too-big", TOO_BIG_TEXT.to_string()),
        TripStatus::Blocked { finish, .. } => match finish {
            Finish::StepLimit { max_steps } => (
                "step-limit",
                format!("Stopped after {max_steps} steps, still short of the end."),
            ),
            Finish::Blocked {
                reason: BlockReason::DepartureBeforeForecast,
                ..
            } => (
                "before-forecast",
                format!(
                    "Departure is before the forecast starts ({}).",
                    clock_text(forecast_starts_ms)
                ),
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
        isochrones: 0,
        candidates: 0,
        points_merged: 0,
        unchecked_legs: 0,
        safety_depth_m,
        digest: Digest::new().hex(),
        wind: wind.into(),
        forecasts: choices.iter().map(ForecastInfo::from).collect(),
        notes,
        warnings,
    }
}

fn done_of(summary: Summary, used: Vec<String>) -> Result<Done, String> {
    let text = serde_json::to_string(&summary).map_err(|e| e.to_string())?;
    Ok(Done {
        summary,
        text,
        used,
    })
}

fn push_unique(v: &mut Vec<WarningOut>, w: WarningOut) {
    if !v.contains(&w) {
        v.push(w);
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

    // 1. weather: read no further than the longest passage the settings
    // allow, and never past the budget
    reporter.stage(LOADING_WEATHER);
    let boat = boat_from(host, &spec.polar)?;
    let cfg = config_for(&spec, boat);
    let mut settings = Settings::new(cfg);
    let passage_ms = longest_passage_ms(&settings.config.step, settings.max_steps, leg_nm.len());
    let weather = match FieldWeather::load_within(
        host,
        start,
        end,
        spec.departure_ms,
        Want {
            currents: spec.currents,
            waves: spec.waves,
        },
        spec.wind_field.as_deref(),
        Limits {
            until_ms: spec.departure_ms.saturating_add(passage_ms),
            budget_bytes: BUDGET_BYTES,
        },
    ) {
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
            return done_of(s, Vec::new());
        }
        Err(p) => return Err(p.to_string()),
    };

    // 2. charts
    reporter.stage(CHECKING_CHARTS);
    let hazards = match ChartHazards::open(host, host, Policy::default()) {
        Ok(h) => h,
        Err(e) if e.is_cancelled() => {
            let s = no_route(
                "cancelled",
                "Cancelled.".to_string(),
                &weather.wind,
                &weather.choices,
                weather.notes.clone(),
                Vec::new(),
                0.0,
            );
            return done_of(s, weather.used.clone());
        }
        Err(e) => return Err(e.0),
    };

    // 3. the run, with the weather counted against the budget
    let waypoints = via.iter().map(|p| Waypoint::PassThrough(*p)).collect();
    let trip = Trip::new(start, spec.departure_ms, waypoints, end);
    settings.budget_bytes = engine_budget_bytes(weather.bytes);
    let out = trip::plan(&trip, &settings, &weather, &hazards, &mut reporter);

    if let TripStatus::Invalid(t) | TripStatus::Unsupported(t) = &out.status {
        return Err(format!("The request cannot be run: {t}"));
    }
    let (mut status, mut message) = status_of(&out.status, &out.legs, weather.starts_ms);

    // everything the engine and the trip said, as data
    let mut warnings: Vec<WarningOut> = Vec::new();
    for w in out.legs.iter().flat_map(|l| l.warnings.iter()) {
        push_unique(&mut warnings, describe_warning(w));
    }
    for w in &out.warnings {
        push_unique(&mut warnings, describe_trip_warning(w));
    }
    let mut route = route_points(&out.legs);

    // The last check of the route went straight to the charts, not through
    // the mask. Land or shallow water on it: no route.
    let unsafe_at = out
        .legs
        .iter()
        .flat_map(|l| l.warnings.iter())
        .find_map(|w| match w {
            Warning::RouteHitsHazard {
                class: SegmentClass::Land | SegmentClass::Shallow,
                at,
                ..
            } => Some(*at),
            _ => None,
        });
    if let Some(at) = unsafe_at {
        status = "route-unsafe";
        message = format!(
            "The route touches land or shallow water near {}; not offered.",
            pos_text(at)
        );
    }
    // Fail safe: if the charts could not be asked, whatever route there is
    // was not checked, and it is not shown as a route.
    if let Some(why) = hazards.failure() {
        status = "charts-failed";
        message = format!("The charts could not be checked: {why}. No route.");
    } else if hazards.was_cancelled() && status != "cancelled" {
        status = "cancelled";
        message = "Cancelled.".to_string();
    }
    // A run that did not give a route is no result, whatever legs it had.
    if matches!(
        status,
        "charts-failed" | "cancelled" | "route-unsafe" | "before-forecast"
    ) {
        route.clear();
    }
    if !route.is_empty() {
        let pts: Vec<(f64, f64)> = route.iter().map(|p| (p.lat_deg, p.lon_deg)).collect();
        if hazards.base_map_only_on(&pts) {
            push_unique(
                &mut warnings,
                out_warning(
                    "base-map-only",
                    "Coast from the world map only: keep well off".to_string(),
                ),
            );
        }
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
        warnings,
    };
    done_of(summary, weather.used.clone())
}
