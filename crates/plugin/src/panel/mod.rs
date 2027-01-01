// SPDX-License-Identifier: GPL-3.0-or-later
//! The panel, as a model that makes a plain tree of nodes for each page:
//! the plan and its pages, the run, the routes and each problem. It follows
//! the prototype the user approved, with every text in `text.rs`. Native
//! tests look at the tree; the glue in `plugin.rs` sends it to the host and
//! does the [`Effect`]s.
//!
//! Night, Dusk and the sizes are the host's job, not the plugin's. Times
//! are typed cells, so the app writes them in the person's zone: the plugin
//! does not know it.
//!
//! **Cancel** while a run goes is the host's: the progress node carries the
//! job's id. The job takes the other presses: it does the Isochrones switch
//! at once and keeps the rest for its end.

mod boat;
mod compare;
mod details;
mod files;
mod fit;
mod leave;
mod limits_page;
mod offer;
mod own_wind;
mod plan;
mod results;
mod running;
mod stop;
mod wind;

pub use fit::fit;
pub use offer::Want;
pub use own_wind::{OwnWind, of_route, of_run};

use crate::boat_limits::{self, BoatLimits};
use crate::fields::covers;
use crate::forecast::Forecast;
use crate::job::{
    BatchSpec, BoatSpec, ForecastInfo, Pos, RunSpec, SideSpec, Summary, WaypointSpec, WindSpec,
};
use crate::keep::Boats;
use crate::layers::{LIMITS, Mark, Place, ROUTE};
use crate::limits::Limits;
use crate::open_file::{Kept, Outcome};
use crate::routes::{Found, MAX_ROUTES, Routes};
use crate::share_files::ME;
use crate::text;
use crate::verdict::Verdict;
use dhruva_plugin_sdk::dhruva::plugin::fields::{Bbox, FieldInfo};
use dhruva_plugin_sdk::prelude::*;
use isochrone::geo::LatLon as GeoLatLon;
use serde::{Deserialize, Serialize};
use std::borrow::Cow;
use std::collections::BTreeMap;

const HOUR_MS: i64 = 3_600_000;
const DAY_MS: i64 = 86_400_000;
/// The motor boat's speed until the person sets another, knots.
const MOTOR_KN: f64 = 8.0;
/// The wind set by hand until the person sets another.
const HAND_KN: f64 = 12.0;
const HAND_FROM_DEG: f64 = 225.0;
/// A leaving time this far back has gone by: it was picked to the minute.
const LATE_MS: i64 = 60_000;
/// The most stops of one trip.
const MAX_STOPS: usize = 10;
/// The longest a place's name is in a reason (the app cuts it at 80).
const MAX_NAME_CHARS: usize = 60;

/// What the panel needs to know from outside, each time it is drawn.
#[derive(Clone, Debug)]
pub struct Env {
    /// The boat's position, if there is a fix.
    pub boat_fix: Option<Pos>,
    pub now_ms: i64,
    pub boats: Boats,
    /// The wind forecasts that cover the start at the leaving time, the
    /// newest first.
    pub forecasts: Vec<ForecastInfo>,
    /// Those that cover the start, but not the leaving time.
    pub other_times: Vec<ForecastInfo>,
    /// Those that cover where the routes found start, whenever they are
    /// for: the boat or the plan's From may be elsewhere by now.
    pub route_winds: Vec<ForecastInfo>,
    /// Every field the store lists, to find the wind the chart draws.
    /// None: not known.
    pub store_fields: Option<Vec<FieldInfo>>,
    /// Where each of these forecasts has wind, by its field id.
    pub areas: BTreeMap<String, Bbox>,
    /// A fix came, but it is too old to be the boat's position.
    pub gps_old: bool,
    pub limits: Limits,
    /// The wind and wave limits of each boat.
    pub boat_limits: boat_limits::Kept,
    /// The routes found, of one trip.
    pub routes: Routes,
    /// The places of the plan that the charts refuse, and why.
    pub bad: Vec<(Pos, Verdict)>,
    /// The letters of the routes that have kept isochrones.
    pub lined: Vec<char>,
    /// There are waves, and currents, over the start for the leaving time
    /// or later.
    pub has_waves: bool,
    pub has_currents: bool,
    /// The opened GRIB files kept, newest opened first.
    pub opened: Vec<Kept>,
    /// The wind fields of those in the field store, with the file's id:
    /// also of one that is not over the start.
    pub file_fields: Vec<(String, String)>,
}

impl Env {
    /// Nothing known: enough to draw the run and the result.
    pub fn bare(now_ms: i64) -> Env {
        Env {
            boat_fix: None,
            now_ms,
            boats: Boats::default(),
            forecasts: Vec::new(),
            other_times: Vec::new(),
            route_winds: Vec::new(),
            store_fields: None,
            areas: BTreeMap::new(),
            gps_old: false,
            limits: Limits::default(),
            boat_limits: boat_limits::Kept::default(),
            routes: Routes::default(),
            bad: Vec::new(),
            lined: Vec::new(),
            has_waves: false,
            has_currents: false,
            opened: Vec::new(),
            file_fields: Vec::new(),
        }
    }

    fn motor(&self) -> bool {
        matches!(self.boats.chosen(), Some(BoatSpec::Motor { .. }))
    }

    /// Every forecast that covers the start, whenever it is for.
    fn all_winds(&self) -> impl Iterator<Item = &ForecastInfo> {
        self.forecasts.iter().chain(&self.other_times)
    }

    /// The kept file a forecast is, if it is one.
    fn file_of(&self, f: &ForecastInfo) -> Option<&Kept> {
        let mine = (f.publisher == ME).then_some(&f.dataset)?;
        self.opened.iter().find(|k| &k.id == mine)
    }

    /// The file's name under its model's, where that is the title.
    fn file_cell(&self, f: &ForecastInfo) -> Option<Cell> {
        let k = self.file_of(f)?;
        k.model.is_some().then(|| words(&k.name))
    }

    /// The forecast to use for `f`'s run on a trip by these places: of the
    /// same model and run, one whose area has them all, and the leaving time
    /// too if any of them has that. None: there is no such choice.
    fn covering(&self, f: &ForecastInfo, places: &[Pos]) -> Option<&ForecastInfo> {
        // an opened file is only ever itself, across 180° in two parts
        let alike = |x: &&ForecastInfo| {
            if f.publisher == ME {
                x.publisher == ME && x.dataset == f.dataset
            } else {
                x.publisher != ME && x.model == f.model && x.run_time_ms == f.run_time_ms
            }
        };
        let same: Vec<&ForecastInfo> = self.all_winds().filter(alike).collect();
        if same.len() < 2 || places.is_empty() {
            return None;
        }
        let in_time = |x: &ForecastInfo| self.forecasts.iter().any(|y| y.field_id == x.field_id);
        let any_in_time = same.iter().any(|x| in_time(x));
        let size = |a: &Bbox| (a.north_deg - a.south_deg) * (a.east_deg - a.west_deg);
        same.into_iter()
            .filter(|x| !any_in_time || in_time(x))
            .filter_map(|x| {
                let area = self.areas.get(&x.field_id)?;
                places
                    .iter()
                    .all(|p| {
                        let at = GeoLatLon {
                            lat_deg: p.lat_deg,
                            lon_deg: p.lon_deg,
                        };
                        covers(area, at)
                    })
                    .then_some((x, size(area)))
            })
            // the one that goes furthest, then the biggest
            .max_by(|a, b| (a.0.last_valid_ms.cmp(&b.0.last_valid_ms)).then(a.1.total_cmp(&b.1)))
            .map(|x| x.0)
    }

