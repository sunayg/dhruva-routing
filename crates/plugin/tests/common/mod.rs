// SPDX-License-Identifier: GPL-3.0-or-later
#![allow(dead_code)]
//! A host for the job's tests: fields, charts, storage and the job's own
//! calls, all in memory. The charts are the test kit's `ChartSet` (the same
//! code the kit's fake `chart-query` runs), the fields are cut by
//! `read-grid` as the interface says, so a run here sees exactly the
//! numbers a run in the kit does.

use dhruva_plugin_host::testkit::{HostError as KHostError, LatLon as KLatLon};
use dhruva_plugin_sdk::dhruva::plugin::chart_query as wit;
use dhruva_plugin_sdk::dhruva::plugin::fields::{
    Bbox, FieldInfo, FieldLevel, FieldMeta, FieldQuantity, Grid as WitGrid, GridSet,
};
use dhruva_plugin_sdk::dhruva::plugin::types::{HostError, LatLon as WitLatLon};
use dhruva_plugin_testkit::ChartSet;
use dhruva_plugin_testkit::chart_query as kq;
use isochrone::wgrid::Grid;
use routing_plugin::chart::ChartCalls;
use routing_plugin::fields::{FieldSource, grid_set_from_wgrid};
use routing_plugin::job::{Host, JobIo};
use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::path::PathBuf;

pub const T0: i64 = 1_798_761_600_000;

pub fn k_point(lat_deg: f64, lon_deg: f64) -> KLatLon {
    KLatLon { lat_deg, lon_deg }
}

pub fn repo() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../..")
}

pub fn read(rel: &str) -> Vec<u8> {
    std::fs::read(repo().join(rel)).unwrap_or_else(|e| panic!("{rel}: {e}"))
}

/// The uniform-w scenario's request as the job's `spec` JSON.
pub fn uniform_w_spec(extra: &str) -> String {
    spec_at(T0, extra)
}

/// The same request leaving at `departure_ms`.
pub fn spec_at(departure_ms: i64, extra: &str) -> String {
    format!(
        r#"{{"start":{{"lat_deg":50.0,"lon_deg":-5.0}},
            "end":{{"lat_deg":49.989615385,"lon_deg":-3.445548393}},
            "departure_ms":{departure_ms},
            "boat":{{"file":"cruiser-35ft.pol"}},"delta_time_s":3600{extra}}}"#
    )
}

pub fn wind_field(id: &str, g: &Grid, run_time_ms: i64) -> (FieldInfo, GridSet) {
    let set = grid_set_from_wgrid(g, run_time_ms);
    let info = FieldInfo {
        id: id.into(),
        publisher: "org.dhruva.weather".into(),
        meta: FieldMeta {
            dataset: "gfs-00".into(),
            quantity: FieldQuantity::WindMps,
            level: FieldLevel::HeightM(10.0),
            part: 0,
            run_time_ms,
            valid_times_ms: g.step_times_ms.clone(),
            source: "GFS test".into(),
        },
        area: set.grids[0].area,
        columns: g.columns,
        rows: g.rows,
        shown: false,
    };
    (info, set)
}

fn k_ll(p: WitLatLon) -> KLatLon {
    KLatLon {
        lat_deg: p.lat_deg,
        lon_deg: p.lon_deg,
    }
}

fn w_ll(p: KLatLon) -> WitLatLon {
    WitLatLon {
        lat_deg: p.lat_deg,
        lon_deg: p.lon_deg,
    }
}

fn herr(e: KHostError) -> HostError {
    match e {
        KHostError::NotAllowed => HostError::NotAllowed,
        KHostError::InvalidInput(t) => HostError::InvalidInput(t),
        KHostError::RateLimited => HostError::RateLimited,
        KHostError::TooLarge => HostError::TooLarge,
        KHostError::Busy => HostError::Busy,
        KHostError::Unavailable(t) => HostError::Unavailable(t),
        KHostError::Failed(t) => HostError::Failed(t),
        KHostError::Offline => HostError::Offline,
        KHostError::TimedOut => HostError::TimedOut,
        KHostError::NoRoom => HostError::NoRoom,
        KHostError::NotFound => HostError::NotFound,
    }
}

