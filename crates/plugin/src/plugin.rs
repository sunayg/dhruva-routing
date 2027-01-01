// SPDX-License-Identifier: GPL-3.0-or-later
//! The plugin: glue between the host API and the rest of the crate.
//!
//! A run's chart calls are made through [`WasmHost`], which only the job
//! builds. Outside a run one thing asks the charts: whether a run would
//! refuse a place of the plan ([`bad_places`]), a short check or two.

use crate::boat_limits;
use crate::chart::ChartCalls;
use crate::drafts::route_draft;
use crate::fields::{FieldSource, all_winds, covers, wind_choices, winds_at};
use crate::forecast::{GetError, Offer, Refused};
use crate::fronts::{self, Front, Fronts};
use crate::gps;
use crate::job::{
    BatchSpec, Done, Failure, ForecastInfo, Host, JobIo, Pos, RunSpec, WindSpec, run_batch,
};
use crate::keep::{self, Boats, Files};
use crate::layers::{self as lay, limit_features, picture, place_features, routes_buttons};
use crate::limits::{Limits, run_min_depth_m};
use crate::offers;
use crate::open_file::{self, Kept};
use crate::opened::OpenedFiles;
use crate::panel::{Effect, Env, Miss, Model, OwnWind, SavedPlan, fit};
use crate::routes::{Found, Routes};
use crate::share_files::{self, Publish, Report, Sharing};
use crate::state::ResultState;
use crate::text;
use crate::verdict::{Checker, Verdict};
use dhruva_plugin_sdk::dhruva::plugin::chart_query as wit;
use dhruva_plugin_sdk::prelude::*;
use isochrone::geo::LatLon as GeoLatLon;
use std::cell::{Cell, RefCell};
use std::collections::BTreeMap;
use std::time::{Duration, Instant};

fn warn(text: String) {
    log::log(&LogLine {
        level: LogLevel::Warn,
        text,
    });
}

thread_local! {
    /// Is the last result still good. Calls come one at a time.
    static STATE: RefCell<ResultState> = RefCell::new(ResultState::new());
    /// What the panel shows.
    static MODEL: RefCell<Model> = RefCell::new(Model::new());
    /// The boats kept in the folder.
    static BOATS: RefCell<Boats> = RefCell::new(Boats::default());
    /// The routes of the trip.
    static ROUTES: RefCell<Routes> = RefCell::new(Routes::default());
    /// The isochrones of those routes.
    static FRONTS: RefCell<Fronts> = RefCell::new(Fronts::default());
    /// The routes and the lines under them as the chart has them now, so
    /// they are sent only when they change.
    static DRAWN: RefCell<Option<(Routes, Vec<Front>)>> = const { RefCell::new(None) };
    /// Presses a job took that wait for its end, in order.
    static LATE: RefCell<Vec<PanelPress>> = const { RefCell::new(Vec::new()) };
    /// What the last Clear took, for Undo.
    static CLEARED: RefCell<Option<(Routes, Fronts, ResultState)>> = const { RefCell::new(None) };
    /// The plan as the folder has it, so it is written only when it changes.
    static KEPT_PLAN: RefCell<Option<SavedPlan>> = const { RefCell::new(None) };
    /// What the charts said of the places picked.
    static CHECKER: RefCell<Checker> = RefCell::new(Checker::default());
    /// The opened files in the field store.
    static SHARING: RefCell<Sharing> = RefCell::new(Sharing::new());
    /// An opened file still waits to go into the field store.
    static SHARE_PENDING: Cell<bool> = const { Cell::new(false) };
    /// The weather fields the host was last asked to draw.
    static SHOWN: RefCell<Option<Option<String>>> = const { RefCell::new(None) };
    /// The panel as last drawn knew where the boat is.
    static DRAWN_WITH_BOAT: Cell<bool> = const { Cell::new(false) };
}

#[cfg(feature = "test-probe")]
thread_local! {
    /// The last run's summary, whatever it came to.
    static LAST_SUMMARY: RefCell<String> = const { RefCell::new(String::new()) };
}

/// A call to the engine that must not be lost to its limit on calls (a run
/// near a coast uses it up every second).
fn patiently<T>(call: impl FnMut() -> Result<T, HostError>) -> Result<T, HostError> {
    crate::rate::patiently(
        |ms| std::thread::sleep(std::time::Duration::from_millis(ms)),
        call,
    )
}

/// The plugin's folder, through the host.
struct StorageFiles;

impl Files for StorageFiles {
    fn read(&self, name: &str) -> Result<Vec<u8>, String> {
        dhruva_plugin_sdk::storage::read_file(name).map_err(|e| e.to_string())
    }
    fn write(&self, name: &str, data: &[u8]) -> Result<(), String> {
        dhruva_plugin_sdk::storage::write_file(name, data).map_err(|e| e.to_string())
    }
    fn remove(&self, name: &str) -> Result<(), String> {
        storage::remove(name).map_err(|e| format!("{e:?}"))
    }
    fn list(&self) -> Result<Vec<(String, u64)>, String> {
        let all = storage::list().map_err(|e| format!("{e:?}"))?;
        Ok(all.into_iter().map(|f| (f.name, f.size_bytes)).collect())
    }
}

fn now_ms() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis() as i64)
        .unwrap_or(0)
}

fn pos_of(p: LatLon) -> Pos {
    Pos {
        lat_deg: p.lat_deg,
        lon_deg: p.lon_deg,
    }
}

fn gps_fix(f: FixData) -> gps::Fix {
    gps::Fix {
        at: pos_of(f.at),
        utc_ms: f.utc_ms,
        simulated: f.simulated,
    }
}

/// The field store as the host gives it.
struct LiveFields;

impl FieldSource for LiveFields {
    fn list_fields(&self) -> Result<Vec<fields::FieldInfo>, HostError> {
        patiently(fields::list_fields)
    }

    fn read_grid(
        &self,
        field_id: &str,
        area: fields::Bbox,
        from_ms: i64,
        to_ms: i64,
    ) -> Result<fields::GridSet, HostError> {
        fields::read_grid(field_id, area, from_ms, to_ms)
    }
}

/// The field store, for publishing. A refusal over the limit on calls is
/// not waited out: the rest goes on a later call.
struct HostPublish;

impl Publish for HostPublish {
    fn list(&self) -> Result<Vec<fields::FieldInfo>, HostError> {
        LiveFields.list_fields()
    }
    fn publish(
        &self,
        meta: &fields::FieldMeta,
        grids: &[fields::Grid],
    ) -> Result<String, HostError> {
        fields::publish(meta, grids)
    }
    fn replace(
        &self,
        id: &str,
        meta: &fields::FieldMeta,
        grids: &[fields::Grid],
    ) -> Result<(), HostError> {
        fields::replace(id, meta, grids)
    }
    fn remove(&self, id: &str) -> Result<(), HostError> {
        patiently(|| fields::remove(id))
    }
}

/// How long a call may spend putting opened files into the field store:
/// `init` has 5 s, any other quick call 2 s, and one part is always done.
const SHARE_INIT: Duration = Duration::from_millis(1500);
const SHARE_QUICK: Duration = Duration::from_millis(500);

/// What came of publishing or taking out: a route that read a field of a
/// file no longer kept is out of date.
fn shared(r: &Report) {
    STATE.with(|s| {
        let mut s = s.borrow_mut();
        for id in &r.gone {
            s.field_dropped(id);
        }
    });
    SHARE_PENDING.set(r.pending);
    for name in &r.damaged {
        let line = text::file_copy_damaged(name);
        MODEL.with(|m| m.borrow_mut().set_note(Level::Warning, &line));
    }
}

