// SPDX-License-Identifier: GPL-3.0-or-later
//! Weather from the field store (design §4.1).
//!
//! Other plugins publish fields; routing lists them, picks one wind forecast
//! (the newest that covers the start when the boat leaves, with every other
//! candidate shown: no silent winner), and copies what it needs **once per
//! run** with `fields.read-grid`. The engine then samples its own copy, with
//! the classic interpolation (`isochrone::weather::GridWeather`), so the
//! same numbers give the same route as from a file.
//!
//! The publisher need not be running: the store answers from what was
//! published.

use crate::text;
use dhruva_plugin_sdk::dhruva::plugin::fields::{
    Bbox, FieldInfo, FieldLevel, FieldQuantity, Grid as WitGrid, GridSet,
};
use dhruva_plugin_sdk::dhruva::plugin::types::HostError;
use isochrone::geo::{LatLon, gc_distance_nm};
use isochrone::weather::{Coverage, GridWeather, Waves, Weather};
use isochrone::wgrid::{Grid, Quantity};

/// The wind a run uses is at this height (m).
pub(crate) const WIND_HEIGHT_M: f64 = 10.0;
/// The read area grows by the passage's length, at most this much (degrees).
const MAX_GROW_DEG: f64 = 20.0;
const NM_PER_DEG: f64 = 60.0;

/// The two calls of `fields` a run needs.
pub trait FieldSource {
    fn list_fields(&self) -> Result<Vec<FieldInfo>, HostError>;
    fn read_grid(
        &self,
        field_id: &str,
        area: Bbox,
        from_ms: i64,
        to_ms: i64,
    ) -> Result<GridSet, HostError>;
}

/// What the run needs besides wind.
#[derive(Clone, Copy, Debug)]
pub struct Want {
    /// "Use currents".
    pub currents: bool,
    /// Wave height and direction (a max-swell limit, or a power boat).
    pub waves: bool,
}

/// One wind forecast that covers the start: what the panel shows ("Wind:
/// ECMWF IFS 0.25°, run 06Z, 9 h ago").
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Choice {
    pub field_id: String,
    pub publisher: String,
    pub dataset: String,
    /// The model name.
    pub source: String,
    pub run_time_ms: i64,
    pub first_valid_ms: i64,
    pub last_valid_ms: i64,
}

#[derive(Debug, PartialEq, Eq)]
pub enum WeatherProblem {
    /// No wind forecast covers the start.
    NoWind,
    /// Some cover the start, none at the leaving time.
    NoWindThen,
    /// The forecast the person chose is gone.
    ChoiceGone(String),
    /// The passage crosses 180° longitude (not supported yet).
    Crosses180,
    /// A position that is not a place.
    BadPosition,
    /// `fields` refused or failed.
    Read(String),
    /// What came back cannot be used.
    Grid(String),
    /// The copy would pass the run's budget; nothing was read.
    TooBig {
        needed_bytes: u64,
        limit_bytes: u64,
        wind: Box<Choice>,
        choices: Vec<Choice>,
    },
}

impl core::fmt::Display for WeatherProblem {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        match self {
            WeatherProblem::NoWind => f.write_str(text::WARN_NO_WIND),
            WeatherProblem::NoWindThen => f.write_str(text::NO_WIND_THEN),
            WeatherProblem::ChoiceGone(_) => f.write_str(text::WARN_CHOICE_GONE),
            WeatherProblem::Crosses180 => f.write_str(text::WARN_180),
            WeatherProblem::BadPosition => f.write_str(text::WARN_BAD_POS),
            WeatherProblem::Read(t) => f.write_str(&text::forecast_not_read(t)),
            WeatherProblem::Grid(t) => f.write_str(&text::forecast_unusable(t)),
            WeatherProblem::TooBig { .. } => f.write_str(text::TOO_BIG),
        }
    }
}

