// SPDX-License-Identifier: GPL-3.0-or-later
//! The panel (design §8.1, §8.3), as a model that makes a plain tree of
//! nodes for each state: plan, run, result and each problem. It follows
//! the prototype the user approved, with every text as short as possible
//! (`text.rs`). Native tests look at the tree; the glue in `plugin.rs`
//! sends it to the host and does the [`Effect`]s.
//!
//! Night, Dusk and the sizes are the host's job, not the plugin's.
//!
//! **Cancel** while a run goes is the host's: the progress node carries the
//! job's id, and a press cannot reach the plugin while its job holds it.

use crate::job::{ForecastInfo, Pos, RunSpec, SideSpec, Summary, WaypointSpec, WindSpec};
use crate::keep::Boats;
use crate::layers::Mark;
use crate::limits::Limits;
use crate::progress::{clock_text, day_name};
use crate::text;
use dhruva_plugin_sdk::prelude::*;
use isochrone::geo::LatLon as GeoLatLon;

const HOUR_MS: i64 = 3_600_000;
const DAY_MS: i64 = 86_400_000;
/// Rows of the legs table.
const MAX_LEG_ROWS: usize = 24;
/// A row of the legs table about every this long.
const LEG_ROW_EVERY_MS: i64 = 2 * HOUR_MS;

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
    /// The ids of those that cover the start, but not the leaving time.
    pub other_times: Vec<String>,
    /// A fix came, but it is too old to be the boat's position.
    pub gps_old: bool,
    pub limits: Limits,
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
            gps_old: false,
            limits: Limits::default(),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum StopKind {
    /// Pass through a point.
    Via,
    Stop,
    /// Leave a mark to port or starboard.
    Round,
    /// Pass between two points.
    Gate,
}

const KINDS: [StopKind; 4] = [
    StopKind::Via,
    StopKind::Stop,
    StopKind::Round,
    StopKind::Gate,
];

/// One stop, via mark or gate, as set.
#[derive(Clone, Debug, PartialEq)]
pub struct Row {
    pub kind: StopKind,
    pub at: Option<Pos>,
    /// The second end of a gate.
    pub b: Option<Pos>,
    /// The names of the places, when a mark was picked.
    pub at_name: Option<String>,
    pub b_name: Option<String>,
    pub stay_h: f64,
    pub side: SideSpec,
    pub clearance_nm: f64,
}

impl Row {
    fn new() -> Row {
        Row {
            kind: StopKind::Via,
            at: None,
            b: None,
            at_name: None,
            b_name: None,
            stay_h: 1.0,
            side: SideSpec::Port,
            clearance_nm: 0.2,
        }
    }

    fn set(&self) -> bool {
        self.at.is_some() && (self.kind != StopKind::Gate || self.b.is_some())
    }
}

/// What the person has set.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Plan {
    pub from: Option<Pos>,
    pub to: Option<Pos>,
    /// The names of From and To, when a mark was picked.
    pub from_name: Option<String>,
    pub to_name: Option<String>,
    pub rows: Vec<Row>,
    pub leave_ms: Option<i64>,
    /// The forecast the person chose, by field id (not by place in the
    /// list, which changes when a newer run comes). None: the newest.
    pub wind: Option<String>,
}

/// What Compute asks for.
#[allow(clippy::large_enum_variant)] // one at a time, made and used at once
#[derive(Clone, Debug, PartialEq)]
pub enum ComputeRequest {
    /// Not yet: why, in a few words.
    Blocked(&'static str),
    /// Ready to run with this request.
    Ready(RunSpec),
}

/// Which forecast Compute would use.
enum Wind<'a> {
    Pick(&'a ForecastInfo),
    /// There is wind here, or the picked one, but not when leaving.
    NotThen,
    /// The person chose one and it is no longer in the list.
    Gone,
    NoneHere,
}

fn wind_of<'a>(plan: &Plan, env: &'a Env) -> Wind<'a> {
    // one that only covers another time is not gone, and not no forecast
    let not_then = match &plan.wind {
        Some(id) => env.other_times.contains(id),
        None => env.forecasts.is_empty() && !env.other_times.is_empty(),
    };
    if not_then {
        return Wind::NotThen;
    }
    match &plan.wind {
        Some(id) => env
            .forecasts
            .iter()
            .find(|f| &f.field_id == id)
            .map_or(Wind::Gone, Wind::Pick),
        None => env.forecasts.first().map_or(Wind::NoneHere, Wind::Pick),
    }
}