/// Lets go of ended files and puts into the field store what is missing of
/// the others, for as long as `budget` allows (`None`: all of it). Gives the
/// kept files as the panel lists them.
fn share(budget: Option<Duration>) -> Vec<Kept> {
    let wanted = MODEL.with(|m| m.borrow().wanted_file());
    let files = StorageFiles;
    let mut opened = OpenedFiles::load(&files);
    let first: Vec<String> = wanted.into_iter().collect();
    let started = Instant::now();
    // the real time: a simulator's clock must not end a sailor's file
    let r = SHARING.with(|s| {
        s.borrow_mut()
            .sync(&mut opened, &HostPublish, &first, now_ms(), &mut || {
                budget.is_none_or(|b| started.elapsed() < b)
            })
    });
    shared(&r);
    kept_files(&opened)
}

fn kept_files(opened: &OpenedFiles) -> Vec<Kept> {
    SHARING.with(|s| open_file::kept(opened, &s.borrow()))
}

/// Takes an opened file out of the folder, the store and the chart.
fn remove_file(id: &str) {
    let files = StorageFiles;
    let mut opened = OpenedFiles::load(&files);
    let r = SHARING.with(|s| {
        s.borrow_mut()
            .remove(&mut opened, &HostPublish, id, now_ms())
    });
    shared(&r);
}

/// The `open-file` job's host: the file window, progress and cancel.
struct HostFile(files::PickedFile);

impl open_file::Picked for HostFile {
    fn name(&self) -> String {
        self.0.name()
    }
    fn size_bytes(&self) -> u64 {
        self.0.size_bytes()
    }
    fn read(&self, offset: u64, len: u64) -> Option<Vec<u8>> {
        self.0.read(offset, len).ok()
    }
}

/// With the panel's view of things as the job began, to draw it again.
struct OpenJob(u64, Env);

impl open_file::Watch for OpenJob {
    fn progress(&mut self, fraction: Option<f32>, line: &str) {
        let _ = patiently(|| jobs::progress(self.0, fraction, line));
        MODEL.with(|m| m.borrow_mut().open_report(fraction, line));
        set_panel(&self.1);
    }
    fn cancelled(&mut self) -> bool {
        jobs::is_cancelled(self.0)
    }
}

/// Starts the job; a routing run in the way is said.
fn start_open() {
    match jobs::start(offers::JOB_OPEN, &[]) {
        Ok(job) => MODEL.with(|m| m.borrow_mut().open_started(job)),
        Err(e) => {
            let busy = matches!(e, HostError::Busy);
            if !busy {
                warn(format!("Cannot start the job: {e:?}"));
            }
            MODEL.with(|m| m.borrow_mut().start_refused(busy));
        }
    }
}

/// Picks a file, keeps it, publishes it and makes it the plan's wind.
///
/// Presses are not taken while this goes: they wait for its end, so a route
/// asked for meanwhile is found with the new file.
fn open_picked(job: u64) -> open_file::Outcome {
    use open_file::Outcome;
    let exts: Vec<String> = open_file::EXTENSIONS
        .iter()
        .map(|e| (*e).to_string())
        .collect();
    let picked = match files::pick_file(text::PICK_GRIB, &exts) {
        Ok(Some(f)) => HostFile(f),
        Ok(None) => return Outcome::Cancelled,
        Err(e) => {
            warn(format!("Cannot pick: {e:?}"));
            return Outcome::NoPicker;
        }
    };
    let mut watch = OpenJob(job, env_now());
    let folder = StorageFiles;
    let mut opened = OpenedFiles::load(&folder);
    let outcome = open_file::open(&mut opened, &picked, now_ms(), &mut watch);
    // the host lets go of the picked file, and the folder's list is read anew
    drop(picked);
    drop(opened);
    let Outcome::Opened(done) = outcome else {
        return outcome;
    };
    open_file::Watch::progress(&mut watch, Some(0.9), text::DRAWING_FILE);
    let wanted = MODEL.with(|m| m.borrow().wanted_file());
    let mut opened = OpenedFiles::load(&folder);
    let (outcome, reports) = SHARING.with(|s| {
        let s = &mut s.borrow_mut();
        open_file::publish(&mut opened, s, &HostPublish, done, wanted, now_ms())
    });
    drop(opened);
    reports.iter().for_each(shared);
    let Outcome::Opened(mut done) = outcome else {
        return outcome;
    };
    if done.wind && done.not_shared.is_none() {
        done.away = !use_file(&done.id);
    }
    Outcome::Opened(done)
}

/// The plan uses the file just opened, if its wind reaches the start (or no
/// start is known). False if it does not.
fn use_file(id: &str) -> bool {
    let Ok(listed) = list_winds() else {
        return true;
    };
    let env = env_now();
    let start = MODEL.with(|m| m.borrow().plan().from).or(env.boat_fix);
    let reaches = start.is_none_or(|p| {
        let at = GeoLatLon {
            lat_deg: p.lat_deg,
            lon_deg: p.lon_deg,
        };
        listed
            .iter()
            .filter(|f| f.meta.dataset == id)
            .filter(|f| f.meta.quantity == fields::FieldQuantity::WindMps)
            .any(|f| covers(&f.area, at))
    });
    let wind = start
        .and_then(|p| wind_over(&listed, id, p))
        .or_else(|| share_files::wind_of(&listed, id))
        .map(|f| f.id.clone())
        .and_then(|field| all_winds(&listed).into_iter().find(|c| c.field_id == field));
    if let Some(wind) = wind.filter(|_| reaches) {
        MODEL.with(|m| m.borrow_mut().use_wind(&ForecastInfo::from(&wind)));
        keep_plan(&env_now());
    }
    reaches
}

/// The wind field of an opened file over `at`: across 180° it has two.
fn wind_over<'a>(
    listed: &'a [fields::FieldInfo],
    file: &str,
    at: Pos,
) -> Option<&'a fields::FieldInfo> {
    let at = GeoLatLon {
        lat_deg: at.lat_deg,
        lon_deg: at.lon_deg,
    };
    listed.iter().find(|f| {
        f.publisher == share_files::ME
            && f.meta.dataset == file
            && f.meta.quantity == fields::FieldQuantity::WindMps
            && covers(&f.area, at)
    })
}

/// The forecasts on this device: the field store's, and no others. One its
/// publisher deleted is gone here too.
fn list_winds() -> Result<Vec<fields::FieldInfo>, HostError> {
    LiveFields.list_fields()
}

/// Older versions kept copies of the wind in the folder: they go, also one
/// that a cut write left out of its list.
fn drop_wind_copies() {
    let Ok(kept) = storage::list() else {
        return;
    };
    for f in kept {
        if f.name.starts_with("wind/") || f.name == "wind.json" || f.name == "wind.2.json" {
            let _ = StorageFiles.remove(&f.name);
        }
    }
}

/// What the panel needs now: the boat, the boats kept and the forecasts
/// that cover the start. Best effort: a refusal is "none".
fn env() -> Env {
    env_with(share(Some(SHARE_QUICK)))
}

/// The same with nothing put into the field store first: while a file is
/// being opened, what goes into it is the open job's to say.
fn env_now() -> Env {
    env_with(kept_files(&OpenedFiles::load(&StorageFiles)))
}

