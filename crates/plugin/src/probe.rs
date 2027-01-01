// SPDX-License-Identifier: GPL-3.0-or-later
//! Test-only: runs a golden scenario with exactly the settings the golden
//! comparison uses (`crates/golden/src/scenario.rs`), and fingerprints the
//! result. Built into the `test-probe` component so the same run can be made
//! on the host and inside the wasm, and the two compared bit for bit
//! (design §7.3).
//!
//! Not part of the shipped plugin.

use crate::digest::{self, Digest};
use dhruva_plugin_sdk::prelude::{
    Axis, Cell, ChartKind, LatLon as Place, Level, Node, Quantity, Series, UiChoice, UiDataChart,
    UiDataTable, UiDateTime, UiKind, UiNumber, UiPosition, UiProgress, UiRow, UiRows, UiTable,
    UiTextField,
};
use isochrone::config::{BoatModel, Config, Integrator, Step};
use isochrone::geo::LatLon;
use isochrone::hazards::NoHazards;
use isochrone::result::{Finish, NoControl, Outcome};
use isochrone::run::{Request, route};
use isochrone::weather::GridWeather;
use isochrone::wgrid::Grid;
use polar::{Boat, Polar};
use serde::{Deserialize, Serialize};

/// What the scenario file says, for a wind-only, polar-only scenario.
#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct Params {
    /// The polar's file name (read from the plugin's storage on wasm).
    pub polar: String,
    /// The `.wgrid` wind file's name.
    pub wgrid: String,
    pub start: [f64; 2],
    pub end: [f64; 2],
    pub departure_ms: i64,
    pub delta_time_s: f64,
    /// `newton` or `runge_kutta`.
    pub integrator: String,
    pub max_steps: u32,
    /// Run the shipped search (`passage`) and not the classic one.
    #[serde(default)]
    pub passage: bool,
}

/// What the run came to: a few numbers in clear (so a mismatch can be read)
/// and the fingerprint of everything.
#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
pub struct Probe {
    pub finish: String,
    pub arrival_ms: Option<i64>,
    pub isochrones: u32,
    pub route_points: u32,
    pub candidates: u64,
    pub points_merged: u64,
    pub digest: String,
}

/// The digest of an outcome alone (the host side of the comparison uses it
/// on the golden crate's own run).
pub fn outcome_digest(o: &Outcome) -> String {
    let mut d = Digest::new();
    digest::outcome(&mut d, o);
    d.hex()
}

pub fn probe_of(o: &Outcome) -> Probe {
    Probe {
        finish: match &o.finish {
            Finish::Reached => "reached".to_string(),
            other => format!("{other:?}"),
        },
        arrival_ms: o.arrival_ms,
        isochrones: o.work.isochrones,
        route_points: o.route.len() as u32,
        candidates: o.work.candidates,
        points_merged: o.work.points_merged,
        digest: outcome_digest(o),
    }
}

/// The scenario run, built as `golden::scenario::Scenario::run` builds it.
pub fn golden_run(p: &Params, polar_bytes: &[u8], wgrid_bytes: &[u8]) -> Result<Outcome, String> {
    let polar = Polar::open_bytes(&p.polar, polar_bytes).map_err(|e| format!("{e:?}"))?;
    let model = BoatModel::Sail(Boat {
        polars: vec![polar],
    });
    let mut cfg = Config::new(model);
    cfg.step = Step::Fixed(p.delta_time_s);
    cfg.integrator = match p.integrator.as_str() {
        "runge_kutta" => Integrator::RungeKutta,
        "newton" | "" => Integrator::Newton,
        other => return Err(format!("unknown integrator {other:?}")),
    };
    cfg.tacking_time_s = 0.0;
    cfg.jibing_time_s = 0.0;
    cfg.sail_plan_change_time_s = 0.0;
    cfg.wind_vs_current = 0.0;
    cfg.upwind_efficiency = 1.0;
    cfg.downwind_efficiency = 1.0;
    cfg.night_efficiency = 1.0;
    cfg.optimize_tacking = false;
    cfg.inverted_regions = false;
    cfg.use_motor = false;
    cfg.from_deg = 0.0;
    cfg.to_deg = 180.0;
    cfg.by_deg = 5.0;
    let wind = Grid::parse(wgrid_bytes).map_err(|e| format!("wind: {e:?}"))?;
    let w = GridWeather::new(wind).map_err(|e| format!("wind: {e:?}"))?;
    let ll = |p: [f64; 2]| LatLon {
        lat_deg: p[0],
        lon_deg: p[1],
    };
    let mut req = Request::new(ll(p.start), ll(p.end), p.departure_ms, cfg);
    req.max_points = 1_000_000;
    req.max_steps = p.max_steps;
    let search = if p.passage { passage::route } else { route };
    search(&req, &w, &NoHazards, &mut NoControl).map_err(|e| format!("{e:?}"))
}

