// SPDX-License-Identifier: GPL-3.0-or-later
//! B4: the panel tree for each state (plan, run, result, each problem),
//! the Compute press, and the marks for the chart. The tree is plain
//! `Node`s, checked here without the host; Night/Dusk and the sizes are the
//! host's job.

mod common;

use common::*;
use dhruva_plugin_sdk::prelude::*;
use routing_plugin::job::{
    ForecastInfo, Pos, RunSpec, Summary, WaypointSpec, WindSpec, run_compute,
};
use routing_plugin::keep::{Boats, MemFiles};
use routing_plugin::layers::Mark;
use routing_plugin::panel::{ComputeRequest, Effect, Env, Model, request_compute};

const H: i64 = 3_600_000;

fn find<'a>(n: &'a Node, id: &str) -> Option<&'a Node> {
    if n.id == id {
        return Some(n);
    }
    n.children.iter().find_map(|c| find(c, id))
}

fn ids(n: &Node) -> Vec<String> {
    n.children.iter().map(|c| c.id.clone()).collect()
}

fn texts(n: &Node, out: &mut Vec<String>) {
    match &n.kind {
        UiKind::Text(t) => out.push(t.text.clone()),
        UiKind::Status(s) => out.push(s.text.clone()),
        UiKind::Button(b) => out.push(b.label.clone()),
        UiKind::Progress(p) => out.push(p.text.clone()),
        _ => {}
    }
    n.children.iter().for_each(|c| texts(c, out));
}

fn all_texts(n: &Node) -> Vec<String> {
    let mut v = Vec::new();
    texts(n, &mut v);
    v
}

fn status_text(n: &Node, id: &str) -> String {
    match &find(n, id).unwrap_or_else(|| panic!("no node {id}")).kind {
        UiKind::Status(s) => s.text.clone(),
        other => panic!("{id}: {other:?}"),
    }
}

fn button<'a>(n: &'a Node, id: &str) -> &'a UiButton {
    match &find(n, id).unwrap_or_else(|| panic!("no button {id}")).kind {
        UiKind::Button(b) => b,
        other => panic!("{id}: {other:?}"),
    }
}

/// Why a node is greyed out (`off`), if it is.
fn off_of(n: &Node, id: &str) -> Option<String> {
    find(n, id)
        .unwrap_or_else(|| panic!("no node {id}"))
        .off
        .clone()
}

fn has(n: &Node, id: &str) -> bool {
    find(n, id).is_some()
}

fn here() -> Pos {
    Pos {
        lat_deg: 50.0,
        lon_deg: -5.0,
    }
}

fn there() -> Pos {
    Pos {
        lat_deg: 49.99,
        lon_deg: -3.4,
    }
}

fn forecast(id: &str) -> ForecastInfo {
    ForecastInfo {
        field_id: id.into(),
        publisher: "org.dhruva.weather".into(),
        dataset: "gfs-00".into(),
        model: "GFS 0.25°".into(),
        run_time_ms: T0 - 3 * H,
        last_valid_ms: T0 + 40 * H,
        on_chart: false,
    }
}

fn boats(files: &MemFiles, names: &[&str]) -> Boats {
    let mut b = Boats::load(files);
    for n in names {
        b.add(files, n, &read("testdata/polars/cruiser-35ft.pol"))
            .unwrap();
    }
    b
}

fn env_with(b: Boats, fc: Vec<ForecastInfo>, fix: Option<Pos>) -> Env {
    Env {
        boat_fix: fix,
        now_ms: T0,
        boats: b,
        forecasts: fc,
        gps_old: false,
        settings: Default::default(),
    }
}

/// Everything in place: a boat, a forecast, a fix.
fn ready_env() -> Env {
    env_with(
        boats(&MemFiles::new(), &["cruiser.pol"]),
        vec![forecast("w1")],
        Some(here()),
    )
}

fn set_to(m: &mut Model, env: &Env) {
    m.act(
        env,
        "to",
        UiAction::SetPosition(PickedPlace {
            at: LatLon {
                lat_deg: there().lat_deg,
                lon_deg: there().lon_deg,
            },
            name: None,
        }),
    );
}

fn result_summary() -> Summary {
    let h = FakeHost::uniform_w();
    let s = run_compute(&h, &uniform_w_spec("")).unwrap().summary;
    assert_eq!(s.status, "reached");
    s
}

fn with_status(status: &str, message: &str) -> Summary {
    let mut s = result_summary();
    s.status = status.into();
    s.message = message.into();
    s.route.clear();
    s.draft = Default::default();
    s.gates.clear();
    s
}

// ------------------------------------------------------------------- plan

#[test]
fn the_plan_has_from_to_stops_leave_boat_wind_compute_and_settings() {
    let env = ready_env();
    let m = Model::new();
    let t = m.tree(&env);
    let want = [
        "from", "to", "addStop", "leave", "boat", "wx", "compute", "settings",
    ];
    assert_eq!(ids(&t), want, "{:?}", all_texts(&t));
    assert_eq!(button(&t, "addStop").label, "Add stop or via");
    assert_eq!(button(&t, "settings").label, "Route settings");
}

