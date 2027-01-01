// SPDX-License-Identifier: GPL-3.0-or-later
// Written for Dhruva (design routing-plugin §8, §7.4); the leg figures
// follow `RoutePoint::GetPlotData` of weather_routing_pi v1.15.45.7.

//! What a run gives back, and how a caller controls it.

use crate::geo::LatLon;
use crate::hazards::SegmentClass;
use crate::propagate::Counts;

/// One closed loop of an isochrone.
#[derive(Clone, Debug, PartialEq)]
pub struct Ring {
    /// An inverted region (a hole: land or a gap the front has not
    /// filled).
    pub inverted: bool,
    /// For a hole, the index (in the same isochrone's `rings`) of the ring
    /// it lies in; `None` for a ring of the front. The classic keeps holes
    /// as children of their ring.
    pub parent: Option<usize>,
    /// The points in the classic order (from the ring's skip head).
    pub points: Vec<LatLon>,
    /// For each point, the number of its node in the run's route tree:
    /// the id that [`RoutePoint::node`] names. Same length as `points`.
    pub nodes: Vec<u32>,
}

/// The front at one time. Rings come in the classic order: a ring, then
/// its holes.
#[derive(Clone, Debug, PartialEq)]
pub struct Isochrone {
    pub time_ms: i64,
    /// The step length this isochrone is stepped from, seconds (the
    /// classic `IsoChron::delta`).
    pub delta_s: f64,
    pub rings: Vec<Ring>,
}

/// What the boat does on the leg that leaves a route point (the classic
/// `PlotData`), in the weather at the point's time.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Leg {
    /// Course over ground, degrees true.
    pub cog_deg: f64,
    /// Speed over ground, knots.
    pub sog_kn: f64,
    /// Course through the water, degrees true.
    pub ctw_deg: f64,
    /// Speed through the water, knots.
    pub stw_kn: f64,
    /// True wind over the water: speed kn and the direction it comes from.
    pub tws_kn: f64,
    pub twd_deg: f64,
    /// Angle between the wind and the course through the water, degrees,
    /// relative to the wind (`ctw − twd`, −180…180; positive when the
    /// course is clockwise of the wind direction).
    pub twa_deg: f64,
    /// Current over ground: speed kn and the direction it flows to.
    pub current_kn: f64,
    pub current_dir_deg: f64,
    /// Significant wave height at the point, metres, if the weather has it.
    pub hs_m: Option<f64>,
    /// How those waves meet the boat on this leg's heading (power boats
    /// with a wave height at the point; a height with no direction counts
    /// as head seas). `None` when there are no waves.
    pub wave_class: Option<polar::WaveClass>,
    /// Fuel burned on this leg, litres: power boats only (hours under way
    /// times the profile's burn).
    pub fuel_l: Option<f64>,
    /// Seconds from this point to the next.
    pub dt_s: f64,
}

/// A point of the best route.
#[derive(Clone, Debug, PartialEq)]
pub struct RoutePoint {
    /// The number in the run's route tree (see [`Ring::nodes`]); `None` for
    /// the end point itself, which is not in any isochrone.
    pub node: Option<u32>,
    /// How many isochrones lie between the start and this point (the start
    /// is 0, the end point is one more than the point before it). The point
    /// is on the isochrone of this number (or a copy of it in a later one).
    pub depth: u32,
    pub time_ms: i64,
    pub at: LatLon,
    /// The leg to the next point; `None` at the last point.
    pub leg: Option<Leg>,
    /// Fuel used from the start to here, litres: power boats only.
    pub fuel_used_l: Option<f64>,
    /// The leg *into* this point tacked, jibed or changed the sail plan.
    pub tacked: bool,
    pub jibed: bool,
    pub sail_plan_changed: bool,
    /// The leg into this point was kept although its depth could not be
    /// checked (design §6.2: shown dashed, listed).
    pub depth_unchecked: bool,
    /// The boat waited here at anchor: the point before is the arrival at
    /// the same place, with no leg, and this is when it leaves.
    pub anchored: bool,
    /// The classic `DataMask` bits of this point.
    pub data_mask: u32,
}

/// How the run ended.
#[derive(Clone, Debug, PartialEq)]
pub enum Finish {
    /// The front contains the end point. The route ends at it, at
    /// `arrival_ms`.
    Reached,
    /// The forecast stopped before the front got to the end. `short_by_nm`
    /// is the distance from the nearest point of the last front, `at_ms`
    /// the time with no forecast. The route is to that nearest point.
    ForecastEnded { short_by_nm: f64, at_ms: i64 },
    /// No point could move on at isochrone number `step` (the first one is
    /// the start, number 0). `reasons` counts why, over that step, and
    /// `reason` says what kind of block it was. The route is to the nearest
    /// point of the last front.
    Blocked {
        step: u32,
        reasons: Counts,
        reason: BlockReason,
    },
    /// The run made `max_steps` isochrones and the front still did not hold
    /// the end. The route is to the nearest point of the last front.
    StepLimit { max_steps: u32 },
}