pub struct FakeHost {
    pub fields: Vec<FieldInfo>,
    pub sets: Vec<(String, GridSet)>,
    pub files: HashMap<String, Vec<u8>>,
    /// None: no `chart-query` permission.
    pub charts: Option<ChartSet>,
    /// Every chart call answers busy.
    pub always_busy: bool,
    /// The safety depth is answered, every other chart call is busy.
    pub busy_after_depth: bool,
    /// The safety mask calls every cell `open`, whatever the charts say.
    pub lying_mask: bool,
    /// Every leg checked is flagged `base-map-only`.
    pub base_map_only: bool,
    /// Cancel once a progress line has said this fraction.
    pub cancel_at_fraction: Cell<Option<f32>>,
    /// Cancel once this many chart calls have been made.
    pub cancel_after_calls: Cell<Option<u32>>,
    pub said: RefCell<Vec<(Option<f32>, String)>>,
    pub cancel: Cell<bool>,
    pub elapsed_s: Cell<f64>,
    pub chart_calls: Cell<u32>,
    /// Every area the safety mask was asked for, with its cell size.
    pub mask_asked: RefCell<Vec<[u64; 5]>>,
    /// The chart calls with these numbers (from 1, both ends) answer busy.
    pub busy_on_calls: Cell<(u32, u32)>,
    pub segment_calls: Cell<u32>,
    /// The leg check with this number (from 1) says land.
    pub land_on_call: Cell<Option<u32>>,
    /// From the second time this very segment is asked: land, or (with
    /// true) no answer. The first time is as charted.
    pub turns_bad: Cell<Option<(wit::Segment, bool)>>,
    pub turns_bad_asked: Cell<u32>,
    /// The depth the last leg check asked for.
    pub asked_depth_m: Cell<f64>,
    pub reads: Cell<u32>,
    /// `(elapsed, features)` of each isochrone layer shown.
    pub layers: RefCell<Vec<(f64, usize)>>,
    /// Takes no notice of the isochrones, as a `JobIo` may.
    pub shows_nothing: bool,
    /// How long each chart call takes, seconds of the fake clock.
    pub call_s: f64,
}

impl FakeHost {
    pub fn new() -> FakeHost {
        FakeHost {
            fields: Vec::new(),
            sets: Vec::new(),
            files: HashMap::new(),
            charts: Some(ChartSet::empty()),
            always_busy: false,
            busy_after_depth: false,
            lying_mask: false,
            base_map_only: false,
            cancel_at_fraction: Cell::new(None),
            cancel_after_calls: Cell::new(None),
            said: RefCell::new(Vec::new()),
            cancel: Cell::new(false),
            elapsed_s: Cell::new(0.0),
            chart_calls: Cell::new(0),
            mask_asked: RefCell::new(Vec::new()),
            busy_on_calls: Cell::new((0, 0)),
            segment_calls: Cell::new(0),
            land_on_call: Cell::new(None),
            turns_bad: Cell::new(None),
            turns_bad_asked: Cell::new(0),
            asked_depth_m: Cell::new(f64::NAN),
            reads: Cell::new(0),
            layers: RefCell::new(Vec::new()),
            shows_nothing: false,
            call_s: 0.0,
        }
    }

    /// The uniform-w scenario's polar and wind.
    pub fn uniform_w() -> FakeHost {
        let mut h = FakeHost::new();
        h.files.insert(
            "cruiser-35ft.pol".into(),
            read("testdata/polars/cruiser-35ft.pol"),
        );
        let g = Grid::parse(&read("testdata/wgrid/uniform-w.wgrid")).unwrap();
        let (info, set) = wind_field("w1", &g, T0 - 6 * 3_600_000);
        h.fields.push(info);
        h.sets.push(("w1".into(), set));
        h
    }

    pub fn texts(&self) -> Vec<String> {
        self.said.borrow().iter().map(|(_, t)| t.clone()).collect()
    }

    fn charts(&self) -> Result<&ChartSet, HostError> {
        self.chart_calls.set(self.chart_calls.get() + 1);
        self.elapsed_s.set(self.elapsed_s.get() + self.call_s);
        let (from, to) = self.busy_on_calls.get();
        if self.always_busy || (from..=to).contains(&self.chart_calls.get()) {
            return Err(HostError::Busy);
        }
        self.charts.as_ref().ok_or(HostError::NotAllowed)
    }
}

