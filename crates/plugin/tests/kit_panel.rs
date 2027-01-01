// SPDX-License-Identifier: GPL-3.0-or-later
//! B4 wiring under the Dhruva test kit, with the wasm component: the plan
//! panel at start, the run and result panels and layers, Save as route,
//! the picked polar kept in storage, the last result across a restart.
//! The trees themselves are checked natively in `panel.rs`.
//!
//! Needs the wasm: `scripts/build-plugin.sh` first.

mod common;

use common::*;
use dhruva_plugin_testkit::protocol::PickedPlace;
use dhruva_plugin_testkit::protocol::{
    Cell, ColourRole, Geometry, ProposedData, UiKind, UiNode, Value,
};
use dhruva_plugin_testkit::{FixData, Kit, KitBuilder, LatLon, Permission, UiAction};
use routing_plugin::keep::{Files, MemFiles};
use routing_plugin::routes::{Found, Routes};
use std::path::{Path, PathBuf};

const ALL: &[Permission] = &[
    Permission::FieldsRead,
    Permission::ChartQuery,
    Permission::RoutesRead,
    Permission::Position,
    Permission::Propose,
    Permission::Files,
];
const ME: &str = "org.dhruva.routing";
const RUN_MS: i64 = T0 - 6 * 3_600_000;

fn warnings(kit: &Kit) -> Vec<String> {
    kit.warnings()
}

fn wasm_path(name: &str) -> PathBuf {
    let target = std::env::var_os("CARGO_TARGET_DIR")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../target"));
    target.join(format!("plugins/{name}.wasm"))
}

/// The wall clock the component sees (the kit gives it the host's clock).
fn wall_ms() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_millis() as i64
}

/// A real (not simulated) fix of the boat, `age_ms` old by the wall clock.
fn real_fix(age_ms: i64) -> FixData {
    FixData {
        at: LatLon {
            lat_deg: 50.0,
            lon_deg: -5.0,
        },
        cog_deg: None,
        sog_kn: None,
        accuracy_m: Some(5.0),
        utc_ms: wall_ms() - age_ms,
        simulated: false,
    }
}

/// The boat for most tests: a simulated fix at T0. It is always fresh and
/// brings its own clock, so a slow runner or today's date changes nothing.
fn sim_fix() -> FixData {
    let mut f = real_fix(0);
    f.simulated = true;
    f.utc_ms = T0;
    f
}

/// A data folder outside /tmp (RAM), removed at the end.
struct Dir(PathBuf);

impl Drop for Dir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn dir(name: &str) -> Dir {
    let home = std::env::var_os("HOME").map(PathBuf::from).unwrap();
    let d = home
        .join(".cache/dhruva-scratch/routing-plugin-data")
        .join(format!("{name}-{}", std::process::id()));
    std::fs::create_dir_all(&d).unwrap();
    std::fs::write(
        d.join("uniform-w.wgrid"),
        read("testdata/wgrid/uniform-w.wgrid"),
    )
    .unwrap();
    Dir(d)
}

fn builder(d: &Path) -> KitBuilder {
    let wasm = Kit::read_wasm(&wasm_path("routing-probe"))
        .unwrap_or_else(|e| panic!("{e} (run scripts/build-plugin.sh first)"));
    Kit::builder(wasm)
        .plugin_id(ME)
        .permissions(ALL)
        .data_dir(d)
        .fix_data(sim_fix())
        .memory_bytes(256 * 1024 * 1024)
        .call_timeout(std::time::Duration::from_secs(600))
}

fn text(v: Value) -> String {
    match v {
        Value::Text(t) => t,
        other => panic!("not a text: {other:?}"),
    }
}

fn seed(kit: &mut Kit) -> String {
    text(
        kit.command(
            "test-seed",
            &[
                ("wgrid", Value::Text("uniform-w.wgrid".into())),
                ("dataset", Value::Text("gfs-00".into())),
                ("run_time_ms", Value::Text(RUN_MS.to_string())),
            ],
        )
        .unwrap(),
    )
}

/// The id without what makes it new for each route found.
fn base(id: &str) -> &str {
    id.split('#').next().unwrap_or(id)
}

fn find<'a>(n: &'a UiNode, id: &str) -> Option<&'a UiNode> {
    if base(&n.id) == id {
        return Some(n);
    }
    n.children.iter().find_map(|c| find(c, id))
}

fn panel(kit: &Kit) -> UiNode {
    kit.panel("routing").expect("the panel is set")
}

fn ids(kit: &Kit) -> Vec<String> {
    panel(kit).children.iter().map(|c| c.id.clone()).collect()
}

fn texts(kit: &Kit) -> Vec<String> {
    fn walk(n: &UiNode, out: &mut Vec<String>) {
        match &n.kind {
            UiKind::Text { text, .. } | UiKind::Status { text, .. } => out.push(text.clone()),
            UiKind::Button { label, .. } => out.push(label.clone()),
            _ => {}
        }
        n.children.iter().for_each(|c| walk(c, out));
    }
    let mut v = Vec::new();
    walk(&panel(kit), &mut v);
    v
}

fn press(kit: &mut Kit, id: &str) {
    kit.ui("routing", id, UiAction::Press).unwrap();
}

/// Picks a row of a list.
fn pick(kit: &mut Kit, id: &str, row: &str) {
    kit.ui("routing", id, UiAction::PickRow(row.into()))
        .unwrap();
}

/// Picks a polar file on the boat page, and goes back to the plan.
fn pick_polar(kit: &mut Kit) {
    pick(kit, "settings", "boat");
    press(kit, "open");
    press(kit, "back");
}

fn leave_at(kit: &mut Kit, ms: i64) {
    pick(kit, "settings", "leave");
    kit.ui("routing", "when", UiAction::SetDateTime(ms))
        .unwrap();
    press(kit, "back");
}

/// A row's detail on the plan, a time as `<ms>`.
fn line(kit: &Kit, row: &str) -> Option<String> {
    let t = panel(kit);
    let UiKind::Rows { rows, .. } = &find(&t, "settings")?.kind else {
        panic!("not rows");
    };
    let r = rows.iter().find(|r| r.id == row)?;
    let cells = r.detail.iter().map(|c| match c {
        Cell::Text(t) => t.clone(),
        Cell::Time(t) => format!("<{t}>"),
        Cell::Age(a) => format!("<age {}>", a.since_ms),
        other => panic!("{other:?}"),
    });
    Some(cells.collect::<Vec<_>>().join(", "))
}

fn set_to(kit: &mut Kit) {
    kit.ui(
        "routing",
        "to",
        UiAction::SetPosition(PickedPlace {
            at: LatLon {
                lat_deg: 49.989615385,
                lon_deg: -3.445548393,
            },
            name: None,
        }),
    )
    .unwrap();
}

/// A boat picked, a forecast seeded, a place to go.
fn ready(d: &Dir) -> Kit {
    ready_with(d, "{}")
}

/// The app started again: the field store starts empty, and the publisher
/// publishes again.
fn restarted(d: &Dir) -> Kit {
    let mut kit = builder(&d.0).start().unwrap();
    seed(&mut kit);
    kit.fields_changed().unwrap();
    kit
}

/// The same, with the settings page's values.
fn ready_with(d: &Dir, settings: &str) -> Kit {
    let polar = read("testdata/polars/cruiser-35ft.pol");
    let mut kit = builder(&d.0)
        .settings_json(settings)
        .picked_file("cruiser-35ft.pol", polar)
        .start()
        .unwrap();
    seed(&mut kit);
    pick_polar(&mut kit);
    set_to(&mut kit);
    kit
}

fn spec(polar: &str) -> String {
    format!(
        r#"{{"start":{{"lat_deg":50.0,"lon_deg":-5.0}},
            "end":{{"lat_deg":49.989615385,"lon_deg":-3.445548393}},
            "departure_ms":{T0},"boat":{{"file":"{polar}"}},"delta_time_s":3600,
            "waypoints":[{{"kind":"stop","at":{{"lat_deg":50.0,"lon_deg":-4.4}},
                           "name":"Cowes","stay_h":12.0}}]}}"#
    )
}