    /// The forecasts to list for a trip: one for each run that one area of
    /// it covers, and each of those that none covers.
    fn listed_winds(&self, places: &[Pos]) -> Vec<&ForecastInfo> {
        self.all_winds()
            .filter(|f| {
                self.covering(f, places)
                    .is_none_or(|c| c.field_id == f.field_id)
            })
            .collect()
    }

    fn verdict(&self, at: Pos) -> Verdict {
        let found = self.bad.iter().find(|(p, _)| *p == at);
        found.map_or(Verdict::Fine, |(_, v)| *v)
    }

    /// Of a mark to round or a gate's end only land is wrong: a buoy in
    /// shallow water is where it belongs.
    fn verdict_at(&self, kind: StopKind, at: Pos) -> Verdict {
        let v = self.verdict(at);
        let goes_there = matches!(kind, StopKind::Via | StopKind::Stop);
        if goes_there || v == Verdict::OnLand {
            v
        } else {
            Verdict::Fine
        }
    }

    /// The worst of a stop's places.
    fn verdict_of(&self, r: &Row) -> Verdict {
        let b = r.b.filter(|_| r.kind == StopKind::Gate);
        let b = b.map_or(Verdict::Fine, |b| self.verdict_at(r.kind, b));
        self.verdict_at(r.kind, r.at).max(b)
    }

    /// Said under From and To.
    fn pick_line(&self, v: Verdict) -> Option<String> {
        match v {
            Verdict::Fine => None,
            Verdict::OnLand => Some(text::ON_LAND_PICK.to_string()),
            Verdict::TooShallow => Some(text::TOO_SHALLOW_PICK.to_string()),
            Verdict::TooClose => Some(text::too_close(self.limits.off_land_nm)),
        }
    }

    /// Said of a stop.
    fn move_line(&self, v: Verdict) -> Option<String> {
        match v {
            Verdict::Fine => None,
            Verdict::OnLand => Some(text::ON_LAND_MOVE.to_string()),
            Verdict::TooShallow => Some(text::TOO_SHALLOW_MOVE.to_string()),
            Verdict::TooClose => Some(text::too_close(self.limits.off_land_nm)),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum StopKind {
    /// Pass through a point.
    Via,
    Stop,
    /// Leave a mark to port.
    Port,
    Starboard,
    /// Pass between two points.
    Gate,
}

const KINDS: [StopKind; 5] = [
    StopKind::Via,
    StopKind::Stop,
    StopKind::Port,
    StopKind::Starboard,
    StopKind::Gate,
];

/// One stop, via mark or gate, as set.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Row {
    pub kind: StopKind,
    pub at: Pos,
    /// The second end of a gate.
    pub b: Option<Pos>,
    /// The names of the places, when a mark was picked.
    pub at_name: Option<String>,
    pub b_name: Option<String>,
    pub stay_h: f64,
    pub clearance_nm: f64,
}

impl Row {
    fn new(at: Pos, at_name: Option<String>) -> Row {
        Row {
            kind: StopKind::Via,
            at,
            b: None,
            at_name,
            b_name: None,
            stay_h: 1.0,
            clearance_nm: 0.2,
        }
    }

    /// What the person calls it: the mark's name, or its number.
    pub fn name(&self, i: usize) -> String {
        match &self.at_name {
            Some(n) => n.clone(),
            None if self.kind == StopKind::Stop => text::default_stop(i + 1),
            None => text::default_via(i + 1),
        }
    }
}

/// Which wind the person asked for.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub enum WindPick {
    /// The newest that covers the leaving time.
    #[default]
    Auto,
    /// The forecast the person chose, by field id (not by place in the
    /// list, which changes when a newer run comes).
    Field(String),
    /// Set by hand.
    Hand,
    /// None: a motor boat can go without.
    None,
}

/// What the person has set.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Plan {
    pub from: Option<Pos>,
    pub to: Option<Pos>,
    /// The names of From and To, when a mark was picked.
    pub from_name: Option<String>,
    pub to_name: Option<String>,
    pub rows: Vec<Row>,
    /// None: now, the moment Find route is pressed.
    pub leave_ms: Option<i64>,
    pub wind: WindPick,
    pub hand_kn: f64,
    pub hand_from_deg: f64,
}

impl Default for Plan {
    fn default() -> Plan {
        Plan {
            from: None,
            to: None,
            from_name: None,
            to_name: None,
            rows: Vec::new(),
            leave_ms: None,
            wind: WindPick::Auto,
            hand_kn: HAND_KN,
            hand_from_deg: HAND_FROM_DEG,
        }
    }
}

impl Plan {
    /// The places the plan names, to ask the charts about. Not the boat's
    /// own: a coarse chart may have it on land in its berth.
    pub fn places(&self) -> Vec<Pos> {
        let mut out: Vec<Pos> = self.from.into_iter().chain(self.to).collect();
        for r in &self.rows {
            out.push(r.at);
            if r.kind == StopKind::Gate {
                out.extend(r.b);
            }
        }
        out
    }
}

/// A forecast told apart from every other: its id starts again with the app.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
struct WindId {
    publisher: String,
    model: String,
    run_time_ms: i64,
    /// For an opened file, its id: the same after a restart, when the store
    /// gives new field ids. Two files may share a model and a run.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    dataset: String,
}

impl WindId {
    fn of(f: &ForecastInfo) -> WindId {
        WindId {
            publisher: f.publisher.clone(),
            model: f.model.clone(),
            run_time_ms: f.run_time_ms,
            dataset: if f.publisher == ME {
                f.dataset.clone()
            } else {
                String::new()
            },
        }
    }

    fn is(&self, f: &ForecastInfo) -> bool {
        if self.publisher != f.publisher {
            false
        } else if self.dataset.is_empty() {
            self.model == f.model && self.run_time_ms == f.run_time_ms
        } else {
            // the model is the file's name when it names none: may change
            self.dataset == f.dataset
        }
    }
}

/// The plan as kept in the folder: it is there after a restart, and after a
/// run that was cut short.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct SavedPlan {
    plan: Plan,
    /// The forecast the person picked.
    wind: Option<WindId>,
    /// The person was at the plan or one of its pages, not at the routes.
    #[serde(default)]
    planning: bool,
}

/// What Find route asks for.
#[allow(clippy::large_enum_variant)] // one at a time, made and used at once
#[derive(Clone, Debug, PartialEq)]
pub enum ComputeRequest {
    /// Not yet: why, in a few words.
    Blocked(String),
    /// Ready to run with this request.
    Ready(RunSpec),
}

/// The wind a run would have.
enum Wind<'a> {
    Forecast(&'a ForecastInfo),
    Hand,
    /// A motor boat goes without.
    Calm,
    /// There is wind here, or the picked one, but not when leaving.
    NotThen,
    /// The person chose one and it is no longer in the list.
    Gone,
    /// The person chose an opened file with no wind at the start.
    Away(&'a Kept),
    /// Nothing to sail by.
    Needs,
}

fn wind_of<'a>(plan: &Plan, env: &'a Env) -> Wind<'a> {
    let calm = || if env.motor() { Wind::Calm } else { Wind::Needs };
    let places = places_of(plan, env);
    // of one run, the area that has the whole trip
    let best = |f| env.covering(f, &places).unwrap_or(f);
    match &plan.wind {
        WindPick::Hand => Wind::Hand,
        WindPick::None => calm(),
        // one that only covers another time is not gone
        WindPick::Field(id) => match env.all_winds().find(|f| &f.field_id == id).map(best) {
            Some(f) if env.forecasts.iter().any(|x| x.field_id == f.field_id) => Wind::Forecast(f),
            Some(_) => Wind::NotThen,
            None => away(id, plan, env).map_or(Wind::Gone, Wind::Away),
        },
        WindPick::Auto => match env.forecasts.first().map(best) {
            Some(f) => Wind::Forecast(f),
            None if !env.other_times.is_empty() => Wind::NotThen,
            None => calm(),
        },
    }
}

