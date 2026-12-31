// SPDX-License-Identifier: GPL-3.0-or-later
//! B2 + B3 under the Dhruva test kit: the Compute job run as the wasm
//! component, against the kit's fake fields and charts. The result is the
//! same as the native run of the same job against the same numbers
//! (`job.rs`), and a replaced field makes it stale.
//!
//! The kit cannot put another plugin's fields in the store, so the
//! `test-probe` component publishes a wind field of its own from a `.wgrid`
//! file in its storage (`test-seed`); its own fields are listed without
//! `fields-read`. Needs the wasm: `scripts/build-plugin.sh` first.

mod common;

use common::*;
use dhruva_plugin_testkit::protocol::{UiKind, UiNode};
use dhruva_plugin_testkit::{CallError, ChartSet, Kit, KitBuilder, Permission, Value};
use routing_plugin::job::{Summary, run_compute};
use serde_json::json;
use std::path::PathBuf;

const ALL: &[Permission] = &[
    Permission::FieldsRead,
    Permission::ChartQuery,
    Permission::RoutesRead,
    Permission::Position,
    Permission::Propose,
    Permission::Files,
];

const ME: &str = "org.dhruva.routing";

fn wasm_path(name: &str) -> PathBuf {
    let target = std::env::var_os("CARGO_TARGET_DIR")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../target"));
    target.join(format!("plugins/{name}.wasm"))
}

fn island_geojson() -> String {
    let rect = |lon0: f64, lat0: f64, lon1: f64, lat1: f64| json!({"type":"Polygon","coordinates":[[[lon0,lat0],[lon1,lat0],[lon1,lat1],[lon0,lat1],[lon0,lat0]]]});
    json!({"type":"FeatureCollection","features":[
        {"type":"Feature","properties":{"kind":"coverage","chart":"enc","finest":5},"geometry":rect(-8.0,48.0,-2.0,52.0)},
        {"type":"Feature","properties":{"kind":"land","chart":"enc"},"geometry":rect(-4.4,49.9,-4.2,50.1)}
    ]})
    .to_string()
}

struct Rig {
    kit: Kit,
    dir: PathBuf,
}