/// "ICON 06Z" for each forecast; with the day when two would be alike.
fn forecast_names(list: &[ForecastInfo]) -> Vec<String> {
    let hour = |f: &ForecastInfo| f.run_time_ms.rem_euclid(DAY_MS) / HOUR_MS;
    let plain: Vec<String> = list
        .iter()
        .map(|f| text::forecast_name(&f.model, hour(f)))
        .collect();
    list.iter()
        .zip(&plain)
        .map(|(f, p)| {
            if plain.iter().filter(|q| *q == p).count() > 1 {
                text::forecast_name_day(&f.model, day_name(f.run_time_ms), hour(f))
            } else {
                p.clone()
            }
        })
        .collect()
}

fn start_of(plan: &Plan, env: &Env) -> Option<Pos> {
    plan.from.or(env.boat_fix)
}

/// Why Compute is off, if it is.
fn why_off(plan: &Plan, env: &Env) -> Option<&'static str> {
    if plan.to.is_none() {
        Some(text::WHY_NO_END)
    } else if start_of(plan, env).is_none() {
        Some(text::WHY_NO_START)
    } else if env.boats.chosen().is_none() {
        Some(text::WHY_NO_BOAT)
    } else if env.forecasts.is_empty() {
        Some(text::WHY_NO_WIND)
    } else if matches!(wind_of(plan, env), Wind::Gone) {
        Some(text::WHY_WIND_GONE)
    } else if matches!(wind_of(plan, env), Wind::NotThen) {
        Some(text::NO_WIND_THEN)
    } else if plan.rows.iter().any(|r| !r.set()) {
        Some(text::WHY_STOP_UNSET)
    } else {
        None
    }
}

/// The one place Compute goes through: why not, or the request the job
/// runs. [`Model::act`] turns a ready request into [`Effect::Start`].
pub fn request_compute(plan: &Plan, env: &Env) -> ComputeRequest {
    if let Some(why) = why_off(plan, env) {
        return ComputeRequest::Blocked(why);
    }
    let (Some(start), Some(end), Some(boat)) = (start_of(plan, env), plan.to, env.boats.chosen())
    else {
        return ComputeRequest::Blocked(text::WHY_NO_END);
    };
    let waypoints = plan
        .rows
        .iter()
        .filter_map(|r| {
            let at = r.at?;
            Some(match r.kind {
                StopKind::Via => WaypointSpec::Via {
                    at,
                    name: r.at_name.clone(),
                },
                StopKind::Stop => WaypointSpec::Stop {
                    at,
                    name: r.at_name.clone(),
                    stay_h: r.stay_h,
                },
                StopKind::Round => WaypointSpec::Round {
                    at,
                    side: r.side,
                    clearance_nm: r.clearance_nm,
                    name: r.at_name.clone(),
                },
                StopKind::Gate => WaypointSpec::Between {
                    a: at,
                    b: r.b?,
                    clearance_nm: r.clearance_nm,
                    // both ends named: "A – B"
                    name: match (&r.at_name, &r.b_name) {
                        (Some(a), Some(b)) => Some(format!("{a} – {b}")),
                        _ => None,
                    },
                },
            })
        })
        .collect();
    let mut spec = RunSpec {
        start,
        end,
        departure_ms: plan.leave_ms.unwrap_or(env.now_ms),
        boat,
        via: Vec::new(),
        waypoints,
        delta_time_s: None,
        currents: false,
        waves: false,
        // the one the panel names, never another
        wind: match wind_of(plan, env) {
            Wind::Pick(f) => WindSpec::Field(f.field_id.clone()),
            Wind::Gone | Wind::NotThen | Wind::NoneHere => WindSpec::Best,
        },
        min_depth_m: None,
        clearance_m: None,
        avoid_unknown: false,
        end_name: plan.to_name.clone(),
    };
    env.limits.apply(&mut spec);
    ComputeRequest::Ready(spec)
}

