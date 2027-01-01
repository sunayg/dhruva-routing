// SPDX-License-Identifier: GPL-3.0-or-later
//! What the job runs in: the app's chart service with its limits, the
//! made-up forecast as the field store's, and the job's own calls.
use dhruva_engine::plugins::chart_query::{ChartData, ChartQuery, Limits};
use dhruva_plugin_protocol as p;
use dhruva_plugin_sdk::dhruva::plugin::chart_query as w;
use dhruva_plugin_sdk::dhruva::plugin::fields::{Bbox, FieldInfo, Grid as WitGrid, GridSet};
use dhruva_plugin_sdk::dhruva::plugin::types as t;
use dhruva_plugin_sdk::prelude::Feature;
use routing_plugin::chart::ChartCalls;
use routing_plugin::fields::FieldSource;
use routing_plugin::job;
use std::cell::{Cell, RefCell};
use std::sync::Arc;
use std::time::{Duration, Instant};

/// The engine takes this many requests a second from a plugin.
const REQUESTS_PER_SECOND: u32 = 100;

#[derive(Clone, Copy, Default)]
pub struct Counts {
    pub check_calls: u64,
    pub segments: u64,
    pub mask_calls: u64,
    pub mask_cells: u64,
    pub depth_calls: u64,
    /// Answered `busy`: the chart service's CPU budget or a call's deadline.
    pub busy: u64,
    /// Answered `rate-limited`.
    pub refused: u64,
    /// In the chart service, s.
    pub chart_s: f64,
    /// Asleep, waiting to ask again, s.
    pub wait_s: f64,
}

impl Counts {
    pub fn since(self, a: Counts) -> Counts {
        Counts {
            check_calls: self.check_calls - a.check_calls,
            segments: self.segments - a.segments,
            mask_calls: self.mask_calls - a.mask_calls,
            mask_cells: self.mask_cells - a.mask_cells,
            depth_calls: self.depth_calls - a.depth_calls,
            busy: self.busy - a.busy,
            refused: self.refused - a.refused,
            chart_s: self.chart_s - a.chart_s,
            wait_s: self.wait_s - a.wait_s,
        }
    }
}

pub struct Host {
    q: ChartQuery,
    forecast: Vec<(FieldInfo, GridSet)>,
    t0: Instant,
    limit_s: f64,
    window: Cell<(Instant, u32)>,
    counts: Cell<Counts>,
    /// The time and the counts as each run of the job began: a run lists the
    /// fields once, first of all.
    marks: RefCell<Vec<(f64, Counts)>>,
}

impl Host {
    pub fn new(
        data: Arc<dyn ChartData>,
        forecast: Vec<(FieldInfo, GridSet)>,
        limit_s: f64,
    ) -> Host {
        Host {
            q: ChartQuery::with_limits(data, Limits::default()),
            forecast,
            t0: Instant::now(),
            limit_s,
            window: Cell::new((Instant::now(), 0)),
            counts: Cell::new(Counts::default()),
            marks: RefCell::new(Vec::new()),
        }
    }

    pub fn counts(&self) -> Counts {
        self.counts.get()
    }

    pub fn tiles_built(&self) -> u64 {
        self.q.tiles_built()
    }

    pub fn timed_out(&self) -> bool {
        self.t0.elapsed().as_secs_f64() > self.limit_s
    }

    /// Each run's seconds and counts, up to now.
    pub fn runs(&self) -> Vec<(f64, Counts)> {
        let mut marks = self.marks.borrow().clone();
        marks.push((self.t0.elapsed().as_secs_f64(), self.counts()));
        marks
            .windows(2)
            .map(|m| (m[1].0 - m[0].0, m[1].1.since(m[0].1)))
            .collect()
    }

    fn count(&self, f: impl FnOnce(&mut Counts)) {
        let mut c = self.counts.get();
        f(&mut c);
        self.counts.set(c);
    }

    /// Counts a request against the second's limit.
    fn request(&self) -> bool {
        let (since, n) = self.window.get();
        if since.elapsed() >= Duration::from_secs(1) {
            self.window.set((Instant::now(), 1));
            return true;
        }
        self.window.set((since, n.saturating_add(1)));
        n < REQUESTS_PER_SECOND
    }

    fn chart<T>(&self, f: impl FnOnce() -> Result<T, p::HostError>) -> Result<T, t::HostError> {
        if !self.request() {
            self.count(|c| c.refused += 1);
            return Err(t::HostError::RateLimited);
        }
        let started = Instant::now();
        let r = f();
        let busy = matches!(r, Err(p::HostError::Busy));
        self.count(|c| {
            c.chart_s += started.elapsed().as_secs_f64();
            c.busy += u64::from(busy);
        });
        r.map_err(|e| match e {
            p::HostError::Busy => t::HostError::Busy,
            p::HostError::TooLarge => t::HostError::TooLarge,
            e => t::HostError::Failed(format!("{e:?}")),
        })
    }
}

fn point(a: t::LatLon) -> p::LatLon {
    p::LatLon {
        lat_deg: a.lat_deg,
        lon_deg: a.lon_deg,
    }
}

fn options(o: &w::CheckOptions) -> p::ChartOptions {
    p::ChartOptions {
        min_depth_m: o.min_depth_m,
        clearance_m: o.clearance_m,
    }
}