impl Drop for Rig {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

fn builder(dir_name: &str, perms: &[Permission]) -> (KitBuilder, PathBuf) {
    // Not in /tmp (RAM).
    let home = std::env::var_os("HOME").map(PathBuf::from).unwrap();
    let dir = home
        .join(".cache/dhruva-scratch/routing-plugin-data")
        .join(format!("{dir_name}-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(
        dir.join("cruiser-35ft.pol"),
        read("testdata/polars/cruiser-35ft.pol"),
    )
    .unwrap();
    std::fs::write(
        dir.join("uniform-w.wgrid"),
        read("testdata/wgrid/uniform-w.wgrid"),
    )
    .unwrap();
    let wasm = Kit::read_wasm(&wasm_path("routing-probe"))
        .unwrap_or_else(|e| panic!("{e} (run scripts/build-plugin.sh first)"));
    let b = Kit::builder(wasm)
        .plugin_id(ME)
        .permissions(perms)
        .data_dir(&dir)
        .memory_bytes(256 * 1024 * 1024)
        .call_timeout(std::time::Duration::from_secs(600));
    (b, dir)
}

fn rig(dir_name: &str, charts: Option<String>) -> Rig {
    let (mut b, dir) = builder(dir_name, ALL);
    if let Some(c) = charts {
        b = b.charts_geojson(&c);
    }
    Rig {
        kit: b.start().unwrap(),
        dir,
    }
}

fn text(v: Value) -> String {
    match v {
        Value::Text(t) => t,
        other => panic!("not a text: {other:?}"),
    }
}

fn seed(kit: &mut Kit, dataset: &str, run_time_ms: i64) -> String {
    text(
        kit.command(
            "test-seed",
            &[
                ("wgrid", Value::Text("uniform-w.wgrid".into())),
                ("dataset", Value::Text(dataset.into())),
                ("run_time_ms", Value::Text(run_time_ms.to_string())),
            ],
        )
        .unwrap(),
    )
}

fn compute(kit: &mut Kit, job: u64, spec: &str) -> Result<Summary, CallError> {
    kit.job(
        job,
        "compute",
        &[("spec", Value::Text(format!(r#"{{"runs":[{spec}]}}"#)))],
    )?;
    Ok(serde_json::from_str(&text(kit.command("test-summary", &[]).unwrap())).unwrap())
}

fn panel_text(kit: &Kit) -> String {
    fn walk(n: &UiNode, out: &mut Vec<String>) {
        match &n.kind {
            UiKind::Text { text, .. } | UiKind::Status { text, .. } => out.push(text.clone()),
            _ => {}
        }
        n.children.iter().for_each(|c| walk(c, out));
    }
    let mut v = Vec::new();
    walk(&kit.panel("routing").unwrap(), &mut v);
    v.join(" | ")
}

fn has_node(kit: &Kit, id: &str) -> bool {
    fn walk(n: &UiNode, id: &str) -> bool {
        // Past the # is what makes an id new for each route found.
        n.id.split('#').next() == Some(id) || n.children.iter().any(|c| walk(c, id))
    }
    walk(&kit.panel("routing").unwrap(), id)
}

fn status(kit: &mut Kit) -> String {
    text(kit.command("status", &[]).unwrap())
}

const RUN_MS: i64 = T0 - 6 * 3_600_000;

/// The same job, natively, over the same charts and the same field.
fn host_summary(charts: Option<String>) -> Summary {
    let mut h = FakeHost::uniform_w();
    h.fields[0].publisher = ME.into();
    // the kit numbers its fields field-1, field-2 …
    h.fields[0].id = "field-1".into();
    h.sets[0].0 = "field-1".into();
    if let Some(c) = charts {
        h.charts = Some(ChartSet::from_geojson(&c).unwrap());
    }
    run_compute(&h, &uniform_w_spec("")).unwrap().summary
}

#[test]
fn compute_in_wasm_gives_the_same_route_as_the_native_job() {
    let mut r = rig("same", Some(island_geojson()));
    seed(&mut r.kit, "gfs-00", RUN_MS);
    let wasm = compute(&mut r.kit, 1, &uniform_w_spec("")).unwrap();
    let host = host_summary(Some(island_geojson()));
    assert_eq!(wasm.status, "reached", "{}", wasm.message);
    assert!(wasm.isochrones > 10);
    // route, times, counts and the fingerprint of every isochrone: bit for bit
    assert_eq!(wasm, host);
    assert!(r.kit.problems().is_empty(), "{:?}", r.kit.problems());
    assert!(r.kit.faults().is_empty(), "{:?}", r.kit.faults());
}

#[test]
fn compute_in_wasm_says_its_stages_in_order() {
    let mut r = rig("stages", None);
    seed(&mut r.kit, "gfs-00", RUN_MS);
    compute(&mut r.kit, 7, &uniform_w_spec("")).unwrap();
    let said: Vec<String> = r
        .kit
        .progress()
        .into_iter()
        .filter(|(j, _, _)| *j == 7)
        .map(|(_, _, t)| t)
        .collect();
    assert_eq!(said[0], "Loading weather…");
    assert_eq!(said[1], "Checking charts…");
    assert!(
        said[2].ends_with(" nm to go") && !said[2].contains("UTC"),
        "{said:?}"
    );
    // the last line is the one nearest the end
    assert!(said.len() > 5, "{said:?}");
}

#[test]
fn a_new_forecast_run_makes_the_result_stale_and_compute_again_clears_it() {
    let mut r = rig("stale", None);
    let id = seed(&mut r.kit, "gfs-00", RUN_MS);
    assert_eq!(status(&mut r.kit), "none");
    assert!(has_node(&r.kit, "find"), "the plan");
    compute(&mut r.kit, 1, &uniform_w_spec("")).unwrap();
    assert_eq!(status(&mut r.kit), "fresh");
    assert!(has_node(&r.kit, "figures"), "{}", panel_text(&r.kit));

    // a field it did not read changes nothing
    r.kit.field_replaced("some-other-field").unwrap();
    assert_eq!(status(&mut r.kit), "fresh");

    r.kit.field_replaced(&id).unwrap();
    assert_eq!(status(&mut r.kit), "stale");

    compute(&mut r.kit, 2, &uniform_w_spec("")).unwrap();
    assert_eq!(status(&mut r.kit), "fresh");
    r.kit.field_dropped(&id).unwrap();
    assert_eq!(status(&mut r.kit), "stale");
}

#[test]
fn nothing_runs_by_itself_when_the_result_goes_stale() {
    let mut r = rig("noauto", None);
    let id = seed(&mut r.kit, "gfs-00", RUN_MS);
    compute(&mut r.kit, 1, &uniform_w_spec("")).unwrap();
    let before = r.kit.progress().len();
    r.kit.field_replaced(&id).unwrap();
    assert_eq!(r.kit.progress().len(), before, "no job, no progress");
}

#[test]
fn the_panel_press_and_events_ask_the_charts_nothing() {
    // No chart-query permission at all: a quick call that asked the charts
    // would be refused, and the plugin would fail or log. None does.
    let (b, dir) = builder("quick", &[Permission::FieldsRead]);
    let mut r = Rig {
        kit: b.start().unwrap(),
        dir,
    };
    r.kit
        .ui("routing", "find", dhruva_plugin_testkit::UiAction::Press)
        .unwrap();
    r.kit.field_replaced("x").unwrap();
    r.kit.chart_time_now().unwrap();
    assert_eq!(status(&mut r.kit), "none");
    assert!(r.kit.problems().is_empty() && r.kit.faults().is_empty());
    assert!(
        r.kit.logs().iter().all(|l| !l.text.contains("chart")),
        "{:?}",
        r.kit.logs()
    );
}

#[test]
fn without_chart_query_the_job_says_so_and_there_is_no_result() {
    let (b, dir) = builder("nocharts", &[Permission::FieldsRead]);
    let mut r = Rig {
        kit: b.start().unwrap(),
        dir,
    };
    seed(&mut r.kit, "gfs-00", RUN_MS);
    let e = compute(&mut r.kit, 1, &uniform_w_spec("")).unwrap_err();
    assert!(e.to_string().contains("Charts unchecked"), "{e}");
    assert_eq!(status(&mut r.kit), "none");
}

#[test]
fn with_no_forecast_the_job_says_what_is_needed() {
    let mut r = rig("nowind", None);
    let e = compute(&mut r.kit, 1, &uniform_w_spec("")).unwrap_err();
    assert!(
        e.to_string()
            .contains("No wind forecast here: download or open one"),
        "{e}"
    );
}

#[test]
fn two_forecasts_are_both_offered_and_the_newest_run_wins() {
    let mut r = rig("two", None);
    seed(&mut r.kit, "gfs-00", RUN_MS);
    let newer = seed(&mut r.kit, "gfs-06", RUN_MS + 6 * 3_600_000);
    let s = compute(&mut r.kit, 1, &uniform_w_spec("")).unwrap();
    assert_eq!(s.forecasts.len(), 2, "no silent winner");
    assert_eq!(s.wind.field_id, newer);
    assert_eq!(s.wind.dataset, "gfs-06");
    // and the person's own choice wins over the newest
    let older = s.forecasts[1].field_id.clone();
    let spec = uniform_w_spec(&format!(r#","wind":{{"field":"{older}"}}"#));
    let s2 = compute(&mut r.kit, 2, &spec).unwrap();
    assert_eq!(s2.wind.field_id, older);
}

#[test]
fn a_run_cancelled_before_it_starts_says_cancelled_and_has_no_route() {
    let mut r = rig("cancel", None);
    seed(&mut r.kit, "gfs-00", RUN_MS);
    r.kit.cancel_job(3);
    let s = compute(&mut r.kit, 3, &uniform_w_spec("")).unwrap();
    assert_eq!(s.status, "cancelled");
    assert!(s.route.is_empty());
}

#[test]
fn the_shipped_component_offers_the_job_and_needs_no_test_command_to_run_it() {
    let wasm = Kit::read_wasm(&wasm_path("routing")).unwrap();
    let kit = Kit::builder(wasm).permissions(ALL).start().unwrap();
    assert!(
        kit.offers()
            .commands
            .iter()
            .any(|c| c.name == "compute" && c.is_job)
    );
    assert!(
        kit.offers()
            .commands
            .iter()
            .all(|c| !c.name.starts_with("test-"))
    );
}

#[test]
fn a_cancelled_run_is_not_a_result_and_leaves_the_state_as_it_was() {
    let mut r = rig("cancelstate", None);
    let id = seed(&mut r.kit, "gfs-00", RUN_MS);
    r.kit.cancel_job(3);
    compute(&mut r.kit, 3, &uniform_w_spec("")).unwrap();
    assert_eq!(status(&mut r.kit), "none");
    assert_eq!(panel_text(&r.kit), "Cancelled");
    // a good run, a new forecast, then a cancelled run: still stale
    compute(&mut r.kit, 4, &uniform_w_spec("")).unwrap();
    r.kit.field_replaced(&id).unwrap();
    r.kit.cancel_job(5);
    compute(&mut r.kit, 5, &uniform_w_spec("")).unwrap();
    assert_eq!(status(&mut r.kit), "stale");
}

/// The lines in the route layer that are of no route: faint, with no id.
fn isochrone_lines(kit: &Kit) -> usize {
    use dhruva_plugin_testkit::protocol::{ColourRole, Geometry};
    kit.layer("route").map_or(0, |l| {
        l.features
            .iter()
            .filter(|f| matches!(f.role, ColourRole::Muted | ColourRole::Secondary))
            .filter(|f| f.id.is_none() && matches!(f.geometry, Geometry::Polyline { .. }))
            .count()
    })
}

#[test]
fn search_lines_go_when_the_run_ends() {
    let mut r = rig("lines", None);
    // an error: there is no wind yet
    r.kit.command("test-isochrones", &[]).unwrap();
    compute(&mut r.kit, 1, &uniform_w_spec("")).unwrap_err();
    assert!(r.kit.layer("route").is_none());
    seed(&mut r.kit, "gfs-00", RUN_MS);
    let s = compute(&mut r.kit, 2, &uniform_w_spec("")).unwrap();
    assert_eq!(s.status, "reached", "{}", s.message);
    assert!(r.kit.layer_replacements("route") > 1, "they were drawn");
    let l = r.kit.layer("route").expect("the route stays");
    assert_eq!(l.times.len(), l.features.len(), "the picture, timed");
    // a cancel brings back the route picked, with its own lines
    let had = isochrone_lines(&r.kit);
    r.kit.cancel_job(3);
    let s = compute(&mut r.kit, 3, &uniform_w_spec("")).unwrap();
    assert_eq!(s.status, "cancelled");
    assert_eq!(r.kit.layer("route").unwrap(), l);
    assert_eq!(isochrone_lines(&r.kit), had);
    assert!(r.kit.problems().is_empty(), "{:?}", r.kit.problems());
}

/// The app draws a feature with a time range only when the chart time is in
/// it, and the chart shows now: the search lines have no range.
#[test]
fn search_lines_show_whatever_the_chart_time_is() {
    let mut r = rig("untimed", None);
    r.kit.command("test-isochrones", &[]).unwrap();
    let l = r.kit.layer("route").expect("drawn");
    assert!(!l.features.is_empty());
    assert_eq!(l.times, [], "a plain layer");
}

#[test]
fn search_lines_go_when_a_run_that_drew_them_gets_nowhere() {
    // land all round the start: a few fronts, then no point can move
    let rect = |lon0: f64, lat0: f64, lon1: f64, lat1: f64| json!({"type":"Polygon","coordinates":[[[lon0,lat0],[lon1,lat0],[lon1,lat1],[lon0,lat1],[lon0,lat0]]]});
    let mut features = vec![
        json!({"type":"Feature","properties":{"kind":"coverage","chart":"enc","finest":5},"geometry":rect(-8.0,48.0,-2.0,52.0)}),
    ];
    for g in [
        rect(-5.05, 50.02, -4.95, 50.05),
        rect(-5.05, 49.95, -4.95, 49.98),
        rect(-4.98, 49.95, -4.95, 50.05),
        rect(-5.05, 49.95, -5.02, 50.05),
    ] {
        features.push(
            json!({"type":"Feature","properties":{"kind":"land","chart":"enc"},"geometry":g}),
        );
    }
    let charts = json!({"type":"FeatureCollection","features":features}).to_string();
    let mut r = rig("shutin", Some(charts));
    seed(&mut r.kit, "gfs-00", RUN_MS);
    let s = compute(&mut r.kit, 1, &uniform_w_spec(""));
    assert_eq!(status(&mut r.kit), "none", "{s:?}");
    assert!(r.kit.layer_replacements("route") >= 1, "drawn");
    assert!(r.kit.layer("route").is_none(), "and gone");
}

/// A job of the routes `specs`.
fn compare(kit: &mut Kit, job: u64, specs: &[String]) {
    let runs = format!(r#"{{"runs":[{}]}}"#, specs.join(","));
    kit.job(job, "compute", &[("spec", Value::Text(runs))])
        .unwrap();
}

/// Each route of a comparison shows as soon as it is found, the last with
/// the finished picture. The kit sees only how often the layer was set.
#[test]
fn a_comparison_draws_the_routes_it_has_while_it_searches_for_the_next() {
    let mut r = rig("compare", None);
    seed(&mut r.kit, "gfs-00", RUN_MS);
    // with no search lines, the routes' own draws can be counted
    r.kit
        .ui(
            "routing",
            "isochrones",
            dhruva_plugin_testkit::UiAction::SetBool(false),
        )
        .unwrap();
    compare(&mut r.kit, 1, &[uniform_w_spec("")]);
    assert_eq!(
        r.kit.layer_replacements("route"),
        1,
        "one route: at the end"
    );
    let three: Vec<String> = (0..3).map(|i| spec_at(T0 + i * 3_600_000, "")).collect();
    compare(&mut r.kit, 2, &three);
    assert_eq!(r.kit.layer_replacements("route"), 1 + 3);
    let l = r.kit.layer("route").expect("drawn");
    assert!(!r.kit.chart_buttons().is_empty());
    assert!(format!("{l:?}").contains("Boat"), "the finished picture");
    // the second run gets nowhere: the finished picture is still drawn
    let mut bad: Vec<String> = three.clone();
    bad[1] = uniform_w_spec("").replace("cruiser-35ft.pol", "gone.pol");
    bad.truncate(2);
    compare(&mut r.kit, 3, &bad);
    assert_eq!(r.kit.layer_replacements("route"), 1 + 3 + 2);
    assert!(!r.kit.chart_buttons().is_empty());
}