impl JobIo for FakeHost {
    fn cancelled(&self) -> bool {
        if let Some(f) = self.cancel_at_fraction.get()
            && self
                .said
                .borrow()
                .iter()
                .any(|(x, _)| x.is_some_and(|x| x >= f))
        {
            return true;
        }
        self.cancel.get()
            || self
                .cancel_after_calls
                .get()
                .is_some_and(|n| self.chart_calls.get() >= n)
    }
    fn report(&self, fraction: Option<f32>, text: &str) {
        self.said.borrow_mut().push((fraction, text.to_string()));
    }
    fn elapsed_s(&self) -> f64 {
        self.elapsed_s.get()
    }
    fn show_isochrones(&self, features: Vec<dhruva_plugin_sdk::prelude::Feature>) {
        if self.shows_nothing {
            return;
        }
        self.layers
            .borrow_mut()
            .push((self.elapsed_s.get(), features.len()));
    }
    fn sleep_ms(&self, ms: u64) {
        self.elapsed_s
            .set(self.elapsed_s.get() + ms as f64 / 1000.0);
    }
}

impl ChartCalls for FakeHost {
    fn check_segments(
        &self,
        segments: &[wit::Segment],
        options: &wit::CheckOptions,
    ) -> Result<Vec<wit::SegmentResult>, HostError> {
        if self.busy_after_depth {
            return Err(HostError::Busy);
        }
        let cs = self.charts()?;
        self.segment_calls.set(self.segment_calls.get() + 1);
        let land = self.land_on_call.get() == Some(self.segment_calls.get());
        self.asked_depth_m.set(options.min_depth_m);
        let segs: Vec<kq::Segment> = segments
            .iter()
            .map(|s| kq::Segment {
                from: k_ll(s.from),
                to: k_ll(s.to),
            })
            .collect();
        let o = kq::CheckOptions {
            min_depth_m: options.min_depth_m,
            clearance_m: options.clearance_m,
        };
        let r = cs.check_segments(&segs, o).map_err(herr)?;
        let mut bad = vec![false; segments.len()];
        if let Some((b, silent)) = self.turns_bad.get() {
            let same =
                |p: WitLatLon, q: WitLatLon| (p.lat_deg, p.lon_deg) == (q.lat_deg, q.lon_deg);
            for (i, s) in segments.iter().enumerate() {
                if same(s.from, b.from) && same(s.to, b.to) {
                    self.turns_bad_asked.set(self.turns_bad_asked.get() + 1);
                    if self.turns_bad_asked.get() > 1 {
                        if silent {
                            return Err(HostError::Failed("chart gone".into()));
                        }
                        bad[i] = true;
                    }
                }
            }
        }
        Ok(r.into_iter()
            .zip(bad)
            .map(|(r, bad)| wit::SegmentResult {
                class: match r.class {
                    _ if land || bad => wit::SegmentClass::Land,
                    kq::SegmentClass::Land => wit::SegmentClass::Land,
                    kq::SegmentClass::Shallow => wit::SegmentClass::Shallow,
                    kq::SegmentClass::Unknown => wit::SegmentClass::Unknown,
                    kq::SegmentClass::Clear => wit::SegmentClass::Clear,
                },
                first_fail: r.first_fail.map(w_ll),
                base_map_only: r.base_map_only || self.base_map_only,
            })
            .collect())
    }

    fn safety_mask(
        &self,
        area: wit::MaskArea,
        cell_deg: f64,
        options: &wit::CheckOptions,
    ) -> Result<wit::SafetyGrid, HostError> {
        self.mask_asked.borrow_mut().push(
            [
                area.south_deg,
                area.west_deg,
                area.north_deg,
                area.east_deg,
                cell_deg,
            ]
            .map(f64::to_bits),
        );
        if self.busy_after_depth {
            return Err(HostError::Busy);
        }
        let cs = self.charts()?;
        if self.lying_mask {
            let width = if area.east_deg > area.west_deg {
                area.east_deg - area.west_deg
            } else {
                area.east_deg + 360.0 - area.west_deg
            };
            let columns = (width / cell_deg).ceil() as u32;
            let rows = ((area.north_deg - area.south_deg) / cell_deg).ceil() as u32;
            let n = u64::from(columns) * u64::from(rows);
            return Ok(wit::SafetyGrid {
                area,
                cell_deg,
                columns,
                rows,
                cells: vec![0b10_10_10_10; n.div_ceil(4) as usize],
            });
        }
        let a = kq::MaskArea {
            south_deg: area.south_deg,
            west_deg: area.west_deg,
            north_deg: area.north_deg,
            east_deg: area.east_deg,
        };
        let o = kq::CheckOptions {
            min_depth_m: options.min_depth_m,
            clearance_m: options.clearance_m,
        };
        let g = cs.safety_mask(a, cell_deg, o).map_err(herr)?;
        Ok(wit::SafetyGrid {
            area: wit::MaskArea {
                south_deg: g.area.south_deg,
                west_deg: g.area.west_deg,
                north_deg: g.area.north_deg,
                east_deg: g.area.east_deg,
            },
            cell_deg: g.cell_deg,
            columns: g.columns,
            rows: g.rows,
            cells: g.cells,
        })
    }