/// The opened file whose wind field `id` is, if it has none at the start.
fn away<'a>(id: &str, plan: &Plan, env: &'a Env) -> Option<&'a Kept> {
    let (_, file) = env.file_fields.iter().find(|(field, _)| field == id)?;
    let start = start_of(plan, env)?;
    let k = env.opened.iter().find(|k| &k.id == file)?;
    (!k.reaches(geo(start))).then_some(k)
}

/// An opened file's name: its model and the file, or the file alone.
fn file_title(k: &Kept) -> (String, Option<&str>) {
    match &k.model {
        Some(m) => (text::short_model(m).to_string(), Some(&k.name)),
        None => (k.name.clone(), None),
    }
}

/// Where the wind the plan would use ends. None: it does not.
fn wind_ends_ms(plan: &Plan, env: &Env) -> Option<i64> {
    match &plan.wind {
        WindPick::Hand | WindPick::None => None,
        WindPick::Field(id) => env.all_winds().find(|f| &f.field_id == id).map(|f| {
            env.covering(f, &places_of(plan, env))
                .unwrap_or(f)
                .last_valid_ms
        }),
        WindPick::Auto => env.all_winds().map(|f| f.last_valid_ms).max(),
    }
}

/// "ICON 06Z" for each forecast; with the day when two would be alike. An
/// opened file has its model's name, or its own.
fn forecast_names(list: &[&ForecastInfo], env: &Env) -> Vec<String> {
    let others: Vec<&ForecastInfo> = list
        .iter()
        .copied()
        .filter(|f| env.file_of(f).is_none())
        .collect();
    let mut named = others_names(&others, &env.areas).into_iter();
    list.iter()
        .map(|f| match env.file_of(f) {
            Some(k) => file_title(k).0,
            None => named.next().unwrap_or_default(),
        })
        .collect()
}

fn others_names(list: &[&ForecastInfo], areas: &BTreeMap<String, Bbox>) -> Vec<String> {
    let hour = |f: &ForecastInfo| f.run_time_ms.rem_euclid(DAY_MS) / HOUR_MS;
    let plain: Vec<String> = list
        .iter()
        .map(|f| text::forecast_name(&f.model, hour(f)))
        .collect();
    let names: Vec<String> = list
        .iter()
        .zip(&plain)
        .map(|(f, p)| {
            let other_run =
                |(x, q): (&&ForecastInfo, &String)| q == p && x.run_time_ms != f.run_time_ms;
            if list.iter().zip(&plain).any(other_run) {
                let day = crate::progress::day_name(f.run_time_ms);
                text::forecast_name_day(&f.model, day, hour(f))
            } else {
                p.clone()
            }
        })
        .collect();
    // Still alike: the same run over two areas. Say where they differ.
    list.iter()
        .zip(&names)
        .map(|(f, name)| {
            let alike: Vec<&Bbox> = list
                .iter()
                .zip(&names)
                .filter(|(_, n)| *n == name)
                .filter_map(|(x, _)| areas.get(&x.field_id))
                .collect();
            match areas.get(&f.field_id).zip(widest_edge(&alike)) {
                Some((a, (edge, of))) => text::area_to(name, edge, of(a)),
                None => name.clone(),
            }
        })
        .collect()
}

type EdgeOf = fn(&Bbox) -> f64;

/// The edge in which these areas differ most. None: they do not.
fn widest_edge(areas: &[&Bbox]) -> Option<(text::Edge, EdgeOf)> {
    let edges: [(text::Edge, EdgeOf); 4] = [
        (text::Edge::North, |a| a.north_deg),
        (text::Edge::South, |a| a.south_deg),
        (text::Edge::East, |a| a.east_deg),
        (text::Edge::West, |a| a.west_deg),
    ];
    let spread = |of: EdgeOf| {
        let at = areas.iter().map(|a| of(a));
        let max = at.clone().fold(f64::NEG_INFINITY, f64::max);
        max - at.fold(f64::INFINITY, f64::min)
    };
    let widest = edges.into_iter().reduce(|best, e| {
        if spread(e.1) > spread(best.1) {
            e
        } else {
            best
        }
    })?;
    (spread(widest.1) > 0.0).then_some(widest)
}

/// Every place of the trip as planned: where a forecast has to have wind.
fn places_of(plan: &Plan, env: &Env) -> Vec<Pos> {
    let rows = plan.rows.iter().flat_map(|r| [Some(r.at), r.b]);
    [start_of(plan, env), plan.to]
        .into_iter()
        .chain(rows)
        .flatten()
        .collect()
}

fn start_of(plan: &Plan, env: &Env) -> Option<Pos> {
    plan.from.or(env.boat_fix)
}

/// The places of the request: what makes it one trip.
fn waypoints_of(plan: &Plan) -> Vec<WaypointSpec> {
    plan.rows
        .iter()
        .filter_map(|r| {
            let (at, name) = (r.at, r.at_name.clone());
            let clearance_nm = r.clearance_nm;
            let round = |side, name| WaypointSpec::Round {
                at,
                side,
                clearance_nm,
                name,
            };
            Some(match r.kind {
                StopKind::Via => WaypointSpec::Via { at, name },
                StopKind::Stop => WaypointSpec::Stop {
                    at,
                    name,
                    stay_h: r.stay_h,
                },
                StopKind::Port => round(SideSpec::Port, name),
                StopKind::Starboard => round(SideSpec::Starboard, name),
                StopKind::Gate => WaypointSpec::Between {
                    a: at,
                    b: r.b?,
                    clearance_nm,
                    // both ends named: "A – B"
                    name: match (&r.at_name, &r.b_name) {
                        (Some(a), Some(b)) => Some(format!("{a} – {b}")),
                        _ => None,
                    },
                },
            })
        })
        .collect()
}

/// The request as far as the plan goes, without the checks.
fn spec_of(plan: &Plan, env: &Env) -> Option<RunSpec> {
    let mut spec = RunSpec {
        start: start_of(plan, env)?,
        end: plan.to?,
        departure_ms: plan.leave_ms.unwrap_or(env.now_ms),
        left_now: plan.leave_ms.is_none(),
        from_boat: plan.from.is_none(),
        from_name: plan.from.and(plan.from_name.clone()),
        boat: env.boats.chosen().unwrap_or(BoatSpec::Motor {
            cruise_kn: MOTOR_KN,
        }),
        via: Vec::new(),
        waypoints: waypoints_of(plan),
        delta_time_s: None,
        currents: false,
        waves: false,
        // the one the panel names, never another
        wind: match wind_of(plan, env) {
            Wind::Forecast(f) => WindSpec::Field(f.field_id.clone()),
            Wind::Hand => WindSpec::Hand {
                tws_kn: plan.hand_kn,
                from_deg: plan.hand_from_deg,
            },
            Wind::Calm => WindSpec::None,
            Wind::Gone | Wind::Away(_) | Wind::NotThen | Wind::Needs => WindSpec::Best,
        },
        min_depth_m: None,
        clearance_m: None,
        avoid_unknown: false,
        end_name: plan.to_name.clone(),
        max_wind_kn: None,
        max_waves_m: None,
        tack_s: None,
        gybe_s: None,
        downwind_deg: None,
        needed_motor_kn: None,
        motor: None,
        anchor: None,
    };
    env.limits.apply(&mut spec);
    env.boat_limits.apply(&mut spec);
    Some(spec)
}