fn batch_of(spec: &str) -> String {
    format!(r#"{{"runs":[{spec}]}}"#)
}

fn run_job(kit: &mut Kit, job: u64) -> routing_plugin::job::Summary {
    let polar = kit_polar(kit);
    kit.job(
        job,
        "compute",
        &[("spec", Value::Text(batch_of(&spec(&polar))))],
    )
    .unwrap();
    summary(kit)
}

/// The last run's whole summary (the job itself answers with one line).
fn summary(kit: &mut Kit) -> routing_plugin::job::Summary {
    serde_json::from_str(&text(kit.command("test-summary", &[]).unwrap())).unwrap()
}

/// The large figures' titles.
fn figure_titles(kit: &Kit) -> Vec<String> {
    let p = panel(kit);
    match &find(&p, "figures").expect("a result").kind {
        UiKind::Rows { rows, .. } => rows.iter().map(|r| r.title.clone()).collect(),
        other => panic!("{other:?}"),
    }
}

/// The kept copy's name, from the folder.
fn kit_polar(kit: &Kit) -> String {
    let p = kit.data_path().unwrap().join("polars");
    let mut v: Vec<_> = std::fs::read_dir(p)
        .expect("a kept polar")
        .map(|e| e.unwrap().file_name().to_string_lossy().to_string())
        .collect();
    v.sort();
    format!("polars/{}", v[0])
}

#[test]
fn at_the_start_the_plan_is_set_and_the_layers_are_offered() {
    let d = dir("kp-init");
    let kit = builder(&d.0).start().unwrap();
    assert_eq!(ids(&kit), ["from", "to", "line", "settings", "find"]);
    let layers: Vec<_> = kit.offers().layers.iter().map(|l| l.id.as_str()).collect();
    assert_eq!(layers, ["route", "limits"]);
    assert!(kit.problems().is_empty(), "{:?}", kit.problems());
}

#[test]
fn the_picked_polar_is_copied_into_storage_and_the_panel_names_it() {
    let d = dir("kp-pick");
    let kit = ready(&d);
    let kept = kit.data_path().unwrap().join("polars/cruiser-35ft.pol");
    assert_eq!(
        std::fs::read(kept).unwrap(),
        read("testdata/polars/cruiser-35ft.pol")
    );
    assert_eq!(line(&kit, "boat").as_deref(), Some("cruiser-35ft.pol"));
    assert!(kit.problems().is_empty(), "{:?}", kit.problems());
}

#[test]
fn a_file_that_is_not_a_polar_is_refused_in_a_few_words() {
    let d = dir("kp-badpolar");
    let mut kit = builder(&d.0)
        .picked_file("notes.txt", b"hello".to_vec())
        .start()
        .unwrap();
    pick(&mut kit, "settings", "boat");
    press(&mut kit, "open");
    assert!(
        texts(&kit).contains(&"Not a polar file".to_string()),
        "{:?}",
        texts(&kit)
    );
    assert!(!kit.data_path().unwrap().join("polars").exists());
}

#[test]
fn the_compute_press_starts_the_job_and_the_panel_shows_the_result() {
    let d = dir("kp-compute");
    let mut kit = ready(&d);
    // The leave time is set here, so the test depends on neither the
    // kit's clock nor the wall clock.
    leave_at(&mut kit, T0);
    press(&mut kit, "find");
    let started = kit.started_jobs();
    assert_eq!(started.len(), 1, "{started:?}");
    assert_eq!(started[0].name, "compute");
    assert!(started[0].args.iter().any(|(k, _)| k == "spec"));
    // what it answers is what its chip on the chart says
    let line = text(started[0].result.clone().expect("the job ran to its end"));
    assert!(
        line.starts_with("Route found, ") && line.ends_with(" nm"),
        "{line}"
    );
    let s = summary(&mut kit);
    assert_eq!(s.status, "reached", "{}", s.message);
    // the run state was shown on the way (progress went to this job)
    assert!(
        kit.progress().iter().any(|(j, _, _)| *j == started[0].job),
        "{:?}",
        kit.progress()
    );
    // and the panel now shows the result
    assert_eq!(figure_titles(&kit), ["Arrive about", "Time", "Distance"]);
    assert!(!texts(&kit).contains(&"Needs host support".to_string()));
    assert!(kit.layer("route").is_some());
    assert!(kit.problems().is_empty(), "{:?}", kit.problems());
}

#[test]
fn a_blocked_compute_press_starts_nothing() {
    let d = dir("kp-blocked");
    let mut kit = builder(&d.0).start().unwrap();
    press(&mut kit, "find");
    assert!(kit.started_jobs().is_empty());
    // the button is greyed out with its reason; nothing warns after a press
    assert_eq!(
        find(&panel(&kit), "find").unwrap().off.as_deref(),
        Some("Pick where to go")
    );
    assert!(!texts(&kit).contains(&"Pick where to go".to_string()));
}

#[test]
fn a_run_sets_the_run_panel_the_isochrones_then_the_result_and_the_route() {
    let d = dir("kp-run");
    let mut kit = ready(&d);
    let s = run_job(&mut kit, 3);
    assert_eq!(s.status, "reached", "{}", s.message);
    // the route: primary, one line when depths are known, over its
    // isochrones
    let route = kit.layer("route").expect("the route");
    assert!(route.features.iter().all(|f| matches!(
        f.role,
        ColourRole::Primary | ColourRole::Caution | ColourRole::Muted
    )));
    assert!(isochrone_lines(&kit) > 0);
    // the route's own places are marked (the run had a stop at Cowes)
    assert_eq!(marks(&kit), ["From", "To", "Cowes"]);
    // the panel now shows the result
    assert_eq!(figure_titles(&kit), ["Arrive about", "Time", "Distance"]);
    assert!(texts(&kit).contains(&"Save as route".to_string()));
    assert_eq!(warnings(&kit), Vec::<String>::new());
    assert!(kit.problems().is_empty(), "{:?}", kit.problems());
    assert!(kit.faults().is_empty());
}

/// The panel's time hints, by name.
fn time_hints(kit: &Kit) -> Vec<(String, String)> {
    let mut hints = panel(kit).hints.clone();
    hints.retain(|(k, _)| k.starts_with("time-"));
    hints
}

#[test]
fn the_app_takes_the_picked_routes_times_and_loses_them_with_the_route() {
    let d = dir("kp-times");
    let mut kit = ready(&d);
    assert_eq!(time_hints(&kit), []);
    let s = run_job(&mut kit, 14);
    let route = &s.route;
    let want = [
        ("time-from", route.first().unwrap().time_ms.to_string()),
        ("time-to", route.last().unwrap().time_ms.to_string()),
        ("time-at", "route".to_string()),
    ]
    .map(|(k, v)| (k.to_string(), v));
    assert_eq!(time_hints(&kit), want);
    assert_eq!(warnings(&kit), Vec::<String>::new());
    assert!(kit.problems().is_empty(), "{:?}", kit.problems());
    press(&mut kit, "clear");
    assert_eq!(time_hints(&kit), []);
}

#[test]
fn unknown_depth_legs_are_dashed_in_caution_on_the_chart() {
    let d = dir("kp-dash");
    let mut kit = ready(&d);
    run_job(&mut kit, 4);
    let route = kit.layer("route").unwrap();
    // no charts in this kit: every leg is of unknown depth
    assert!(
        route
            .features
            .iter()
            .any(|f| matches!(f.role, ColourRole::Caution)
                && matches!(&f.geometry, Geometry::Polyline { style, .. }
            if matches!(style, dhruva_plugin_testkit::protocol::LineStyle::Dash)))
    );
}

#[test]
fn save_as_route_proposes_a_named_draft_with_etas_and_activates_nothing() {
    let d = dir("kp-save");
    let mut kit = ready(&d);
    run_job(&mut kit, 5);
    assert!(kit.drafts().is_empty());
    press(&mut kit, "save");
    let drafts = kit.drafts();
    assert_eq!(drafts.len(), 1);
    match &drafts[0].proposal.data {
        ProposedData::NewNamedRoute(r) => {
            assert!(
                r.name.starts_with("To ") && r.name.ends_with(" UTC"),
                "{}",
                r.name
            );
            let names: Vec<_> = r.points.iter().filter_map(|p| p.name.as_deref()).collect();
            assert!(names.contains(&"Cowes, stop 12 h"), "{names:?}");
            assert_eq!(r.points[0].eta_ms, Some(T0));
            assert!(r.points.iter().all(|p| p.eta_ms.is_some()));
        }
        other => panic!("{other:?}"),
    }
    assert!(
        drafts[0]
            .proposal
            .note
            .as_deref()
            .unwrap()
            .contains(" min · ")
    );
    assert!(texts(&kit).contains(&"Waiting for your yes".to_string()));
    // pressing again does not propose again
    press(&mut kit, "save");
    assert_eq!(kit.drafts().len(), 1);
    assert!(kit.problems().is_empty(), "{:?}", kit.problems());
}

#[test]
fn a_mark_to_round_draws_its_circle_as_soon_as_it_is_set() {
    let d = dir("kp-limits");
    let mut kit = builder(&d.0).start().unwrap();
    kit.ui(
        "routing",
        "addStop",
        UiAction::SetPosition(PickedPlace {
            at: LatLon {
                lat_deg: 50.0,
                lon_deg: -4.2,
            },
            name: None,
        }),
    )
    .unwrap();
    press(&mut kit, "back");
    assert_eq!(marks(&kit), ["Point 1"]);
    pick(&mut kit, "stops", "stop0");
    pick(&mut kit, "kind", "port");
    let l = kit.layer("limits").expect("the circle");
    assert!(matches!(l.features[0].geometry, Geometry::Polygon { .. }));
    assert!(kit.problems().is_empty(), "{:?}", kit.problems());
}

#[test]
fn the_last_result_and_the_boats_survive_a_restart() {
    let d = dir("kp-restart");
    {
        let mut kit = ready(&d);
        run_job(&mut kit, 6);
        press(&mut kit, "save");
    }
    let kit = builder(&d.0).start().unwrap();
    let t = texts(&kit);
    assert_eq!(figure_titles(&kit), ["Arrive about", "Time", "Distance"]);
    assert!(
        t.contains(&"Save as route".to_string()),
        "the draft went with the restart: {t:?}"
    );
    assert!(
        kit.layer("route").is_some(),
        "the route is back on the chart"
    );
    // and the boat is still chosen once the person goes back to the plan
    let mut kit = kit;
    press(&mut kit, "edit");
    assert_eq!(line(&kit, "boat").as_deref(), Some("cruiser-35ft.pol"));
}

#[test]
fn clear_takes_the_run_off_the_chart_and_forgets_it() {
    let d = dir("kp-clear");
    let mut kit = ready(&d);
    run_job(&mut kit, 7);
    press(&mut kit, "clear");
    assert!(kit.layer("route").is_none() || kit.layer("route").unwrap().features.is_empty());
    assert!(!kit.data_path().unwrap().join("last.json").exists());
    assert!(ids(&kit).contains(&"find".to_string()));
    let kit2 = builder(&d.0).start().unwrap();
    assert!(
        ids(&kit2).contains(&"find".to_string()),
        "nothing comes back"
    );
}

#[test]
fn a_run_mark_left_behind_says_the_app_was_in_the_background() {
    let d = dir("kp-bg");
    std::fs::write(d.0.join("running"), b"1").unwrap();
    let kit = builder(&d.0).start().unwrap();
    assert!(
        texts(&kit).contains(&"Stopped when you left Dhruva".to_string()),
        "{:?}",
        texts(&kit)
    );
    assert!(ids(&kit).contains(&"find".to_string()), "{:?}", ids(&kit));
    // told once
    assert!(!d.0.join("running").exists());
    let kit2 = builder(&d.0).start().unwrap();
    assert!(ids(&kit2).contains(&"find".to_string()));
}

#[test]
fn a_cancelled_run_is_a_status_with_compute_again_and_clear() {
    let d = dir("kp-cancel");
    let mut kit = ready(&d);
    kit.cancel_job(8);
    let polar = kit_polar(&kit);
    let v = kit
        .job(
            8,
            "compute",
            &[("spec", Value::Text(batch_of(&spec(&polar))))],
        )
        .unwrap();
    assert_eq!(text(v), "Cancelled");
    assert_eq!(summary(&mut kit).status, "cancelled");
    let t = texts(&kit);
    assert!(t.contains(&"Cancelled".to_string()), "{t:?}");
    assert!(ids(&kit).contains(&"find".to_string()), "{:?}", ids(&kit));
    assert!(kit.problems().is_empty(), "{:?}", kit.problems());
}

fn from_at(kit: &Kit) -> Option<(f64, f64)> {
    match &find(&panel(kit), "from").unwrap().kind {
        UiKind::Position { at, .. } => at.map(|a| (a.lat_deg, a.lon_deg)),
        other => panic!("{other:?}"),
    }
}

/// The moment the leaving-time control holds while Now is picked: the
/// plugin's clock.
fn now_on_page(kit: &mut Kit) -> i64 {
    pick(kit, "settings", "leave");
    let ms = match &find(&panel(kit), "when").unwrap().kind {
        UiKind::DateTime { utc_ms, .. } => *utc_ms,
        other => panic!("{other:?}"),
    };
    press(kit, "back");
    ms
}

/// The clock moves while a test runs.
fn assert_near(got: i64, want: i64) {
    assert!((got - want).abs() < 10_000, "{got} is not about {want}");
}

#[test]
fn a_fresh_real_fix_is_the_start_and_leave_defaults_to_the_wall_clock() {
    // The plugin starts with an old fix, and the fresh one comes after that: a
    // start on a busy machine can take longer than a fix stays fresh.
    let d = dir("kp-fresh");
    let mut kit = builder(&d.0).fix_data(real_fix(120_000)).start().unwrap();
    assert_eq!(from_at(&kit), None);
    kit.clock().set_utc_ms(wall_ms() - 10_000);
    kit.push_fix(50.0, -5.0).unwrap();
    // any press draws the panel again
    assert_near(now_on_page(&mut kit), wall_ms());
    assert_eq!(from_at(&kit), Some((50.0, -5.0)));
    assert_eq!(line(&kit, "leave").as_deref(), Some("Now"));
    assert_near(now_on_page(&mut kit), wall_ms());
    assert!(!texts(&kit).contains(&"No GPS fix".to_string()));
}

#[test]
fn a_lost_gps_is_not_the_start_and_the_panel_says_so() {
    let d = dir("kp-lost");
    let mut kit = builder(&d.0).fix_data(real_fix(120_000)).start().unwrap();
    assert_eq!(from_at(&kit), None, "an old fix is not the boat");
    assert!(
        texts(&kit).contains(&"No GPS fix".to_string()),
        "{:?}",
        texts(&kit)
    );
    // and the leave time is now, not the old fix's time
    assert_eq!(line(&kit, "leave").as_deref(), Some("Now"));
    assert_near(now_on_page(&mut kit), wall_ms());
}

#[test]
fn a_simulated_fix_brings_its_own_clock() {
    let d = dir("kp-sim");
    let mut f = real_fix(0);
    f.simulated = true;
    f.utc_ms = T0 + 5 * 3_600_000;
    let mut kit = builder(&d.0).fix_data(f).start().unwrap();
    assert_eq!(from_at(&kit), Some((50.0, -5.0)));
    assert_near(now_on_page(&mut kit), T0 + 5 * 3_600_000);
    assert!(!texts(&kit).contains(&"No GPS fix".to_string()));
}

/// A started app with a destination, restarted with a GPS fix too old to
/// be the boat: what it draws before the first fix comes.
fn restarted_without_a_boat(d: &Dir) -> Kit {
    {
        let mut kit = builder(&d.0).start().unwrap();
        pick(&mut kit, "settings", "boat");
        pick(&mut kit, "boats", "motor");
        press(&mut kit, "back");
        set_to(&mut kit);
    }
    let kit = builder(&d.0).fix_data(real_fix(120_000)).start().unwrap();
    assert_eq!(from_at(&kit), None);
    assert!(find(&panel(&kit), "find").unwrap().off.is_some());
    assert!(texts(&kit).contains(&"No GPS fix".to_string()));
    kit
}

#[test]
fn the_first_good_fix_draws_the_boat_and_find_route_with_no_press() {
    let d = dir("kp-firstfix");
    let mut kit = restarted_without_a_boat(&d);
    kit.clock().set_utc_ms(wall_ms() - 10_000);
    kit.push_fix(50.0, -5.0).unwrap();
    assert_eq!(from_at(&kit), Some((50.0, -5.0)));
    assert!(!texts(&kit).contains(&"No GPS fix".to_string()));
    let find_route = find(&panel(&kit), "find").unwrap().off.clone();
    assert_eq!(find_route, None);
    // fixes come every second: with the boat there, none draws the panel
    kit.push_fix(50.01, -5.0).unwrap();
    assert_eq!(from_at(&kit), Some((50.0, -5.0)), "not drawn again");
    assert!(kit.problems().is_empty(), "{:?}", kit.problems());
}

/// The request the last Compute press sent to the job.
fn started_spec(kit: &Kit) -> serde_json::Value {
    let started = kit.started_jobs();
    let (_, v) = started
        .last()
        .expect("a job was started")
        .args
        .iter()
        .find(|(k, _)| k == "spec")
        .expect("a spec");
    serde_json::from_str::<serde_json::Value>(&text(v.clone())).unwrap()["runs"][0].clone()
}

#[test]
fn the_old_settings_pages_values_go_into_the_job_request() {
    let d = dir("kp-settings");
    let mut kit = ready_with(
        &d,
        r#"{"currents":true,"waves":true,"min_depth_m":3.5,
            "clearance_nm":0.5,"avoid_unknown":true}"#,
    );
    leave_at(&mut kit, T0);
    press(&mut kit, "find");
    let s = started_spec(&kit);
    assert_eq!(s["currents"], true, "currents");
    assert_eq!(s["waves"], true, "waves");
    assert_eq!(s["min_depth_m"], 3.5, "min depth");
    assert_eq!(s["clearance_m"], 926.0, "clearance");
    assert_eq!(s["avoid_unknown"], true, "avoid unknown");
}