#[test]
fn from_is_the_boat_until_another_place_is_set() {
    let env = ready_env();
    let mut m = Model::new();
    let t = m.tree(&env);
    match &find(&t, "from").unwrap().kind {
        UiKind::Position(p) => {
            assert_eq!(p.label, "From · boat");
            assert_eq!(p.at.map(|a| (a.lat_deg, a.lon_deg)), Some((50.0, -5.0)));
        }
        other => panic!("{other:?}"),
    }
    m.act(
        &env,
        "from",
        UiAction::SetPosition(PickedPlace {
            at: LatLon {
                lat_deg: 51.0,
                lon_deg: -2.0,
            },
            name: None,
        }),
    );
    match &find(&m.tree(&env), "from").unwrap().kind {
        UiKind::Position(p) => {
            assert_eq!(p.label, "From");
            assert_eq!(p.at.map(|a| a.lat_deg), Some(51.0));
        }
        other => panic!("{other:?}"),
    }
}

#[test]
fn compute_is_off_with_one_short_reason_until_everything_is_set() {
    let mut m = Model::new();
    let env = ready_env();
    let t = m.tree(&env);
    assert_eq!(off_of(&t, "compute").as_deref(), Some("Choose where to go"));
    assert!(matches!(button(&t, "compute").style, ButtonStyle::Normal));
    // no boat position
    let no_fix = env_with(ready_env().boats, vec![forecast("w1")], None);
    set_to(&mut m, &no_fix);
    assert_eq!(
        off_of(&m.tree(&no_fix), "compute").as_deref(),
        Some("No boat position")
    );
    // no boat
    let no_boat = env_with(Boats::default(), vec![forecast("w1")], Some(here()));
    assert_eq!(
        off_of(&m.tree(&no_boat), "compute").as_deref(),
        Some("Add a boat")
    );
    // no forecast
    let no_wx = env_with(ready_env().boats, vec![], Some(here()));
    assert_eq!(
        off_of(&m.tree(&no_wx), "compute").as_deref(),
        Some("No forecast here")
    );
    // ready: primary, no reason
    let t = m.tree(&env);
    assert_eq!(off_of(&t, "compute"), None);
    assert!(matches!(button(&t, "compute").style, ButtonStyle::Primary));
}

#[test]
fn an_old_gps_fix_is_said_while_from_is_the_boat_and_not_silently_dropped() {
    let mut m = Model::new();
    let mut env = ready_env();
    env.boat_fix = None;
    env.gps_old = true;
    let t = m.tree(&env);
    assert_eq!(status_text(&t, "gps"), "No GPS fix");
    assert!(
        matches!(find(&t, "gps").unwrap().kind, UiKind::Status(ref s) if s.level == Level::Warning)
    );
    // no fix at all is not "old": the From row already says no position
    env.gps_old = false;
    assert!(!has(&m.tree(&env), "gps"));
    // a From the person set is used, so there is nothing to say
    env.gps_old = true;
    m.act(
        &env,
        "from",
        UiAction::SetPosition(PickedPlace {
            at: LatLon {
                lat_deg: 51.0,
                lon_deg: -2.0,
            },
            name: None,
        }),
    );
    assert!(!has(&m.tree(&env), "gps"));
}

#[test]
fn the_boat_row_shows_the_chosen_boat_and_several_make_a_choice() {
    let files = MemFiles::new();
    let one = env_with(
        boats(&files, &["a.pol"]),
        vec![forecast("w1")],
        Some(here()),
    );
    let t = Model::new().tree(&one);
    match &find(&t, "boat").unwrap().kind {
        UiKind::File(f) => assert_eq!(
            (f.label.as_str(), f.name.as_deref()),
            ("Boat", Some("a.pol"))
        ),
        other => panic!("{other:?}"),
    }
    assert!(!has(&t, "boats"));
    let none = env_with(Boats::default(), vec![], None);
    match &find(&Model::new().tree(&none), "boat").unwrap().kind {
        UiKind::File(f) => assert_eq!((f.label.as_str(), f.name.as_deref()), ("Add boat", None)),
        other => panic!("{other:?}"),
    }
    let files2 = MemFiles::new();
    let two = env_with(
        boats(&files2, &["a.pol", "b.pol"]),
        vec![forecast("w1")],
        None,
    );
    let t = Model::new().tree(&two);
    match &find(&t, "boats").unwrap().kind {
        UiKind::Choice(c) => {
            assert_eq!(c.options, ["a.pol", "b.pol"]);
            assert_eq!(c.selected, 1, "the newest is chosen");
        }
        other => panic!("{other:?}"),
    }
}

#[test]
fn picking_a_boat_asks_the_glue_and_choosing_is_an_effect() {
    let mut m = Model::new();
    let env = ready_env();
    assert_eq!(m.act(&env, "boat", UiAction::Press), [Effect::PickBoat]);
    assert_eq!(
        m.act(&env, "boats", UiAction::SetChoice(0)),
        [Effect::ChooseBoat(0)]
    );
}