/// The routes kept are of another trip than the one planned.
fn new_trip(plan: &Plan, env: &Env) -> bool {
    !env.routes.all().is_empty() && spec_of(plan, env).is_some_and(|s| !env.routes.same_trip(&s))
}

fn why_off(plan: &Plan, env: &Env) -> Option<String> {
    let say = |s: &str| Some(s.to_string());
    let Some(to) = plan.to else {
        return say(text::WHY_NO_END);
    };
    // A bad place is said in its own line (From, To or the stop's), so
    // the button is off without saying it again.
    let from = plan.from.map_or(Verdict::Fine, |f| env.verdict(f));
    let ends = env.verdict(to).max(from);
    if ends != Verdict::Fine || plan.rows.iter().any(|r| env.verdict_of(r) != Verdict::Fine) {
        return say("");
    }
    if plan
        .rows
        .iter()
        .any(|r| r.kind == StopKind::Gate && r.b.is_none())
    {
        return say(text::WHY_STOP_UNSET);
    }
    if start_of(plan, env).is_none() {
        return say(text::WHY_NO_START);
    }
    if env.boats.chosen().is_none() {
        return say(text::UNKNOWN_BOAT);
    }
    let wind = wind_of(plan, env);
    match wind {
        Wind::Needs => return say(text::NEEDS_WIND),
        Wind::Gone => return say(text::WHY_WIND_GONE),
        // the warning above names the file
        Wind::Away(_) => return say(text::NEEDS_WIND),
        _ => {}
    }
    if plan.leave_ms.is_some_and(|t| t < env.now_ms - LATE_MS) {
        return say(text::TIME_PASSED);
    }
    if matches!(wind, Wind::NotThen) {
        return say(text::NO_WIND_THEN);
    }
    if env.routes.all().len() >= MAX_ROUTES && !new_trip(plan, env) {
        return say(text::ROUTES_FULL);
    }
    None
}

/// The one place Find route goes through: why not, or the request the job
/// runs.
pub fn request_compute(plan: &Plan, env: &Env) -> ComputeRequest {
    match (why_off(plan, env), spec_of(plan, env)) {
        (Some(why), _) => ComputeRequest::Blocked(why),
        (None, Some(spec)) => ComputeRequest::Ready(spec),
        (None, None) => ComputeRequest::Blocked(text::WHY_NO_END.to_string()),
    }
}

/// The leaving times apart offered when comparing, hours.
const GAPS_H: [u32; 5] = [1, 3, 6, 12, 24];

/// An arrival as it is shown: the next 5 minutes, never earlier.
pub fn round_5_min(ms: i64) -> i64 {
    const STEP: i64 = 5 * 60_000;
    ms.div_euclid(STEP) * STEP + if ms.rem_euclid(STEP) > 0 { STEP } else { 0 }
}

/// How long a trip takes, to the nearest minute. From the real arrival,
/// never the rounded one: it must say what the saved route says.
pub fn trip_min(departure_ms: i64, arrival_ms: i64) -> i64 {
    ((arrival_ms - departure_ms).max(0) + 30_000) / 60_000
}

#[derive(Clone, Debug, PartialEq)]
struct RunView {
    job: u64,
    /// "Finding route 2 of 4", when there are several.
    of: Option<String>,
    stage: String,
    fraction: Option<f32>,
}