#[test]
fn the_old_page_is_taken_over_once_and_the_usual_limits_are_sent() {
    let d = dir("kp-settings2");
    let mut kit = ready_with(&d, "{}");
    leave_at(&mut kit, T0);
    press(&mut kit, "find");
    let s = started_spec(&kit);
    assert_eq!(s["currents"], false);
    assert_eq!(s["avoid_unknown"], false);
    assert!(s["min_depth_m"].is_null(), "the chart's safety depth");
    let c = s["clearance_m"].as_f64().expect("a clearance");
    assert!((c - 185.2).abs() < 1e-9, "0.1 nm, got {c}");
}

#[test]
fn a_picked_marks_name_is_shown_and_goes_into_the_request_and_the_draft() {
    let d = dir("kp-name");
    let polar = read("testdata/polars/cruiser-35ft.pol");
    let mut kit = builder(&d.0)
        .picked_file("cruiser-35ft.pol", polar)
        .start()
        .unwrap();
    seed(&mut kit);
    pick_polar(&mut kit);
    kit.ui(
        "routing",
        "to",
        UiAction::SetPosition(PickedPlace {
            at: LatLon {
                lat_deg: 49.989615385,
                lon_deg: -3.445548393,
            },
            name: Some("Cowes".to_string()),
        }),
    )
    .unwrap();
    match &find(&panel(&kit), "to").unwrap().kind {
        UiKind::Position { name, at, .. } => {
            assert_eq!(name.as_deref(), Some("Cowes"));
            assert!(at.is_some());
        }
        other => panic!("{other:?}"),
    }
    leave_at(&mut kit, T0);
    press(&mut kit, "find");
    assert_eq!(started_spec(&kit)["end_name"], "Cowes");
    press(&mut kit, "save");
    match &kit.drafts()[0].proposal.data {
        ProposedData::NewNamedRoute(r) => {
            assert!(r.name.starts_with("To Cowes, "), "{}", r.name);
        }
        other => panic!("{other:?}"),
    }
}

#[test]
fn a_new_forecast_shows_at_once_when_the_list_of_fields_changes() {
    let d = dir("kp-fields");
    let mut kit = no_wind(&d);
    assert!(has(&kit, "fclack"), "{:?}", ids(&kit));
    // a forecast arrives (the panel is not asked to redraw by anything else)
    seed(&mut kit);
    assert!(has(&kit, "fclack"), "nothing redraws it by itself");
    kit.fields_changed().unwrap();
    assert!(!has(&kit, "fclack"));
    let wind = line(&kit, "wind").unwrap();
    assert!(wind.starts_with("GFS test "), "{wind}");
    assert!(kit.problems().is_empty(), "{:?}", kit.problems());
}

#[test]
fn setting_the_start_lists_the_forecasts_for_it_at_once() {
    let d = dir("kp-from");
    // an old fix is no boat position: the start is unknown until From is set
    let mut kit = builder(&d.0).fix_data(real_fix(3_600_000)).start().unwrap();
    seed(&mut kit);
    set_to(&mut kit);
    // the seeded forecast's own time, not the wall clock's
    leave_at(&mut kit, T0);
    assert!(!line(&kit, "wind").unwrap().starts_with("GFS test "));
    kit.ui(
        "routing",
        "from",
        UiAction::SetPosition(PickedPlace {
            at: LatLon {
                lat_deg: 49.99,
                lon_deg: -3.4,
            },
            name: None,
        }),
    )
    .unwrap();
    let wind = line(&kit, "wind").unwrap();
    assert!(wind.starts_with("GFS test "), "{wind}");
}

#[test]
fn when_to_leave_is_a_page_the_app_takes() {
    let d = dir("kp-leave");
    let mut kit = ready(&d);
    pick(&mut kit, "settings", "leave");
    for id in ["when", "caption", "done"] {
        assert!(find(&panel(&kit), id).is_some(), "{id}: {:?}", ids(&kit));
    }
    // and with a picked time, which changes the hints
    kit.ui("routing", "when", UiAction::SetDateTime(T0 + 3_600_000))
        .unwrap();
    assert!(kit.problems().is_empty(), "{:?}", kit.problems());
    assert_eq!(warnings(&kit), Vec::<String>::new());
}

#[test]
fn a_boat_picked_from_the_list_is_kept() {
    let d = dir("kp-typical");
    {
        let mut kit = builder(&d.0).start().unwrap();
        pick(&mut kit, "settings", "boat");
        pick(&mut kit, "boats", "motor");
        kit.ui("routing", "speed", UiAction::SetNumber(6.5))
            .unwrap();
        assert!(kit.problems().is_empty(), "{:?}", kit.problems());
        assert_eq!(warnings(&kit), Vec::<String>::new());
    }
    let kit = builder(&d.0).start().unwrap();
    assert_eq!(line(&kit, "boat").as_deref(), Some("Motor boat 6.5 kn"));
}

#[test]
fn a_boats_limits_are_kept_and_sent() {
    let d = dir("kp-boat-limits");
    {
        let mut kit = ready(&d);
        pick(&mut kit, "settings", "boat");
        kit.ui("routing", "mostWind", UiAction::SetNumber(25.0))
            .unwrap();
        kit.ui("routing", "highestWaves", UiAction::SetNumber(2.5))
            .unwrap();
        kit.ui("routing", "tackTime", UiAction::SetNumber(2.5))
            .unwrap();
        kit.ui("routing", "gybeTime", UiAction::SetNumber(6.0))
            .unwrap();
        assert!(kit.problems().is_empty(), "{:?}", kit.problems());
        assert_eq!(warnings(&kit), Vec::<String>::new());
    }
    let mut kit = ready(&d);
    leave_at(&mut kit, T0);
    press(&mut kit, "find");
    let s = started_spec(&kit);
    assert_eq!(s["max_wind_kn"], 25.0);
    assert_eq!(s["max_waves_m"], 2.5);
    assert_eq!((&s["tack_s"], &s["gybe_s"]), (&150.0.into(), &360.0.into()));
}