#[derive(Clone, Debug, PartialEq)]
struct RunView {
    job: u64,
    stage: String,
    sub: String,
    fraction: Option<f32>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum ProblemKind {
    Cancelled,
    Background,
    Other,
}

#[derive(Clone, Debug, PartialEq)]
struct Done {
    summary: Summary,
    /// How old a result kept from before is.
    age_ms: Option<i64>,
}

#[derive(Clone, Debug, PartialEq)]
enum View {
    Plan,
    Run(RunView),
    Done(Box<Done>),
    Problem { text: String, kind: ProblemKind },
}

/// What the glue does for a press.
#[derive(Clone, Debug, PartialEq)]
pub enum Effect {
    /// Open the file picker for a polar.
    PickBoat,
    ChooseBoat(usize),
    /// Start the compute job with this request (`jobs.start`).
    Start(Box<RunSpec>),
    /// Propose the result as a draft route.
    Save,
    /// Take the run off the chart.
    Clear,
}

pub struct Model {
    plan: Plan,
    view: View,
    stale: bool,
    drafted: bool,
    note: Option<(Level, String)>,
    last: Option<Summary>,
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

fn column(id: &str, children: Vec<Node>) -> Node {
    Node::new(id, UiKind::Column, children)
}

fn row(id: &str, children: Vec<Node>) -> Node {
    Node::new(id, UiKind::Row, children)
}

fn position(id: &str, label: &str, at: Option<Pos>, name: Option<&String>) -> Node {
    node(
        id,
        UiKind::Position(UiPosition {
            label: label.to_string(),
            at: at.map(wit),
            // shown instead of the coordinates
            name: name.filter(|_| at.is_some()).cloned(),
        }),
    )
}

fn choice(id: &str, label: &str, options: &[&str], selected: usize) -> Node {
    node(
        id,
        UiKind::Choice(UiChoice {
            label: label.to_string(),
            options: options.iter().map(|s| s.to_string()).collect(),
            selected: selected as u32,
        }),
    )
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

/// "SW" for a wind from 225°.
fn compass(deg: f64) -> &'static str {
    const P: [&str; 8] = ["N", "NE", "E", "SE", "S", "SW", "W", "NW"];
    P[(((deg.rem_euclid(360.0) + 22.5) / 45.0) as usize) % 8]
}

fn age_text(ms: i64) -> String {
    let m = (ms.max(0) + 30_000) / 60_000;
    if m < 60 {
        text::age_min(m)
    } else if m < 48 * 60 {
        text::age_h(m / 60)
    } else {
        text::age_d(m / (24 * 60))
    }
}

fn hhmm(ms: i64) -> String {
    let m = ms.rem_euclid(DAY_MS) / 60_000;
    format!("{:02}:{:02}", m / 60, m % 60)
}

fn side_index(s: SideSpec) -> usize {
    match s {
        SideSpec::Port => 0,
        SideSpec::Starboard => 1,
    }
}

impl Model {
    pub fn new() -> Model {
        Model {
            plan: Plan::default(),
            view: View::Plan,
            stale: false,
            drafted: false,
            note: None,
            last: None,
        }
    }

    /// A short line under Compute (a refused pick, for instance).
    pub fn set_note(&mut self, level: Level, line: &str) {
        self.note = Some((level, line.to_string()));
    }

    pub fn plan(&self) -> &Plan {
        &self.plan
    }

    /// The last good result (kept while a later run fails).
    pub fn last_result(&self) -> Option<&Summary> {
        self.last.as_ref()
    }

    /// Forgets the result (Clear): back to the plan.
    pub fn forget_result(&mut self) {
        self.last = None;
        self.drafted = false;
        self.view = View::Plan;
    }

    pub fn is_running(&self) -> bool {
        matches!(self.view, View::Run(_))
    }

    pub fn is_done(&self) -> bool {
        matches!(self.view, View::Done(_))
    }

    pub fn set_stale(&mut self, stale: bool) {
        self.stale = stale;
    }