fn env_with(opened: Vec<Kept>) -> Env {
    let fix = patiently(nav::latest_fix).ok().flatten().map(gps_fix);
    // An old fix is not the boat's position, and only a simulated fix
    // brings its own clock (the engine keeps the last fix after a loss).
    let boat = gps::boat_and_now(fix, now_ms());
    let (now, boat_fix) = (boat.now_ms, boat.at);
    let start = MODEL
        .with(|m| m.borrow().plan().from)
        .or(boat_fix)
        // with neither, where the route shown began: its wind still matters
        .or_else(|| ROUTES.with(|r| r.borrow().picked().map(|f| f.spec.start)))
        .map(|p| GeoLatLon {
            lat_deg: p.lat_deg,
            lon_deg: p.lon_deg,
        });
    let leave = MODEL.with(|m| m.borrow().plan().leave_ms).unwrap_or(now);
    let (mut forecasts, mut other_times) = (Vec::new(), Vec::new());
    let mut route_winds = Vec::new();
    let mut areas = BTreeMap::new();
    let began = ROUTES.with(|r| r.borrow().picked().map(|f| f.spec.start));
    let listed = list_winds();
    let store_fields = listed.as_ref().ok().cloned();
    // the picked forecast may be listed only now, or under another id: those
    // over the start first
    if let Ok(list) = &listed {
        let over_start = start.map_or_else(Vec::new, |at| winds_at(list, at));
        let winds: Vec<ForecastInfo> = over_start
            .iter()
            .chain(&all_winds(list))
            .map(ForecastInfo::from)
            .collect();
        MODEL.with(|m| m.borrow_mut().find_wind(&winds));
    }
    if let (Some(at), Ok(list)) = (start, &listed) {
        areas = list.iter().map(|f| (f.id.clone(), f.area)).collect();
        forecasts = wind_choices(list, at, leave)
            .iter()
            .map(ForecastInfo::from)
            .collect::<Vec<_>>();
        other_times = winds_at(list, at)
            .iter()
            .map(ForecastInfo::from)
            .filter(|f| forecasts.iter().all(|x| x.field_id != f.field_id))
            .collect();
        if let Some(p) = began {
            let at = GeoLatLon {
                lat_deg: p.lat_deg,
                lon_deg: p.lon_deg,
            };
            route_winds = winds_at(list, at).iter().map(ForecastInfo::from).collect();
        }
    }
    let mut file_fields = Vec::new();
    if let Ok(list) = &listed {
        let own = |f: &&fields::FieldInfo| {
            f.publisher == share_files::ME && f.meta.quantity == fields::FieldQuantity::WindMps
        };
        let ids = list.iter().filter(own);
        file_fields = ids
            .map(|f| (f.id.clone(), f.meta.dataset.clone()))
            .collect();
        // With no start yet nothing covers it: an opened file is listed all
        // the same, as the person chose it.
        if start.is_none() {
            for c in all_winds(list).iter().map(ForecastInfo::from) {
                let kept = opened.iter().any(|k| k.id == c.dataset);
                if c.publisher != share_files::ME || !kept {
                    continue;
                }
                let on_time = list.iter().any(|f| {
                    let times = &f.meta.valid_times_ms;
                    f.id == c.field_id
                        && times.first().is_some_and(|t| *t <= leave)
                        && times.last().is_some_and(|t| *t >= leave)
                });
                if on_time {
                    forecasts.push(c);
                } else {
                    other_times.push(c);
                }
            }
        }
    }
    let has = |q: fields::FieldQuantity| {
        let at = start.filter(|_| listed.is_ok());
        at.is_some_and(|at| {
            listed.iter().flatten().any(|f| {
                let later = f.meta.valid_times_ms.last().is_some_and(|t| *t >= leave);
                f.meta.quantity == q && covers(&f.area, at) && later
            })
        })
    };
    let has_waves = has(fields::FieldQuantity::WaveHeightM);
    let has_currents = has(fields::FieldQuantity::CurrentMps);
    let limits = Limits::load(&StorageFiles, Some(&settings::get()));
    let lined = ROUTES.with(|r| {
        FRONTS.with(|f| {
            let (r, f) = (r.borrow(), f.borrow());
            let lined = r.all().iter().filter(|x| !f.of(x).is_empty());
            lined.map(|x| x.letter).collect()
        })
    });
    Env {
        lined,
        has_waves,
        has_currents,
        boat_fix,
        now_ms: now,
        boats: BOATS.with(|b| b.borrow().clone()),
        forecasts,
        other_times,
        route_winds,
        areas,
        gps_old: boat.old,
        limits,
        boat_limits: boat_limits::Kept::load(&StorageFiles),
        routes: ROUTES.with(|r| r.borrow().clone()),
        store_fields,
        bad: bad_places(&limits),
        opened,
        file_fields,
    }
}

/// The places of the plan a run with these limits would refuse.
fn bad_places(limits: &Limits) -> Vec<(Pos, Verdict)> {
    let places = MODEL.with(|m| m.borrow().plan().places());
    if places.is_empty() {
        return Vec::new();
    }
    let chart = chart_query::safety_depth_m()
        .ok()
        .filter(|d| d.is_finite() && *d >= 0.0);
    let min_depth_m = run_min_depth_m(limits.min_depth_m.unwrap_or(0.0), chart);
    CHECKER.with(|c| {
        c.borrow_mut().bad(
            &places,
            min_depth_m,
            limits.clearance_m(),
            chart_query::check_segments,
        )
    })
}

/// Draws the route's wind and no other, when that is not what was last
/// asked.
fn show_wind(wind: &OwnWind) {
    let field = wind.field().map(str::to_string);
    if SHOWN.with(|s| s.borrow().as_ref() == Some(&field)) {
        return;
    }
    let list: Vec<fields::FieldShow> = field
        .iter()
        .map(|id| fields::FieldShow {
            field: id.clone(),
            look: fields::FieldLook::Shading,
        })
        .collect();
    match patiently(|| fields::show(&list)) {
        Ok(()) => SHOWN.with(|s| *s.borrow_mut() = Some(field)),
        Err(e) => warn(format!("Cannot show the wind: {e:?}")),
    }
}

/// The wind of the run that starts, for the chart while it goes.
fn run_wind(spec: Option<&RunSpec>) {
    let listed = list_winds().ok();
    MODEL.with(|m| m.borrow_mut().set_run_wind(spec, listed.as_deref()));
}

/// Draws the panel, and asks for a forecast if the page shown calls for one.
fn set_panel(env: &Env) {
    MODEL.with(|m| m.borrow_mut().forecast_sync(env, now_ms()));
    draw_panel(env);
    ask_supply(env);
}

/// Asks the app for a forecast if an ask is due. However soon after the last
/// one: the engine holds it and the newest wins, so nothing waits here.
fn ask_supply(env: &Env) {
    if !MODEL.with(|m| m.borrow_mut().forecast().pending()) {
        return;
    }
    let Some(want) = MODEL.with(|m| m.borrow().forecast_want(env)) else {
        return;
    };
    let mut quantities = vec![fields::FieldQuantity::WindMps];
    if want.waves {
        quantities.push(fields::FieldQuantity::WaveHeightM);
        quantities.push(fields::FieldQuantity::WaveDirMeanFromDeg);
    }
    if want.currents {
        quantities.push(fields::FieldQuantity::CurrentMps);
    }
    let asked = supply::ask(&supply::Want {
        area: fields::Bbox {
            south_deg: want.area.south,
            west_deg: want.area.west,
            north_deg: want.area.north,
            east_deg: want.area.east,
        },
        from_ms: want.from_ms,
        to_ms: want.to_ms,
        quantities,
    });
    let asked = asked.map_err(|e| match e {
        HostError::RateLimited => Refused::Later,
        other => {
            warn(format!("Cannot ask for a forecast: {other:?}"));
            Refused::Never
        }
    });
    let never = asked == Err(Refused::Never);
    MODEL.with(|m| m.borrow_mut().forecast().asked(asked, now_ms()));
    if never {
        draw_panel(env);
    }
}

