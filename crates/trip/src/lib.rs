// SPDX-License-Identifier: GPL-3.0-or-later
// Written for Dhruva (design routing-plugin §8.4, §8.5, §9.4); no upstream
// code.

//! Trips: legs, stops, via marks and gates.
//!
//! A trip is a start, a list of waypoints and an end. [`plan`] routes the
//! legs one after another with the isochrone engine; each leg is a normal
//! run. How a leg ends at a gate today, and what a later engine change
//! would make exact, is in `docs/DECISIONS.md` (task A10).

pub mod gate;
mod plan;
pub mod sun;
pub mod thin;
pub mod via;

use gate::Gate;
use isochrone::config::{Config, Step};
use isochrone::geo::LatLon;
use isochrone::propagate::Counts;
use isochrone::result::{
    Control, Finish, Isochrone, NoControl, Progress, RoutePoint, Warning, Work,
};

pub use plan::{CALM_MPS, plan};

/// Which side a mark is left on.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Side {
    /// The mark is on the boat's port side: the boat passes to its right.
    Port,
    /// The mark is on the boat's starboard side: the boat passes to its
    /// left.
    Starboard,
}

/// How a stop ends.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Leave {
    /// Leave this long after arriving.
    After { stay_s: i64 },
    /// Leave at this time (UTC ms); on arrival if that is later.
    At { leave_at_ms: i64 },
}

/// A place the trip goes through, in order.
#[derive(Clone, Debug, PartialEq)]
pub enum Waypoint {
    /// Arrive, wait, leave.
    Stop { at: LatLon, leave: Leave },
    /// A stop with no stay: the leg ends exactly here.
    PassThrough(LatLon),
    /// Leave a mark to port or starboard, at least `clearance_nm` off.
    Round {
        mark: LatLon,
        side: Side,
        clearance_nm: f64,
    },
    /// Pass between two points, at least `clearance_nm` from each.
    Between {
        a: LatLon,
        b: LatLon,
        clearance_nm: f64,
    },
}

/// What to plan.
#[derive(Clone, Debug, PartialEq)]
pub struct Trip {
    pub start: LatLon,
    /// UTC milliseconds.
    pub departure_ms: i64,
    pub waypoints: Vec<Waypoint>,
    pub end: LatLon,
    /// Names of the waypoints, by index; a missing or `None` name is
    /// "Stop 2", "Via 3" and so on.
    pub names: Vec<Option<String>>,
    pub end_name: Option<String>,
}

impl Trip {
    pub fn new(start: LatLon, departure_ms: i64, waypoints: Vec<Waypoint>, end: LatLon) -> Trip {
        Trip {
            start,
            departure_ms,
            waypoints,
            end,
            names: Vec::new(),
            end_name: None,
        }
    }
}

/// How each leg is run.
#[derive(Clone, Debug)]
pub struct Settings {
    /// Settings of every leg. Start and end are set per leg.
    pub config: Config,
    /// What the host gave, bytes: the legs already done and the leg being
    /// run share it.
    pub budget_bytes: u64,
    pub max_points: usize,
    pub max_steps: u32,
    /// The step of the second run of a leg no point could leave. `None`:
    /// the same step as the first.
    pub retry_step: Option<Step>,
    /// The most chart questions that second run may ask: one for each point
    /// of its search that needs the charts (points that share a call count
    /// each), and one for each other call. A run that needs more is given
    /// up, and the first run's result stands.
    pub retry_max_chart_calls: u32,
}

/// How far the second run may search: this was three minutes of it when
/// each question was a call, at the host's 100 calls a second.
pub const RETRY_MAX_CHART_CALLS: u32 = 18_000;

impl Settings {
    /// The engine's usual limits (`Request::new`).
    pub fn new(config: Config) -> Settings {
        let r = isochrone::run::Request::new(
            LatLon {
                lat_deg: 0.0,
                lon_deg: 0.0,
            },
            LatLon {
                lat_deg: 0.0,
                lon_deg: 0.0,
            },
            0,
            config.clone(),
        );
        Settings {
            config,
            budget_bytes: r.budget_bytes,
            max_points: r.max_points,
            max_steps: r.max_steps,
            retry_step: None,
            retry_max_chart_calls: RETRY_MAX_CHART_CALLS,
        }
    }
}

/// Why a trip stopped before its end.
#[derive(Clone, Debug, PartialEq)]
pub enum TripStatus {
    /// Every leg reached its end.
    Complete,
    /// The forecast ended: this leg, if it was started, got as far as the
    /// forecast allowed; the legs from `first_not_routed` on are not
    /// routed.
    ForecastEnded {
        first_not_routed: usize,
        forecast_ends_ms: i64,
    },
    /// The caller said stop during `leg`; the legs before it are kept.
    Cancelled { leg: usize },
    /// `leg` would hold more than its share of the budget.
    TooBig {
        leg: usize,
        needed_bytes: u64,
        limit_bytes: u64,
    },
    /// `leg` ended with something other than reaching its end.
    Blocked { leg: usize, finish: Finish },
    /// The route of `leg` did not cross its gate the right way.
    GateFailed { leg: usize, why: GateFailure },
    /// The trip cannot be planned as given.
    Invalid(String),
    /// The engine refused the request.
    Unsupported(String),
}