fn read_problem(e: &HostError) -> WeatherProblem {
    WeatherProblem::Read(match e {
        HostError::NotAllowed => text::REASON_NO_PERMISSION.to_string(),
        HostError::InvalidInput(t) => text::refused(t),
        HostError::RateLimited => text::REASON_RATE.to_string(),
        HostError::TooLarge => text::REASON_TOO_LARGE.to_string(),
        HostError::Busy => text::REASON_BUSY.to_string(),
        HostError::Unavailable(t) => text::unavailable(t),
        HostError::Failed(t) => text::failed(t),
        HostError::Offline => text::REASON_OFFLINE.to_string(),
        HostError::TimedOut => text::REASON_TIMED_OUT.to_string(),
        HostError::NoRoom => text::REASON_NO_ROOM.to_string(),
        HostError::NotFound => text::REASON_NOT_FOUND.to_string(),
    })
}

// ------------------------------------------------------------------ grids

fn components(q: Quantity) -> usize {
    q.components() as usize
}

/// A `.wgrid`-shaped grid (row 0 the south row; per step, per component) as
/// the field store's: one grid for each step, **row 0 the north row**, a
/// vector's u values then its v values. For tests and the probe (a plugin
/// publishes its own fields this way).
pub fn grid_set_from_wgrid(g: &Grid, run_time_ms: i64) -> GridSet {
    let (cols, rows) = (g.columns as usize, g.rows as usize);
    let area = Bbox {
        south_deg: g.south_deg,
        west_deg: g.west_deg,
        north_deg: g.north_deg,
        east_deg: g.east_deg,
    };
    let comps = components(g.quantity);
    let grids = (0..g.steps())
        .map(|step| {
            let mut values = Vec::with_capacity(comps * cols * rows);
            for comp in 0..comps {
                for north_row in 0..rows {
                    let south_row = rows - 1 - north_row;
                    for col in 0..cols {
                        values.push(g.value(step, comp, south_row, col));
                    }
                }
            }
            WitGrid {
                area,
                columns: g.columns,
                rows: g.rows,
                values,
            }
        })
        .collect();
    GridSet {
        run_time_ms,
        valid_times_ms: g.step_times_ms.clone(),
        grids,
    }
}

/// What a run may take besides the forecast's own end.
#[derive(Clone, Copy, Debug)]
pub struct Limits {
    /// Read no step past the first one at or after this time (the longest
    /// passage the settings allow).
    pub until_ms: i64,
    /// The run's whole budget; the copies of the weather count against it.
    pub budget_bytes: u64,
}

impl Limits {
    pub const NONE: Limits = Limits {
        until_ms: i64::MAX,
        budget_bytes: u64::MAX,
    };
}

/// Checks the shape of one grid of a set and appends it, north row first
/// turned south row first, to `values`.
fn append_grid(
    values: &mut Vec<f32>,
    g: &WitGrid,
    first: (u32, u32, &Bbox),
    comps: usize,
) -> Result<(), String> {
    let (columns, rows, area) = first;
    let (cols, nrows) = (columns as usize, rows as usize);
    if (g.columns, g.rows) != (columns, rows) || !same_box(&g.area, area) {
        return Err(text::GRIDS_DIFFER.to_string());
    }
    if g.values.len() != comps * cols * nrows {
        return Err(text::grid_values(g.values.len(), comps * cols * nrows));
    }
    for comp in 0..comps {
        for south_row in 0..nrows {
            let north_row = nrows - 1 - south_row;
            let at = comp * cols * nrows + north_row * cols;
            values.extend_from_slice(&g.values[at..at + cols]);
        }
    }
    Ok(())
}

fn finish_grid(
    first: &WitGrid,
    times: Vec<i64>,
    values: Vec<f32>,
    quantity: Quantity,
) -> Result<Grid, String> {
    let a = first.area;
    Grid::new(
        quantity,
        [a.south_deg, a.west_deg, a.north_deg, a.east_deg],
        first.columns,
        first.rows,
        times,
        values,
    )
    .map_err(|_| text::GRID_INVALID.to_string())
}