impl ChartCalls for Host {
    fn check_segments(
        &self,
        segments: &[w::Segment],
        o: &w::CheckOptions,
    ) -> Result<Vec<w::SegmentResult>, t::HostError> {
        let s: Vec<_> = segments
            .iter()
            .map(|s| p::ChartSegment {
                from: point(s.from),
                to: point(s.to),
            })
            .collect();
        self.count(|c| {
            c.check_calls += 1;
            c.segments += s.len() as u64;
        });
        let r = self.chart(|| self.q.check_segments(&s, &options(o)))?;
        Ok(r.into_iter()
            .map(|r| w::SegmentResult {
                class: match r.class {
                    p::SegmentClass::Land => w::SegmentClass::Land,
                    p::SegmentClass::Shallow => w::SegmentClass::Shallow,
                    p::SegmentClass::Unknown => w::SegmentClass::Unknown,
                    p::SegmentClass::Clear => w::SegmentClass::Clear,
                },
                first_fail: r.first_fail.map(|a| t::LatLon {
                    lat_deg: a.lat_deg,
                    lon_deg: a.lon_deg,
                }),
                base_map_only: r.base_map_only,
            })
            .collect())
    }

    fn safety_mask(
        &self,
        area: w::MaskArea,
        cell_deg: f64,
        o: &w::CheckOptions,
    ) -> Result<w::SafetyGrid, t::HostError> {
        let a = p::MaskArea {
            south_deg: area.south_deg,
            west_deg: area.west_deg,
            north_deg: area.north_deg,
            east_deg: area.east_deg,
        };
        self.count(|c| c.mask_calls += 1);
        let g = self.chart(|| self.q.safety_mask(&a, cell_deg, &options(o)))?;
        self.count(|c| c.mask_cells += u64::from(g.columns) * u64::from(g.rows));
        Ok(w::SafetyGrid {
            area,
            cell_deg: g.cell_deg,
            columns: g.columns,
            rows: g.rows,
            cells: g.cells,
        })
    }

    fn safety_depth_m(&self) -> Result<f64, t::HostError> {
        self.count(|c| c.depth_calls += 1);
        self.chart(|| Ok(crate::charts::SAFETY_DEPTH_M))
    }
}

impl FieldSource for Host {
    fn list_fields(&self) -> Result<Vec<FieldInfo>, t::HostError> {
        self.request();
        self.marks
            .borrow_mut()
            .push((self.t0.elapsed().as_secs_f64(), self.counts()));
        Ok(self.forecast.iter().map(|f| f.0.clone()).collect())
    }

    fn read_grid(
        &self,
        id: &str,
        area: Bbox,
        from_ms: i64,
        to_ms: i64,
    ) -> Result<GridSet, t::HostError> {
        self.request();
        let set = self.forecast.iter().find(|f| f.0.id == id);
        let set = set.ok_or_else(|| t::HostError::InvalidInput("no such field".into()))?;
        Ok(cut(&set.1, area, from_ms, to_ms))
    }
}

/// `read-grid` as the interface says: the points inside `area` and one more
/// beyond each edge, the steps from the one at or before `from` to the one at
/// or after `to`.
fn cut(set: &GridSet, area: Bbox, from_ms: i64, to_ms: i64) -> GridSet {
    let g0 = &set.grids[0];
    let (cols, rows) = (g0.columns as usize, g0.rows as usize);
    let dlon = (g0.area.east_deg - g0.area.west_deg) / (cols - 1) as f64;
    let dlat = (g0.area.north_deg - g0.area.south_deg) / (rows - 1) as f64;
    let lon = |c: usize| g0.area.west_deg + c as f64 * dlon;
    let lat = |r: usize| g0.area.north_deg - r as f64 * dlat;
    let cs: Vec<usize> = (0..cols)
        .filter(|&c| (area.west_deg..=area.east_deg).contains(&lon(c)))
        .collect();
    let rs: Vec<usize> = (0..rows)
        .filter(|&r| (area.south_deg..=area.north_deg).contains(&lat(r)))
        .collect();
    let c0 = cs.first().copied().unwrap_or(0).saturating_sub(1);
    let c1 = (cs.last().copied().unwrap_or(cols - 1) + 1).min(cols - 1);
    let r0 = rs.first().copied().unwrap_or(0).saturating_sub(1);
    let r1 = (rs.last().copied().unwrap_or(rows - 1) + 1).min(rows - 1);
    let t = &set.valid_times_ms;
    let i0 = t.iter().rposition(|&x| x <= from_ms).unwrap_or(0);
    let i1 = t.iter().position(|&x| x >= to_ms).unwrap_or(t.len() - 1);
    let per = g0.values.len() / (cols * rows);
    let grids = (i0..=i1)
        .map(|i| {
            let mut values = Vec::new();
            for comp in 0..per {
                for r in r0..=r1 {
                    let row = comp * cols * rows + r * cols;
                    values.extend_from_slice(&set.grids[i].values[row + c0..=row + c1]);
                }
            }
            WitGrid {
                area: Bbox {
                    south_deg: lat(r1),
                    west_deg: lon(c0),
                    north_deg: lat(r0),
                    east_deg: lon(c1),
                },
                columns: (c1 - c0 + 1) as u32,
                rows: (r1 - r0 + 1) as u32,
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

impl job::JobIo for Host {
    fn cancelled(&self) -> bool {
        self.timed_out()
    }

    fn report(&self, _: Option<f32>, _: &str) {
        self.request();
    }

    fn elapsed_s(&self) -> f64 {
        self.t0.elapsed().as_secs_f64()
    }

    fn sleep_ms(&self, ms: u64) {
        let started = Instant::now();
        routing_plugin::progress::sleep_in_slices(
            ms,
            100,
            || self.timed_out(),
            |s| std::thread::sleep(Duration::from_millis(s)),
        );
        self.count(|c| c.wait_s += started.elapsed().as_secs_f64());
    }

    fn show_isochrones(&self, _: Vec<Feature>) {
        self.request();
    }
}

impl job::Host for Host {
    fn read_file(&self, name: &str) -> Result<Vec<u8>, String> {
        // only the typical boats are used, which need no file
        Err(format!("{name}: not found"))
    }
}