/// `supply.get`: only from inside a press.
fn get_forecast(ask: u64, offer: &str) {
    let got = supply::get(ask, offer).map_err(|e| match e {
        HostError::Busy => GetError::Busy,
        other => {
            warn(format!("Cannot get the forecast: {other:?}"));
            GetError::Gone
        }
    });
    MODEL.with(|m| m.borrow_mut().forecast().got(got));
}

fn cancel_forecast(ask: u64) {
    if let Err(e) = supply::cancel(ask) {
        warn(format!("Cannot cancel the download: {e:?}"));
        MODEL.with(|m| m.borrow_mut().forecast().forget());
    }
}

fn draw_panel(env: &Env) {
    // the host refuses a panel over a limit: cut to fit, never refused
    let tree = fit(MODEL.with(|m| m.borrow().tree(env))).flatten();
    // The fields before a panel that draws only them, and after one that
    // does not: the chart never shows an empty or wrong picture between.
    let wind = MODEL.with(|m| m.borrow().chart_wind(env));
    let first = wind != OwnWind::AsItIs;
    if first {
        show_wind(&wind);
    }
    match patiently(|| ui::set_panel(offers::PANEL, &tree)) {
        Ok(()) => DRAWN_WITH_BOAT.set(env.boat_fix.is_some()),
        Err(e) => warn(format!("Cannot set the panel: {e:?}")),
    }
    if !first {
        show_wind(&wind);
    }
}

fn set_layer(id: &str, features: Vec<Feature>) {
    let r = if features.is_empty() {
        patiently(|| layers::remove_layer(id))
    } else {
        let data = LayerData {
            layer: id.to_string(),
            features,
        };
        patiently(|| layers::set_layer(&data))
    };
    if let Err(e) = r {
        warn(format!("Cannot set layer {id}: {e:?}"));
    }
}

/// The places, circles and gates, as soon as they are set.
fn show_limits(env: &Env) {
    let features = MODEL.with(|m| {
        let m = m.borrow();
        let mut features = limit_features(&m.marks(&env.routes));
        // on top of the circles
        features.extend(place_features(&m.places(env)));
        features
    });
    set_layer(lay::LIMITS, features);
}

/// The routes of the trip on the chart, the picked one's isochrones under
/// them, and the button that names when it arrives.
fn show_routes() {
    let routes = ROUTES.with(|r| r.borrow().clone());
    let on = MODEL.with(|m| m.borrow().isochrones());
    let lines = FRONTS.with(|f| {
        let f = f.borrow();
        let picked = routes.picked().filter(|_| on);
        picked.map_or_else(Vec::new, |p| f.of(p).to_vec())
    });
    let drawn = |d: &(Routes, Vec<Front>)| d.0 == routes && d.1 == lines;
    if DRAWN.with(|d| d.borrow().as_ref().is_some_and(drawn)) {
        return;
    }
    let features = FRONTS.with(|f| picture(&routes, &f.borrow(), on));
    let sent = if features.is_empty() {
        patiently(|| layers::remove_layer(lay::ROUTE))
    } else {
        let data = timed_layers::TimedLayerData {
            layer: lay::ROUTE.to_string(),
            features,
        };
        patiently(|| timed_layers::set_timed_layer(&data))
    };
    let buttons = routes_buttons(&routes);
    let set = patiently(|| ui::set_chart_buttons(&buttons));
    if let Err(e) = sent.as_ref().and(set.as_ref()) {
        warn(format!("Cannot show the routes: {e:?}"));
        return;
    }
    DRAWN.with(|d| *d.borrow_mut() = Some((routes, lines)));
}

/// The routes and their button go from the chart.
fn hide_routes() {
    let _ = patiently(|| layers::remove_layer(lay::ROUTE));
    let _ = patiently(|| ui::set_chart_buttons(&[]));
    DRAWN.with(|d| *d.borrow_mut() = None);
}

/// The panel says what the state is, the layers follow.
fn show_all() {
    let env = env();
    set_panel(&env);
    show_limits(&env);
}

/// Compute: starts the job. The job runs after this press returns; a
/// refusal is a short line on the panel.
/// `again` names the routes this job's runs take the place of.
fn start_compute(batch: &BatchSpec, again: &[String]) {
    let Ok(json) = serde_json::to_string(batch) else {
        return;
    };
    let mut args = vec![("spec".to_string(), Value::Text(json))];
    if !again.is_empty() {
        let letters = again.join(",");
        args.push(("again".to_string(), Value::Text(letters)));
    }
    if let Err(e) = jobs::start(offers::JOB_COMPUTE, &args) {
        let busy = matches!(e, HostError::Busy);
        if !busy {
            warn(format!("Cannot start the job: {e:?}"));
        }
        MODEL.with(|m| m.borrow_mut().start_refused(busy));
        return;
    }
    // The person was told a new trip clears the routes of the one before.
    let new_trip = ROUTES.with(|r| {
        let r = r.borrow();
        batch.runs.first().is_some_and(|s| !r.same_trip(s))
    });
    if new_trip {
        clear_all();
    }
}

/// Takes a polar from the picker into the folder.
fn pick_boat() {
    let picked = match files::pick_file(
        text::PICK_POLAR,
        &["pol".into(), "csv".into(), "txt".into()],
    ) {
        Ok(Some(f)) => f,
        Ok(None) => return,
        Err(e) => {
            warn(format!("Cannot pick: {e:?}"));
            return;
        }
    };
    let say = |line: &str| MODEL.with(|m| m.borrow_mut().set_note(Level::Warning, line));
    const MAX_BYTES: u64 = 8 << 20;
    if picked.size_bytes() > MAX_BYTES {
        say(text::POLAR_BAD);
        return;
    }
    let mut bytes = Vec::new();
    while (bytes.len() as u64) < picked.size_bytes() {
        match picked.read(bytes.len() as u64, 1 << 20) {
            Ok(part) if !part.is_empty() => bytes.extend(part),
            _ => {
                say(text::POLAR_BAD);
                return;
            }
        }
    }
    let name = picked.name();
    let result = BOATS.with(|b| b.borrow_mut().add(&StorageFiles, &name, &bytes));
    if let Err(e) = result {
        say(&e);
    }
}

/// Save as route: a draft the person approves. Nothing is activated.
fn save_route(letter: char) {
    let found = ROUTES.with(|r| {
        let r = r.borrow();
        r.all().iter().find(|f| f.letter == letter).cloned()
    });
    let Some(d) = found.and_then(|f| route_draft(&f.summary, &f.spec)) else {
        return;
    };
    let points: Vec<route_drafts::RoutePoint> = d
        .points
        .iter()
        .map(|p| route_drafts::RoutePoint {
            at: LatLon {
                lat_deg: p.lat_deg,
                lon_deg: p.lon_deg,
            },
            name: p.name.clone(),
            note: None,
            eta_ms: p.eta_ms,
        })
        .collect();
    match route_drafts::propose_route(&d.name, &points, Some(&d.note)) {
        Ok(id) => ROUTES.with(|r| r.borrow_mut().set_draft(letter, id)),
        Err(e) => {
            warn(format!("Cannot save the route: {e:?}"));
            MODEL.with(|m| {
                m.borrow_mut()
                    .set_note(Level::Warning, &text::failed("save"))
            });
        }
    }
}