/// The field store's grids as the engine's grid: the other way round, and
/// checked.
pub fn wgrid_from_grid_set(set: &GridSet, quantity: Quantity) -> Result<Grid, String> {
    let first = set.grids.first().ok_or(text::GRIDS_NONE)?;
    if set.valid_times_ms.len() != set.grids.len() {
        return Err(text::GRIDS_TIMES.to_string());
    }
    let comps = components(quantity);
    let shape = (first.columns, first.rows, &first.area);
    let mut values =
        Vec::with_capacity(set.grids.len() * comps * first.columns as usize * first.rows as usize);
    for g in &set.grids {
        append_grid(&mut values, g, shape, comps)?;
    }
    finish_grid(first, set.valid_times_ms.clone(), values, quantity)
}

/// The same, taking the set: each grid of it is dropped as soon as it is
/// copied, so the set and the whole copy are not both full at the end.
pub fn grid_from_set(set: GridSet, quantity: Quantity) -> Result<Grid, String> {
    let GridSet {
        valid_times_ms,
        grids,
        ..
    } = set;
    if grids.is_empty() {
        return Err(text::GRIDS_NONE.to_string());
    }
    if valid_times_ms.len() != grids.len() {
        return Err(text::GRIDS_TIMES.to_string());
    }
    let comps = components(quantity);
    let (columns, rows, area) = (grids[0].columns, grids[0].rows, grids[0].area);
    let mut values = Vec::with_capacity(grids.len() * comps * columns as usize * rows as usize);
    let mut head: Option<WitGrid> = None;
    for g in grids {
        append_grid(&mut values, &g, (columns, rows, &area), comps)?;
        if head.is_none() {
            // keep the shape of the first grid, not its numbers
            head = Some(WitGrid {
                area: g.area,
                columns: g.columns,
                rows: g.rows,
                values: Vec::new(),
            });
        }
    }
    let first = head.ok_or(text::GRIDS_NONE)?;
    finish_grid(&first, valid_times_ms, values, quantity)
}

// ------------------------------------------------------------------ choosing

fn same_box(a: &Bbox, b: &Bbox) -> bool {
    a.south_deg == b.south_deg
        && a.west_deg == b.west_deg
        && a.north_deg == b.north_deg
        && a.east_deg == b.east_deg
}

pub(crate) fn covers(area: &Bbox, at: LatLon) -> bool {
    (area.south_deg..=area.north_deg).contains(&at.lat_deg)
        && (area.west_deg..=area.east_deg).contains(&at.lon_deg)
}

fn is_surface(l: &FieldLevel) -> bool {
    matches!(l, FieldLevel::Surface)
}

fn choice_of(f: &FieldInfo) -> Option<Choice> {
    let m = &f.meta;
    Some(Choice {
        field_id: f.id.clone(),
        publisher: f.publisher.clone(),
        dataset: m.dataset.clone(),
        source: m.source.clone(),
        run_time_ms: m.run_time_ms,
        first_valid_ms: *m.valid_times_ms.first()?,
        last_valid_ms: *m.valid_times_ms.last()?,
    })
}

fn is_wind(f: &&FieldInfo) -> bool {
    f.meta.quantity == FieldQuantity::WindMps
        && f.meta.part == 0
        && matches!(f.meta.level, FieldLevel::HeightM(h) if h == WIND_HEIGHT_M)
}

/// Every wind forecast (10 m), wherever and whenever it is for.
pub fn all_winds(fields: &[FieldInfo]) -> Vec<Choice> {
    fields
        .iter()
        .filter(is_wind)
        .filter_map(choice_of)
        .collect()
}