/// What kind of block ended a run with [`Finish::Blocked`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BlockReason {
    /// Every point was refused (see the counts).
    NoPointCouldMove,
    /// The departure time is before the first step of the forecast, so
    /// there is no weather to start from.
    DepartureBeforeForecast,
}

/// Something the person should be told, that is not a failure.
#[derive(Clone, Debug, PartialEq)]
pub enum Warning {
    /// Merging an isochrone ran out of its work budget and left some
    /// rings overlapping (`Reduced::truncated`). The front may be a little
    /// wrong at this step.
    MergeTruncated { step: u32 },
    /// The shortest step was longer than the setting, so that a long
    /// passage along a coast does not make too many isochrones
    /// (`Request::step_floor_isochrones`). Seconds.
    ShortestStepRaised { set_s: f64, used_s: f64 },
    /// An isochrone was thinned to the per-isochrone point cap.
    Thinned {
        step: u32,
        before: usize,
        after: usize,
    },
    /// Legs kept although their depth could not be checked.
    DepthNotChecked { legs: u32 },
    /// Candidates with a position that is not a number were dropped.
    NonFinitePositions { step: u32, dropped: u32 },
    /// A power boat's profile uses waves and the forecast has none.
    WavesMissing,
    /// A power boat's route burns more than the tank less the reserve
    /// (planning advice, never an alarm; design §5.2). `needed_l` is the
    /// fuel the whole route burns, `usable_l` the tank less the reserve
    /// (never below 0). `leg` is the number of the route point the leg
    /// leaves where the fuel left falls below the reserve, and `at` and
    /// `time_ms` the place and time on that leg where it does.
    FuelBelowReserve {
        needed_l: f64,
        usable_l: f64,
        leg: u32,
        at: LatLon,
        time_ms: i64,
    },
    /// A power boat's fuel setting is not usable: `burn_l_h` is not a
    /// number or is below 0 (then there is no fuel figure at all), or the
    /// tank or the reserve is not a number or is below 0 (then the reserve
    /// is not judged). 0 for the tank means "not given" and is fine.
    FuelInputInvalid { field: FuelField },
    /// The weather of this leg could not be read again when the route was
    /// written out, so its fuel is the step length times the burn (`leg` is
    /// the number of the route point the leg leaves). Not counted as fuel
    /// that was never burned.
    FuelEstimated { leg: u32 },
    /// The final check of a power boat's route (design §5.2) sampled this leg
    /// along its length and found a wave or wind limit broken, which the
    /// search did not see (`leg` is the number of the route point the leg
    /// leaves). The route is still given: do not present it as within limits.
    PowerLimitOnLeg { leg: u32 },
    /// The last leg to the end point could not be worked out (the classic
    /// says so with no number): the arrival time is the end of the step it
    /// was in, and the route stops at the nearest point of the last front.
    ArrivalEstimated,
    /// The safety check answered with a different number of results than
    /// segments asked about (at this step, or `step` = the last isochrone
    /// for the last leg to the end). The whole batch was refused.
    HazardAnswerWrongLength { step: u32 },
    /// The final check of the route found a leg that fails (design §6.2).
    /// `leg` is the number of the route point the leg leaves; `at` is the
    /// first point of it where it fails. The run still gives the route:
    /// the caller must not present it as checked.
    RouteHitsHazard {
        leg: u32,
        class: SegmentClass,
        at: LatLon,
    },
}

/// Which fuel setting of a power boat's profile is not usable.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FuelField {
    Burn,
    Tank,
    Reserve,
}

/// What a run without a wave forecast says (design §5.2).
pub const WAVES_MISSING_TEXT: &str =
    "No wave forecast: speed not reduced for waves, wave limits not checked";

/// "This route needs 410 L; you have 380 L above your reserve." (design
/// §5.2), litres to the whole litre.
pub fn fuel_text(needed_l: f64, usable_l: f64) -> String {
    format!("This route needs {needed_l:.0} L; you have {usable_l:.0} L above your reserve.")
}

impl Warning {
    /// The words for the person, for the warnings that have fixed words
    /// (design §5.2); `None` for the others.
    pub fn text(&self) -> Option<String> {
        match self {
            Warning::WavesMissing => Some(WAVES_MISSING_TEXT.to_string()),
            Warning::FuelBelowReserve {
                needed_l, usable_l, ..
            } => Some(fuel_text(*needed_l, *usable_l)),
            _ => None,
        }
    }
}

/// How much work a run did (design §7.4). Deterministic: the same request
/// gives the same numbers.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Work {
    /// Isochrones made, the start included.
    pub isochrones: u32,
    /// Headings tried: one for every direction of the fan of every point
    /// stepped from.
    pub candidates: u64,
    /// Points handed to the merge (the copies of the old front and the new
    /// ones), all steps together.
    pub points_merged: u64,
    /// The most the run counted itself holding at any of its checks, bytes
    /// (design §7.3): what the heap may reach, by the fixed figures of
    /// `budget.rs`. Deterministic, like the other counts.
    pub peak_bytes: u64,
    /// Candidate legs the safety check was asked about (design §6.2), all
    /// steps and the last leg together: the ones the mask could not clear.
    pub segments_asked: u64,
    /// Candidate legs the mask cleared without asking.
    pub segments_masked_open: u64,
}