/// Keeps the routes of the trip in the folder, and the lines of those.
fn keep_routes() {
    if let Err(e) = ROUTES.with(|r| r.borrow().save(&StorageFiles)) {
        warn(format!("Cannot keep the result: {e}"));
    }
    let kept = ROUTES.with(|r| {
        FRONTS.with(|f| {
            let mut f = f.borrow_mut();
            f.prune(&r.borrow());
            f.save(&StorageFiles)
        })
    });
    if let Err(e) = kept {
        warn(format!("Cannot keep the isochrones: {e}"));
    }
}

/// Keeps the plan in the folder: From, To and the stops are still there
/// after a restart.
fn keep_plan(env: &Env) {
    let plan = MODEL.with(|m| m.borrow().kept_plan(env));
    KEPT_PLAN.with(|k| {
        let mut k = k.borrow_mut();
        if k.as_ref() != Some(&plan) {
            keep::save_plan(&StorageFiles, &plan);
            *k = Some(plan);
        }
    });
}

/// Undo after Clear: the routes as they were, with their lines.
fn unclear() {
    let Some((routes, fronts, state)) = CLEARED.with(|c| c.borrow_mut().take()) else {
        return;
    };
    ROUTES.with(|r| *r.borrow_mut() = routes);
    FRONTS.with(|f| *f.borrow_mut() = fronts.unsaved());
    STATE.with(|s| *s.borrow_mut() = state);
    keep_routes();
    show_routes();
}

fn clear_all() {
    hide_routes();
    ROUTES.with(|r| r.borrow_mut().clear());
    keep_routes();
    MODEL.with(|m| m.borrow_mut().forget_result());
    STATE.with(|s| *s.borrow_mut() = ResultState::new());
}

/// How often a job looks for presses, and the most it takes at once.
const PRESS_GAP: Duration = Duration::from_millis(500);
const MAX_PRESSES: usize = 16;

/// The host's side of one running job.
struct WasmHost {
    job: u64,
    started: Instant,
    /// The search lines as last made, and the routes found so far: what the
    /// chart is drawn from while the job runs.
    search: RefCell<Vec<Feature>>,
    so_far: RefCell<Vec<Feature>>,
    /// When presses were last looked for.
    looked: Cell<Option<Instant>>,
}

impl WasmHost {
    fn new(job: u64) -> WasmHost {
        WasmHost {
            job,
            started: Instant::now(),
            search: RefCell::default(),
            so_far: RefCell::default(),
            looked: Cell::new(None),
        }
    }

    /// Takes the presses that came since the last look. The job holds the
    /// plugin, so they would wait for its end: the Isochrones switch must
    /// not.
    fn take_presses(&self) {
        if self.looked.get().is_some_and(|t| t.elapsed() < PRESS_GAP) {
            return;
        }
        self.looked.set(Some(Instant::now()));
        for _ in 0..MAX_PRESSES {
            match jobs::wait(self.job, 0) {
                Ok(Wake::Press(p)) => self.take(p),
                _ => break,
            }
        }
    }

    /// The switch is done now; every other press is kept for the end of the
    /// job, where it does what it would have done then.
    fn take(&self, press: PanelPress) {
        if press.panel == offers::PANEL && press.node == "isochrones" {
            let env = Env::bare(now_ms());
            let effects = MODEL.with(|m| m.borrow_mut().act(&env, &press.node, press.action));
            for e in effects {
                if let Effect::Isochrones(on) = e {
                    keep_switch(on);
                    self.draw();
                    set_panel(&env);
                }
            }
            return;
        }
        // only straight after the press may the panel be opened
        if press.panel == offers::PLACE_PANEL && press.node == offers::COMMAND_ROUTE_HERE {
            open_panel();
        }
        LATE.with(|l| l.borrow_mut().push(press));
    }

    /// While the job runs: the search lines, if the switch is on, and the
    /// routes found so far over them. A plain layer, so no time bar comes
    /// up.
    fn draw(&self) {
        let on = MODEL.with(|m| m.borrow().isochrones());
        let mut features = if on {
            self.search.borrow().clone()
        } else {
            Vec::new()
        };
        features.extend(self.so_far.borrow().iter().cloned());
        set_layer(lay::ROUTE, features);
        DRAWN.with(|d| *d.borrow_mut() = None);
    }

    /// The routes under `letters`, on the chart while the job searches for
    /// the next. The end of the job draws it all.
    fn show_so_far(&self, letters: &[char]) {
        let features = ROUTES.with(|r| {
            let r = r.borrow();
            let found: Vec<&Found> = r
                .all()
                .iter()
                .filter(|f| letters.contains(&f.letter))
                .collect();
            lay::so_far_features(&found)
        });
        *self.so_far.borrow_mut() = features.into_iter().map(|t| t.feature).collect();
        self.draw();
    }
}

impl JobIo for WasmHost {
    fn cancelled(&self) -> bool {
        self.take_presses();
        jobs::is_cancelled(self.job)
    }

    fn report(&self, fraction: Option<f32>, text: &str) {
        // Over the limit the next chart call would wait as long, so waiting
        // here costs nothing and the row never falls behind.
        self.take_presses();
        let _ = patiently(|| jobs::progress(self.job, fraction, text));
        MODEL.with(|m| m.borrow_mut().run_report(fraction, text));
        set_panel(&Env::bare(now_ms()));
    }

    fn show_isochrones(&self, features: Vec<Feature>) {
        *self.search.borrow_mut() = features;
        // switched off, they are only kept, and nothing is sent for them
        if MODEL.with(|m| m.borrow().isochrones()) {
            self.draw();
        }
    }

    fn elapsed_s(&self) -> f64 {
        self.started.elapsed().as_secs_f64()
    }

    fn sleep_ms(&self, ms: u64) {
        // In slices, so a cancel is seen within 100 ms, not after the pause.
        crate::progress::sleep_in_slices(
            ms,
            100,
            || self.cancelled(),
            |s| std::thread::sleep(Duration::from_millis(s)),
        );
    }
}

impl ChartCalls for WasmHost {
    fn check_segments(
        &self,
        segments: &[wit::Segment],
        options: &wit::CheckOptions,
    ) -> Result<Vec<wit::SegmentResult>, HostError> {
        chart_query::check_segments(segments, *options)
    }

    fn safety_mask(
        &self,
        area: wit::MaskArea,
        cell_deg: f64,
        options: &wit::CheckOptions,
    ) -> Result<wit::SafetyGrid, HostError> {
        chart_query::safety_mask(area, cell_deg, *options)
    }

    fn safety_depth_m(&self) -> Result<f64, HostError> {
        chart_query::safety_depth_m()
    }
}

impl FieldSource for WasmHost {
    fn list_fields(&self) -> Result<Vec<fields::FieldInfo>, HostError> {
        list_winds()
    }

    fn read_grid(
        &self,
        field_id: &str,
        area: fields::Bbox,
        from_ms: i64,
        to_ms: i64,
    ) -> Result<fields::GridSet, HostError> {
        LiveFields.read_grid(field_id, area, from_ms, to_ms)
    }
}

impl Host for WasmHost {
    fn read_file(&self, name: &str) -> Result<Vec<u8>, String> {
        dhruva_plugin_sdk::storage::read_file(name).map_err(|e| e.to_string())
    }
}

fn text_arg<'a>(args: &'a [Arg], name: &str) -> Result<&'a str, String> {
    match args.iter().find(|(n, _)| n == name) {
        Some((_, Value::Text(t))) => Ok(t),
        _ => Err(format!("argument {name} (a text) is missing")),
    }
}