#[test]
fn the_wind_page_and_wind_by_hand_are_taken_by_the_app() {
    let d = dir("kp-hand");
    let mut kit = ready(&d);
    pick(&mut kit, "settings", "wind");
    pick(&mut kit, "winds", "hand");
    for id in ["hand_kn", "hand_from"] {
        assert!(find(&panel(&kit), id).is_some(), "{id}: {:?}", ids(&kit));
    }
    // and with a picked time, which changes the hints
    kit.ui("routing", "when", UiAction::SetDateTime(T0 + 3_600_000))
        .unwrap();
    assert!(kit.problems().is_empty(), "{:?}", kit.problems());
    assert_eq!(warnings(&kit), Vec::<String>::new());
    press(&mut kit, "back");
    leave_at(&mut kit, T0);
    press(&mut kit, "find");
    assert_eq!(started_spec(&kit)["wind"]["hand"]["tws_kn"], 12.0);
}

#[test]
fn limits_changed_on_their_page_are_kept_and_sent() {
    let d = dir("kp-limits-page");
    {
        let mut kit = ready(&d);
        pick(&mut kit, "settings", "limits");
        kit.ui("routing", "off", UiAction::SetNumber(0.5)).unwrap();
        kit.ui("routing", "unknown", UiAction::SetBool(true))
            .unwrap();
        assert!(kit.problems().is_empty(), "{:?}", kit.problems());
        assert_eq!(warnings(&kit), Vec::<String>::new());
    }
    let mut kit = ready(&d);
    leave_at(&mut kit, T0);
    press(&mut kit, "find");
    let s = started_spec(&kit);
    assert_eq!(s["clearance_m"], 926.0);
    assert_eq!(s["avoid_unknown"], true);
}

#[test]
fn every_page_is_taken_by_the_app_with_no_warning() {
    let d = dir("kp-pages");
    let mut kit = ready(&d);
    let fine = |kit: &Kit| {
        assert!(kit.problems().is_empty(), "{:?}", kit.problems());
        assert_eq!(warnings(kit), Vec::<String>::new());
    };
    kit.ui(
        "routing",
        "addStop",
        UiAction::SetPosition(PickedPlace {
            at: at(50.0, -4.2),
            name: None,
        }),
    )
    .unwrap();
    press(&mut kit, "back");
    fine(&kit);
    pick(&mut kit, "stops", "stop0");
    for k in ["stop", "port", "starboard", "gate"] {
        pick(&mut kit, "kind", k);
        fine(&kit);
    }
    press(&mut kit, "rm");
    for page in ["leave", "boat", "wind", "limits"] {
        pick(&mut kit, "settings", page);
        fine(&kit);
        press(&mut kit, "back");
    }
}

// ---------------------------------------------------- places on the chart

/// The names of the places marked on the chart, in order.
fn marks(kit: &Kit) -> Vec<String> {
    kit.layer("limits")
        .map(|l| {
            l.features
                .iter()
                .filter_map(|f| match &f.geometry {
                    Geometry::Point { label, .. } => label.clone(),
                    _ => None,
                })
                .collect()
        })
        .unwrap_or_default()
}

fn set_place(kit: &mut Kit, id: &str, lat_deg: f64, lon_deg: f64, name: Option<&str>) {
    kit.ui(
        "routing",
        id,
        UiAction::SetPosition(PickedPlace {
            at: at(lat_deg, lon_deg),
            name: name.map(str::to_string),
        }),
    )
    .unwrap();
}

#[test]
fn each_picked_place_is_marked_at_once() {
    let d = dir("kp-marks");
    let mut kit = builder(&d.0).start().unwrap();
    assert!(marks(&kit).is_empty());
    kit.press_place("route-here", at(49.99, -3.4), Some("Cowes"))
        .unwrap();
    assert_eq!(marks(&kit), ["To"]);
    set_place(&mut kit, "from", 50.0, -5.0, None);
    assert_eq!(marks(&kit), ["From", "To"]);
    set_place(&mut kit, "addStop", 50.0, -4.2, Some("Pier"));
    assert_eq!(marks(&kit), ["From", "To", "Pier"]);
    press(&mut kit, "rm");
    assert_eq!(marks(&kit), ["From", "To"]);
    press(&mut kit, "useboat");
    assert_eq!(marks(&kit), ["To"]);
    assert!(kit.problems().is_empty(), "{:?}", kit.problems());
}

#[test]
fn the_marks_follow_the_route_the_restart_and_clear() {
    let d = dir("kp-marks-run");
    {
        let mut kit = ready(&d);
        leave_at(&mut kit, T0);
        press(&mut kit, "find");
        // from the route's own places: it started at the boat
        assert_eq!(marks(&kit), ["From", "To"]);
    }
    let mut kit = builder(&d.0).start().unwrap();
    assert_eq!(marks(&kit), ["From", "To"]);
    // the plan is kept over a restart too
    press(&mut kit, "clear");
    assert_eq!(marks(&kit), ["To"]);
    assert!(kit.problems().is_empty(), "{:?}", kit.problems());
}

#[test]
fn clear_leaves_the_marks_of_the_plan() {
    let d = dir("kp-marks-clear");
    let mut kit = ready(&d);
    leave_at(&mut kit, T0);
    press(&mut kit, "find");
    press(&mut kit, "clear");
    assert_eq!(marks(&kit), ["To"]);
}

// ------------------------------------------------------- a tapped place

/// Land at 49.5–49.6 N, 3.1–2.9 W, on a detailed chart.
fn land_chart() -> String {
    let square = |s: f64, w: f64, n: f64, e: f64| {
        format!(
            r#"{{"type":"Polygon","coordinates":[[[{w},{s}],[{e},{s}],[{e},{n}],[{w},{n}],[{w},{s}]]]}}"#
        )
    };
    format!(
        r#"{{"type":"FeatureCollection","features":[
            {{"type":"Feature","geometry":{},"properties":{{"kind":"coverage","chart":"a","finest":2}}}},
            {{"type":"Feature","geometry":{},"properties":{{"kind":"land","chart":"a"}}}}]}}"#,
        square(48.0, -7.0, 52.0, -1.0),
        square(49.5, -3.1, 49.6, -2.9),
    )
}

fn at(lat_deg: f64, lon_deg: f64) -> LatLon {
    LatLon { lat_deg, lon_deg }
}

#[test]
fn route_here_fills_to_and_opens_the_panel() {
    let d = dir("kp-here");
    let mut kit = builder(&d.0).start().unwrap();
    kit.press_place("route-here", at(49.99, -3.4), Some("Cowes"))
        .unwrap();
    assert_eq!(kit.opened_panels(), ["routing"]);
    match &find(&panel(&kit), "to").unwrap().kind {
        UiKind::Position { name, at, .. } => {
            assert_eq!(name.as_deref(), Some("Cowes"));
            assert_eq!(at.map(|a| a.lat_deg), Some(49.99));
        }
        other => panic!("{other:?}"),
    }
    assert!(kit.problems().is_empty(), "{:?}", kit.problems());
    assert_eq!(warnings(&kit), Vec::<String>::new());
}

#[test]
fn a_place_on_land_is_said_when_picked() {
    let d = dir("kp-land");
    let mut kit = builder(&d.0).charts_geojson(&land_chart()).start().unwrap();
    let off = |kit: &Kit| find(&panel(kit), "find").unwrap().off.clone();
    kit.press_place("route-here", at(49.55, -3.0), None)
        .unwrap();
    assert_eq!(off(&kit).as_deref(), Some(""));
    assert!(find(&panel(&kit), "toLand").is_some());
    kit.press_place("route-here", at(49.99, -3.4), None)
        .unwrap();
    assert_ne!(off(&kit).as_deref(), Some(""));
    assert!(find(&panel(&kit), "toLand").is_none());
    // a stop on land too
    kit.ui(
        "routing",
        "addStop",
        UiAction::SetPosition(PickedPlace {
            at: at(49.55, -3.0),
            name: Some("Rock".into()),
        }),
    )
    .unwrap();
    press(&mut kit, "back");
    assert_eq!(off(&kit).as_deref(), Some(""));
    assert!(kit.problems().is_empty(), "{:?}", kit.problems());
}

/// Water 2 m deep at 49.3–49.4 N, 3.1–2.9 W, and the land of
/// [`land_chart`]. The chart's safety depth is 10 m.
fn shallow_chart() -> String {
    let shallows = r#"{"type":"Feature","geometry":{"type":"Polygon","coordinates":
        [[[-3.1,49.3],[-2.9,49.3],[-2.9,49.4],[-3.1,49.4],[-3.1,49.3]]]},
        "properties":{"kind":"depth-area","chart":"a","depth_m":2.0}}"#;
    let chart = land_chart();
    let end = chart.rfind(']').unwrap();
    format!("{},{shallows}{}", &chart[..end], &chart[end..])
}

/// The role of the mark whose label starts with `name`.
fn mark_role(kit: &Kit, name: &str) -> ColourRole {
    let layer = kit.layer("limits").expect("marks");
    let found = layer.features.iter().find(
        |f| matches!(&f.geometry, Geometry::Point { label: Some(l), .. } if l.starts_with(name)),
    );
    found.expect("the mark").role
}

#[test]
fn a_place_in_shallows_or_close_to_land_is_said_when_picked() {
    let d = dir("kp-shallow");
    let mut kit = builder(&d.0)
        .charts_geojson(&shallow_chart())
        .start()
        .unwrap();
    let off = |kit: &Kit| find(&panel(kit), "find").unwrap().off.clone();
    set_place(&mut kit, "to", 49.35, -3.0, None);
    assert_eq!(off(&kit).as_deref(), Some(""));
    assert_eq!(marks(&kit), ["To: too shallow"]);
    assert!(matches!(mark_role(&kit, "To"), ColourRole::Danger));
    // 100 m north of the land, inside the 0.1 nm kept off it
    set_place(&mut kit, "to", 49.6009, -3.0, None);
    assert_eq!(off(&kit).as_deref(), Some(""));
    assert_eq!(marks(&kit), ["To: too close to land"]);
    // a changed limit clears it at once
    pick(&mut kit, "settings", "limits");
    kit.ui("routing", "off", UiAction::SetNumber(0.0)).unwrap();
    press(&mut kit, "back");
    assert_eq!(marks(&kit), ["To"]);
    assert!(matches!(mark_role(&kit, "To"), ColourRole::Primary));
    assert!(find(&panel(&kit), "toLand").is_none());
    assert!(kit.problems().is_empty(), "{:?}", kit.problems());
}