    pub fn mark_drafted(&mut self) {
        self.drafted = true;
    }

    pub fn is_drafted(&self) -> bool {
        self.drafted
    }

    // ----------------------------------------------------------- the run

    pub fn start_run(&mut self, job: u64) {
        self.note = None;
        self.drafted = false;
        self.view = View::Run(RunView {
            job,
            stage: text::LOADING_WEATHER.to_string(),
            sub: String::new(),
            fraction: None,
        });
    }

    /// A line of the job's progress: a stage line, or "<time> · <n> nm to
    /// go" with a fraction.
    pub fn run_report(&mut self, fraction: Option<f32>, line: &str) {
        if let View::Run(r) = &mut self.view {
            if line == text::LOADING_WEATHER || line == text::CHECKING_CHARTS {
                r.stage = line.to_string();
                r.sub.clear();
                r.fraction = None;
            } else {
                r.stage = text::BUILDING.to_string();
                r.sub = line.to_string();
                r.fraction = fraction;
            }
        }
    }

    /// The run ended with this summary. A result is shown (and kept as the
    /// last good one); anything else is shown as a problem and the last
    /// good result stays.
    pub fn finish(&mut self, s: Summary, age_ms: Option<i64>) {
        self.note = None;
        let shown = s.is_offered();
        if shown {
            self.last = Some(s.clone());
            self.drafted = false;
            self.view = View::Done(Box::new(Done { summary: s, age_ms }));
        } else {
            let kind = if s.status == "cancelled" {
                ProblemKind::Cancelled
            } else {
                ProblemKind::Other
            };
            self.view = View::Problem {
                text: s.message,
                kind,
            };
        }
    }

    /// The job ended with an error text.
    pub fn fail(&mut self, why: &str) {
        self.note = None;
        self.view = View::Problem {
            text: why.to_string(),
            kind: ProblemKind::Other,
        };
    }

    /// A run was cut short: the app was in the background.
    pub fn background_stop(&mut self) {
        self.view = View::Problem {
            text: text::BACKGROUND_STOP.to_string(),
            kind: ProblemKind::Background,
        };
    }

    // ------------------------------------------------------------ marks