/// A run of the job ended: if it can be offered it is kept, in the place
/// of the routes `replaces` if it was found again. `several`: it is one of a
/// comparison, so the route shown stays. A cancelled or failed run leaves
/// the routes as they were. Answers with the letter it is kept under.
fn route_ended(
    spec: Option<&RunSpec>,
    done: &Done,
    replaces: Option<&str>,
    several: bool,
) -> Option<char> {
    #[cfg(feature = "test-probe")]
    LAST_SUMMARY.with(|s| {
        *s.borrow_mut() = serde_json::to_string(&done.summary).unwrap_or_default();
    });
    if !done.summary.is_offered() {
        return None;
    }
    STATE.with(|s| s.borrow_mut().finished(done.used.clone()));
    let spec = spec?;
    let mut found =
        BOATS.with(|b| Found::of(spec.clone(), done.summary.clone(), &b.borrow(), now_ms()));
    let wind = &done.summary.wind;
    if found.wind_run_ms.is_some() && wind.publisher == share_files::ME {
        let folder = StorageFiles;
        let opened = OpenedFiles::load(&folder);
        if let Some(o) = opened.get(&wind.dataset) {
            found.from_file(o.model(), &o.name);
        }
    }
    let letter = ROUTES.with(|r| {
        let mut r = r.borrow_mut();
        let picked = r.picked().map(|f| f.letter);
        match replaces {
            Some(l) if r.same_trip(&found.spec) => {
                r.replace_group(l, found);
                l.chars().next()
            }
            _ => {
                let letter = r.keep(found);
                if let Some(l) = picked.filter(|_| several) {
                    r.pick(l);
                }
                if several {
                    r.prefer_within(letter);
                }
                Some(letter)
            }
        }
    });
    if let Some(l) = letter {
        let found_ms = ROUTES.with(|r| {
            let r = r.borrow();
            r.all().iter().find(|f| f.letter == l).map(|f| f.found_ms)
        });
        if let Some(at) = found_ms {
            FRONTS.with(|f| f.borrow_mut().put(l, at, &done.lines));
        }
    }
    keep_routes();
    letter
}

fn open_panel() {
    if let Err(e) = patiently(|| ui::open_panel(offers::PANEL)) {
        warn(format!("Cannot open the panel: {e:?}"));
    }
}

fn keep_switch(on: bool) {
    if let Err(e) = fronts::save_switch(&StorageFiles, on) {
        warn(format!("Cannot keep the switch: {e}"));
    }
}

/// "Find route" on a tapped place: it is where to go, and the panel opens
/// (`late`: a job took the press, and opened it then).
fn route_here(command: &str, action: UiAction, late: bool) {
    let UiAction::SetPosition(place) = action else {
        return;
    };
    if command != offers::COMMAND_ROUTE_HERE {
        return;
    }
    MODEL.with(|m| m.borrow_mut().route_here(place.at, place.name));
    if !late {
        open_panel();
    }
    // a run's panel is the run's to draw
    if !MODEL.with(|m| m.borrow().is_running()) {
        let env = env();
        keep_plan(&env);
        set_panel(&env);
        show_limits(&env);
    }
}

/// A press on a panel. `late`: a job took it, and it is done at the job's
/// end.
fn press(panel: &str, node: &str, action: UiAction, late: bool) {
    if panel == offers::PLACE_PANEL {
        route_here(node, action, late);
        return;
    }
    let env = env();
    let effects = MODEL.with(|m| m.borrow_mut().act(&env, node, action));
    for e in effects {
        match e {
            // a job cannot start a job, and a press that old is not worth
            // a word about it
            Effect::Start(_) | Effect::Again(..) | Effect::GetForecast(..) | Effect::OpenFile
                if late => {}
            Effect::OpenFile => start_open(),
            Effect::GetForecast(ask, offer) => get_forecast(ask, &offer),
            Effect::CancelForecast(ask) => cancel_forecast(ask),
            Effect::Start(batch) => start_compute(&batch, &[]),
            Effect::Again(batch, letters) => start_compute(&batch, &letters),
            Effect::Pick(l) => {
                ROUTES.with(|r| r.borrow_mut().pick(l));
                keep_routes();
                show_routes();
            }
            Effect::Remove(l) => {
                ROUTES.with(|r| r.borrow_mut().remove(l));
                keep_routes();
                show_routes();
                if ROUTES.with(|r| r.borrow().all().is_empty()) {
                    MODEL.with(|m| m.borrow_mut().forget_result());
                }
            }
            Effect::PickBoat => pick_boat(),
            Effect::RemoveFile(id) => remove_file(&id),
            Effect::ChooseBoat(b) => {
                let chosen = BOATS.with(|x| x.borrow_mut().choose_spec(&StorageFiles, b));
                if let Err(e) = chosen {
                    MODEL.with(|m| m.borrow_mut().set_note(Level::Warning, &e));
                }
            }
            Effect::SaveLimits(l) => {
                if let Err(e) = l.save(&StorageFiles) {
                    warn(format!("Cannot keep the limits: {e}"));
                }
            }
            Effect::SaveBoatLimits(boat, l) => {
                if let Err(e) = boat_limits::save(&StorageFiles, &boat, l) {
                    warn(format!("Cannot keep the limits: {e}"));
                }
            }
            Effect::Save(l) => save_route(l),
            Effect::Isochrones(on) => {
                keep_switch(on);
                show_routes();
            }
            Effect::Clear => {
                let was = (
                    ROUTES.with(|r| r.borrow().clone()),
                    FRONTS.with(|f| f.borrow().clone()),
                    STATE.with(|s| s.borrow().clone()),
                );
                CLEARED.with(|c| *c.borrow_mut() = Some(was));
                clear_all();
            }
            Effect::Unclear => unclear(),
        }
    }
    // as things are after the press: the boat, the places, the wind
    let env = self::env();
    keep_plan(&env);
    set_panel(&env);
    show_limits(&env);
}

/// The request with each opened file's wind under the field id it has now:
/// the store may have dropped it and taken it back since the press.
fn current_winds(json: &str) -> String {
    let Ok(mut batch) = serde_json::from_str::<BatchSpec>(json) else {
        return json.to_string();
    };
    let Ok(listed) = HostPublish.list() else {
        return json.to_string();
    };
    let mut changed = false;
    for run in &mut batch.runs {
        let WindSpec::Field(id) = &mut run.wind else {
            continue;
        };
        if listed.iter().any(|f| f.id == *id) {
            continue;
        }
        let now = SHARING.with(|s| {
            let s = s.borrow();
            let file = s.file_of(id)?;
            wind_over(&listed, file, run.start)
                .or_else(|| share_files::wind_of(&listed, file))
                .map(|f| f.id.clone())
        });
        if let Some(now) = now {
            *id = now;
            changed = true;
        }
    }
    if !changed {
        return json.to_string();
    }
    serde_json::to_string(&batch).unwrap_or_else(|_| json.to_string())
}

struct Routing;