/// A finished run.
#[derive(Clone, Debug, PartialEq)]
pub struct Outcome {
    pub finish: Finish,
    /// Every isochrone, the start first.
    pub isochrones: Vec<Isochrone>,
    /// The best route, start first. For `Reached` it ends at the end point.
    pub route: Vec<RoutePoint>,
    /// When the boat is at the end point (`Reached` only).
    pub arrival_ms: Option<i64>,
    pub warnings: Vec<Warning>,
    /// Why headings and points were refused, all steps together.
    pub counts: Counts,
    pub work: Work,
    /// The final check of the route against the hazards (design §6.2);
    /// `None` when the hazard source is inactive.
    pub route_check: Option<RouteCheck>,
}

/// The first leg of the final route that failed the check.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct RouteFailure {
    /// The number of the route point the leg leaves (0 = the start).
    pub leg: u32,
    pub class: SegmentClass,
    /// The first point of the leg where it fails: what the source said,
    /// or the leg's start if it gave none.
    pub at: LatLon,
    pub from: LatLon,
    pub to: LatLon,
}

/// What the final check of the route found, leg by leg (design §6.2).
#[derive(Clone, Debug, PartialEq)]
pub struct RouteCheck {
    /// The depth the route was checked at, metres at chart datum: the
    /// larger of the chart's safety depth and the setting.
    pub min_depth_m: f64,
    /// Legs asked about.
    pub legs: u32,
    /// Legs kept although their depth could not be checked.
    pub unchecked_legs: u32,
    /// The first leg that fails, if any. Land and shallow always fail;
    /// unknown depth fails only with "avoid unknown".
    pub first_failure: Option<RouteFailure>,
    /// Every leg was answered. `false`: the source answered with the wrong
    /// number of results, or the caller stopped; the route is **not**
    /// checked.
    pub complete: bool,
}

/// What a cancelled run had so far.
#[derive(Clone, Debug, PartialEq)]
pub struct Partial {
    pub isochrones: Vec<Isochrone>,
    pub work: Work,
}

/// Why a run gave no outcome.
#[derive(Clone, Debug, PartialEq)]
pub enum Error {
    /// The caller said stop. The isochrones made so far are kept.
    Cancelled(Box<Partial>),
    /// The run would hold more than its share of the budget. Nothing was
    /// allocated past it.
    TooBig {
        /// The isochrone that could not be made.
        step: u32,
        /// What the run would have held, bytes.
        needed_bytes: u64,
        /// What it may hold (80% of the budget), bytes.
        limit_bytes: u64,
        /// The isochrones made before it stopped (the caller may show
        /// them, as for a cancelled run).
        partial: Box<Partial>,
    },
    /// The request cannot be run: a number is not finite, or a setting is
    /// not there yet.
    Unsupported(String),
}

impl core::fmt::Display for Error {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        match self {
            Error::Cancelled(p) => write!(f, "cancelled after {} isochrones", p.isochrones.len()),
            Error::TooBig {
                step,
                needed_bytes,
                limit_bytes,
                ..
            } => write!(
                f,
                "route too big at isochrone {step}: {needed_bytes} bytes needed, \
                 {limit_bytes} allowed: use a larger time step or a smaller area"
            ),
            Error::Unsupported(why) => write!(f, "{why}"),
        }
    }
}

impl std::error::Error for Error {}

/// What the run tells the caller after a step and every 2,000 candidates.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Progress {
    /// The isochrone being made (the first step is 1).
    pub step: u32,
    /// The time of the newest finished isochrone.
    pub time_ms: i64,
    /// Share of the start–end distance covered by the nearest point, 0…1.
    pub fraction: f64,
    /// Distance from the nearest point to the end, nm.
    pub nm_to_go: f64,
    /// Headings tried so far, all steps together.
    pub candidates: u64,
}

/// The caller's side: progress out, cancel in. Called between steps and
/// every 2,000 candidates, and before each merge.
pub trait Control {
    /// Should the run stop?
    fn cancelled(&mut self) -> bool;
    /// The run's state; at least once a step.
    fn progress(&mut self, progress: &Progress);
    /// The newest front, shown after each step and with the progress
    /// calls inside a step (so it may come more than once for a front).
    /// A caller that draws the run as it goes; the default ignores it.
    fn isochrone(&mut self, _iso: &Isochrone) {}
    /// The way from the start to the point of the newest front that is
    /// nearest the goal, start first. Comes once for each new front, after
    /// [`Control::isochrone`]; the default ignores it.
    fn best_so_far(&mut self, _track: &[LatLon]) {}
}

/// Never cancels, ignores progress.
#[derive(Clone, Copy, Debug, Default)]
pub struct NoControl;

impl Control for NoControl {
    fn cancelled(&mut self) -> bool {
        false
    }
    fn progress(&mut self, _progress: &Progress) {}
}