#[test]
fn the_wind_row_is_facts_a_choice_or_a_warning() {
    let m = Model::new();
    let t = m.tree(&ready_env());
    match &find(&t, "wx").unwrap().kind {
        UiKind::Facts(rows) => {
            let k: Vec<_> = rows.iter().map(|r| r.0.as_str()).collect();
            assert_eq!(k, ["Wind", "Run", "Until"]);
            assert_eq!(rows[0].1, "GFS 0.25°");
            assert!(rows[1].1.ends_with("3 h old"), "{}", rows[1].1);
        }
        other => panic!("{other:?}"),
    }
    let none = env_with(ready_env().boats, vec![], Some(here()));
    assert_eq!(
        status_text(&m.tree(&none), "wx"),
        "No wind forecast here: download or open one"
    );
    let mut two = ready_env();
    let mut second = forecast("w2");
    second.model = "ECMWF 0.25°".into();
    two.forecasts.push(second);
    let t = m.tree(&two);
    assert!(has(&t, "wind"), "several forecasts: a choice");
    assert!(has(&t, "wx"));
}

#[test]
fn stops_and_via_marks_are_rows_that_can_be_changed_and_removed() {
    let mut m = Model::new();
    let env = ready_env();
    m.act(&env, "addStop", UiAction::Press);
    let t = m.tree(&env);
    let sec = find(&t, "stop0").expect("a row");
    assert!(matches!(&sec.kind, UiKind::Section(s) if s == "Via 1"));
    assert!(has(&t, "stop0-at") && has(&t, "stop0-kind") && has(&t, "stop0-rm"));
    assert!(!has(&t, "stop0-stay"), "a via has no stay");
    // a stop has a stay
    m.act(&env, "stop0-kind", UiAction::SetChoice(1));
    let t = m.tree(&env);
    assert!(matches!(&find(&t, "stop0").unwrap().kind, UiKind::Section(s) if s == "Stop 1"));
    assert!(has(&t, "stop0-stay"));
    m.act(&env, "stop0-stay", UiAction::SetNumber(12.0));
    // a mark to round has a side and a clearance, a gate two points
    m.act(&env, "stop0-kind", UiAction::SetChoice(2));
    let t = m.tree(&env);
    assert!(has(&t, "stop0-side") && has(&t, "stop0-clear"));
    m.act(&env, "stop0-kind", UiAction::SetChoice(3));
    let t = m.tree(&env);
    assert!(has(&t, "stop0-at") && has(&t, "stop0-b") && has(&t, "stop0-clear"));
    assert!(!has(&t, "stop0-side"));
    // removing it
    m.act(&env, "stop0-rm", UiAction::Press);
    assert!(!has(&m.tree(&env), "stop0"));
}

#[test]
fn a_stop_with_no_place_blocks_compute_with_a_reason() {
    let mut m = Model::new();
    let env = ready_env();
    set_to(&mut m, &env);
    m.act(&env, "addStop", UiAction::Press);
    assert_eq!(
        off_of(&m.tree(&env), "compute").as_deref(),
        Some("Set every stop")
    );
    m.act(
        &env,
        "stop0-at",
        UiAction::SetPosition(PickedPlace {
            at: LatLon {
                lat_deg: 50.0,
                lon_deg: -4.0,
            },
            name: None,
        }),
    );
    assert_eq!(off_of(&m.tree(&env), "compute"), None);
}

// ---------------------------------------------------------------- compute

#[test]
fn request_compute_builds_the_job_spec_from_the_plan() {
    let mut m = Model::new();
    let env = ready_env();
    set_to(&mut m, &env);
    m.act(&env, "leave", UiAction::SetDateTime(T0 + 2 * H));
    m.act(&env, "addStop", UiAction::Press);
    m.act(&env, "stop0-kind", UiAction::SetChoice(1));
    m.act(
        &env,
        "stop0-at",
        UiAction::SetPosition(PickedPlace {
            at: LatLon {
                lat_deg: 50.0,
                lon_deg: -4.4,
            },
            name: None,
        }),
    );
    m.act(&env, "stop0-stay", UiAction::SetNumber(12.0));
    match request_compute(m.plan(), &env) {
        ComputeRequest::Ready(spec) => {
            assert_eq!(spec.start, here());
            assert_eq!(spec.end, there());
            assert_eq!(spec.departure_ms, T0 + 2 * H);
            assert!(
                matches!(&spec.boat, routing_plugin::job::BoatSpec::File(f) if f.starts_with("polars/")),
                "{:?}",
                spec.boat
            );
            assert_eq!(spec.wind, WindSpec::Field("w1".into()));
            assert!(matches!(
                &spec.waypoints[..],
                [WaypointSpec::Stop { stay_h, name: None, .. }] if *stay_h == 12.0
            ));
            // it is what the job reads
            let json = serde_json::to_string(&spec).unwrap();
            let back: RunSpec = serde_json::from_str(&json).unwrap();
            assert_eq!(back, spec);
        }
        other => panic!("{other:?}"),
    }
}

#[test]
fn leaving_now_uses_the_time_the_panel_was_given() {
    let mut m = Model::new();
    let env = ready_env();
    set_to(&mut m, &env);
    match request_compute(m.plan(), &env) {
        ComputeRequest::Ready(spec) => assert_eq!(spec.departure_ms, env.now_ms),
        other => panic!("{other:?}"),
    }
}