#[test]
fn a_new_trip_clears_the_routes_at_find_route() {
    let d = dir("kp-newtrip");
    let mut kit = ready(&d);
    leave_at(&mut kit, T0);
    press(&mut kit, "find");
    let count = || {
        routing_plugin::routes::Routes::load(&Folder(&d.0))
            .all()
            .len()
    };
    assert_eq!(count(), 1);
    press(&mut kit, "edit");
    kit.ui(
        "routing",
        "to",
        UiAction::SetPosition(PickedPlace {
            at: at(49.9, -3.6),
            name: None,
        }),
    )
    .unwrap();
    assert!(find(&panel(&kit), "newtrip").is_some());
    assert_eq!(count(), 1, "nothing goes before the press");
    press(&mut kit, "find");
    assert_eq!(count(), 1, "the new trip's own");
    assert!(kit.problems().is_empty(), "{:?}", kit.problems());
}

/// A restart empties the field store here, as Delete in the publisher does.
#[test]
fn a_forecast_gone_from_the_store_is_gone_here_too() {
    let d = dir("kp-deleted");
    {
        let mut kit = ready(&d);
        kit.fields_changed().unwrap();
        leave_at(&mut kit, T0);
        assert!(line(&kit, "wind").is_some_and(|w| w.starts_with("GFS")));
    }
    // what an older version copied
    std::fs::create_dir_all(d.0.join("wind")).unwrap();
    std::fs::write(d.0.join("wind/0.bin"), b"old").unwrap();
    // one a cut write never listed
    std::fs::write(d.0.join("wind/1.bin"), b"old").unwrap();
    let list = br#"{"seq":1,"next":1,"files":["wind/0.bin"]}"#;
    std::fs::write(d.0.join("wind.json"), list).unwrap();

    let mut kit = builder(&d.0).start().unwrap();
    leave_at(&mut kit, T0);
    assert!(
        has(&kit, "fclack"),
        "{:?} {:?}",
        ids(&kit),
        find(&panel(&kit), "to")
    );
    assert_eq!(line(&kit, "wind"), None);
    assert!(!d.0.join("wind.json").exists());
    assert!(!d.0.join("wind/0.bin").exists());
    assert!(!d.0.join("wind/1.bin").exists());
}

#[test]
fn each_result_is_kept_as_a_route_of_the_trip_and_clear_takes_them_all() {
    let d = dir("kp-routes");
    let mut kit = ready(&d);
    let letters = || {
        let r = routing_plugin::routes::Routes::load(&Folder(&d.0));
        r.all().iter().map(|f| f.letter).collect::<String>()
    };
    run_job(&mut kit, 6);
    press(&mut kit, "edit");
    run_job(&mut kit, 7);
    assert_eq!(letters(), "AB");
    press(&mut kit, "clear");
    assert_eq!(letters(), "");
}

/// The plugin's folder, read from outside.
struct Folder<'a>(&'a std::path::Path);

impl routing_plugin::keep::Files for Folder<'_> {
    fn list(&self) -> Result<Vec<(String, u64)>, String> {
        Ok(Vec::new())
    }
    fn read(&self, name: &str) -> Result<Vec<u8>, String> {
        std::fs::read(self.0.join(name)).map_err(|e| e.to_string())
    }
    fn write(&self, _: &str, _: &[u8]) -> Result<(), String> {
        Err("read only".into())
    }
    fn remove(&self, _: &str) -> Result<(), String> {
        Err("read only".into())
    }
}

#[test]
fn routes_are_compared_picked_saved_and_removed_in_the_app() {
    let d = dir("kp-compare");
    let mut kit = ready(&d);
    leave_at(&mut kit, T0);
    press(&mut kit, "find");
    let folder = || routing_plugin::routes::Routes::load(&Folder(&d.0));
    let letters = || folder().all().iter().map(|f| f.letter).collect::<String>();
    let fine = |kit: &Kit| {
        assert!(kit.problems().is_empty(), "{:?}", kit.problems());
        assert_eq!(warnings(kit), Vec::<String>::new());
    };
    pick(&mut kit, "more", "compare");
    kit.ui("routing", "every", UiAction::SetChoice(0)).unwrap();
    fine(&kit);
    press(&mut kit, "findmore");
    fine(&kit);
    let n = letters().len();
    assert!(n > 1, "{}", letters());
    let job = kit.started_jobs().last().unwrap().clone();
    let said = text(job.result.expect("the job ran"));
    assert_eq!(said, format!("{} routes found", n - 1));
    // the route shown stays picked through a comparison
    assert_eq!(folder().picked().map(|f| f.letter), Some('A'));
    assert!(find(&panel(&kit), "routes").is_some(), "{:?}", ids(&kit));
    let drawn = kit.layer_replacements("route");
    pick(&mut kit, "routes", "A");
    assert_eq!(
        kit.layer_replacements("route"),
        drawn,
        "nothing changed, nothing sent"
    );
    pick(&mut kit, "routes", "B");
    assert_eq!(folder().picked().map(|f| f.letter), Some('B'));
    assert!(
        kit.layer_replacements("route") > drawn,
        "the chart shows the picked one"
    );
    press(&mut kit, "save");
    assert_eq!(kit.drafts().len(), 1);
    press(&mut kit, "save");
    assert_eq!(kit.drafts().len(), 1, "once");
    press(&mut kit, "details");
    assert!(find(&panel(&kit), "figures").is_some());
    fine(&kit);
    press(&mut kit, "removeB");
    assert!(!letters().contains('B'), "{}", letters());
    fine(&kit);
}

#[test]
fn a_job_sends_the_routes_once_for_each_route_it_makes() {
    let d = dir("kp-rate");
    let mut kit = ready(&d);
    leave_at(&mut kit, T0);
    press(&mut kit, "find");
    // with no search lines, the routes' own draws can be counted
    set_switch(&mut kit, false);
    pick(&mut kit, "more", "compare");
    kit.ui("routing", "every", UiAction::SetChoice(0)).unwrap();
    let before = kit.layer_replacements("route");
    press(&mut kit, "findmore");
    let said = text(
        kit.started_jobs()
            .last()
            .unwrap()
            .result
            .clone()
            .expect("the job ran"),
    );
    assert_ne!(said, "1 routes found", "{said}");
    // each route as it is found, the last with the finished picture
    let made: u32 = said.split(' ').next().unwrap().parse().unwrap();
    assert!(made > 1, "{said}");
    assert_eq!(kit.layer_replacements("route"), before + made);
}

#[test]
fn the_chart_button_opens_the_panel_and_goes_with_clear() {
    let d = dir("kp-button");
    let mut kit = ready(&d);
    assert!(kit.chart_buttons().is_empty());
    leave_at(&mut kit, T0);
    press(&mut kit, "find");
    let b = kit.chart_buttons();
    assert_eq!(b.len(), 1, "{b:?}");
    assert_eq!(b[0].id, "routes");
    assert_eq!(b[0].opens.as_deref(), Some("routing"));
    // still there after a restart
    drop(kit);
    let mut kit = builder(&d.0).start().unwrap();
    assert_eq!(kit.chart_buttons().len(), 1);
    press(&mut kit, "clear");
    assert!(kit.chart_buttons().is_empty());
    assert!(kit.layer("route").is_none());
    assert!(kit.problems().is_empty(), "{:?}", kit.problems());
}

#[test]
fn undo_brings_the_cleared_routes_back_also_after_a_restart() {
    let d = dir("kp-undo");
    let mut kit = ready(&d);
    run_job(&mut kit, 5);
    press(&mut kit, "clear");
    assert!(kit.layer("route").is_none());
    press(&mut kit, "undo");
    assert!(kit.layer("route").is_some());
    assert_eq!(kit.chart_buttons().len(), 1);
    assert!(find(&panel(&kit), "figures").is_some());
    assert!(kit.problems().is_empty(), "{:?}", kit.problems());
    drop(kit);
    let kit = builder(&d.0).start().unwrap();
    assert_eq!(kit.chart_buttons().len(), 1);
}

#[test]
fn from_to_and_the_stops_are_still_there_after_a_restart() {
    let d = dir("kp-plan");
    let mut kit = ready(&d);
    let place = |lat_deg, name: &str| {
        UiAction::SetPosition(PickedPlace {
            at: LatLon {
                lat_deg,
                lon_deg: -5.0,
            },
            name: Some(name.to_string()),
        })
    };
    kit.ui("routing", "from", place(50.1, "Start")).unwrap();
    kit.ui("routing", "to", place(50.3, "End")).unwrap();
    kit.ui("routing", "addStop", place(50.2, "Halfway"))
        .unwrap();
    press(&mut kit, "back");
    let before = format!("{:?}", panel(&kit));
    for name in ["Start", "Halfway", "End"] {
        assert!(before.contains(name), "{name}: {before}");
    }
    drop(kit);
    let kit = restarted(&d);
    assert_eq!(format!("{:?}", panel(&kit)), before);
}

/// A route found, then Change: the plan is where the person is.
fn changing(d: &Dir) -> Kit {
    let mut kit = ready(d);
    leave_at(&mut kit, T0);
    press(&mut kit, "find");
    assert!(find(&panel(&kit), "figures").is_some(), "{:?}", ids(&kit));
    press(&mut kit, "edit");
    kit
}

#[test]
fn a_stop_added_after_change_is_still_there_after_a_restart() {
    let d = dir("kp-change-stop");
    let mut kit = changing(&d);
    kit.ui(
        "routing",
        "addStop",
        UiAction::SetPosition(PickedPlace {
            at: at(50.0, -4.4),
            name: Some("Halfway".to_string()),
        }),
    )
    .unwrap();
    press(&mut kit, "back");
    let before = format!("{:?}", panel(&kit));
    assert!(before.contains("Halfway"), "{before}");
    drop(kit);
    let mut kit = restarted(&d);
    assert_eq!(format!("{:?}", panel(&kit)), before);
    // the found route is on the chart all the same
    assert_eq!(kit.chart_buttons().len(), 1);
    press(&mut kit, "find");
    let stop = started_spec(&kit)["waypoints"][0].clone();
    assert_eq!(stop["name"], "Halfway", "{stop}");
}