    /// The circles and gate lines to draw. Before a run: those the person
    /// has set. After: the circles, and the gates the run made.
    pub fn marks(&self) -> Vec<Mark> {
        let mut out = Vec::new();
        let done = match &self.view {
            View::Done(d) => Some(&d.summary),
            _ => None,
        };
        for r in &self.plan.rows {
            match (r.kind, r.at, r.b) {
                (StopKind::Round, Some(at), _) => out.push(Mark::Circle {
                    at: geo(at),
                    radius_nm: r.clearance_nm,
                }),
                (StopKind::Gate, Some(a), Some(b)) if done.is_none() => out.push(Mark::Gate {
                    a: geo(a),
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

    // ------------------------------------------------------------ presses

    /// A press, a pick or a typed value. What the glue must do, if
    /// anything.
    pub fn act(&mut self, env: &Env, id: &str, a: UiAction) -> Vec<Effect> {
        if self.is_running() {
            return Vec::new();
        }
        // a note goes at the next change
        self.note = None;
        match &self.view {
            View::Done(_) => return self.act_done(env, id, a),
            View::Problem { kind, .. } => {
                let kind = *kind;
                return self.act_problem(env, id, a, kind);
            }
            _ => {}
        }
        self.act_plan(env, id, a)
    }

    fn compute_press(&mut self, env: &Env) -> Vec<Effect> {
        match request_compute(&self.plan, env) {
            // The button was off, so the person was told why before the
            // press. A press that crosses with an update is dropped quietly.
            ComputeRequest::Blocked(_) => Vec::new(),
            ComputeRequest::Ready(spec) => vec![Effect::Start(Box::new(spec))],
        }
    }

    /// The host would not start the job: busy (one is running), or
    /// another refusal.
    pub fn start_refused(&mut self, busy: bool) {
        let line = if busy { text::BUSY } else { text::CANNOT_START };
        self.note = Some((Level::Warning, line.to_string()));
    }

    fn act_done(&mut self, env: &Env, id: &str, _a: UiAction) -> Vec<Effect> {
        match id {
            "save" if !self.drafted => vec![Effect::Save],
            "edit" => {
                self.view = View::Plan;
                Vec::new()
            }
            "clear" => {
                self.view = View::Plan;
                vec![Effect::Clear]
            }
            _ => {
                let _ = env;
                Vec::new()
            }
        }
    }

    fn act_problem(&mut self, env: &Env, id: &str, _a: UiAction, _k: ProblemKind) -> Vec<Effect> {
        match id {
            "again" => {
                self.view = View::Plan;
                self.compute_press(env)
            }
            "edit" => {
                self.view = View::Plan;
                Vec::new()
            }
            "clear" => {
                self.view = View::Plan;
                vec![Effect::Clear]
            }
            _ => Vec::new(),
        }
    }

    fn act_plan(&mut self, env: &Env, id: &str, a: UiAction) -> Vec<Effect> {
        match (id, a) {
            ("from", UiAction::SetPosition(p)) => {
                self.plan.from = Some(pos(p.at));
                self.plan.from_name = clean_name(p.name);
            }
            ("to", UiAction::SetPosition(p)) => {
                self.plan.to = Some(pos(p.at));
                self.plan.to_name = clean_name(p.name);
            }
            ("leave", UiAction::SetDateTime(ms)) => self.plan.leave_ms = Some(ms),
            ("addStop", UiAction::Press) => self.plan.rows.push(Row::new()),
            ("boat", UiAction::Press) => return vec![Effect::PickBoat],
            ("boats", UiAction::SetChoice(i)) => return vec![Effect::ChooseBoat(i as usize)],
            ("wind", UiAction::SetChoice(i)) => {
                // With the choice gone, option 0 is "Choose": nothing yet.
                let gone = matches!(wind_of(&self.plan, env), Wind::Gone | Wind::NotThen);
                let at = (i as usize).checked_sub(usize::from(gone));
                if let Some(f) = at.and_then(|k| env.forecasts.get(k)) {
                    self.plan.wind = Some(f.field_id.clone());
                }
            }
            ("compute", UiAction::Press) => return self.compute_press(env),
            (id, a) => self.act_row(id, a),
        }
        Vec::new()
    }

    /// `stop<i>-<part>`.
    fn act_row(&mut self, id: &str, a: UiAction) {
        let Some(rest) = id.strip_prefix("stop") else {
            return;
        };
        let Some((i, part)) = rest.split_once('-') else {
            return;
        };
        let Ok(i) = i.parse::<usize>() else {
            return;
        };
        if i >= self.plan.rows.len() {
            return;
        }
        if part == "rm" {
            self.plan.rows.remove(i);
            return;
        }
        let r = &mut self.plan.rows[i];
        match (part, a) {
            ("kind", UiAction::SetChoice(k)) => {
                if let Some(k) = KINDS.get(k as usize) {
                    r.kind = *k;
                }
            }
            ("at", UiAction::SetPosition(p)) => {
                r.at = Some(pos(p.at));
                r.at_name = clean_name(p.name);
            }
            ("b", UiAction::SetPosition(p)) => {
                r.b = Some(pos(p.at));
                r.b_name = clean_name(p.name);
            }
            ("stay", UiAction::SetNumber(h)) if h.is_finite() => r.stay_h = h.clamp(0.0, 240.0),
            ("side", UiAction::SetChoice(s)) => {
                r.side = if s == 0 {
                    SideSpec::Port
                } else {
                    SideSpec::Starboard
                }
            }
            ("clear", UiAction::SetNumber(c)) if c.is_finite() => {
                r.clearance_nm = c.clamp(0.05, 20.0)
            }
            _ => {}
        }
    }

    // -------------------------------------------------------------- trees

    pub fn tree(&self, env: &Env) -> Node {
        match &self.view {
            View::Plan => self.plan_tree(env),
            View::Run(r) => run_tree(r),
            View::Done(d) => self.done_tree(d),
            View::Problem { text, kind } => problem_tree(text, *kind),
        }
    }

    fn plan_tree(&self, env: &Env) -> Node {
        let plan = &self.plan;
        let mut c = Vec::new();
        let from_label = if plan.from.is_none() {
            text::FROM_BOAT
        } else {
            text::FROM
        };
        c.push(position(
            "from",
            from_label,
            start_of(plan, env),
            plan.from_name.as_ref(),
        ));
        if plan.from.is_none() && env.gps_old {
            c.push(status("gps", Level::Warning, text::GPS_OLD));
        }
        c.push(position("to", text::TO, plan.to, plan.to_name.as_ref()));
        for (i, r) in plan.rows.iter().enumerate() {
            c.push(self.row_tree(i, r));
        }
        c.push(btn("addStop", text::ADD_STOP, ButtonStyle::Normal));
        c.push(node(
            "leave",
            UiKind::DateTime(UiDateTime {
                label: text::LEAVE.to_string(),
                utc_ms: plan.leave_ms.unwrap_or(env.now_ms),
            }),
        ));
        if env.boats.len() >= 2 {
            c.push(choice(
                "boats",
                text::BOATS,
                &env.boats.names(),
                env.boats.chosen_index().unwrap_or(0),
            ));
        }
        c.push(node(
            "boat",
            UiKind::File(UiFile {
                label: if env.boats.is_empty() {
                    text::ADD_BOAT.to_string()
                } else {
                    text::BOAT.to_string()
                },
                name: env.boats.chosen_name().map(str::to_string),
            }),
        ));
        c.extend(wind_nodes(plan, env));
        // Compute is greyed out with its reason, not warned about after a
        // press. "Forecast gone" is already said by the wind row above, so
        // the button is off with no reason of its own.
        let why = why_off(plan, env);
        c.push(
            btn(
                "compute",
                text::COMPUTE,
                if why.is_none() {
                    ButtonStyle::Primary
                } else {
                    ButtonStyle::Normal
                },
            )
            .off_if(why.map(|w| if w == text::WHY_WIND_GONE { "" } else { w })),
        );
        if let Some((level, t)) = &self.note {
            c.push(status("note", *level, t));
        }
        if env.limits.unreadable {
            c.push(status("limits", Level::Warning, text::LIMITS_UNREADABLE));
        }
        column("root", c)
    }

    fn row_tree(&self, i: usize, r: &Row) -> Node {
        let n = i + 1;
        let title = if r.kind == StopKind::Stop {
            text::default_stop(n)
        } else {
            text::default_via(n)
        };
        let id = |p: &str| format!("stop{i}-{p}");
        let mut c = vec![choice(
            &id("kind"),
            text::KIND,
            &[
                text::KIND_VIA,
                text::KIND_STOP,
                text::KIND_ROUND,
                text::KIND_GATE,
            ],
            KINDS.iter().position(|k| *k == r.kind).unwrap_or(0),
        )];
        if r.kind == StopKind::Gate {
            c.push(position(&id("at"), text::POINT_A, r.at, r.at_name.as_ref()));
            c.push(position(&id("b"), text::POINT_B, r.b, r.b_name.as_ref()));
        } else {
            c.push(position(&id("at"), text::AT, r.at, r.at_name.as_ref()));
        }
        match r.kind {
            StopKind::Stop => c.push(number(
                &id("stay"),
                text::STAY_H,
                r.stay_h,
                (0.0, 240.0, 0.5),
                Quantity::DurationH,
            )),
            StopKind::Round => {
                c.push(choice(
                    &id("side"),
                    text::SIDE,
                    &[text::SIDE_PORT, text::SIDE_STARBOARD],
                    side_index(r.side),
                ));
                c.push(number(
                    &id("clear"),
                    text::CLEARANCE_NM,
                    r.clearance_nm,
                    (0.05, 20.0, 0.05),
                    Quantity::DistanceNm,
                ));
            }
            StopKind::Gate => c.push(number(
                &id("clear"),
                text::CLEARANCE_NM,
                r.clearance_nm,
                (0.05, 20.0, 0.05),
                Quantity::DistanceNm,
            )),
            StopKind::Via => {}
        }
        c.push(btn(&id("rm"), text::REMOVE, ButtonStyle::Normal));
        Node::new(format!("stop{i}"), UiKind::Section(title), c)
    }

    fn done_tree(&self, d: &Done) -> Node {
        let s = &d.summary;
        let mut c = vec![txt("big", &s.message, TextStyle::Heading)];
        if let Some(age) = d.age_ms {
            c.push(status("age", Level::Info, &text::last_run(&age_text(age))));
        }
        if self.stale {
            c.push(status("stale", Level::Warning, text::STATE_STALE));
        }
        c.push(node("facts", UiKind::Facts(facts(s))));
        for (i, w) in s.warnings.iter().enumerate() {
            c.push(status(&format!("warn{i}"), Level::Warning, &w.text));
        }
        c.push(row(
            "btns",
            vec![
                btn(
                    "save",
                    if self.drafted {
                        text::IN_DRAFTS
                    } else {
                        text::SAVE_AS_ROUTE
                    },
                    if self.drafted {
                        ButtonStyle::Normal
                    } else {
                        ButtonStyle::Primary
                    },
                ),
                btn("edit", text::CHANGE, ButtonStyle::Normal),
            ],
        ));
        c.push(Node::new(
            "legs",
            UiKind::Section(text::LEGS.to_string()),
            vec![node(
                "legsT",
                UiKind::Table(UiTable {
                    columns: [
                        text::COL_TIME,
                        text::COL_WIND,
                        text::COL_TWA,
                        text::COL_SPEED,
                        text::COL_DEPTH,
                    ]
                    .iter()
                    .map(|s| s.to_string())
                    .collect(),
                    rows: leg_rows(s),
                }),
            )],
        ));
        c.push(btn("clear", text::CLEAR, ButtonStyle::Normal));
        column("root", c)
    }
}

fn wind_nodes(plan: &Plan, env: &Env) -> Vec<Node> {
    let names = forecast_names(&env.forecasts);
    let f = match wind_of(plan, env) {
        Wind::Pick(f) => f,
        // with no start there is nothing to cover yet: the button says why
        Wind::NoneHere if start_of(plan, env).is_none() => return Vec::new(),
        Wind::NoneHere => return vec![status("wx", Level::Warning, text::WARN_NO_WIND)],
        away @ (Wind::Gone | Wind::NotThen) => {
            let why = match away {
                Wind::Gone => text::WHY_WIND_GONE,
                _ => text::NO_WIND_THEN,
            };
            if env.forecasts.is_empty() && matches!(away, Wind::NotThen) {
                return vec![status("wx", Level::Warning, why)];
            }
            // say so, and offer the choice with nothing chosen
            let mut options = vec![text::PICK_WIND.to_string()];
            options.extend(names);
            return vec![
                node(
                    "wind",
                    UiKind::Choice(UiChoice {
                        label: text::WIND.to_string(),
                        options,
                        selected: 0,
                    }),
                ),
                status("wx", Level::Warning, why),
            ];
        }
    };
    let mut out = Vec::new();
    if env.forecasts.len() >= 2 {
        let at = env
            .forecasts
            .iter()
            .position(|x| x.field_id == f.field_id)
            .unwrap_or(0);
        let options: Vec<&str> = names.iter().map(String::as_str).collect();
        out.push(choice("wind", text::WIND, &options, at));
    }
    out.push(node(
        "wx",
        UiKind::Facts(vec![
            (text::WIND.to_string(), f.model.clone()),
            (
                text::RUN.to_string(),
                format!(
                    "{:02}Z, {} old",
                    f.run_time_ms.rem_euclid(DAY_MS) / HOUR_MS,
                    age_text(env.now_ms - f.run_time_ms)
                ),
            ),
            (text::UNTIL.to_string(), clock_text(f.last_valid_ms)),
        ]),
    ));
    out
}

fn run_tree(r: &RunView) -> Node {
    column(
        "root",
        vec![
            txt("stage", &r.stage, TextStyle::Heading),
            txt("sub", &r.sub, TextStyle::Caption),
            node(
                "progress",
                UiKind::Progress(UiProgress {
                    job: Some(r.job),
                    fraction: r.fraction,
                    text: String::new(),
                }),
            ),
        ],
    )
}

fn problem_tree(t: &str, kind: ProblemKind) -> Node {
    let buttons = match kind {
        ProblemKind::Cancelled => vec![
            btn("again", text::COMPUTE_AGAIN, ButtonStyle::Primary),
            btn("clear", text::CLEAR, ButtonStyle::Normal),
        ],
        ProblemKind::Background => vec![
            btn("again", text::RUN_AGAIN, ButtonStyle::Primary),
            btn("clear", text::CLEAR, ButtonStyle::Normal),
        ],
        ProblemKind::Other => vec![
            btn("edit", text::CHANGE, ButtonStyle::Primary),
            btn("clear", text::CLEAR, ButtonStyle::Normal),
        ],
    };
    column(
        "root",
        vec![status("problem", Level::Warning, t), row("btns", buttons)],
    )
}

fn facts(s: &Summary) -> Vec<(String, String)> {
    let leave = (text::LEAVE.to_string(), clock_text(s.departure_ms));
    // the forecast the run used, by model and run (design §4.1)
    let wind = (
        text::WIND.to_string(),
        text::forecast_name(
            &s.wind.model,
            s.wind.run_time_ms.rem_euclid(DAY_MS) / HOUR_MS,
        ),
    );
    if s.status == "forecast-ended" {
        return vec![
            (
                text::REACHED.to_string(),
                text::of_nm(s.distance_nm.round() as i64, s.total_nm.round() as i64),
            ),
            leave,
            wind,
        ];
    }
    let end_ms = s
        .arrival_ms
        .or_else(|| s.route.last().map(|p| p.time_ms))
        .unwrap_or(s.departure_ms);
    let mins = ((end_ms - s.departure_ms).max(0) + 30_000) / 60_000;
    let hours = (end_ms - s.departure_ms).max(1) as f64 / HOUR_MS as f64;
    vec![
        (
            text::TIME.to_string(),
            text::hours_min(mins / 60, mins % 60),
        ),
        (
            text::DISTANCE.to_string(),
            format!("{:.1} nm", s.distance_nm),
        ),
        (
            text::AVERAGE.to_string(),
            format!("{:.1} kn", s.distance_nm / hours),
        ),
        leave,
        wind,
    ]
}

/// A row about every two hours, at most 24: time, wind, angle, speed, and
/// whether the depth was checked. A row stands for every leg up to the
/// next row (the last row, up to the end), so it says "unknown" if any of
/// them was not checked, not just the first.
fn leg_rows(s: &Summary) -> Vec<Vec<String>> {
    // the points that start a row
    let mut starts = Vec::new();
    let mut last = i64::MIN;
    for (i, p) in s.route.iter().enumerate() {
        if p.tws_kn.is_none() || p.twd_deg.is_none() || p.twa_deg.is_none() || p.sog_kn.is_none() {
            continue;
        }
        if last != i64::MIN && p.time_ms - last < LEG_ROW_EVERY_MS {
            continue;
        }
        last = p.time_ms;
        starts.push(i);
    }
    let mut out = Vec::new();
    for (k, &i) in starts.iter().enumerate() {
        let p = &s.route[i];
        let (Some(tws), Some(twd), Some(twa), Some(sog)) =
            (p.tws_kn, p.twd_deg, p.twa_deg, p.sog_kn)
        else {
            continue;
        };
        // the legs into the points after this one, up to the next row's
        // point (the leg into a point is flagged on that point)
        let to = starts.get(k + 1).copied().unwrap_or(s.route.len() - 1);
        let unchecked = s.route[i + 1..=to].iter().any(|q| q.depth_unchecked);
        out.push(vec![
            hhmm(p.time_ms),
            text::wind_row(tws, compass(twd)),
            format!("{:.0}°", twa.abs()),
            format!("{sog:.1} kn"),
            if unchecked {
                text::DEPTH_UNKNOWN
            } else {
                text::DEPTH_OK
            }
            .to_string(),
        ]);
        if out.len() >= MAX_LEG_ROWS {
            break;
        }
    }
    out
}