/// Every wind forecast over `start`, whenever it is for.
pub fn winds_at(fields: &[FieldInfo], start: LatLon) -> Vec<Choice> {
    let mut v: Vec<Choice> = fields
        .iter()
        .filter(is_wind)
        .filter(|f| covers(&f.area, start))
        .filter_map(choice_of)
        .collect();
    v.sort_by(|a, b| {
        b.run_time_ms
            .cmp(&a.run_time_ms)
            .then(b.last_valid_ms.cmp(&a.last_valid_ms))
            .then(a.field_id.cmp(&b.field_id))
    });
    v
}

/// The winds that cover `start` at the leaving time, the one to use first:
/// the newest run, then the one that reaches furthest, then by id. What the
/// chart shows plays no part. Only the western part (`part` 0) of a field
/// that crosses 180° is read, for now.
pub fn wind_choices(fields: &[FieldInfo], start: LatLon, leave_ms: i64) -> Vec<Choice> {
    let mut v = winds_at(fields, start);
    v.retain(|c| (c.first_valid_ms..=c.last_valid_ms).contains(&leave_ms));
    v
}

/// The person's choice if there is one, else the first of the choices. A choice that
/// is no longer there is a problem, never a quiet switch to another.
pub fn pick_wind<'a>(
    choices: &'a [Choice],
    pinned: Option<&str>,
) -> Result<&'a Choice, WeatherProblem> {
    match pinned {
        Some(id) => choices
            .iter()
            .find(|c| c.field_id == id)
            .ok_or_else(|| WeatherProblem::ChoiceGone(id.to_string())),
        None => choices.first().ok_or(WeatherProblem::NoWind),
    }
}

// ------------------------------------------------------------------ by hand

const MS_PER_KN: f64 = 1852.0 / 3600.0;

/// The same wind everywhere in `area` from `from_ms` to `to_ms`: `tws_kn`
/// blowing from `from_deg` (true).
pub fn uniform_wind(area: Bbox, from_ms: i64, to_ms: i64, tws_kn: f64, from_deg: f64) -> Grid {
    let speed = tws_kn * MS_PER_KN;
    let from = from_deg.to_radians();
    let u = (-speed * libm::sin(from)) as f32;
    let v = (-speed * libm::cos(from)) as f32;
    // two steps of four corners: all u, then all v
    let step = [u, u, u, u, v, v, v, v];
    let values = [step, step].concat();
    let south = area.south_deg.min(89.0);
    let west = area.west_deg.min(179.0);
    Grid::new(
        Quantity::Wind,
        [
            south,
            west,
            area.north_deg.max(south + 0.01),
            area.east_deg.max(west + 0.01),
        ],
        2,
        2,
        vec![from_ms, to_ms.max(from_ms.saturating_add(1))],
        values,
    )
    .expect("a grid of four corners")
}

/// Where a run's wind comes from.
#[derive(Clone, Copy)]
enum Source<'a> {
    Forecast(Option<&'a str>),
    Uniform { tws_kn: f64, from_deg: f64 },
}

/// The longest a wind set by hand is made for, when the run has no end.
const HAND_SPAN_MS: i64 = 400 * 86_400_000;

fn hand_choice(until_ms: i64) -> Choice {
    Choice {
        field_id: String::new(),
        publisher: String::new(),
        dataset: String::new(),
        source: text::WIND_BY_HAND.to_string(),
        run_time_ms: 0,
        first_valid_ms: 0,
        last_valid_ms: until_ms,
    }
}

// ------------------------------------------------------------------ the area

fn is_place(p: LatLon) -> bool {
    p.lat_deg.is_finite()
        && p.lon_deg.is_finite()
        && (-90.0..=90.0).contains(&p.lat_deg)
        && (-180.0..=180.0).contains(&p.lon_deg)
}