/// How a gate was missed.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum GateFailure {
    /// The route never crossed the gate line.
    NotCrossed,
    /// The route crossed it from the wrong side first.
    WrongWay,
    /// The leg after the gate came back across it.
    CrossedBack,
}

/// Something to tell the person.
#[derive(Clone, Debug, PartialEq)]
pub enum TripWarning {
    /// The boat reached a stop after the planned departure time: it
    /// leaves on arrival.
    LeftAfterPlanned {
        name: String,
        planned_ms: i64,
        arrival_ms: i64,
    },
    /// An arrival at a stop or the end is after dark.
    NightArrival { name: String, time_ms: i64 },
    /// A departure from the start or a stop is in the dark.
    NightDeparture { name: String, time_ms: i64 },
    /// A power boat's trip burns more than the tank less the reserve,
    /// counted over all legs from the start (a stop does not refuel).
    /// `leg` is the leg in which the fuel left falls below the reserve,
    /// and `at` and `time_ms` the place and time. Planning advice only.
    FuelBelowReserve {
        leg: usize,
        needed_l: f64,
        usable_l: f64,
        at: LatLon,
        time_ms: i64,
    },
    /// A power boat's profile uses waves and the forecast of `leg` has
    /// none: speed was not reduced for waves and wave limits were not
    /// checked (`isochrone::result::WAVES_MISSING_TEXT`).
    NoWaveForecast { leg: usize },
    /// Legs `first_leg..=last_leg` are past the end of the forecast.
    LegsPastForecast {
        first_leg: usize,
        last_leg: usize,
        forecast_ends_ms: i64,
    },
}

/// One leg, routed.
#[derive(Clone, Debug, PartialEq)]
pub struct LegResult {
    /// 0-based; leg `i` ends at waypoint `i`, the last at the end.
    pub index: usize,
    /// The waypoint the leg ends at; `None` for the end.
    pub to_waypoint: Option<usize>,
    pub from: LatLon,
    pub departure_ms: i64,
    /// When the boat is at the leg's end (the gate crossing for a via
    /// mark), if it got there.
    pub arrival_ms: Option<i64>,
    pub finish: Finish,
    /// The best route, in full. For a gate leg it is cut where the route
    /// first crosses the gate.
    pub route: Vec<RoutePoint>,
    /// Thinned to 500 points an isochrone.
    pub isochrones: Vec<Isochrone>,
    pub warnings: Vec<Warning>,
    pub counts: Counts,
    pub work: Work,
    pub distance_nm: f64,
    pub max_tws_kn: f64,
    pub max_hs_m: Option<f64>,
    /// Fuel burned on this leg, litres (power boats; stays burn none).
    pub fuel_l: Option<f64>,
}

/// What a named point of the trip is.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PointKind {
    Start,
    Stop,
    Via,
    End,
}

/// A named point of the trip with its times.
#[derive(Clone, Debug, PartialEq)]
pub struct TripPoint {
    pub waypoint: Option<usize>,
    pub name: String,
    pub kind: PointKind,
    pub at: LatLon,
    /// When the boat is there (the start: the departure).
    pub arrival_ms: i64,
    /// When it leaves (equal to `arrival_ms` for all but stops).
    pub departure_ms: i64,
}

/// The draft route: the thinned route with names, notes and ETAs.
#[derive(Clone, Debug, PartialEq)]
pub struct Draft {
    pub name: String,
    /// At most 300 characters.
    pub note: String,
    pub points: Vec<DraftPoint>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DraftKind {
    /// A kept point of the route (a course change or 6 h).
    Turn,
    Start,
    Stop,
    Via,
    End,
}

#[derive(Clone, Debug, PartialEq)]
pub struct DraftPoint {
    pub at: LatLon,
    pub time_ms: i64,
    pub kind: DraftKind,
    pub name: Option<String>,
    pub note: Option<String>,
}

/// What [`plan`] gives back.
#[derive(Clone, Debug, PartialEq)]
pub struct TripOutcome {
    pub status: TripStatus,
    pub legs: Vec<LegResult>,
    /// Legs not routed (past the forecast, or after a leg that stopped).
    pub not_routed: Vec<usize>,
    pub warnings: Vec<TripWarning>,
    /// Fuel burned over the legs routed, litres (power boats).
    pub fuel_total_l: Option<f64>,
    /// The gate of each waypoint (`None` for a stop, a pass-through, or a
    /// gate that could not be made).
    pub gates: Vec<Option<Gate>>,
    pub points: Vec<TripPoint>,
    pub draft: Draft,
    /// The isochrones (thinned) of a leg that was cancelled or too big.
    pub partial_isochrones: Vec<Isochrone>,
}

/// The caller's side: the engine's [`Control`] plus the leg being routed.
pub trait TripControl: Control {
    /// Leg `leg` of `legs` (both 0-based count: `leg` < `legs`) is about
    /// to be routed from `departure_ms`.
    fn leg_started(&mut self, _leg: usize, _legs: usize, _departure_ms: i64) {}
    /// Leg `leg` got nowhere and is run again from its start: the steps and
    /// fronts seen so far of it no longer count.
    fn leg_again(&mut self, _leg: usize) {}
}

impl TripControl for NoControl {}

/// Progress of the leg being routed, for callers that wrap [`Control`].
pub type LegProgress = Progress;