#[test]
fn after_change_and_a_restart_the_found_route_is_one_press_away() {
    let d = dir("kp-change-back");
    drop(changing(&d));
    let mut kit = builder(&d.0).start().unwrap();
    assert!(find(&panel(&kit), "backres").is_some(), "{:?}", ids(&kit));
    press(&mut kit, "backres");
    assert!(find(&panel(&kit), "figures").is_some(), "{:?}", ids(&kit));
}

#[test]
fn a_found_route_left_open_is_open_after_a_restart() {
    let d = dir("kp-open-route");
    let mut kit = ready(&d);
    leave_at(&mut kit, T0);
    press(&mut kit, "find");
    drop(kit);
    let kit = builder(&d.0).start().unwrap();
    assert!(find(&panel(&kit), "figures").is_some(), "{:?}", ids(&kit));
}

/// Design §7: a run cut short leaves the plan.
#[test]
fn a_cut_run_keeps_the_plan_for_run_again() {
    use routing_plugin::keep::{Files, MemFiles, mark_running, save_plan};
    use routing_plugin::panel::{Env, Model};
    let d = dir("kp-cut");
    drop(ready(&d));
    // what the plugin had written when it was stopped
    let mut env = Env::bare(T0);
    env.boat_fix = Some(routing_plugin::job::Pos {
        lat_deg: 50.0,
        lon_deg: -5.0,
    });
    let mut m = Model::new();
    let run: routing_plugin::job::RunSpec = serde_json::from_str(&uniform_w_spec("")).unwrap();
    let mem = MemFiles::new();
    mark_running(&mem);
    save_plan(&mem, &m.plan_to_keep(&env, &run));
    for name in mem.names() {
        std::fs::write(d.0.join(&name), mem.read(&name).unwrap()).unwrap();
    }
    let mut kit = restarted(&d);
    press(&mut kit, "find");
    assert_eq!(kit.started_jobs().len(), 1, "{:?}", texts(&kit));
}

#[test]
fn a_dismissed_draft_can_be_saved_again_and_an_approved_one_says_saved() {
    let d = dir("kp-answer");
    let mut kit = ready(&d);
    run_job(&mut kit, 5);
    press(&mut kit, "save");
    let first = kit.drafts()[0].id.clone();
    kit.reject_draft(&first).unwrap();
    assert!(texts(&kit).contains(&"Save as route".to_string()));
    press(&mut kit, "save");
    let second = kit.drafts()[1].id.clone();
    kit.approve_draft(&second).unwrap();
    assert!(
        texts(&kit).contains(&"Saved".to_string()),
        "{:?}",
        texts(&kit)
    );
    assert!(find(&panel(&kit), "save").unwrap().off.is_some());
    assert!(kit.problems().is_empty(), "{:?}", kit.problems());
    // the app undoes the save: Save is offered again, and saves
    kit.reject_draft(&second).unwrap();
    assert!(
        texts(&kit).contains(&"Save as route".to_string()),
        "{:?}",
        texts(&kit)
    );
    press(&mut kit, "save");
    let third = kit.drafts().last().unwrap().id.clone();
    assert_ne!(third, second);
    kit.approve_draft(&third).unwrap();
    assert!(kit.problems().is_empty(), "{:?}", kit.problems());
    // still saved after a restart
    drop(kit);
    let kit = builder(&d.0).start().unwrap();
    assert!(texts(&kit).contains(&"Saved".to_string()));
}

#[test]
fn after_a_restart_no_route_says_in_drafts() {
    let d = dir("kp-lost");
    {
        let mut kit = ready(&d);
        run_job(&mut kit, 6);
        press(&mut kit, "save");
        assert!(texts(&kit).contains(&"Waiting for your yes".to_string()));
    }
    let kit = builder(&d.0).start().unwrap();
    let t = texts(&kit);
    assert!(!t.contains(&"Waiting for your yes".to_string()), "{t:?}");
    assert!(t.contains(&"Save as route".to_string()), "{t:?}");
}

#[test]
fn change_finds_the_forecast_where_the_route_starts() {
    let d = dir("kp-change-away");
    // the boat is where there is no forecast
    let mut away = sim_fix();
    away.at = LatLon {
        lat_deg: 0.0,
        lon_deg: 100.0,
    };
    let polar = read("testdata/polars/cruiser-35ft.pol");
    let mut kit = builder(&d.0)
        .fix_data(away)
        .picked_file("cruiser-35ft.pol", polar)
        .start()
        .unwrap();
    let field = seed(&mut kit);
    pick_polar(&mut kit);
    set_to(&mut kit);
    // a run with that forecast, as the panel asks for one
    let with = format!(r#""wind":{{"field":"{field}"}},"departure_ms""#);
    let run = spec(&kit_polar(&kit)).replace(r#""departure_ms""#, &with);
    kit.job(1, "compute", &[("spec", Value::Text(batch_of(&run)))])
        .unwrap();
    press(&mut kit, "edit");
    let wind = line(&kit, "wind").unwrap();
    assert!(wind.starts_with("GFS test "), "{wind}");
}

// ------------------------------------------------------------- isochrones

/// The isochrone lines on the chart: faint lines with no id.
fn isochrone_lines(kit: &Kit) -> usize {
    let lines = |l: dhruva_plugin_testkit::protocol::LayerData| {
        l.features
            .iter()
            .filter(|f| matches!(f.role, ColourRole::Muted) && f.id.is_none())
            .filter(|f| matches!(f.geometry, Geometry::Polyline { .. }))
            .count()
    };
    kit.layer("route").map_or(0, lines)
}

/// The Isochrones switch on the panel, if it has one.
fn switch(kit: &Kit) -> Option<bool> {
    match &find(&panel(kit), "isochrones")?.kind {
        UiKind::Toggle { on, .. } => Some(*on),
        other => panic!("{other:?}"),
    }
}

fn set_switch(kit: &mut Kit, on: bool) {
    kit.ui("routing", "isochrones", UiAction::SetBool(on))
        .unwrap();
}

#[test]
fn the_switch_takes_the_isochrones_off_the_route_and_puts_them_back() {
    let d = dir("kp-iso");
    let mut kit = ready(&d);
    run_job(&mut kit, 1);
    assert_eq!(switch(&kit), Some(true));
    let (all, lines) = (kit.layer("route").unwrap(), isochrone_lines(&kit));
    assert!(lines > 5, "{lines}");
    assert_eq!(all.times.len(), all.features.len(), "timed, as the routes");
    set_switch(&mut kit, false);
    assert_eq!(switch(&kit), Some(false));
    assert_eq!(isochrone_lines(&kit), 0);
    let off = kit.layer("route").unwrap();
    assert_eq!(off.features[..], all.features[lines..], "only the routes");
    set_switch(&mut kit, true);
    assert_eq!(kit.layer("route").unwrap(), all);
    assert!(kit.problems().is_empty(), "{:?}", kit.problems());
}

#[test]
fn switched_off_before_a_run_it_stays_off() {
    let d = dir("kp-iso-off");
    let mut kit = ready(&d);
    set_switch(&mut kit, false);
    run_job(&mut kit, 1);
    assert_eq!(switch(&kit), Some(false));
    assert_eq!(isochrone_lines(&kit), 0);
    assert!(kit.layer("route").is_some());
}

#[test]
fn the_isochrones_and_the_switch_are_remembered_over_a_restart() {
    let d = dir("kp-iso-restart");
    let lines = {
        let mut kit = ready(&d);
        run_job(&mut kit, 1);
        let lines = isochrone_lines(&kit);
        set_switch(&mut kit, false);
        lines
    };
    let mut kit = builder(&d.0).start().unwrap();
    assert_eq!(switch(&kit), Some(false));
    assert_eq!(isochrone_lines(&kit), 0);
    set_switch(&mut kit, true);
    assert_eq!(isochrone_lines(&kit), lines);
    assert!(lines > 0);
    // Clear takes them away with the route
    press(&mut kit, "clear");
    assert!(kit.layer("route").is_none());
    assert!(!d.0.join("isochrones.json").exists());
}

// ------------------------------------------------- presses during a search

fn press_in_job(kit: &mut Kit, id: &str, action: UiAction) {
    kit.press_during_job("routing", id, action);
}

/// "Find route" on a tapped place, while the job runs.
fn route_here_in_job(kit: &mut Kit) {
    let place = PickedPlace {
        at: LatLon {
            lat_deg: 49.99,
            lon_deg: -3.6,
        },
        name: Some("Fowey".into()),
    };
    kit.press_during_job("chart-place", "route-here", UiAction::SetPosition(place));
}

/// The plan is up, with Fowey as where to go.
fn goes_to_fowey(kit: &Kit) {
    let p = panel(kit);
    match &find(&p, "to")
        .unwrap_or_else(|| panic!("{:?}", ids(kit)))
        .kind
    {
        UiKind::Position { name, .. } => assert_eq!(name.as_deref(), Some("Fowey")),
        other => panic!("{other:?}"),
    }
}

fn logged(kit: &Kit) -> Vec<String> {
    kit.logs().into_iter().map(|l| l.text).collect()
}

#[test]
fn the_switch_pressed_during_a_search_works_at_once_and_is_remembered() {
    let d = dir("kp-mid");
    let mut kit = ready(&d);
    press_in_job(&mut kit, "isochrones", UiAction::SetBool(false));
    run_job(&mut kit, 1);
    // taken by the job: the panel it drew says off, and no search line
    // was sent
    assert_eq!(switch(&kit), Some(false));
    assert_eq!(isochrone_lines(&kit), 0);
    assert_eq!(kit.layer_replacements("route"), 1, "only the picture");
    drop(kit);
    let kit = builder(&d.0).start().unwrap();
    assert_eq!(switch(&kit), Some(false));
}

#[test]
fn another_press_during_a_search_is_done_when_it_ends() {
    let d = dir("kp-late");
    let mut kit = ready(&d);
    route_here_in_job(&mut kit);
    // and in order: this Find route was on a page since left, and a job
    // cannot start one: nothing is said
    press_in_job(&mut kit, "find", UiAction::Press);
    let s = run_job(&mut kit, 1);
    assert_eq!(s.status, "reached", "{}", s.message);
    goes_to_fowey(&kit);
    assert_eq!(kit.opened_panels(), ["routing"]);
    assert!(kit.started_jobs().is_empty());
    let t = texts(&kit);
    assert!(
        !t.iter()
            .any(|l| l.contains("Could not") || l.contains("Already")),
        "{t:?}"
    );
    assert!(
        !logged(&kit).iter().any(|l| l.contains("Cannot")),
        "{:?}",
        logged(&kit)
    );
    assert!(kit.problems().is_empty(), "{:?}", kit.problems());
}

#[test]
fn a_press_is_not_lost_when_the_job_fails() {
    let d = dir("kp-late-fail");
    // no forecast: the job gives an error
    let mut kit = builder(&d.0).start().unwrap();
    route_here_in_job(&mut kit);
    let polar = "gone.pol";
    kit.job(
        1,
        "compute",
        &[("spec", Value::Text(batch_of(&spec(polar))))],
    )
    .unwrap_err();
    goes_to_fowey(&kit);
}

#[test]
fn the_switch_changes_nothing_in_the_result() {
    let d = dir("kp-same");
    let mut kit = ready(&d);
    let on = run_job(&mut kit, 1);
    set_switch(&mut kit, false);
    let off = run_job(&mut kit, 2);
    press_in_job(&mut kit, "isochrones", UiAction::SetBool(true));
    let pressed = run_job(&mut kit, 3);
    assert_eq!(switch(&kit), Some(true));
    assert!(!on.digest.is_empty());
    assert_eq!(on, off);
    assert_eq!(on, pressed);
}

#[test]
fn the_host_takes_a_panel_cut_to_fit_and_refuses_it_as_it_is() {
    let d = dir("kp-bounds");
    let mut kit = builder(&d.0).start().unwrap();
    let said = text(kit.command("test-bounds", &[]).unwrap());
    let (raw, cut) = said.split_once('|').unwrap();
    assert!(raw.starts_with("Err"), "{said}");
    assert!(cut.starts_with("Ok"), "{said}");
    assert!(find(&panel(&kit), "rows").is_some());
}

/// Routes whose list row had more cells than the host takes: nothing was
/// shown after a restart.
#[test]
fn kept_routes_with_every_note_draw_a_panel_after_a_restart() {
    let summary = routing_plugin::job::run_compute(&FakeHost::uniform_w(), &uniform_w_spec(""))
        .unwrap()
        .summary;
    let mut routes = Routes::default();
    for (i, boat) in ["Cruiser", "Other boat"].iter().enumerate() {
        let mut s = summary.clone();
        s.distance_nm += 10.0 * i as f64;
        s.over = Some(routing_plugin::job::Over {
            hours: 2.0,
            max_wind_kn: 40.0,
            max_waves_m: None,
            at: routing_plugin::job::Pos {
                lat_deg: 50.0,
                lon_deg: -5.0,
            },
            at_ms: T0,
        });
        for (code, at) in [
            ("night-departure", Some(s.departure_ms)),
            ("night-arrival", s.arrival_ms),
        ] {
            s.warnings.push(routing_plugin::job::WarningOut {
                code: code.into(),
                text: code.into(),
                leg: None,
                lat_deg: None,
                lon_deg: None,
                time_ms: at,
            });
        }
        let mut spec: routing_plugin::job::RunSpec =
            serde_json::from_str(&uniform_w_spec("")).unwrap();
        // other limits than the boat's now
        spec.tack_s = Some(600.0);
        let mut found = Found::of(spec, s, &Default::default(), T0);
        found.boat = boat.to_string();
        found.wind = format!("wind {i}");
        routes.add(found).unwrap();
    }
    let d = dir("kp-bounds-restart");
    let files = MemFiles::new();
    routes.save(&files).unwrap();
    for name in files.names() {
        std::fs::write(d.0.join(&name), files.read(&name).unwrap()).unwrap();
    }
    let kit = builder(&d.0).start().unwrap();
    let t = panel(&kit);
    let UiKind::Rows { rows, .. } = &find(&t, "routes").expect("the list").kind else {
        panic!("not rows");
    };
    assert_eq!(rows[0].detail.len(), 6);
    assert_eq!(kit.warnings(), Vec::<String>::new());
}

/// The app starts and the forecast is not listed yet; when it comes, under
/// another id, the plan has it again.
#[test]
fn a_forecast_listed_after_the_start_is_the_plans_again() {
    let d = dir("kp-late-wind");
    std::fs::write(
        d.0.join("plan.json"),
        format!(
            r#"{{"plan":{{"from":null,"to":{{"lat_deg":49.99,"lon_deg":-3.45}},
                "from_name":null,"to_name":null,"rows":[],"leave_ms":null,
                "wind":{{"Field":"gone"}},"hand_kn":12.0,"hand_from_deg":225.0}},
                "wind":{{"publisher":"{ME}","model":"GFS test","run_time_ms":{RUN_MS}}},
                "planning":true}}"#
        ),
    )
    .unwrap();
    let mut kit = builder(&d.0).start().unwrap();
    let wind = |kit: &Kit| line(kit, "wind").unwrap();
    assert_eq!(wind(&kit), "Forecast gone");
    seed(&mut kit);
    // any press draws the panel again, as the host's news of the fields does
    pick(&mut kit, "settings", "boat");
    press(&mut kit, "back");
    assert!(wind(&kit).starts_with("GFS test"), "{}", wind(&kit));
}