/// The box round the start and end, grown by the start–end distance on each
/// side (at most 20°) so that the widest diverted course can be reached.
/// Cut at the poles and at ±180°; the flag says it was cut. A passage that
/// crosses 180° is refused.
pub fn read_area(start: LatLon, end: LatLon) -> Result<(Bbox, bool), WeatherProblem> {
    if !is_place(start) || !is_place(end) {
        return Err(WeatherProblem::BadPosition);
    }
    if (start.lon_deg - end.lon_deg).abs() > 180.0 {
        return Err(WeatherProblem::Crosses180);
    }
    let grow_nm = gc_distance_nm(start, end);
    let (lat0, lat1) = (
        start.lat_deg.min(end.lat_deg),
        start.lat_deg.max(end.lat_deg),
    );
    let (lon0, lon1) = (
        start.lon_deg.min(end.lon_deg),
        start.lon_deg.max(end.lon_deg),
    );
    let grow_lat = (grow_nm / NM_PER_DEG).min(MAX_GROW_DEG);
    let cos = libm::cos(lat0.abs().max(lat1.abs()).to_radians()).max(0.05);
    let grow_lon = (grow_nm / NM_PER_DEG / cos).min(MAX_GROW_DEG);
    let want = Bbox {
        south_deg: lat0 - grow_lat,
        west_deg: lon0 - grow_lon,
        north_deg: lat1 + grow_lat,
        east_deg: lon1 + grow_lon,
    };
    let area = Bbox {
        south_deg: want.south_deg.max(-90.0),
        west_deg: want.west_deg.max(-180.0),
        north_deg: want.north_deg.min(90.0),
        east_deg: want.east_deg.min(180.0),
    };
    Ok((area, !same_box(&area, &want)))
}

// ------------------------------------------------------------------ reading

/// The weather of one run: grids copied from the field store and sampled
/// from memory, and where they came from.
pub struct FieldWeather {
    grids: GridWeather,
    /// The wind forecast used.
    pub wind: Choice,
    /// Every wind forecast that covered the start (for the panel's choice).
    pub choices: Vec<Choice>,
    /// The field ids read: if one is replaced or dropped, the result is
    /// stale.
    pub used: Vec<String>,
    /// Things to tell the person ("No wave forecast: …").
    pub notes: Vec<String>,
    /// Currents were asked for, but no current run covers the departure.
    /// The job turns this into a warning.
    pub no_currents: bool,
    /// When the currents used end.
    pub currents_end_ms: Option<i64>,
    /// Bytes of the copies held.
    pub bytes: u64,
    /// The first step the run can start from: the latest first step of the
    /// wind and (if used) the current.
    pub starts_ms: i64,
}

fn read_set(
    src: &dyn FieldSource,
    id: &str,
    area: Bbox,
    from_ms: i64,
    to_ms: i64,
    quantity: Quantity,
) -> Result<Grid, WeatherProblem> {
    let set = src
        .read_grid(id, area, from_ms.min(to_ms), to_ms)
        .map_err(|e| read_problem(&e))?;
    grid_from_set(set, quantity).map_err(WeatherProblem::Grid)
}

fn grid_bytes(g: &Grid) -> u64 {
    g.values.len() as u64 * 4
}

/// What reading `f` over `area` and `from…to` will hold, from the field's
/// own description (nothing is read yet): its points in the area (with a
/// margin of a point on each edge, as the store gives) times the steps
/// from the one at or before `from` to the one at or after `to`, times the
/// components, as f32.
fn estimate_bytes(f: &FieldInfo, comps: u64, area: &Bbox, from_ms: i64, to_ms: i64) -> u64 {
    let along = |lo: f64, hi: f64, f_lo: f64, f_hi: f64, n: u32| -> u64 {
        let n = u64::from(n.max(1));
        if n == 1 {
            return 1;
        }
        let d = (f_hi - f_lo) / (n - 1) as f64;
        let overlap = (hi.min(f_hi) - lo.max(f_lo)).max(0.0);
        if !(d.is_finite() && d > 0.0 && overlap.is_finite()) {
            return n;
        }
        (((overlap / d).ceil() as u64).saturating_add(3)).min(n)
    };
    let cols = along(
        area.west_deg,
        area.east_deg,
        f.area.west_deg,
        f.area.east_deg,
        f.columns,
    );
    let rows = along(
        area.south_deg,
        area.north_deg,
        f.area.south_deg,
        f.area.north_deg,
        f.rows,
    );
    let t = &f.meta.valid_times_ms;
    let steps = if t.is_empty() {
        1
    } else {
        let i0 = t.iter().rposition(|&x| x <= from_ms).unwrap_or(0);
        let i1 = t.iter().position(|&x| x >= to_ms).unwrap_or(t.len() - 1);
        (i1.max(i0) - i0 + 1) as u64
    };
    comps
        .saturating_mul(cols)
        .saturating_mul(rows)
        .saturating_mul(steps)
        .saturating_mul(4)
}

