// SPDX-License-Identifier: GPL-3.0-or-later
//! The panel tree for each page, the Find route press and the marks for
//! the chart. The tree is plain `Node`s, checked here without the host;
//! Night, Dusk and the sizes are the host's job.

#[path = "../common/mod.rs"]
mod common;

mod anchor;
mod boat;
mod bounds;
mod files;
mod forecast;
mod isochrones;
mod leave;
mod limits;
mod marks;
mod own_wind;
mod pages;
mod plan;
mod result;
mod stop;
mod times;
mod wind;

use common::*;
use dhruva_plugin_sdk::prelude::*;
use routing_plugin::job::{
    ForecastInfo, Over, Pos, RunSpec, Summary, WaypointSpec, WindSpec, run_compute,
};
use routing_plugin::keep::{Boats, MemFiles};
use routing_plugin::panel::{ComputeRequest, Effect, Env, Model, fit, request_compute};
use routing_plugin::routes::{Found, Routes};
use routing_plugin::verdict::Verdict;

pub const H: i64 = 3_600_000;

/// The id without what makes it new for each route found.
fn base(id: &str) -> &str {
    id.split('#').next().unwrap_or(id)
}

fn find<'a>(n: &'a Node, id: &str) -> Option<&'a Node> {
    if base(&n.id) == id {
        return Some(n);
    }
    n.children.iter().find_map(|c| find(c, id))
}

fn ids(n: &Node) -> Vec<String> {
    n.children.iter().map(|c| base(&c.id).to_string()).collect()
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
        other_times: Vec::new(),
        route_winds: Vec::new(),
        store_fields: None,
        areas: Default::default(),
        gps_old: false,
        limits: Default::default(),
        boat_limits: Default::default(),
        routes: Routes::default(),
        bad: Vec::new(),
        lined: Vec::new(),
        has_waves: false,
        has_currents: false,
        opened: Vec::new(),
        file_fields: Vec::new(),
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

fn place(at: Pos, name: Option<&str>) -> UiAction {
    named(at.lat_deg, at.lon_deg, name)
}

fn named(lat: f64, lon: f64, name: Option<&str>) -> UiAction {
    UiAction::SetPosition(PickedPlace {
        at: LatLon {
            lat_deg: lat,
            lon_deg: lon,
        },
        name: name.map(str::to_string),
    })
}

/// The charts refuse all of these places for one reason.
fn refused(places: Vec<Pos>, why: Verdict) -> Vec<(Pos, Verdict)> {
    places.into_iter().map(|p| (p, why)).collect()
}

fn set_to(m: &mut Model, env: &Env) {
    m.act(env, "to", place(there(), None));
}

/// The list of a `Rows` node.
fn list<'a>(n: &'a Node, id: &str) -> &'a UiRows {
    match &find(n, id).unwrap_or_else(|| panic!("no node {id}")).kind {
        UiKind::Rows(r) => r,
        other => panic!("{id}: {other:?}"),
    }
}

fn row_of<'a>(n: &'a Node, id: &str, row: &str) -> &'a UiRow {
    list(n, id)
        .rows
        .iter()
        .find(|r| r.id == row)
        .unwrap_or_else(|| panic!("no row {row} in {id}"))
}

/// A row's detail as words; a time shows as `<ms>`.
fn detail(n: &Node, id: &str, row: &str) -> String {
    row_of(n, id, row)
        .detail
        .iter()
        .map(|c| match c {
            Cell::Text(t) => t.clone(),
            Cell::Time(t) => format!("<{t}>"),
            Cell::Age(a) => format!("<age {}>", a.since_ms),
            Cell::Number((v, _)) => format!("<{v:.0}>"),
            other => panic!("{other:?}"),
        })
        .collect::<Vec<_>>()
        .join(", ")
}

/// Opens a page from the plan.
fn open(m: &mut Model, env: &Env, page: &str) {
    m.act(env, "settings", UiAction::PickRow(page.into()));
}

fn result_summary() -> Summary {
    let h = FakeHost::uniform_w();
    let s = run_compute(&h, &uniform_w_spec("")).unwrap().summary;
    assert_eq!(s.status, "reached");
    s
}

/// A page as drawn: every one any test makes is within the host's limits
/// before anything is cut.
trait Drawn {
    fn drawn(&self, env: &Env) -> Node;
}

impl Drawn for Model {
    fn drawn(&self, env: &Env) -> Node {
        let tree = self.tree(env);
        assert_eq!(bounds::over_limits(&tree), None);
        tree
    }
}