impl Guest for Routing {
    fn init(_ctx: InitContext) -> Result<Offers, String> {
        let files = StorageFiles;
        BOATS.with(|b| *b.borrow_mut() = Boats::load(&files));
        // The routes are still there after a restart, with their age.
        ROUTES.with(|r| *r.borrow_mut() = Routes::load(&files));
        let on = fronts::load_switch(&files);
        MODEL.with(|m| m.borrow_mut().set_isochrones(on));
        FRONTS.with(|f| {
            let mut f = f.borrow_mut();
            *f = Fronts::load(&files);
            ROUTES.with(|r| f.prune(&r.borrow()));
        });
        // what an older version kept
        let _ = files.remove("last.json");
        drop_wind_copies();
        let picked = ROUTES.with(|r| r.borrow().picked().is_some());
        if picked {
            MODEL.with(|m| m.borrow_mut().show_routes());
        }
        // From, To and the stops are as they were left.
        let saved = keep::load_plan(&files);
        // what the plan uses goes into the field store first
        if let Some(saved) = &saved {
            MODEL.with(|m| m.borrow_mut().restore_plan(saved.clone(), &[]));
        }
        share(Some(SHARE_INIT));
        if let Some(saved) = saved {
            let winds: Vec<ForecastInfo> = list_winds()
                .map(|l| all_winds(&l).iter().map(ForecastInfo::from).collect())
                .unwrap_or_default();
            MODEL.with(|m| m.borrow_mut().restore_plan(saved, &winds));
        }
        // A run mark left behind: the run was cut short, the app was in the
        // background (the plugin cannot tell it from other stops).
        if keep::was_running(&files) {
            keep::clear_running(&files);
            MODEL.with(|m| m.borrow_mut().background_stop());
        }
        // The panel first: it says when the chart shows the rest.
        show_all();
        if picked {
            show_routes();
        }
        Ok(offers::offers())
    }

    fn on_event(e: Event) {
        match e {
            // A draft was approved, dismissed or ran out.
            Event::DraftResult(d) => {
                if ROUTES.with(|r| r.borrow_mut().draft_answered(&d.draft, d.approved)) {
                    keep_routes();
                    set_panel(&env());
                }
            }
            // Fixes come every second: only the first good one after a panel
            // drawn without the boat (at a restart, say) draws it again.
            Event::Fix(f)
                if !DRAWN_WITH_BOAT.get()
                    && gps::boat_and_now(Some(gps_fix(f)), now_ms()).at.is_some() =>
            {
                show_all();
            }
            // an ask over the limit on calls goes with the next fix
            Event::Fix(_) if MODEL.with(|m| m.borrow_mut().forecast().pending()) => {
                set_panel(&env());
            }
            // the rest of the opened files, a bit at a time
            Event::Fix(_) if SHARE_PENDING.get() => show_all(),
            _ => {}
        }
    }

    fn on_ui(panel: String, node: String, action: UiAction) {
        press(&panel, &node, action, false);
    }

    fn run_command(name: String, args: Vec<Arg>) -> Result<Value, String> {
        match name.as_str() {
            offers::COMMAND_STATUS => Ok(Value::Text(
                STATE.with(|s| s.borrow().status_text().to_string()),
            )),
            #[cfg(feature = "test-probe")]
            offers::COMMAND_TEST_SEED => test_seed(&args),
            #[cfg(feature = "test-probe")]
            offers::COMMAND_TEST_REMOVE => {
                let id = text_arg(&args, "field")?;
                fields::remove(id).map_err(|e| format!("{e:?}"))?;
                Ok(Value::Text(String::new()))
            }
            #[cfg(feature = "test-probe")]
            offers::COMMAND_TEST_ISOCHRONES => Ok(test_isochrones()),
            #[cfg(feature = "test-probe")]
            offers::COMMAND_TEST_BOUNDS => Ok(test_bounds()),
            #[cfg(feature = "test-probe")]
            offers::COMMAND_TEST_SUMMARY => {
                Ok(Value::Text(LAST_SUMMARY.with(|s| s.borrow().clone())))
            }
            other => {
                let _ = &args;
                Err(format!("unknown command {other}"))
            }
        }
    }

    fn run_job(job: u64, name: String, args: Vec<Arg>) -> Result<Value, String> {
        match name.as_str() {
            offers::JOB_COMPUTE => {
                let spec = text_arg(&args, "spec")?;
                let host = WasmHost::new(job);
                // again before a run, if the store dropped one
                SHARING.with(|s| s.borrow_mut().retry());
                share(None);
                let spec = &current_winds(spec);
                keep::mark_running(&StorageFiles);
                MODEL.with(|m| m.borrow_mut().start_run(job));
                let runs =
                    serde_json::from_str::<BatchSpec>(spec).map_or_else(|_| Vec::new(), |b| b.runs);
                run_wind(runs.first());
                // the routes and lines go; the new search's lines come
                hide_routes();
                set_panel(&Env::bare(now_ms()));
                if let Some(first) = runs.first() {
                    let env = env();
                    MODEL.with(|m| m.borrow_mut().plan_to_keep(&env, first));
                    keep_plan(&env);
                }
                // while it runs the marks are the plan's
                show_limits(&env());
                let again: Vec<&str> = text_arg(&args, "again")
                    .map(|a| a.split(',').collect())
                    .unwrap_or_default();
                // the one line the job answers with
                let mut said: Option<Result<String, String>> = None;
                let mut statuses = Vec::new();
                // the letters of the routes this job has made
                let mut made = Vec::new();
                let mut over = 0;
                let result = run_batch(&host, spec, &mut |i, done| {
                    over += usize::from(done.summary.is_offered() && done.summary.over.is_some());
                    said = Some(done.summary.answer());
                    statuses.push((i, done.summary.status.clone(), done.summary.needs_motor_at));
                    let again = again.get(i).copied();
                    let letter = route_ended(runs.get(i), done, again, runs.len() > 1);
                    made.extend(letter);
                    if i + 1 < runs.len() {
                        run_wind(runs.get(i + 1));
                    }
                    if letter.is_some() && i + 1 < runs.len() {
                        host.show_so_far(&made);
                    }
                });
                keep::clear_running(&StorageFiles);
                let (mut misses, mut cancelled) = (Vec::new(), false);
                let answer = match result {
                    Ok(batch) => {
                        cancelled = batch.cancelled;
                        misses = batch
                            .failed
                            .iter()
                            .map(|(i, why)| Miss {
                                status: statuses
                                    .iter()
                                    .find(|(j, ..)| j == i)
                                    .map_or_else(|| "error".to_string(), |(_, s, _)| s.clone()),
                                at: statuses
                                    .iter()
                                    .find(|(j, ..)| j == i)
                                    .and_then(|(.., at)| *at),
                                message: why.message.clone(),
                                detail: why.detail.clone(),
                            })
                            .collect();
                        match said {
                            _ if runs.len() > 1 && !batch.done.is_empty() => Ok(if over > 0 {
                                text::routes_found_over(batch.done.len(), over)
                            } else {
                                text::routes_found(batch.done.len())
                            }),
                            Some(a) if a.is_ok() || batch.done.is_empty() => {
                                a.map_err(Failure::from)
                            }
                            _ => Err(batch.failed.first().map_or_else(
                                || text::CANCELLED.to_string().into(),
                                |(_, w)| w.clone(),
                            )),
                        }
                    }
                    Err(e) => Err(e),
                };
                // a run with no summary at all shows why
                if let Err(why) = &answer
                    && misses.is_empty()
                    && !cancelled
                {
                    misses.push(Miss {
                        status: "error".to_string(),
                        message: why.message.clone(),
                        detail: why.detail.clone(),
                        at: None,
                    });
                }
                let have = ROUTES.with(|r| !r.borrow().all().is_empty());
                MODEL.with(|m| m.borrow_mut().finish(have, &misses, cancelled));
                // the search's lines are still on the chart: draw over them,
                // or take them off
                DRAWN.with(|d| *d.borrow_mut() = None);
                show_routes();
                show_all();
                // the panel may say less: keep every reason in the log
                for reason in misses.iter().filter_map(|m| m.detail.as_deref()) {
                    warn(reason.to_string());
                }
                // what else was pressed while the job ran, however it ended
                for p in LATE.take() {
                    press(&p.panel, &p.node, p.action, true);
                }
                answer.map(Value::Text).map_err(|f| f.to_string())
            }
            offers::JOB_OPEN => {
                // started by a command, not a press on the panel
                if MODEL.with(|m| m.borrow().opening().is_none()) {
                    MODEL.with(|m| m.borrow_mut().open_started(job));
                }
                set_panel(&env_now());
                let outcome = open_picked(job);
                let env = env_now();
                let with_wind = MODEL.with(|m| m.borrow().has_wind(&env));
                let words: Vec<String> =
                    outcome.says(with_wind).iter().map(|s| s.words()).collect();
                let refused = matches!(outcome, open_file::Outcome::Refused { .. });
                MODEL.with(|m| m.borrow_mut().open_ended(outcome));
                show_all();
                if refused {
                    Err(words.join(" "))
                } else {
                    Ok(Value::Text(words.join(" ")))
                }
            }
            #[cfg(feature = "test-probe")]
            offers::JOB_TEST_GOLDEN => test_golden(&args),
            other => {
                let _ = &args;
                Err(format!("unknown job {other}"))
            }
        }
    }
}