    fn safety_depth_m(&self) -> Result<f64, HostError> {
        if self.busy_after_depth {
            return Ok(10.0);
        }
        Ok(self.charts()?.safety_depth_m())
    }
}

/// `read-grid` as the interface says: the source points inside `area` plus
/// one more beyond each edge, the steps from the one at or before `from` to
/// the one at or after `to`.
pub fn cut(set: &GridSet, area: Bbox, from_ms: i64, to_ms: i64) -> GridSet {
    let g0 = &set.grids[0];
    let (cols, rows) = (g0.columns as usize, g0.rows as usize);
    let dlon = (g0.area.east_deg - g0.area.west_deg) / (cols - 1) as f64;
    let dlat = (g0.area.north_deg - g0.area.south_deg) / (rows - 1) as f64;
    let lon = |c: usize| g0.area.west_deg + c as f64 * dlon;
    let lat = |r: usize| g0.area.north_deg - r as f64 * dlat;
    let inside_c: Vec<usize> = (0..cols)
        .filter(|&c| (area.west_deg..=area.east_deg).contains(&lon(c)))
        .collect();
    let inside_r: Vec<usize> = (0..rows)
        .filter(|&r| (area.south_deg..=area.north_deg).contains(&lat(r)))
        .collect();
    let c0 = inside_c.first().copied().unwrap_or(0).saturating_sub(1);
    let c1 = (inside_c.last().copied().unwrap_or(cols - 1) + 1).min(cols - 1);
    let r0 = inside_r.first().copied().unwrap_or(0).saturating_sub(1);
    let r1 = (inside_r.last().copied().unwrap_or(rows - 1) + 1).min(rows - 1);
    let (ncols, nrows) = (c1 - c0 + 1, r1 - r0 + 1);
    let t = &set.valid_times_ms;
    let i0 = t.iter().rposition(|&x| x <= from_ms).unwrap_or(0);
    let i1 = t.iter().position(|&x| x >= to_ms).unwrap_or(t.len() - 1);
    let per = g0.values.len() / (cols * rows);
    let grids = (i0..=i1)
        .map(|i| {
            let g = &set.grids[i];
            let mut values = Vec::new();
            for comp in 0..per {
                for r in r0..=r1 {
                    for c in c0..=c1 {
                        values.push(g.values[comp * cols * rows + r * cols + c]);
                    }
                }
            }
            WitGrid {
                area: Bbox {
                    south_deg: lat(r1),
                    west_deg: lon(c0),
                    north_deg: lat(r0),
                    east_deg: lon(c1),
                },
                columns: ncols as u32,
                rows: nrows as u32,
                values,
            }
        })
        .collect();
    GridSet {
        run_time_ms: set.run_time_ms,
        valid_times_ms: t[i0..=i1].to_vec(),
        grids,
    }
}

impl FieldSource for FakeHost {
    fn list_fields(&self) -> Result<Vec<FieldInfo>, HostError> {
        Ok(self.fields.clone())
    }
    fn read_grid(
        &self,
        field_id: &str,
        area: Bbox,
        from_ms: i64,
        to_ms: i64,
    ) -> Result<GridSet, HostError> {
        self.reads.set(self.reads.get() + 1);
        let (_, set) = self
            .sets
            .iter()
            .find(|(i, _)| i == field_id)
            .ok_or(HostError::InvalidInput("no such field".into()))?;
        Ok(cut(set, area, from_ms, to_ms))
    }
}

impl Host for FakeHost {
    fn read_file(&self, name: &str) -> Result<Vec<u8>, String> {
        self.files
            .get(name)
            .cloned()
            .ok_or_else(|| format!("{name}: not found"))
    }
}