// ------------------------------------------------------ the route's wind

/// A forecast like `seed`'s: another dataset, run or model.
fn seed_as(
    kit: &mut Kit,
    dataset: &str,
    model: &str,
    run_ms: i64,
    replace: Option<&str>,
) -> String {
    let mut args = vec![
        ("wgrid", Value::Text("uniform-w.wgrid".into())),
        ("dataset", Value::Text(dataset.into())),
        ("source", Value::Text(model.into())),
        ("run_time_ms", Value::Text(run_ms.to_string())),
    ];
    if let Some(id) = replace {
        args.push(("replace", Value::Text(id.into())));
    }
    text(kit.command("test-seed", &args).unwrap())
}

fn drawn(kit: &Kit) -> Vec<(String, String)> {
    let shown = kit.shown_fields().into_iter();
    shown.map(|(id, look)| (id, format!("{look:?}"))).collect()
}

fn shading(id: &str) -> Vec<(String, String)> {
    vec![(id.to_string(), "Shading".to_string())]
}

fn mine(kit: &Kit) -> bool {
    let hints = &panel(kit).hints;
    hints.iter().any(|(k, v)| k == "fields" && v == "mine")
}

const GONE_LINE: &str = "Forecast gone: no wind on the chart";

fn says_gone(kit: &Kit) -> bool {
    texts(kit).contains(&GONE_LINE.to_string())
}

/// Picks a route of the list.
fn pick_route(kit: &mut Kit, letter: &str) {
    let list = ids(kit).into_iter().find(|i| i.starts_with("routes#"));
    pick(kit, &list.expect("the list"), letter);
}

/// A route found with `wind`.
fn run_with(kit: &mut Kit, job: u64, wind: &str) {
    let polar = kit_polar(kit);
    let spec = format!(
        r#"{{"start":{{"lat_deg":50.0,"lon_deg":-5.0}},
            "end":{{"lat_deg":49.989615385,"lon_deg":-3.445548393}},
            "departure_ms":{T0},"boat":{{"file":"{polar}"}},
            "wind":{{"field":"{wind}"}}}}"#
    );
    kit.job(job, "compute", &[("spec", Value::Text(batch_of(&spec)))])
        .unwrap();
    assert_eq!(summary(kit).status, "reached");
}

#[test]
fn the_chart_draws_the_wind_the_picked_route_was_found_with() {
    let d = dir("kp-own-wind");
    let mut kit = ready(&d);
    kit.fields_changed().unwrap();
    let gfs = kit.shown_fields()[0].0.clone();
    assert!(mine(&kit), "the plan draws its own forecast");
    let ecmwf = seed_as(&mut kit, "ec-00", "ECMWF test", RUN_MS - 3_600_000, None);
    run_with(&mut kit, 30, &gfs);
    assert_eq!(drawn(&kit), shading(&gfs));
    assert!(mine(&kit));
    run_with(&mut kit, 31, &ecmwf);
    // a second route of the trip: pick each in turn
    for (letter, id) in [("B", &ecmwf), ("A", &gfs), ("B", &ecmwf), ("A", &gfs)] {
        pick_route(&mut kit, letter);
        assert_eq!(drawn(&kit), shading(id), "route {letter}");
    }

    // a newer run of route A's model: still the old one
    seed_as(&mut kit, "gfs-06", "GFS test", RUN_MS + 3_600_000, None);
    kit.fields_changed().unwrap();
    assert_eq!(drawn(&kit), shading(&gfs));
    assert!(!says_gone(&kit), "{:?}", texts(&kit));

    // its publisher takes it away: no wind, and that is said
    text(
        kit.command("test-remove", &[("field", Value::Text(gfs.clone()))])
            .unwrap(),
    );
    kit.field_dropped(&gfs).unwrap();
    kit.fields_changed().unwrap();
    assert_eq!(drawn(&kit), []);
    assert!(mine(&kit));
    assert!(says_gone(&kit), "{:?}", texts(&kit));

    // route B's is still there
    pick_route(&mut kit, "B");
    assert_eq!(drawn(&kit), shading(&ecmwf));
    assert!(!says_gone(&kit), "{:?}", texts(&kit));

    // and a newer run put under the same id is not route B's
    seed_as(&mut kit, "ec-00", "ECMWF test", RUN_MS, Some(&ecmwf));
    kit.field_replaced(&ecmwf).unwrap();
    assert_eq!(drawn(&kit), []);
    assert!(says_gone(&kit), "{:?}", texts(&kit));

    // Clear: the plan's own again; Undo: the route's
    press(&mut kit, "clear");
    assert_eq!(kit.shown_fields().len(), 1);
    assert!(!says_gone(&kit));
    press(&mut kit, "undo");
    assert_eq!(drawn(&kit), []);

    assert_eq!(warnings(&kit), Vec::<String>::new());
    assert!(kit.problems().is_empty(), "{:?}", kit.problems());
    assert!(kit.faults().is_empty());
}

#[test]
fn after_a_restart_the_routes_wind_is_found_once_it_is_published_again() {
    let d = dir("kp-own-restart");
    let mut kit = ready(&d);
    run_job(&mut kit, 32);
    drop(kit);
    // the store is empty when the app starts
    let mut kit = builder(&d.0).start().unwrap();
    assert!(mine(&kit));
    assert_eq!(drawn(&kit), []);
    // published later, under whatever id it gets now
    seed_as(&mut kit, "ec-00", "ECMWF test", RUN_MS, None);
    let gfs = seed(&mut kit);
    kit.fields_changed().unwrap();
    assert_eq!(drawn(&kit), shading(&gfs));
    assert!(!says_gone(&kit), "{:?}", texts(&kit));
    assert!(kit.problems().is_empty(), "{:?}", kit.problems());
}

// ------------------------------------------------------- a missing forecast

use dhruva_plugin_testkit::protocol::{Event, SupplyEvent, SupplyOffered};

const NO_FORECAST: &str = "No wind forecast for this trip";