/// A scalar or vector field of `quantity` that covers the start, from the
/// same publisher and dataset as the wind if there is one, else the newest.
///
/// With `at_ms`, only a field whose forecast covers that time counts.
fn same_dataset_first(
    fields: &[FieldInfo],
    quantity: FieldQuantity,
    start: LatLon,
    wind: &Choice,
    at_ms: Option<i64>,
) -> Option<Choice> {
    let mut v: Vec<(bool, Choice)> = fields
        .iter()
        .filter(|f| {
            f.meta.quantity == quantity
                && f.meta.part == 0
                && is_surface(&f.meta.level)
                && covers(&f.area, start)
        })
        .filter_map(|f| {
            let c = choice_of(f)?;
            if at_ms.is_some_and(|t| t < c.first_valid_ms || t > c.last_valid_ms) {
                return None;
            }
            Some((
                c.publisher == wind.publisher && c.dataset == wind.dataset,
                c,
            ))
        })
        .collect();
    v.sort_by(|(sa, a), (sb, b)| {
        sb.cmp(sa)
            .then(b.run_time_ms.cmp(&a.run_time_ms))
            .then(b.last_valid_ms.cmp(&a.last_valid_ms))
            .then(a.field_id.cmp(&b.field_id))
    });
    v.into_iter().next().map(|(_, c)| c)
}

/// One read planned: which field, as which quantity, how many components.
struct Plan {
    field_id: String,
    quantity: Quantity,
    comps: u64,
    to_ms: i64,
}

impl FieldWeather {
    /// Reads the weather for a run from `departure_ms` to the end of the
    /// forecast: one `read-grid` for each quantity, no more, as the run's own
    /// copy. `pinned` is the id of the wind field the person chose.
    pub fn load(
        src: &dyn FieldSource,
        start: LatLon,
        end: LatLon,
        departure_ms: i64,
        want: Want,
        pinned: Option<&str>,
    ) -> Result<FieldWeather, WeatherProblem> {
        FieldWeather::load_within(src, start, end, departure_ms, want, pinned, Limits::NONE)
    }

    /// As [`load`](FieldWeather::load), reading no step past `limits.until_ms`
    /// (the longest passage the settings allow), and refusing with
    /// [`WeatherProblem::TooBig`], before anything is read, a copy that
    /// would pass `limits.budget_bytes`. The budget counts what is kept
    /// plus, for the quantity being converted, the set from the store and
    /// its copy together.
    pub fn load_within(
        src: &dyn FieldSource,
        start: LatLon,
        end: LatLon,
        departure_ms: i64,
        want: Want,
        pinned: Option<&str>,
        limits: Limits,
    ) -> Result<FieldWeather, WeatherProblem> {
        let from = Source::Forecast(pinned);
        FieldWeather::load_from(src, start, end, departure_ms, want, from, limits)
    }