impl TimeGuest for Routing {
    // A field the last run read was replaced or dropped: its result is
    // stale. The list of fields changed (a forecast came, went or was
    // replaced): the panel is drawn again, so a new forecast shows at once
    // and a gone one is said. Nothing re-runs by itself (`jobs.start` is
    // refused here anyway).
    fn on_time_event(e: TimeEvent) {
        // A field of an opened file that is still kept: the same forecast
        // goes back or is there under the same content, nothing is stale.
        let kept = |id: &str| SHARING.with(|s| s.borrow().file_of(id).is_some());
        let changed = match e {
            TimeEvent::FieldReplaced(id) | TimeEvent::FieldDropped(id) if kept(&id) => true,
            // drawn again either way: the chart's wind may have gone
            TimeEvent::FieldReplaced(id) => {
                STATE.with(|s| s.borrow_mut().field_replaced(&id));
                true
            }
            TimeEvent::FieldDropped(id) => {
                STATE.with(|s| s.borrow_mut().field_dropped(&id));
                true
            }
            TimeEvent::FieldsChanged => {
                MODEL.with(|m| m.borrow_mut().forecast().fields_changed());
                true
            }
            _ => false,
        };
        if changed {
            show_all();
            // what was downloaded may be the pick now
            keep_plan(&env());
        }
    }
}

// News of the forecast asked for and of its download. Routing supplies none.
impl SupplyGuest for Routing {
    fn on_supply_event(e: SupplyEvent) {
        match e {
            SupplyEvent::Asked(_) => return,
            SupplyEvent::Offers(i) => {
                let offers = i.offers.into_iter().map(|o| Offer {
                    id: o.id,
                    title: o.title,
                    about: o.about,
                    ends_ms: o.ends_ms,
                    size_bytes: o.size_bytes,
                    supplier: o.supplier,
                });
                MODEL.with(|m| {
                    let mut m = m.borrow_mut();
                    let f = m.forecast();
                    f.offers(i.ask, i.metered, i.unanswered, offers.collect());
                });
            }
            SupplyEvent::Progress((fraction, text)) => {
                MODEL.with(|m| m.borrow_mut().forecast().progress(fraction, &text));
            }
            SupplyEvent::Done => {
                MODEL.with(|m| m.borrow_mut().forecast_done());
            }
            SupplyEvent::Stopped => MODEL.with(|m| m.borrow_mut().forecast().stopped()),
            SupplyEvent::Failed(why) => {
                MODEL.with(|m| m.borrow_mut().forecast().failed(&why));
            }
        }
        let env = env();
        set_panel(&env);
        keep_plan(&env);
    }
}

dhruva_plugin_sdk::export_plugin_with_time_and_supply!(Routing);

/// Runs the golden scenario in the params and answers with its fingerprint.
#[cfg(feature = "test-probe")]
fn test_golden(args: &[Arg]) -> Result<Value, String> {
    use crate::probe::{Params, golden_run, probe_of};
    let params: Params =
        serde_json::from_str(text_arg(args, "params")?).map_err(|e| format!("params: {e}"))?;
    let polar = dhruva_plugin_sdk::storage::read_file(&params.polar)
        .map_err(|e| format!("{}: {e}", params.polar))?;
    let wgrid = dhruva_plugin_sdk::storage::read_file(&params.wgrid)
        .map_err(|e| format!("{}: {e}", params.wgrid))?;
    let outcome = golden_run(&params, &polar, &wgrid)?;
    serde_json::to_string(&probe_of(&outcome))
        .map(Value::Text)
        .map_err(|e| e.to_string())
}

/// Publishes the wind of a `.wgrid` file (in the plugin's storage) as the
/// plugin's own field, because the test kit cannot put another plugin's
/// fields in the store. With `replace` (a field's id) it goes in that
/// field's place. Answers with the field's id.
#[cfg(feature = "test-probe")]
fn test_seed(args: &[Arg]) -> Result<Value, String> {
    use crate::fields::grid_set_from_wgrid;
    use isochrone::wgrid::Grid;
    let file = text_arg(args, "wgrid")?;
    let dataset = text_arg(args, "dataset")?;
    let run_time_ms: i64 = text_arg(args, "run_time_ms")?
        .parse()
        .map_err(|_| "run_time_ms is not a number".to_string())?;
    let bytes = dhruva_plugin_sdk::storage::read_file(file).map_err(|e| format!("{file}: {e}"))?;
    let g = Grid::parse(&bytes).map_err(|e| format!("{file}: {e:?}"))?;
    let set = grid_set_from_wgrid(&g, run_time_ms);
    let meta = fields::FieldMeta {
        dataset: dataset.to_string(),
        quantity: fields::FieldQuantity::WindMps,
        level: fields::FieldLevel::HeightM(10.0),
        part: 0,
        run_time_ms,
        valid_times_ms: set.valid_times_ms.clone(),
        source: text_arg(args, "source").unwrap_or("GFS test").to_string(),
    };
    let published = match text_arg(args, "replace") {
        Ok(id) => fields::replace(id, &meta, &set.grids).map(|()| id.to_string()),
        Err(_) => fields::publish(&meta, &set.grids),
    };
    published.map(Value::Text).map_err(|e| format!("{e:?}"))
}

/// Sends one front to the chart, the way a run does.
#[cfg(feature = "test-probe")]
fn test_isochrones() -> Value {
    use isochrone::geo::LatLon;
    use isochrone::result::{Isochrone, Ring};
    let at = |lat_deg| LatLon {
        lat_deg,
        lon_deg: -5.0,
    };
    let mut fronts = crate::layers::IsoLayer::new();
    fronts.push(&Isochrone {
        // long past: it must show whatever the chart time is
        time_ms: 0,
        delta_s: 3600.0,
        rings: vec![Ring {
            inverted: false,
            parent: None,
            points: vec![at(50.0), at(50.1)],
            nodes: vec![0, 1],
        }],
    });
    let host = WasmHost::new(0);
    host.show_isochrones(fronts.features());
    Value::Text(String::new())
}

/// What the host says of a panel over every limit: as it is, then cut.
#[cfg(feature = "test-probe")]
fn test_bounds() -> Value {
    use crate::probe::broken_tree;
    let set = |t: Node| ui::set_panel(offers::PANEL, &t.flatten());
    let raw = set(broken_tree());
    let cut = set(fit(broken_tree()));
    Value::Text(format!("{raw:?}|{cut:?}"))
}