#[test]
fn request_compute_names_what_is_missing() {
    let mut m = Model::new();
    let env = ready_env();
    assert_eq!(
        request_compute(m.plan(), &env),
        ComputeRequest::Blocked("Choose where to go")
    );
    set_to(&mut m, &env);
    let no_boat = env_with(Boats::default(), vec![forecast("w1")], Some(here()));
    assert_eq!(
        request_compute(m.plan(), &no_boat),
        ComputeRequest::Blocked("Add a boat")
    );
}

#[test]
fn a_press_on_compute_asks_the_host_to_start_the_job() {
    let mut m = Model::new();
    let env = ready_env();
    set_to(&mut m, &env);
    let fx = m.act(&env, "compute", UiAction::Press);
    match &fx[..] {
        [Effect::Start(spec)] => assert_eq!(spec.end, there()),
        other => panic!("{other:?}"),
    }
    assert!(!has(&m.tree(&env), "note"));
    // a press that is blocked starts nothing and says nothing: the button
    // was already off, with its reason
    let mut m2 = Model::new();
    assert!(m2.act(&env, "compute", UiAction::Press).is_empty());
    let t = m2.tree(&env);
    assert!(!has(&t, "note"), "no warning after the press");
    assert_eq!(off_of(&t, "compute").as_deref(), Some("Choose where to go"));
}

#[test]
fn a_busy_or_refused_start_is_a_short_status() {
    let env = ready_env();
    let mut m = Model::new();
    set_to(&mut m, &env);
    m.start_refused(true);
    assert_eq!(status_text(&m.tree(&env), "note"), "Already routing");
    m.start_refused(false);
    assert_eq!(status_text(&m.tree(&env), "note"), "Cannot start");
    // the note goes when the plan changes
    m.act(&env, "leave", UiAction::SetDateTime(T0));
    assert!(!has(&m.tree(&env), "note"));
}

#[test]
fn the_settings_link_says_where_the_page_is() {
    let mut m = Model::new();
    let env = ready_env();
    m.act(&env, "settings", UiAction::Press);
    assert_eq!(
        status_text(&m.tree(&env), "note"),
        "Settings › Plugins › Routing"
    );
}

// -------------------------------------------------------------------- run

#[test]
fn a_run_shows_the_stage_the_sub_line_and_progress_with_the_job() {
    let mut m = Model::new();
    let env = ready_env();
    m.start_run(7);
    m.run_report(None, "Loading weather…");
    let t = m.tree(&env);
    assert_eq!(ids(&t), ["stage", "sub", "progress"]);
    assert_eq!(all_texts(&t)[0], "Loading weather…");
    match &find(&t, "progress").unwrap().kind {
        UiKind::Progress(p) => {
            assert_eq!(p.job, Some(7), "the host's Cancel is on this");
            assert_eq!(p.fraction, None);
        }
        other => panic!("{other:?}"),
    }
    m.run_report(Some(0.4), "Wed 08:00 UTC · 38 nm to go · 30 s left");
    let t = m.tree(&env);
    match (
        &find(&t, "stage").unwrap().kind,
        &find(&t, "sub").unwrap().kind,
    ) {
        (UiKind::Text(a), UiKind::Text(b)) => {
            assert_eq!(a.text, "Building isochrones");
            assert_eq!(b.text, "Wed 08:00 UTC · 38 nm to go · 30 s left");
        }
        other => panic!("{other:?}"),
    }
    match &find(&t, "progress").unwrap().kind {
        UiKind::Progress(p) => assert_eq!(p.fraction, Some(0.4)),
        other => panic!("{other:?}"),
    }
    // a stage again after a stage keeps the stage
    m.run_report(None, "Checking charts…");
    assert_eq!(all_texts(&m.tree(&env))[0], "Checking charts…");
}

#[test]
fn a_press_while_running_changes_nothing() {
    let mut m = Model::new();
    let env = ready_env();
    m.start_run(1);
    assert!(m.act(&env, "compute", UiAction::Press).is_empty());
    assert_eq!(ids(&m.tree(&env)), ["stage", "sub", "progress"]);
}

// ----------------------------------------------------------------- result

fn done(s: Summary) -> Model {
    let mut m = Model::new();
    m.finish(s, None);
    m
}