/// Why a run of a job made no route.
#[derive(Clone, Debug, PartialEq)]
pub struct Miss {
    /// A [`Summary`] status, or `error`.
    pub status: String,
    pub message: String,
    /// The technical reason, shown only when asked for.
    pub detail: Option<String>,
    /// Where, if it is one place.
    pub at: Option<Pos>,
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum ProblemKind {
    /// Only the motor gets through, here, and it is not to be used.
    NeedsMotor(Option<Pos>),
    /// `land`: land or depth is what blocks it.
    NoWay {
        land: bool,
    },
    /// An end of the trip is by land or in shallow water.
    BadEnd(BadEnd),
    Other,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum BadEnd {
    Start,
    /// A stop of the plan, by its row.
    Stop(usize),
    End,
    /// No control of its own: Change.
    Other,
}

impl BadEnd {
    /// From a run's status.
    fn of(status: &str) -> Option<BadEnd> {
        match status {
            "bad-start" => Some(BadEnd::Start),
            "bad-end" => Some(BadEnd::End),
            "bad-via" => Some(BadEnd::Other),
            _ => status
                .strip_prefix("bad-stop-")
                .and_then(|i| i.parse().ok())
                .map(BadEnd::Stop),
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
enum View {
    Plan,
    /// When to leave.
    Leave,
    Boat,
    Wind,
    /// The opened files.
    Files,
    Limits,
    /// The forecasts that can be had.
    Forecast,
    /// One stop of the plan.
    Stop(usize),
    Running(RunView),
    /// The routes of the trip: the list, or one route's details.
    Results,
    Details(char),
    Compare,
    Problem {
        text: String,
        kind: ProblemKind,
        detail: Option<String>,
        /// Details was pressed: the reason shows.
        open: bool,
    },
}

/// What the glue does for a press.
#[derive(Clone, Debug, PartialEq)]
pub enum Effect {
    /// Open the file picker for a polar.
    PickBoat,
    /// Start the `open-file` job (`jobs.start`).
    OpenFile,
    /// Take an opened GRIB file out, by its id.
    RemoveFile(String),
    ChooseBoat(BoatSpec),
    /// Keep these limits.
    SaveLimits(Limits),
    /// Keep these limits for this boat.
    SaveBoatLimits(BoatSpec, BoatLimits),
    /// Start the compute job with this request (`jobs.start`).
    Start(BatchSpec),
    /// The same, each run taking the place of the routes with its letters.
    Again(BatchSpec, Vec<String>),
    /// Show this route.
    Pick(char),
    /// Take this route away.
    Remove(char),
    /// Propose the route as a draft.
    Save(char),
    /// Take the routes off the chart.
    Clear,
    /// Bring back what the last Clear took.
    Unclear,
    /// Keep the Isochrones switch like this, and draw by it.
    Isochrones(bool),
    /// `forecasts.get` of this ask's offer: only from a press.
    GetForecast(u64, String),
    /// `forecasts.cancel` of this ask.
    CancelForecast(u64),
}

pub struct Model {
    /// A file being opened: the job, how far, and what is being done.
    opening: Option<(u64, Option<f32>, String)>,
    /// The page Open file was last pressed on.
    open_at: View,
    /// What the last Open file came to, until the next press.
    opened: Option<Outcome>,
    plan: Plan,
    view: View,
    note: Option<(Level, String)>,
    /// How many routes the press just before cleared: Undo is offered.
    cleared: Option<usize>,
    motor_kn: f64,
    /// Which of [`GAPS_H`] is picked for comparing.
    every: usize,
    /// The Isochrones switch: the same on every page that has it.
    isochrones: bool,
    /// What the picked forecast is, to find it again when its id changes or
    /// it is not listed yet (the app's start).
    sought: Option<WindId>,
    /// The page as last drawn said that a new trip clears the routes.
    warned: std::cell::Cell<bool>,
    /// The wind of the run being made.
    run_wind: Option<OwnWind>,
    /// What the chart was last to draw.
    wind_shown: std::cell::RefCell<OwnWind>,
    /// A missing forecast being got.
    forecast: Forecast,
    /// A download is done: a wind that does the trip is to be used.
    landed: bool,
    /// Get forecast was pressed: offer one even if the plan needs none.
    wanted: bool,
}

impl Default for Model {
    fn default() -> Model {
        Model::new()
    }
}

fn pos(p: LatLon) -> Pos {
    Pos {
        lat_deg: p.lat_deg,
        lon_deg: p.lon_deg,
    }
}

/// A picked mark's name: none if it is empty or only blanks.
fn clean_name(n: Option<String>) -> Option<String> {
    n.map(|n| n.trim().to_string()).filter(|n| !n.is_empty())
}

fn wit(p: Pos) -> LatLon {
    LatLon {
        lat_deg: p.lat_deg,
        lon_deg: p.lon_deg,
    }
}

fn geo(p: Pos) -> GeoLatLon {
    GeoLatLon {
        lat_deg: p.lat_deg,
        lon_deg: p.lon_deg,
    }
}

fn node(id: &str, kind: UiKind) -> Node {
    Node::new(id, kind, Vec::new())
}

fn txt(id: &str, s: &str, style: TextStyle) -> Node {
    node(
        id,
        UiKind::Text(UiText {
            text: s.to_string(),
            style,
        }),
    )
}

fn caption(id: &str, s: &str) -> Node {
    txt(id, s, TextStyle::Caption)
}

fn status(id: &str, level: Level, s: &str) -> Node {
    node(
        id,
        UiKind::Status(UiStatus {
            level,
            text: s.to_string(),
        }),
    )
}

fn btn(id: &str, label: &str, style: ButtonStyle) -> Node {
    node(
        id,
        UiKind::Button(UiButton {
            label: label.to_string(),
            style,
        }),
    )
}

/// A lesser action, drawn as plain text.
fn quiet(id: &str, label: &str) -> Node {
    btn(id, label, ButtonStyle::Normal).hint("look", "quiet")
}

/// The page's title, which goes back to the plan. The hint lets the app draw
/// it as its own way back, in the header.
fn back(title: &str) -> Node {
    quiet("back", &text::back(title)).hint("nav", "back")
}

/// A button that saves the picked route. The hint lets the app save at once
/// when it is pressed; an older app ignores it and asks.
fn save_btn(label: &str, style: ButtonStyle) -> Node {
    btn("save", label, style).hint("saves", "route")
}

/// In the place of Save: sent to drafts, or approved there.
fn sent(f: &Found) -> Option<Node> {
    if f.saved {
        // off: there is nothing left to do
        Some(
            btn("save", text::SAVED, ButtonStyle::Normal)
                .off("")
                .hint("look", "done"),
        )
    } else {
        f.draft
            .is_some()
            .then(|| btn("save", text::IN_DRAFTS, ButtonStyle::Normal))
    }
}

/// Whether Save still has something to do.
fn can_save(f: &Found) -> bool {
    !f.saved && f.draft.is_none()
}

fn column(id: &str, children: Vec<Node>) -> Node {
    Node::new(id, UiKind::Column, children)
}

fn row(id: &str, children: Vec<Node>) -> Node {
    Node::new(id, UiKind::Row, children)
}

fn position(id: &str, label: &str, at: Option<Pos>, name: Option<&str>) -> Node {
    node(
        id,
        UiKind::Position(UiPosition {
            label: label.to_string(),
            at: at.map(wit),
            // shown instead of the coordinates
            name: name.filter(|_| at.is_some()).map(str::to_string),
        }),
    )
    .hint("look", "row")
}

/// A place that is set can be dragged on the chart while its mark shows.
/// The pick then comes as any other, with no name.
fn on_chart(n: Node, set: bool) -> Node {
    if set { n.hint("chart", LIMITS) } else { n }
}

fn number(id: &str, label: &str, v: f64, (min, max, step): (f64, f64, f64), q: Quantity) -> Node {
    node(
        id,
        UiKind::Number(UiNumber {
            label: label.to_string(),
            value: v,
            min,
            max,
            step,
            quantity: q,
            slider: false,
        }),
    )
}

fn pick_row(id: &str, title: &str, detail: Vec<Cell>, warn: bool) -> UiRow {
    UiRow {
        id: id.to_string(),
        title: title.to_string(),
        detail,
        value: None,
        level: if warn { Level::Warning } else { Level::Info },
    }
}

fn rows(id: &str, label: &str, list: Vec<UiRow>, selected: Option<String>) -> Node {
    node(
        id,
        UiKind::Rows(UiRows {
            label: label.to_string(),
            rows: list,
            selected,
        }),
    )
}

/// Behind the header's ⋯: for what is seldom pressed.
fn more(n: Node) -> Node {
    n.hint("nav", "more")
}

/// A line between two parts of a page.
fn line(id: &str) -> Node {
    node(id, UiKind::Divider)
}

/// Lines that only tell: there is nothing to press.
fn facts(id: &str, label: &str, list: Vec<UiRow>) -> Node {
    rows(id, label, list, None).hint("look", "facts")
}

fn words(s: &str) -> Cell {
    Cell::Text(s.to_string())
}

impl Model {
    /// Clear: the plan again, with Undo over it.
    fn clear_routes(&mut self, env: &Env) -> Vec<Effect> {
        self.view = View::Plan;
        self.cleared = Some(env.routes.all().len());
        vec![Effect::Clear]
    }

    pub fn new() -> Model {
        Model {
            opening: None,
            open_at: View::Plan,
            opened: None,
            plan: Plan::default(),
            view: View::Plan,
            note: None,
            cleared: None,
            motor_kn: MOTOR_KN,
            every: 1,
            isochrones: true,
            sought: None,
            warned: Default::default(),
            run_wind: None,
            wind_shown: Default::default(),
            forecast: Forecast::default(),
            landed: false,
            wanted: false,
        }
    }

    /// A short line under Find route (a refused pick, for instance).
    pub fn set_note(&mut self, level: Level, line: &str) {
        self.note = Some((level, line.to_string()));
    }

    pub fn isochrones(&self) -> bool {
        self.isochrones
    }

    /// The switch as it was kept.
    pub fn set_isochrones(&mut self, on: bool) {
        self.isochrones = on;
    }

    fn switch(&self) -> Node {
        limits_page::toggle("isochrones", text::ISOCHRONES, self.isochrones)
    }

    pub fn plan(&self) -> &Plan {
        &self.plan
    }

    /// Why Find route is off, if it is.
    pub fn why_off(&self, env: &Env) -> Option<String> {
        why_off(&self.plan, env)
    }

    /// Back to the plan (Clear).
    pub fn forget_result(&mut self) {
        self.view = View::Plan;
    }

    /// The opened file the plan's wind is from, if it is from one: it goes
    /// into the field store first.
    pub fn wanted_file(&self) -> Option<String> {
        let away = matches!(self.plan.wind, WindPick::Field(_));
        let w = self.sought.as_ref().filter(|_| away)?;
        (!w.dataset.is_empty()).then(|| w.dataset.clone())
    }

    /// The Open file job started.
    pub fn open_started(&mut self, job: u64) {
        self.note = None;
        self.opened = None;
        self.opening = Some((job, None, text::OPEN_FILE.to_string()));
    }

    pub fn open_report(&mut self, fraction: Option<f32>, line: &str) {
        if let Some(o) = &mut self.opening {
            *o = (o.0, fraction, line.to_string());
        }
    }

    pub fn open_ended(&mut self, outcome: Outcome) {
        // A good file with wind opened among the winds: on to the plan,
        // unless the person has gone elsewhere meanwhile.
        let wind = matches!(&outcome, Outcome::Opened(d) if d.wind && d.not_shared.is_none());
        let among = |v: &View| matches!(v, View::Wind | View::Files);
        if wind && among(&self.open_at) && (among(&self.view) || self.view == View::Plan) {
            self.view = View::Plan;
            self.open_at = View::Plan;
        }
        self.opening = None;
        self.opened = Some(outcome);
    }

    /// While a file is opened: how far it is and what is being done.
    pub fn opening(&self) -> Option<(Option<f32>, &str)> {
        self.opening.as_ref().map(|(_, f, l)| (*f, l.as_str()))
    }

    /// What the last Open file came to.
    pub fn opened(&self) -> Option<&Outcome> {
        self.opened.as_ref()
    }

    /// Is there a wind to sail by as the plan is?
    pub fn has_wind(&self, env: &Env) -> bool {
        matches!(wind_of(&self.plan, env), Wind::Hand | Wind::Forecast(_))
    }

    /// Why Open file is off now.
    pub fn open_off(&self) -> Option<&'static str> {
        self.is_running().then_some(text::OPEN_OFF_ROUTE)
    }

    /// The plan's wind is this forecast.
    pub fn use_wind(&mut self, f: &ForecastInfo) {
        self.plan.wind = WindPick::Field(f.field_id.clone());
        self.sought = Some(WindId::of(f));
    }

    /// The routes kept are what to look at.
    pub fn show_routes(&mut self) {
        self.view = View::Results;
    }

    pub fn is_running(&self) -> bool {
        matches!(self.view, View::Running(_))
    }

    /// "Find route" on a tapped place: that place is where to go, and the
    /// stops of the plan before are gone. A run is left alone.
    pub fn route_here(&mut self, at: LatLon, name: Option<String>) {
        if self.is_running() {
            return;
        }
        self.plan.to = Some(pos(at));
        self.plan.to_name = clean_name(name);
        self.plan.rows.clear();
        self.note = None;
        self.cleared = None;
        self.view = View::Plan;
    }

    // ----------------------------------------------------------- the run

    /// What to keep when a run of `run` starts. After a restart the plan
    /// may be empty (Compare): then it is filled from the run.
    pub fn plan_to_keep(&mut self, env: &Env, run: &RunSpec) -> SavedPlan {
        if self.plan.to.is_none() {
            self.restore(run);
        }
        self.kept_plan(env)
    }

    /// The plan as it is, to keep.
    pub fn kept_plan(&self, env: &Env) -> SavedPlan {
        let picked = match &self.plan.wind {
            WindPick::Field(id) => env.all_winds().find(|f| &f.field_id == id),
            _ => None,
        };
        let away = matches!(self.plan.wind, WindPick::Field(_));
        SavedPlan {
            plan: self.plan.clone(),
            // one that is not listed now is kept all the same
            wind: picked
                .map(WindId::of)
                .or_else(|| self.sought.clone().filter(|_| away)),
            planning: matches!(
                self.view,
                View::Plan
                    | View::Leave
                    | View::Boat
                    | View::Wind
                    | View::Files
                    | View::Limits
                    | View::Forecast
                    | View::Stop(_)
            ),
        }
    }

    /// The plan as it was before the app was closed. `winds`: every forecast there
    /// is, to find the picked one under the id it has now.
    pub fn restore_plan(&mut self, saved: SavedPlan, winds: &[ForecastInfo]) {
        self.plan = saved.plan;
        if saved.planning {
            self.view = View::Plan;
        }
        self.sought = saved.wind;
        if let WindPick::Field(id) = &mut self.plan.wind {
            // the field ids start again with the app
            id.clear();
        }
        self.find_wind(winds);
    }

    /// `winds`: the forecasts listed now. The picked one is looked for under
    /// the id it has among them; one that is not there has an empty or old
    /// id, which is said and never swapped for another.
    pub fn find_wind(&mut self, winds: &[ForecastInfo]) {
        let WindPick::Field(id) = &mut self.plan.wind else {
            return;
        };
        if let Some(f) = winds.iter().find(|f| &f.field_id == id) {
            self.sought = Some(WindId::of(f));
        } else if let Some(w) = &self.sought
            && let Some(f) = winds.iter().find(|f| w.is(f))
        {
            id.clone_from(&f.field_id);
        }
    }

    pub fn start_run(&mut self, job: u64) {
        self.note = None;
        self.view = View::Running(RunView {
            job,
            of: None,
            stage: text::LOADING_WEATHER.to_string(),
            fraction: None,
        });
    }

    /// A line of the job's progress: a stage line, "Finding route 2 of 4",
    /// or how far one route has to go.
    pub fn run_report(&mut self, fraction: Option<f32>, line: &str) {
        if let View::Running(r) = &mut self.view {
            r.fraction = fraction;
            if line == text::LOADING_WEATHER || line == text::CHECKING_CHARTS {
                r.stage = line.to_string();
            } else {
                r.stage.clear();
                if line.starts_with(text::FINDING_ROUTE) {
                    r.of = Some(line.to_string());
                }
            }
        }
    }

    /// The job ended. `have_routes`: there are routes to show. `misses`:
    /// the runs that made none. Routes made before a cancel stay.
    pub fn finish(&mut self, have_routes: bool, misses: &[Miss], cancelled: bool) {
        self.note = None;
        if have_routes {
            self.view = View::Results;
            if let Some(m) = misses.first() {
                let line = if m.detail.is_some() {
                    text::not_found_again(misses.len())
                } else if BadEnd::of(&m.status).is_some() {
                    text::not_found_named(misses.len(), &m.message)
                } else {
                    text::not_found(misses.len(), &m.message)
                };
                self.note = Some((Level::Warning, line));
            }
            return;
        }
        // a cancel is the person's own: the plan again, not a problem
        if cancelled {
            self.plan_with(Level::Info, text::CANCELLED);
            return;
        }
        let (text, kind) = match misses.first() {
            Some(m) => match m.status.as_str() {
                "blocked" => (String::new(), ProblemKind::NoWay { land: true }),
                "needs-motor" => (String::new(), ProblemKind::NeedsMotor(m.at)),
                "no-way" => (String::new(), ProblemKind::NoWay { land: false }),
                s => {
                    let kind = BadEnd::of(s).map_or(ProblemKind::Other, ProblemKind::BadEnd);
                    (m.message.clone(), kind)
                }
            },
            None => (text::NO_ROUTE.to_string(), ProblemKind::Other),
        };
        self.view = View::Problem {
            text,
            kind,
            detail: misses.first().and_then(|m| m.detail.clone()),
            open: false,
        };
    }

    fn plan_with(&mut self, level: Level, line: &str) {
        self.view = View::Plan;
        self.note = Some((level, line.to_string()));
    }

    /// A run was cut short: the app was in the background. The plan it left
    /// is there to run again.
    pub fn background_stop(&mut self) {
        self.plan_with(Level::Warning, text::BACKGROUND_STOP);
    }

    // ------------------------------------------------------------ marks

    /// The route looked at, whose places the chart shows and not the
    /// plan's: the plan may have changed since, or be empty after a restart.
    fn shown_route<'a>(&self, routes: &'a Routes) -> Option<&'a Found> {
        match &self.view {
            View::Results | View::Details(_) | View::Compare => routes.picked(),
            _ => None,
        }
    }

    /// The stops of the route looked at, or of the plan.
    fn shown_rows(&self, routes: &Routes) -> Cow<'_, [Row]> {
        match self.shown_route(routes) {
            Some(f) => Cow::Owned(f.spec.waypoints.iter().map(row_from).collect()),
            None => Cow::Borrowed(&self.plan.rows),
        }
    }

    /// The circles and gate lines to draw. Before a run: those the person
    /// has set. After: the route's circles, and the gates the run made.
    pub fn marks(&self, routes: &Routes) -> Vec<Mark> {
        let mut out = Vec::new();
        let done = self.shown_route(routes).map(|f| &f.summary);
        for r in self.shown_rows(routes).iter() {
            match (r.kind, r.b) {
                (StopKind::Port | StopKind::Starboard, _) => out.push(Mark::Circle {
                    at: geo(r.at),
                    radius_nm: r.clearance_nm,
                }),
                (StopKind::Gate, Some(b)) if done.is_none() => out.push(Mark::Gate {
                    a: geo(r.at),
                    b: geo(b),
                }),
                _ => {}
            }
        }
        if let Some(s) = done {
            for g in &s.gates {
                out.push(Mark::Gate {
                    a: GeoLatLon {
                        lat_deg: g.a_lat_deg,
                        lon_deg: g.a_lon_deg,
                    },
                    b: GeoLatLon {
                        lat_deg: g.b_lat_deg,
                        lon_deg: g.b_lon_deg,
                    },
                });
            }
        }
        out
    }

    /// The places to mark: From, To and each stop but a whole gate. A start at
    /// the boat is marked only for a route found: the boat has moved on.
    pub fn places(&self, env: &Env) -> Vec<Place> {
        let route = self.shown_route(&env.routes);
        let (from, to) = match route {
            Some(f) => (Some(f.spec.start), Some(f.spec.end)),
            None => (self.plan.from, self.plan.to),
        };
        // a route was found, so there is nothing to say of its places
        let plans = route.is_none();
        let place = |id: String, at: Pos, symbol, name: String, v: Verdict| {
            let v = if plans { v } else { Verdict::Fine };
            let label = match v {
                Verdict::Fine => name,
                Verdict::OnLand => text::mark_on_land(&name),
                Verdict::TooShallow => text::mark_too_shallow(&name),
                Verdict::TooClose => text::mark_too_close(&name),
            };
            Place {
                id,
                at: geo(at),
                symbol,
                label,
                bad: v != Verdict::Fine,
            }
        };
        let mut out = Vec::new();
        let waits = route.map_or_else(Vec::new, |f| crate::job::waits(&f.summary.route));
        if let Some(at) = from {
            let (name, v) = (text::FROM.to_string(), env.verdict(at));
            out.push(place("from".into(), at, PluginSymbol::Dot, name, v));
        }
        if let Some(at) = to {
            let (name, v) = (text::TO.to_string(), env.verdict(at));
            out.push(place("to".into(), at, PluginSymbol::Flag, name, v));
        }
        for (i, r) in self.shown_rows(&env.routes).iter().enumerate() {
            // a gate is a line once it has both ends
            if r.kind != StopKind::Gate || r.b.is_none() {
                let name = r.name(i).chars().take(MAX_NAME_CHARS).collect();
                let (id, v) = (format!("stop{i}"), env.verdict_at(r.kind, r.at));
                out.push(place(id, r.at, PluginSymbol::Dot, name, v));
            }
        }
        // where the route waits at anchor, marked as a stop is
        for (i, w) in waits.iter().enumerate() {
            let name = text::anchor_mark(trip_min(w.from_ms, w.to_ms));
            let id = format!("anchor{i}");
            out.push(place(id, w.at, PluginSymbol::Dot, name, Verdict::Fine));
        }
        out
    }

    // ------------------------------------------------------------ presses

    /// A press, a pick or a typed value. What the glue must do, if
    /// anything.
    pub fn act(&mut self, env: &Env, id: &str, a: UiAction) -> Vec<Effect> {
        // the one press taken while a route is found
        if id == "isochrones" {
            let UiAction::SetBool(on) = a else {
                return Vec::new();
            };
            self.isochrones = on;
            return vec![Effect::Isochrones(on)];
        }
        if self.is_running() {
            return Vec::new();
        }
        // a note goes at the next change, and so does Undo
        self.note = None;
        self.opened = None;
        let cleared = self.cleared.take();
        if id == "undo" {
            return match cleared {
                Some(_) if env.routes.all().is_empty() => {
                    self.view = View::Results;
                    vec![Effect::Unclear]
                }
                _ => Vec::new(),
            };
        }
        if id == "openfile" {
            if !matches!(a, UiAction::Press) || self.opening.is_some() {
                return Vec::new();
            }
            self.open_at = self.view.clone();
            return vec![Effect::OpenFile];
        }
        if id == "back" || id == "done" {
            if self.view == View::Forecast {
                self.wanted = false;
            }
            self.view = match self.view {
                View::Details(_) | View::Compare => View::Results,
                View::Files => View::Wind,
                _ => View::Plan,
            };
            return Vec::new();
        }
        // the press names its route, so a second tap removes nothing more
        if let Some(letter) = id.strip_prefix("remove") {
            let gone = !env
                .routes
                .all()
                .iter()
                .any(|f| letter == f.letter.to_string());
            if gone || !matches!(a, UiAction::Press) {
                return Vec::new();
            }
            if matches!(self.view, View::Details(_)) {
                self.view = View::Results;
            }
            return letter.chars().map(Effect::Remove).collect();
        }
        match &self.view {
            View::Plan => return self.act_plan(env, id, a),
            View::Leave => self.act_leave(env, id, a),
            View::Boat => return self.act_boat(env, id, a),
            View::Wind => self.act_wind(env, id, a),
            View::Files => return self.act_files(env, id, a),
            View::Forecast => return self.act_offer(env, id, a),
            View::Limits => return self.act_limits(env, id, a),
            View::Stop(i) => {
                let i = *i;
                self.act_stop(i, id, a);
            }
            View::Results if env.routes.all().len() > 1 => return self.act_list(env, id, a),
            View::Results => {
                if let Some(f) = env.routes.picked() {
                    return self.act_details(env, f.letter, id, a);
                }
                return self.act_plan(env, id, a);
            }
            View::Details(l) => {
                let l = *l;
                return self.act_details(env, l, id, a);
            }
            View::Compare => return self.act_compare(env, id, a),
            View::Problem { .. } => return self.act_problem(id, a),
            View::Running(_) => {}
        }
        Vec::new()
    }

    fn compute_press(&mut self, env: &Env) -> Vec<Effect> {
        // the boat has moved since the page was drawn: draw it again, with
        // the warning, before any route is cleared
        if new_trip(&self.plan, env) && !self.warned.get() {
            return Vec::new();
        }
        match request_compute(&self.plan, env) {
            // The button was off, so the person was told why; a press that
            // crosses with an update is dropped, and the panel drawn again
            // says why.
            ComputeRequest::Blocked(_) => Vec::new(),
            ComputeRequest::Ready(spec) => {
                vec![Effect::Start(BatchSpec { runs: vec![spec] })]
            }
        }
    }

    /// The host would not start the job: busy (one is running), or
    /// another refusal.
    pub fn start_refused(&mut self, busy: bool) {
        // one job at a time: which one is in the way
        let line = match (busy, self.opening.is_some()) {
            (true, true) => text::ROUTE_OFF_OPEN,
            (true, false) => text::BUSY,
            (false, _) => text::CANNOT_START,
        };
        self.note = Some((Level::Warning, line.to_string()));
    }

    /// Change: the plan becomes the route's own, whatever was planned
    /// since: its places, leaving time, boat and wind.
    fn change(&mut self, env: &Env, letter: char) -> Vec<Effect> {
        self.view = View::Plan;
        let Some(f) = env.routes.all().iter().find(|f| f.letter == letter) else {
            return Vec::new();
        };
        self.restore(&f.spec);
        self.plan.leave_ms = (!f.spec.left_now).then_some(f.spec.departure_ms);
        if let WindSpec::Field(_) = f.spec.wind {
            self.sought = compare::its_wind(f, env).map(WindId::of).or_else(|| {
                let used = &f.summary.wind;
                Some(WindId {
                    publisher: used.publisher.clone(),
                    model: used.model.clone(),
                    run_time_ms: f.wind_run_ms?,
                    dataset: if used.publisher == ME {
                        used.dataset.clone()
                    } else {
                        String::new()
                    },
                })
            });
        }
        self.plan.wind = match f.spec.wind {
            WindSpec::Best => WindPick::Auto,
            WindSpec::Hand { .. } => WindPick::Hand,
            WindSpec::None => WindPick::None,
            // none has an empty id, so a gone one is said and not swapped
            WindSpec::Field(_) => WindPick::Field(
                compare::its_wind(f, env).map_or_else(String::new, |w| w.field_id.clone()),
            ),
        };
        vec![Effect::ChooseBoat(f.spec.boat.clone())]
    }

    fn restore(&mut self, spec: &RunSpec) {
        let from = (!spec.from_boat).then_some(spec.start);
        // an old route keeps no name: the plan's stays with the same place
        let kept = self
            .plan
            .from_name
            .take()
            .filter(|_| self.plan.from == from);
        self.plan.from_name = spec.from_name.clone().or(kept);
        self.plan.from = from;
        self.plan.to = Some(spec.end);
        self.plan.to_name = spec.end_name.clone();
        self.plan.rows = spec.waypoints.iter().map(row_from).collect();
        if let WindSpec::Hand { tws_kn, from_deg } = spec.wind {
            self.plan.wind = WindPick::Hand;
            self.plan.hand_kn = tws_kn;
            self.plan.hand_from_deg = from_deg;
        }
    }

    fn act_problem(&mut self, id: &str, a: UiAction) -> Vec<Effect> {
        match (id, a) {
            ("details", UiAction::Press) => {
                if let View::Problem { open, .. } = &mut self.view {
                    *open = !*open;
                }
            }
            ("edit", UiAction::Press) => self.view = View::Plan,
            ("limits", UiAction::Press) => self.view = View::Limits,
            ("boat", UiAction::Press) => self.view = View::Boat,
            ("to", UiAction::SetPosition(p)) => {
                self.plan.to = Some(pos(p.at));
                self.plan.to_name = clean_name(p.name);
                self.view = View::Plan;
            }
            ("from", UiAction::SetPosition(p)) => {
                self.plan.from = Some(pos(p.at));
                self.plan.from_name = clean_name(p.name);
                self.view = View::Plan;
            }
            ("stopAt", UiAction::SetPosition(p)) => {
                if let View::Problem {
                    kind: ProblemKind::BadEnd(BadEnd::Stop(i)),
                    ..
                } = self.view
                    && let Some(r) = self.plan.rows.get_mut(i)
                {
                    r.at = pos(p.at);
                    r.at_name = clean_name(p.name);
                    self.view = View::Plan;
                }
            }
            ("clear", UiAction::Press) => {
                self.view = View::Plan;
                return vec![Effect::Clear];
            }
            _ => {}
        }
        Vec::new()
    }

    // -------------------------------------------------------------- trees

    /// What the plugin draws on the chart belongs to this panel: the hint on
    /// the root, of every page, asks the app to show it only while the panel
    /// is open. `fields` = `mine` asks it to draw no weather but the fields
    /// this plugin shows ([`Model::chart_wind`]).
    pub fn tree(&self, env: &Env) -> Node {
        let mut tree = self.page(env).hint("on-chart", "while-open");
        if self.chart_wind(env) != OwnWind::AsItIs {
            tree = tree.hint("fields", "mine");
        }
        match self.times(env) {
            Some((from_ms, to_ms)) => tree
                .hint("time-from", from_ms.to_string())
                .hint("time-to", to_ms.to_string())
                .hint("time-at", ROUTE),
            None => tree,
        }
    }

    /// The time the panel is about, for the app's time bar: from when the
    /// picked route's boat is first on the chart to when it is last, on
    /// every page. None while a search runs: its routes have no boat.
    fn times(&self, env: &Env) -> Option<(i64, i64)> {
        if self.is_running() {
            return None;
        }
        let route = &env.routes.picked()?.summary.route;
        let (from_ms, to_ms) = (route.first()?.time_ms, route.last()?.time_ms);
        (from_ms < to_ms).then_some((from_ms, to_ms))
    }

    fn page(&self, env: &Env) -> Node {
        self.warned.set(false);
        match &self.view {
            View::Plan => self.plan_tree(env),
            View::Leave => self.leave_tree(env),
            View::Boat => self.boat_tree(env),
            View::Wind => self.wind_tree(env),
            View::Files => self.files_tree(env),
            View::Forecast => self.forecast_tree(env),
            View::Limits => self.limits_tree(env),
            View::Stop(i) => self.stop_tree(env, *i),
            View::Running(r) => running::run_tree(r, self.switch()),
            View::Results => match env.routes.picked() {
                Some(f) if env.routes.all().len() == 1 => self.details_tree(env, f, false),
                Some(_) => self.list_tree(env),
                None => self.plan_tree(env),
            },
            View::Details(l) => match env.routes.all().iter().find(|f| f.letter == *l) {
                Some(f) => self.details_tree(env, f, env.routes.all().len() > 1),
                None => self.plan_tree(env),
            },
            View::Compare => self.compare_tree(env),
            View::Problem {
                text,
                kind,
                detail,
                open,
            } => {
                let reason = detail.as_deref().map(|d| (d, *open));
                self.problem_tree(env, text, *kind, reason)
            }
        }
    }
}

/// The plan's row for a place of a request.
fn row_from(w: &WaypointSpec) -> Row {
    let side_kind = |s: &SideSpec| match s {
        SideSpec::Port => StopKind::Port,
        SideSpec::Starboard => StopKind::Starboard,
    };
    match w {
        WaypointSpec::Via { at, name } => Row::new(*at, name.clone()),
        WaypointSpec::Stop { at, name, stay_h } => Row {
            kind: StopKind::Stop,
            stay_h: *stay_h,
            ..Row::new(*at, name.clone())
        },
        WaypointSpec::Round {
            at,
            side,
            clearance_nm,
            name,
        } => Row {
            kind: side_kind(side),
            clearance_nm: *clearance_nm,
            ..Row::new(*at, name.clone())
        },
        WaypointSpec::Between {
            a,
            b,
            clearance_nm,
            name,
        } => {
            // named as "A – B" when both ends were
            let ends = name.as_deref().and_then(|n| n.split_once(" – "));
            Row {
                kind: StopKind::Gate,
                b: Some(*b),
                b_name: ends.map(|(_, b)| b.to_string()),
                clearance_nm: *clearance_nm,
                ..Row::new(*a, ends.map(|(a, _)| a.to_string()))
            }
        }
    }
}