/// A panel over every limit the host has for one, for the test of
/// [`crate::panel::fit`] against the host's own check.
pub fn broken_tree() -> Node {
    let long = |n: usize| "é".repeat(n);
    let node = |id: &str, kind| Node::new(id, kind, Vec::new());
    let cells = |n: usize| {
        let mut c: Vec<Cell> = (0..n).map(|i| Cell::Text(format!("{i}"))).collect();
        c.insert(0, Cell::Number((f64::NAN, Quantity::SpeedKn)));
        c.insert(0, Cell::Time(-1));
        c.insert(0, Cell::FieldHere(vec!["f".into(); 12]));
        c
    };
    let rows = (0..250)
        .map(|i| UiRow {
            // two of each id
            id: format!("r{}", i / 2),
            title: "t".into(),
            detail: cells(9),
            value: Some(Cell::Number((f64::INFINITY, Quantity::SpeedKn))),
            level: Level::Info,
        })
        .collect();
    let mut deep = node("leaf", UiKind::Column);
    for i in 0..30 {
        deep = Node::new(format!("d{i}"), UiKind::Column, vec![deep]);
    }
    let mut hinted = node(&long(100), UiKind::Divider).off(long(100));
    for i in 0..10 {
        hinted = hinted.hint(format!("{i}{}", long(20)), long(40));
    }
    let points = |n: usize| Series {
        name: String::new(),
        points: (0..n)
            .map(|i| (i as f64, if i == 0 { f64::NAN } else { 1.0 }))
            .collect(),
    };
    let mut children = vec![
        node(
            "rows",
            UiKind::Rows(UiRows {
                label: String::new(),
                rows,
                selected: Some("gone".into()),
            }),
        ),
        // the same id again, and one with a control character
        node("rows", UiKind::Divider),
        node("a\nb", UiKind::Divider),
        hinted,
        deep,
        node("facts", UiKind::Facts(vec![("a".into(), "b".into()); 600])),
        node(
            "table",
            UiKind::Table(UiTable {
                columns: vec!["c".into(); 70],
                rows: vec![vec!["x".into(); 70]; 3],
            }),
        ),
        node(
            "data",
            UiKind::DataTable(UiDataTable {
                columns: vec!["c".into()],
                rows: vec![cells(1); 600],
            }),
        ),
        node(
            "chart",
            UiKind::DataChart(UiDataChart {
                kind: ChartKind::Line,
                x: Axis::Time,
                y: Quantity::SpeedKn,
                series: [2500, 1, 1, 1, 1, 1].map(points).into(),
            }),
        ),
        node(
            "choice",
            UiKind::Choice(UiChoice {
                label: String::new(),
                options: vec!["o".into(); 300],
                selected: 299,
            }),
        ),
        node(
            "number",
            UiKind::Number(UiNumber {
                label: String::new(),
                value: f64::NAN,
                min: 0.0,
                max: 1.0,
                step: 1.0,
                quantity: Quantity::SpeedKn,
                slider: false,
            }),
        ),
        node(
            "field",
            UiKind::TextField(UiTextField {
                label: String::new(),
                value: long(2000),
                max_len: 5000,
            }),
        ),
        node(
            "when",
            UiKind::DateTime(UiDateTime {
                label: String::new(),
                utc_ms: -1,
            }),
        ),
        node(
            "place",
            UiKind::Position(UiPosition {
                label: String::new(),
                at: Some(Place {
                    lat_deg: 100.0,
                    lon_deg: 0.0,
                }),
                name: Some(long(300)),
            }),
        ),
        node(
            "progress",
            UiKind::Progress(UiProgress {
                job: None,
                fraction: Some(2.0),
                text: String::new(),
            }),
        ),
    ];
    // too many nodes, and then too many bytes
    children.extend((0..2000).map(|i| node(&format!("n{i}"), UiKind::Divider)));
    children.push(node("big", UiKind::Section(long(200_000))));
    Node::new("root", UiKind::Column, children)
}