#[test]
fn the_result_has_facts_warnings_save_change_legs_and_clear() {
    let env = ready_env();
    let s = result_summary();
    let n_warn = s.warnings.len();
    assert!(n_warn > 0, "uniform-w has no charts: depth is unchecked");
    let m = done(s.clone());
    let t = m.tree(&env);
    assert!(
        all_texts(&t)[0].starts_with("Arrive "),
        "{:?}",
        all_texts(&t)
    );
    match &find(&t, "facts").unwrap().kind {
        UiKind::Facts(rows) => {
            let k: Vec<_> = rows.iter().map(|r| r.0.as_str()).collect();
            assert_eq!(k, ["Time", "Distance", "Average", "Leave", "Wind"]);
            assert!(rows[0].1.contains(" h "), "{}", rows[0].1);
            assert!(rows[1].1.ends_with(" nm") && rows[2].1.ends_with(" kn"));
        }
        other => panic!("{other:?}"),
    }
    // each warning of the summary, in its own words
    for (i, w) in s.warnings.iter().enumerate() {
        assert_eq!(status_text(&t, &format!("warn{i}")), w.text);
    }
    assert_eq!(button(&t, "save").label, "Save as route");
    assert!(matches!(button(&t, "save").style, ButtonStyle::Primary));
    assert_eq!(button(&t, "edit").label, "Change");
    assert_eq!(button(&t, "clear").label, "Clear");
    // the legs are folded away in a section
    let legs = find(&t, "legs").unwrap();
    assert!(matches!(&legs.kind, UiKind::Section(s) if s == "Legs"));
    match &find(&t, "legsT").unwrap().kind {
        UiKind::Table(tab) => {
            assert_eq!(tab.columns, ["Time", "Wind", "TWA", "Speed", "Depth"]);
            assert!(!tab.rows.is_empty() && tab.rows.len() <= 24);
            assert!(tab.rows.iter().all(|r| r.len() == 5));
            assert!(
                tab.rows[0][1].ends_with(|c: char| c.is_ascii_uppercase()),
                "{:?}",
                tab.rows[0]
            );
            assert_eq!(tab.rows[0][4], "unknown", "no charts: depth unchecked");
        }
        other => panic!("{other:?}"),
    }
    assert!(t.clone_count() < 120);
}

trait Count {
    fn clone_count(&self) -> usize;
}
impl Count for Node {
    fn clone_count(&self) -> usize {
        1 + self.children.iter().map(|c| c.clone_count()).sum::<usize>()
    }
}

#[test]
fn saving_is_an_effect_and_the_button_then_says_in_drafts() {
    let env = ready_env();
    let mut m = done(result_summary());
    assert_eq!(m.act(&env, "save", UiAction::Press), [Effect::Save]);
    m.mark_drafted();
    assert_eq!(button(&m.tree(&env), "save").label, "In drafts");
    assert!(m.act(&env, "save", UiAction::Press).is_empty(), "once");
}

#[test]
fn change_goes_back_to_the_plan_and_clear_clears() {
    let env = ready_env();
    let mut m = done(result_summary());
    m.act(&env, "edit", UiAction::Press);
    assert!(has(&m.tree(&env), "compute"));
    let mut m = done(result_summary());
    assert_eq!(m.act(&env, "clear", UiAction::Press), [Effect::Clear]);
    assert!(has(&m.tree(&env), "compute"));
}

#[test]
fn when_the_forecast_ends_the_heading_says_so_and_the_facts_say_how_far() {
    let env = ready_env();
    let mut s = result_summary();
    s.status = "forecast-ended".into();
    s.message = "Forecast ends Wed 12:00 UTC, 7 nm short".into();
    s.arrival_ms = None;
    s.total_nm = 38.0;
    s.distance_nm = 31.0;
    let t = done(s).tree(&env);
    assert_eq!(all_texts(&t)[0], "Forecast ends Wed 12:00 UTC, 7 nm short");
    match &find(&t, "facts").unwrap().kind {
        UiKind::Facts(rows) => {
            assert_eq!(rows[0], ("Reached".to_string(), "31 of 38 nm".to_string()));
            assert_eq!(rows[1].0, "Leave");
        }
        other => panic!("{other:?}"),
    }
    assert!(has(&t, "save"), "what there is can be saved");
}

#[test]
fn a_stale_result_says_so_and_a_kept_one_says_its_age() {
    let env = ready_env();
    let mut m = done(result_summary());
    m.set_stale(true);
    assert_eq!(
        status_text(&m.tree(&env), "stale"),
        "Forecast updated: compute again"
    );
    let mut m = Model::new();
    m.finish(result_summary(), Some(3 * H + 1000));
    assert_eq!(status_text(&m.tree(&env), "age"), "Last run, 3 h ago");
}

fn problem_tree(status: &str, message: &str) -> Node {
    let mut m = Model::new();
    m.finish(with_status(status, message), None);
    m.tree(&ready_env())
}

#[test]
fn each_problem_is_one_status_and_the_buttons_that_fit() {
    let cases: [(&str, &str, [&str; 2]); 6] = [
        ("cancelled", "Cancelled", ["again", "clear"]),
        ("blocked", "No way through", ["edit", "clear"]),
        (
            "route-unsafe",
            "Land or shallows near 50.12°N 4.30°W",
            ["edit", "clear"],
        ),
        (
            "charts-failed",
            "Charts unchecked: busy for 300 s",
            ["edit", "clear"],
        ),
        ("too-big", "Too big: larger step or area", ["edit", "clear"]),
        (
            "before-forecast",
            "Forecast starts Wed 06:00 UTC",
            ["edit", "clear"],
        ),
    ];
    for (status, message, buttons) in cases {
        let t = problem_tree(status, message);
        assert_eq!(all_texts(&t)[0], message, "{status}");
        assert!(
            !has(&t, "save") && !has(&t, "legs"),
            "{status}: no result to save"
        );
        for b in buttons {
            assert!(has(&t, b), "{status}: {b}");
        }
    }
    let t = problem_tree("cancelled", "Cancelled");
    assert_eq!(button(&t, "again").label, "Compute again");
}