fn offered(id: &str, title: &str) -> SupplyOffered {
    SupplyOffered {
        id: id.into(),
        title: title.into(),
        about: "2 days".into(),
        ends_ms: T0 + 48 * 3_600_000,
        size_bytes: 140_000,
        supplier: "Weather".into(),
    }
}

/// A kit with a finish set and no wind anywhere.
fn no_wind(d: &Dir) -> Kit {
    let mut kit = builder(&d.0).start().unwrap();
    set_to(&mut kit);
    kit
}

fn with_offers(d: &Dir) -> Kit {
    let mut kit = no_wind(d);
    kit.supply_offers(false, &[offered("o1", "GFS"), offered("o2", "ECMWF")])
        .unwrap();
    kit
}

fn downloading(d: &Dir) -> Kit {
    let mut kit = with_offers(d);
    press(&mut kit, "fcget");
    kit
}

fn has(kit: &Kit, id: &str) -> bool {
    find(&panel(kit), id).is_some()
}

fn to_place(kit: &mut Kit, lat_deg: f64, lon_deg: f64, node: &str) {
    let at = LatLon { lat_deg, lon_deg };
    let place = PickedPlace { at, name: None };
    kit.ui("routing", node, UiAction::SetPosition(place))
        .unwrap();
}

#[test]
fn a_forecast_is_asked_for_when_the_wind_does_not_do() {
    let d = dir("fc-ask");
    let mut kit = builder(&d.0).start().unwrap();
    assert!(kit.supply_asks().is_empty(), "nowhere to go yet");
    set_to(&mut kit);
    let asks = kit.supply_asks();
    assert_eq!(asks.len(), 1);
    let want = &asks[0].1;
    assert_eq!((want.from_ms, want.to_ms), (T0, T0 + 24 * 3_600_000));
    assert_eq!(want.quantities.len(), 1);
    assert!(want.area.west_deg < -5.0 && want.area.east_deg > -3.4);
    // at once, before the offers
    assert!(texts(&kit).contains(&NO_FORECAST.to_string()));
    assert!(texts(&kit).contains(&"Set by hand".to_string()));
    assert!(!has(&kit, "fcget"));
    assert!(kit.problems().is_empty(), "{:?}", kit.problems());
}

#[test]
fn only_a_press_on_download_gets() {
    let d = dir("fc-get");
    let mut kit = with_offers(&d);
    assert!(texts(&kit).contains(&"Download".to_string()));
    // looking, picking another, fixes, fields: nothing is got
    pick(&mut kit, "fcbest", "fcoffer");
    pick(&mut kit, "offers0", "o2");
    kit.event(Event::Fix(sim_fix())).unwrap();
    kit.fields_changed().unwrap();
    assert!(kit.supply_gets().is_empty());
    // the change of fields asked again: its offers first
    kit.supply_offers(false, &[offered("o3", "GFS"), offered("o4", "ECMWF")])
        .unwrap();
    press(&mut kit, "fcget");
    let gets = kit.supply_gets();
    assert_eq!(gets, [(2, "o4".to_string())], "the one picked before");
    assert!(has(&kit, "fcbar"));
    assert!(kit.problems().is_empty(), "{:?}", kit.problems());
}

#[test]
fn a_change_is_asked_for_at_once_however_soon() {
    let d = dir("fc-soon");
    let mut kit = no_wind(&d);
    // the engine holds an ask that comes within a second: no wait here
    let pressed = std::time::Instant::now();
    to_place(&mut kit, 49.0, -2.0, "to");
    let took = pressed.elapsed();
    assert!(took < std::time::Duration::from_millis(800), "{took:?}");
    let asks = kit.supply_asks();
    assert_eq!(asks.len(), 2);
    assert!(asks[1].1.area.east_deg > -1.5, "the last change wins");
    // nothing more to ask
    kit.event(Event::Fix(sim_fix())).unwrap();
    assert_eq!(kit.supply_asks().len(), 2);
}

#[test]
fn a_busy_supplier_is_asked_again_when_the_fields_change() {
    let d = dir("fc-busy");
    let mut kit = no_wind(&d);
    kit.supply_offers_unanswered(false, 1, &[]).unwrap();
    assert!(texts(&kit).contains(&"The weather plugin is busy. Try again soon.".to_string()));
    kit.fields_changed().unwrap();
    assert_eq!(kit.supply_asks().len(), 2);
    kit.supply_offers(false, &[]).unwrap();
    assert!(
        texts(&kit)
            .contains(&"Open a GRIB file, or add a weather plugin to download one.".to_string())
    );
}

#[test]
fn cancel_goes_to_the_engine_and_stopped_brings_the_offer_back() {
    let d = dir("fc-cancel");
    let mut kit = downloading(&d);
    kit.supply_event(SupplyEvent::Progress {
        fraction: Some(0.5),
        text: "step 2 of 4".into(),
    })
    .unwrap();
    press(&mut kit, "fccancel");
    assert_eq!(kit.supply_cancels(), [1]);
    kit.supply_event(SupplyEvent::Stopped).unwrap();
    assert!(!has(&kit, "fcbar"));
    assert!(texts(&kit).contains(&"Download".to_string()));
}

#[test]
fn an_offline_failure_shows_the_line_and_try_again_gets() {
    let d = dir("fc-offline");
    let mut kit = downloading(&d);
    let line = "No internet. Nothing was downloaded.";
    kit.supply_event(SupplyEvent::Failed(line.into())).unwrap();
    assert_eq!(texts(&kit).iter().filter(|t| *t == line).count(), 1);
    assert!(texts(&kit).contains(&"Try again".to_string()));
    press(&mut kit, "fcget");
    assert_eq!(kit.supply_gets().len(), 2);
    assert!(has(&kit, "fcbar"));
}

#[test]
fn done_with_the_wind_there_ends_the_block() {
    let d = dir("fc-done");
    let mut kit = downloading(&d);
    seed(&mut kit);
    kit.supply_event(SupplyEvent::Done).unwrap();
    assert!(
        !has(&kit, "fclack") && !has(&kit, "fcbar"),
        "{:?}",
        texts(&kit)
    );
    assert!(line(&kit, "wind").unwrap().contains("GFS"));
    let off = find(&panel(&kit), "find").unwrap().off.clone();
    assert_ne!(off.as_deref(), Some("Needs wind"));
}

/// The forecast is only with the plugin that got it: no copy is kept here.
#[test]
fn after_a_download_a_route_is_found_and_a_forecast_deleted_then_is_gone() {
    let d = dir("fc-route");
    {
        let polar = read("testdata/polars/cruiser-35ft.pol");
        let mut kit = builder(&d.0)
            .picked_file("cruiser-35ft.pol", polar)
            .start()
            .unwrap();
        set_to(&mut kit);
        kit.supply_offers(false, &[offered("o1", "GFS")]).unwrap();
        press(&mut kit, "fcget");
        seed(&mut kit);
        kit.fields_changed().unwrap();
        kit.supply_event(SupplyEvent::Done).unwrap();
        pick_polar(&mut kit);
        press(&mut kit, "find");
        let started = kit.started_jobs();
        assert_eq!(started.len(), 1, "{:?}", texts(&kit));
        started[0].result.clone().expect("the job ran to its end");
        let s = summary(&mut kit);
        assert_eq!(s.status, "reached", "{}", s.message);
        assert!(!d.0.join("wind.json").exists() && !d.0.join("wind").exists());
    }
    // the store is empty now, as after Delete in the plugin that got it
    let mut kit = builder(&d.0).start().unwrap();
    kit.fields_changed().unwrap();
    press(&mut kit, "edit");
    assert!(has(&kit, "fclack"), "{:?}", texts(&kit));
}

#[test]
fn done_before_the_wind_says_what_is_missing_until_it_comes() {
    let d = dir("fc-done-first");
    let mut kit = downloading(&d);
    kit.supply_event(SupplyEvent::Done).unwrap();
    assert!(texts(&kit).contains(&NO_FORECAST.to_string()));
    assert!(!has(&kit, "fcbar"));
    assert_eq!(kit.supply_asks().len(), 2);
    seed(&mut kit);
    kit.fields_changed().unwrap();
    assert!(!has(&kit, "fclack"), "{:?}", texts(&kit));
}

#[test]
fn after_a_restart_mid_download_the_block_starts_over() {
    let d = dir("fc-restart");
    drop(downloading(&d));
    let kit = builder(&d.0).start().unwrap();
    assert_eq!(kit.supply_asks().len(), 1, "asked at the start");
    assert!(!has(&kit, "fcbar"));
    assert!(texts(&kit).contains(&"Set by hand".to_string()));
}

#[test]
fn wind_by_hand_and_a_motor_boat_ask_nothing() {
    let d = dir("fc-hand");
    let mut kit = no_wind(&d);
    press(&mut kit, "byhand");
    assert!(!has(&kit, "fclack"));
    to_place(&mut kit, 49.0, -2.0, "to");
    assert_eq!(kit.supply_asks().len(), 1);

    let d = dir("fc-motor");
    let mut kit = builder(&d.0).start().unwrap();
    pick(&mut kit, "settings", "boat");
    pick(&mut kit, "boats", "motor");
    press(&mut kit, "back");
    set_to(&mut kit);
    assert!(kit.supply_asks().is_empty(), "{:?}", texts(&kit));
    assert!(!has(&kit, "fclack"));
}

#[test]
fn the_area_asked_for_goes_across_180() {
    let d = dir("fc-180");
    let mut kit = builder(&d.0).start().unwrap();
    to_place(&mut kit, -17.0, 179.0, "from");
    to_place(&mut kit, -17.0, -179.0, "to");
    let asks = kit.supply_asks();
    let area = &asks.last().expect("asked").1.area;
    assert!(area.west_deg > area.east_deg, "{area:?}");
}

#[test]
fn odd_text_from_a_supplier_still_makes_a_panel() {
    let d = dir("fc-odd");
    let mut kit = no_wind(&d);
    let long = "x\n\u{7}".repeat(2_000);
    let mut o = offered("o1", &long);
    (o.about, o.supplier) = (long.clone(), long.clone());
    kit.supply_offers(true, &[o]).unwrap();
    assert!(has(&kit, "fcbest"));
    press(&mut kit, "fcget");
    kit.supply_event(SupplyEvent::Progress {
        fraction: Some(f32::INFINITY),
        text: long.clone(),
    })
    .unwrap();
    assert!(has(&kit, "fcbar"));
    kit.supply_event(SupplyEvent::Failed(long)).unwrap();
    assert!(has(&kit, "fcline"));
    assert!(kit.problems().is_empty(), "{:?}", kit.problems());
    assert!(kit.faults().is_empty());
}