    /// As [`load_within`](FieldWeather::load_within), with the same wind
    /// everywhere and always (set by hand, or none at all). Currents and
    /// waves are still read.
    #[allow(clippy::too_many_arguments)]
    pub fn load_uniform(
        src: &dyn FieldSource,
        start: LatLon,
        end: LatLon,
        departure_ms: i64,
        want: Want,
        tws_kn: f64,
        from_deg: f64,
        limits: Limits,
    ) -> Result<FieldWeather, WeatherProblem> {
        let from = Source::Uniform { tws_kn, from_deg };
        FieldWeather::load_from(src, start, end, departure_ms, want, from, limits)
    }

    fn load_from(
        src: &dyn FieldSource,
        start: LatLon,
        end: LatLon,
        departure_ms: i64,
        want: Want,
        source: Source<'_>,
        limits: Limits,
    ) -> Result<FieldWeather, WeatherProblem> {
        let listed = src.list_fields().map_err(|e| read_problem(&e));
        let (fields, choices, wind) = match source {
            Source::Forecast(pinned) => {
                let fields = listed?;
                let choices = wind_choices(&fields, start, departure_ms);
                // the person's own pick is used whenever it is for: the run
                // then says that it starts later or has ended
                let wind = match pinned {
                    Some(_) => pick_wind(&winds_at(&fields, start), pinned)?.clone(),
                    None if choices.is_empty() && !winds_at(&fields, start).is_empty() => {
                        return Err(WeatherProblem::NoWindThen);
                    }
                    None => pick_wind(&choices, None)?.clone(),
                };
                (fields, choices, wind)
            }
            // no forecast is needed: without the list there are only no
            // currents and no waves, and those are said
            Source::Uniform { .. } => {
                let wind = hand_choice(limits.until_ms);
                (listed.unwrap_or_default(), Vec::new(), wind)
            }
        };
        let (area, clipped) = read_area(start, end)?;
        let mut notes = Vec::new();
        let mut no_currents = false;
        let mut currents_end_ms = None;
        if clipped {
            notes.push(text::AREA_CUT.to_string());
        }
        let to_of = |c: &Choice| c.last_valid_ms.min(limits.until_ms);

        // 1. what will be read
        let mut plans = Vec::new();
        if matches!(source, Source::Forecast(_)) {
            plans.push(Plan {
                field_id: wind.field_id.clone(),
                quantity: Quantity::Wind,
                comps: 2,
                to_ms: to_of(&wind),
            });
        }
        if want.currents {
            // by area and by time, as the waves: a run that does not cover
            // the departure is no current
            match same_dataset_first(
                &fields,
                FieldQuantity::CurrentMps,
                start,
                &wind,
                Some(departure_ms),
            ) {
                Some(c) => plans.push(Plan {
                    to_ms: to_of(&c),
                    field_id: c.field_id,
                    quantity: Quantity::Current,
                    comps: 2,
                }),
                None => no_currents = true,
            }
        }
        if want.waves {
            let at = Some(departure_ms);
            let hs = same_dataset_first(&fields, FieldQuantity::WaveHeightM, start, &wind, at);
            let dir =
                same_dataset_first(&fields, FieldQuantity::WaveDirMeanFromDeg, start, &wind, at);
            match (hs, dir) {
                (Some(hs), Some(dir)) => {
                    plans.push(Plan {
                        to_ms: to_of(&hs),
                        field_id: hs.field_id,
                        quantity: Quantity::WaveHeight,
                        comps: 1,
                    });
                    plans.push(Plan {
                        to_ms: to_of(&dir),
                        field_id: dir.field_id,
                        quantity: Quantity::WaveDirection,
                        comps: 1,
                    });
                }
                (Some(_), None) => notes.push(text::NO_WAVES_DIR.to_string()),
                (None, _) => {
                    let any =
                        same_dataset_first(&fields, FieldQuantity::WaveHeightM, start, &wind, None)
                            .is_some();
                    notes.push(
                        if any {
                            text::NO_WAVES_TIME
                        } else {
                            text::NO_WAVES
                        }
                        .to_string(),
                    );
                }
            }
        }

        // 2. what it will hold, before any of it is read
        let mut kept = 0u64;
        let mut peak = 0u64;
        for p in &plans {
            let b = fields
                .iter()
                .find(|f| f.id == p.field_id)
                .map(|f| estimate_bytes(f, p.comps, &area, departure_ms, p.to_ms))
                .unwrap_or(0);
            peak = peak.max(kept.saturating_add(b.saturating_mul(2)));
            kept = kept.saturating_add(b);
        }
        if peak > limits.budget_bytes {
            return Err(WeatherProblem::TooBig {
                needed_bytes: peak,
                limit_bytes: limits.budget_bytes,
                wind: Box::new(wind),
                choices,
            });
        }

        // 3. read, one quantity at a time
        let mut used = Vec::new();
        let mut bytes = 0u64;
        let mut starts_ms = i64::MIN;
        let mut grids: Option<GridWeather> = None;
        let mut pending_hs: Option<Grid> = None;
        if let Source::Uniform { tws_kn, from_deg } = source {
            let from = departure_ms.saturating_sub(3_600_000);
            let to = limits.until_ms.min(from.saturating_add(HAND_SPAN_MS));
            let g = uniform_wind(area, from, to, tws_kn, from_deg);
            bytes = grid_bytes(&g);
            starts_ms = from;
            let bad = |e: isochrone::weather::WeatherError| WeatherProblem::Grid(e.0);
            grids = Some(GridWeather::new(g).map_err(bad)?);
        }
        for p in plans {
            let g = read_set(src, &p.field_id, area, departure_ms, p.to_ms, p.quantity)?;
            bytes = bytes.saturating_add(grid_bytes(&g));
            if p.quantity != Quantity::WaveHeight && p.quantity != Quantity::WaveDirection {
                starts_ms = starts_ms.max(g.step_times_ms.first().copied().unwrap_or(i64::MIN));
            }
            used.push(p.field_id);
            let bad = |e: isochrone::weather::WeatherError| WeatherProblem::Grid(e.0);
            match p.quantity {
                Quantity::Wind => grids = Some(GridWeather::new(g).map_err(bad)?),
                Quantity::Current => {
                    currents_end_ms = g.step_times_ms.last().copied();
                    grids = Some(
                        grids
                            .take()
                            .expect("wind first")
                            .with_current(g)
                            .map_err(bad)?,
                    )
                }
                Quantity::WaveHeight => pending_hs = Some(g),
                _ => {
                    let hs = pending_hs.take().expect("height before direction");
                    grids = Some(
                        grids
                            .take()
                            .expect("wind first")
                            .with_waves(hs, g)
                            .map_err(bad)?,
                    )
                }
            }
        }
        Ok(FieldWeather {
            grids: grids.expect("wind first"),
            wind,
            choices,
            used,
            notes,
            no_currents,
            currents_end_ms,
            bytes,
            starts_ms,
        })
    }
}

impl Weather for FieldWeather {
    fn wind(&self, at: LatLon, t_ms: i64) -> Option<(f64, f64)> {
        self.grids.wind(at, t_ms)
    }

    fn current(&self, at: LatLon, t_ms: i64) -> Option<(f64, f64)> {
        self.grids.current(at, t_ms)
    }

    fn waves(&self, at: LatLon, t_ms: i64) -> Option<Waves> {
        self.grids.waves(at, t_ms)
    }

    fn wind_polar(&self, at: LatLon, t_ms: i64) -> Option<(f64, f64)> {
        self.grids.wind_polar(at, t_ms)
    }

    fn current_polar(&self, at: LatLon, t_ms: i64) -> Option<(f64, f64)> {
        self.grids.current_polar(at, t_ms)
    }

    /// The wind's end is the forecast's end. Currents that end before it (a
    /// few days, often) count as none from there on, as where there are
    /// none, and the job says so.
    fn covers(&self, t_ms: i64, _with_current: bool) -> Coverage {
        self.grids.covers(t_ms, false)
    }
}