#[test]
fn a_cancelled_run_leaves_a_status_not_a_warning_level() {
    let t = problem_tree("blocked", "No way through");
    match &find(&t, "problem").unwrap().kind {
        UiKind::Status(s) => assert!(matches!(s.level, Level::Warning)),
        other => panic!("{other:?}"),
    }
}

#[test]
fn a_run_cut_short_by_the_background_says_so_and_offers_run_again() {
    let env = ready_env();
    let mut m = Model::new();
    m.background_stop();
    let t = m.tree(&env);
    assert_eq!(status_text(&t, "problem"), "Stopped: app in background");
    assert_eq!(button(&t, "again").label, "Run again");
    assert!(has(&t, "clear"));
}

#[test]
fn an_error_of_the_job_is_a_problem_too() {
    let env = ready_env();
    let mut m = Model::new();
    m.fail("No wind forecast here");
    let t = m.tree(&env);
    assert_eq!(status_text(&t, "problem"), "No wind forecast here");
    assert!(has(&t, "edit") && has(&t, "clear"));
}

#[test]
fn a_problem_does_not_replace_the_kept_result() {
    // the panel shows the problem; the last good result stays in the model
    let mut m = Model::new();
    m.finish(result_summary(), None);
    assert!(m.last_result().is_some());
    m.finish(with_status("cancelled", "Cancelled"), None);
    assert!(m.last_result().is_some(), "still the earlier good one");
}

// ------------------------------------------------------------------ marks

#[test]
fn marks_are_there_as_soon_as_they_are_set() {
    let mut m = Model::new();
    let env = ready_env();
    assert!(m.marks().is_empty());
    m.act(&env, "addStop", UiAction::Press);
    m.act(&env, "stop0-kind", UiAction::SetChoice(2));
    assert!(m.marks().is_empty(), "no place yet");
    m.act(
        &env,
        "stop0-at",
        UiAction::SetPosition(PickedPlace {
            at: LatLon {
                lat_deg: 50.0,
                lon_deg: -4.2,
            },
            name: None,
        }),
    );
    m.act(&env, "stop0-clear", UiAction::SetNumber(0.5));
    assert!(matches!(m.marks()[..], [Mark::Circle { radius_nm, .. }] if radius_nm == 0.5));
    // a gate is its two points
    m.act(&env, "addStop", UiAction::Press);
    m.act(&env, "stop1-kind", UiAction::SetChoice(3));
    m.act(
        &env,
        "stop1-at",
        UiAction::SetPosition(PickedPlace {
            at: LatLon {
                lat_deg: 50.0,
                lon_deg: -3.9,
            },
            name: None,
        }),
    );
    assert_eq!(m.marks().len(), 1, "one point is not a gate yet");
    m.act(
        &env,
        "stop1-b",
        UiAction::SetPosition(PickedPlace {
            at: LatLon {
                lat_deg: 50.1,
                lon_deg: -3.9,
            },
            name: None,
        }),
    );
    assert_eq!(m.marks().len(), 2);
    assert!(matches!(m.marks()[1], Mark::Gate { .. }));
}

#[test]
fn after_a_run_the_gates_of_the_result_are_drawn() {
    let mut s = result_summary();
    s.gates.push(routing_plugin::job::GateOut {
        a_lat_deg: 50.0,
        a_lon_deg: -4.0,
        b_lat_deg: 50.2,
        b_lon_deg: -4.0,
    });
    let m = done(s);
    assert!(matches!(m.marks()[..], [Mark::Gate { .. }]));
}

// ---------------------------------------------------------- the forecast

fn fc(id: &str, model: &str, run_h_ago: i64) -> ForecastInfo {
    ForecastInfo {
        field_id: id.into(),
        publisher: "org.dhruva.weather".into(),
        dataset: format!("{id}-ds"),
        model: model.into(),
        run_time_ms: T0 - run_h_ago * H,
        last_valid_ms: T0 + 40 * H,
        on_chart: false,
    }
}

fn env_fc(list: Vec<ForecastInfo>) -> Env {
    env_with(ready_env().boats, list, Some(here()))
}

fn wind_selected(t: &Node) -> (Vec<String>, u32) {
    match &find(t, "wind").expect("the wind choice").kind {
        UiKind::Choice(c) => (c.options.clone(), c.selected),
        other => panic!("{other:?}"),
    }
}

fn wind_field(m: &Model, env: &Env) -> Option<String> {
    match request_compute(m.plan(), env) {
        ComputeRequest::Ready(spec) => match spec.wind {
            WindSpec::Field(id) => Some(id),
            _ => None,
        },
        other => panic!("{other:?}"),
    }
}

#[test]
fn a_chosen_forecast_stays_chosen_when_a_newer_run_changes_the_list_order() {
    let mut m = Model::new();
    let before = env_fc(vec![fc("gfs", "GFS", 3), fc("icon", "ICON", 6)]);
    set_to(&mut m, &before);
    // the person chooses ICON, the second in the list
    m.act(&before, "wind", UiAction::SetChoice(1));
    assert_eq!(wind_field(&m, &before).as_deref(), Some("icon"));
    // a newer GFS run arrives: the list is now [gfs-new, gfs, icon]
    let after = env_fc(vec![
        fc("gfs-new", "GFS", 0),
        fc("gfs", "GFS", 3),
        fc("icon", "ICON", 6),
    ]);
    assert_eq!(
        wind_field(&m, &after).as_deref(),
        Some("icon"),
        "Compute still uses ICON"
    );
    // and the choice shows ICON, now third
    let (options, selected) = wind_selected(&m.tree(&after));
    assert_eq!(options[selected as usize], "ICON 18Z");
}

#[test]
fn nothing_chosen_is_the_first_listed() {
    let mut m = Model::new();
    let env = env_fc(vec![fc("gfs", "GFS", 3), fc("icon", "ICON", 6)]);
    set_to(&mut m, &env);
    assert_eq!(wind_field(&m, &env).as_deref(), Some("gfs"));
}

#[test]
fn a_chosen_forecast_that_is_gone_is_said_and_compute_is_off_until_one_is_picked() {
    let mut m = Model::new();
    let before = env_fc(vec![fc("gfs", "GFS", 3), fc("icon", "ICON", 6)]);
    set_to(&mut m, &before);
    m.act(&before, "wind", UiAction::SetChoice(1));
    // ICON is dropped: only GFS is left
    let after = env_fc(vec![fc("gfs", "GFS", 3)]);
    assert_eq!(
        request_compute(m.plan(), &after),
        ComputeRequest::Blocked("Forecast gone"),
        "no quiet switch to GFS"
    );
    let t = m.tree(&after);
    assert_eq!(status_text(&t, "wx"), "Forecast gone");
    // the wind row says it; the button is off and does not say it twice
    assert_eq!(off_of(&t, "compute").as_deref(), Some(""));
    assert!(matches!(button(&t, "compute").style, ButtonStyle::Normal));
    // a press on Compute starts nothing
    assert!(m.act(&after, "compute", UiAction::Press).is_empty());
    // the choice is there to pick again, with nothing chosen
    let (options, selected) = wind_selected(&m.tree(&after));
    assert_eq!((options[0].as_str(), selected), ("Choose", 0));
    assert_eq!(options.len(), 2);
    // picking GFS (option 1 here) makes it ready
    m.act(&after, "wind", UiAction::SetChoice(1));
    assert_eq!(wind_field(&m, &after).as_deref(), Some("gfs"));
    let t = m.tree(&after);
    assert_eq!(off_of(&t, "compute"), None);
    assert!(matches!(button(&t, "compute").style, ButtonStyle::Primary));
}

#[test]
fn runs_of_one_model_are_told_apart_in_the_choice() {
    let mut m = Model::new();
    let env = env_fc(vec![
        fc("a", "GFS", 3),
        fc("b", "GFS", 15),
        fc("c", "ICON", 6),
    ]);
    set_to(&mut m, &env);
    let (options, _) = wind_selected(&m.tree(&env));
    // GFS 21Z, GFS 09Z and ICON 18Z of T0 = 1 Jan 2027 00:00
    assert_eq!(options, ["GFS 21Z", "GFS 09Z", "ICON 18Z"]);
    let same_hour = env_fc(vec![fc("a", "GFS", 3), fc("b", "GFS", 27)]);
    let (options, _) = wind_selected(&m.tree(&same_hour));
    assert_ne!(options[0], options[1], "{options:?}");
}

#[test]
fn the_result_names_the_model_and_the_run() {
    let mut m = Model::new();
    let env = ready_env();
    let mut s = result_summary();
    s.wind.model = "ICON".into();
    s.wind.run_time_ms = T0 - 18 * H;
    m.finish(s, None);
    let t = m.tree(&env);
    match &find(&t, "facts").unwrap().kind {
        UiKind::Facts(rows) => {
            let wind = rows.iter().find(|r| r.0 == "Wind").expect("a Wind row");
            assert_eq!(wind.1, "ICON 06Z");
        }
        other => panic!("{other:?}"),
    }
}

// -------------------------------------------------------------- legs table

fn depth_column(m: &Model, env: &Env) -> Vec<String> {
    match &find(&m.tree(env), "legsT").unwrap().kind {
        UiKind::Table(t) => t.rows.iter().map(|r| r[4].clone()).collect(),
        other => panic!("{other:?}"),
    }
}

/// The points that start a row: one about every two hours.
fn row_starts(s: &Summary) -> Vec<usize> {
    let mut out = Vec::new();
    let mut last = i64::MIN;
    for (i, p) in s.route.iter().enumerate() {
        if p.sog_kn.is_none() || (last != i64::MIN && p.time_ms - last < 2 * H) {
            continue;
        }
        last = p.time_ms;
        out.push(i);
    }
    out
}

#[test]
fn a_legs_row_says_unknown_when_any_leg_it_covers_is_unchecked() {
    let env = ready_env();
    let mut s = result_summary();
    for p in &mut s.route {
        p.depth_unchecked = false;
    }
    let starts = row_starts(&s);
    assert!(starts.len() >= 3 && starts[1] > starts[0] + 2, "{starts:?}");
    let all_ok = depth_column(&done(s.clone()), &env);
    assert!(all_ok.iter().all(|d| d == "ok"), "{all_ok:?}");
    // one unchecked leg, into point starts[0] + 2: inside row 0's stretch,
    // not the leg right after row 0's own point
    s.route[starts[0] + 2].depth_unchecked = true;
    let col = depth_column(&done(s.clone()), &env);
    assert_eq!(col[0], "unknown", "row 0 covers that leg: {col:?}");
    assert_eq!(col[1], "ok", "{col:?}");
    // the last row covers the legs to the end of the route
    s.route[starts[0] + 2].depth_unchecked = false;
    let end = s.route.len() - 1;
    s.route[end].depth_unchecked = true;
    let col = depth_column(&done(s.clone()), &env);
    assert_eq!(col.last().unwrap(), "unknown", "{col:?}");
    assert_eq!(col[0], "ok", "{col:?}");
}

// ----------------------------------------------------------- picked places

fn named(lat: f64, lon: f64, name: Option<&str>) -> UiAction {
    UiAction::SetPosition(PickedPlace {
        at: LatLon {
            lat_deg: lat,
            lon_deg: lon,
        },
        name: name.map(str::to_string),
    })
}

fn pos_name(t: &Node, id: &str) -> Option<String> {
    match &find(t, id).unwrap_or_else(|| panic!("no node {id}")).kind {
        UiKind::Position(p) => p.name.clone(),
        other => panic!("{other:?}"),
    }
}

#[test]
fn a_picked_place_shows_its_name_on_the_row() {
    let mut m = Model::new();
    let env = ready_env();
    assert_eq!(
        pos_name(&m.tree(&env), "from"),
        None,
        "the boat has no name"
    );
    m.act(&env, "to", named(49.99, -3.4, Some("Cowes")));
    m.act(&env, "from", named(50.1, -5.1, Some("Falmouth")));
    let t = m.tree(&env);
    assert_eq!(pos_name(&t, "to").as_deref(), Some("Cowes"));
    assert_eq!(pos_name(&t, "from").as_deref(), Some("Falmouth"));
    // a stop's place and a gate's two ends
    m.act(&env, "addStop", UiAction::Press);
    m.act(&env, "stop0-kind", UiAction::SetChoice(3));
    m.act(&env, "stop0-at", named(50.0, -4.4, Some("Pier A")));
    m.act(&env, "stop0-b", named(50.0, -4.3, None));
    let t = m.tree(&env);
    assert_eq!(pos_name(&t, "stop0-at").as_deref(), Some("Pier A"));
    assert_eq!(pos_name(&t, "stop0-b"), None);
    // a later pick of a bare point takes the name off
    m.act(&env, "to", named(49.9, -3.3, None));
    assert_eq!(pos_name(&m.tree(&env), "to"), None);
}

#[test]
fn the_names_go_into_the_request_and_so_into_the_draft() {
    let mut m = Model::new();
    let env = ready_env();
    m.act(&env, "to", named(49.99, -3.4, Some("Cowes")));
    m.act(&env, "addStop", UiAction::Press);
    m.act(&env, "stop0-kind", UiAction::SetChoice(1));
    m.act(&env, "stop0-at", named(50.0, -4.4, Some("Yarmouth")));
    m.act(&env, "addStop", UiAction::Press);
    m.act(&env, "stop1-at", named(50.0, -4.0, None));
    match request_compute(m.plan(), &env) {
        ComputeRequest::Ready(spec) => {
            assert_eq!(spec.end_name.as_deref(), Some("Cowes"));
            assert!(matches!(
                &spec.waypoints[0],
                WaypointSpec::Stop { name: Some(n), .. } if n == "Yarmouth"
            ));
            assert!(matches!(
                &spec.waypoints[1],
                WaypointSpec::Via { name: None, .. }
            ));
        }
        other => panic!("{other:?}"),
    }
}

#[test]
fn the_panel_says_same_as_the_chart_only_for_the_charts_forecast() {
    let mut m = Model::new();
    let mut shown = fc("gfs", "GFS", 3);
    shown.on_chart = true;
    let env = env_fc(vec![shown, fc("icon", "ICON", 6)]);
    set_to(&mut m, &env);
    assert_eq!(status_text(&m.tree(&env), "onChart"), "Same as the chart");
    // a pick of another forecast wins, and the line goes
    m.act(&env, "wind", UiAction::SetChoice(1));
    assert_eq!(wind_field(&m, &env).as_deref(), Some("icon"));
    assert!(find(&m.tree(&env), "onChart").is_none());
}

#[test]
fn nothing_on_the_chart_says_nothing() {
    let mut m = Model::new();
    let env = env_fc(vec![fc("gfs", "GFS", 3), fc("icon", "ICON", 6)]);
    set_to(&mut m, &env);
    assert!(find(&m.tree(&env), "onChart").is_none());
}

#[test]
fn with_no_start_yet_nothing_is_said_about_the_wind() {
    let m = Model::new();
    let env = env_with(ready_env().boats, Vec::new(), None);
    assert!(find(&m.tree(&env), "wx").is_none());
}
