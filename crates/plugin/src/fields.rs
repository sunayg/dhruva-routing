// SPDX-License-Identifier: GPL-3.0-or-later
//! Weather from the field store (design §4.1).
//!
//! The weather plugin publishes fields; routing lists them, picks one wind
//! forecast (the newest run that covers the start, with every other
//! candidate shown: no silent winner), and copies what it needs **once per
//! run** with `fields.read-grid`. The engine then samples its own copy, with
//! the classic interpolation (`isochrone::weather::GridWeather`), so the
//! same numbers give the same route as from a file.
//!
//! The weather plugin need not be running: the store answers from what was
//! published.

use dhruva_plugin_sdk::dhruva::plugin::fields::{
    Bbox, FieldInfo, FieldLevel, FieldQuantity, Grid as WitGrid, GridSet,
};
use dhruva_plugin_sdk::dhruva::plugin::types::HostError;
use isochrone::geo::{LatLon, gc_distance_nm};
use isochrone::weather::{Coverage, GridWeather, Waves, Weather};
use isochrone::wgrid::{Grid, Quantity};

/// The wind a run uses is at this height (m).
const WIND_HEIGHT_M: f64 = 10.0;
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
}

impl core::fmt::Display for WeatherProblem {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        match self {
            WeatherProblem::NoWind => f.write_str("Routing needs a wind forecast for this area."),
            WeatherProblem::ChoiceGone(_) => {
                f.write_str("The forecast you chose is not there any more. Choose again.")
            }
            WeatherProblem::Crosses180 => {
                f.write_str("Routing across 180° longitude is not supported yet.")
            }
            WeatherProblem::BadPosition => f.write_str("The start or end is not a place."),
            WeatherProblem::Read(t) => write!(f, "Could not read the forecast: {t}"),
            WeatherProblem::Grid(t) => write!(f, "The forecast cannot be used: {t}"),
        }
    }
}

fn read_problem(e: &HostError) -> WeatherProblem {
    WeatherProblem::Read(match e {
        HostError::NotAllowed => "not allowed: the forecast permission is off".to_string(),
        HostError::InvalidInput(t) => format!("refused ({t})"),
        HostError::RateLimited => "too many requests".to_string(),
        HostError::TooLarge => "the forecast is too large".to_string(),
        HostError::Busy => "the field store is busy".to_string(),
        HostError::Unavailable(t) => format!("not available ({t})"),
        HostError::Failed(t) => format!("failed ({t})"),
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

/// The field store's grids as the engine's grid: the other way round, and
/// checked.
pub fn wgrid_from_grid_set(set: &GridSet, quantity: Quantity) -> Result<Grid, String> {
    let first = set.grids.first().ok_or("no grids")?;
    if set.valid_times_ms.len() != set.grids.len() {
        return Err("the times and the grids do not match".to_string());
    }
    let (columns, rows) = (first.columns, first.rows);
    let (cols, nrows) = (columns as usize, rows as usize);
    let comps = components(quantity);
    let mut values = Vec::with_capacity(set.grids.len() * comps * cols * nrows);
    for g in &set.grids {
        if (g.columns, g.rows) != (columns, rows) || !same_box(&g.area, &first.area) {
            return Err("the grids differ in shape or area".to_string());
        }
        if g.values.len() != comps * cols * nrows {
            return Err(format!(
                "a grid has {} values, {} expected",
                g.values.len(),
                comps * cols * nrows
            ));
        }
        for comp in 0..comps {
            for south_row in 0..nrows {
                let north_row = nrows - 1 - south_row;
                let at = comp * cols * nrows + north_row * cols;
                values.extend_from_slice(&g.values[at..at + cols]);
            }
        }
    }
    let a = first.area;
    Grid::new(
        quantity,
        [a.south_deg, a.west_deg, a.north_deg, a.east_deg],
        columns,
        rows,
        set.valid_times_ms.clone(),
        values,
    )
    .map_err(|e| format!("{e:?}"))
}

// ------------------------------------------------------------------ choosing

fn same_box(a: &Bbox, b: &Bbox) -> bool {
    a.south_deg == b.south_deg
        && a.west_deg == b.west_deg
        && a.north_deg == b.north_deg
        && a.east_deg == b.east_deg
}

fn covers(area: &Bbox, at: LatLon) -> bool {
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

/// Newest run first, then the one that reaches furthest, then by id (so
/// the order is always the same).
fn newest_first(v: &mut [Choice]) {
    v.sort_by(|a, b| {
        b.run_time_ms
            .cmp(&a.run_time_ms)
            .then(b.last_valid_ms.cmp(&a.last_valid_ms))
            .then(a.field_id.cmp(&b.field_id))
    });
}

/// Every wind forecast (10 m) that covers `start`, newest first. Only the
/// western part (`part` 0) of a field that crosses 180° is read, for now.
pub fn wind_choices(fields: &[FieldInfo], start: LatLon) -> Vec<Choice> {
    let mut v: Vec<Choice> = fields
        .iter()
        .filter(|f| {
            f.meta.quantity == FieldQuantity::WindMps
                && f.meta.part == 0
                && matches!(f.meta.level, FieldLevel::HeightM(h) if h == WIND_HEIGHT_M)
                && covers(&f.area, start)
        })
        .filter_map(choice_of)
        .collect();
    newest_first(&mut v);
    v
}

/// The person's choice if there is one, else the newest run. A choice that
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
    wgrid_from_grid_set(&set, quantity).map_err(WeatherProblem::Grid)
}

/// A scalar or vector field of `quantity` that covers the start, from the
/// same publisher and dataset as the wind if there is one, else the newest.
fn same_dataset_first(
    fields: &[FieldInfo],
    quantity: FieldQuantity,
    start: LatLon,
    wind: &Choice,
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
        let fields = src.list_fields().map_err(|e| read_problem(&e))?;
        let choices = wind_choices(&fields, start);
        let wind = pick_wind(&choices, pinned)?.clone();
        let (area, clipped) = read_area(start, end)?;
        let mut notes = Vec::new();
        if clipped {
            notes.push("The forecast area was cut at the pole or at 180°.".to_string());
        }

        let wind_grid = read_set(
            src,
            &wind.field_id,
            area,
            departure_ms,
            wind.last_valid_ms,
            Quantity::Wind,
        )?;
        let mut used = vec![wind.field_id.clone()];
        let mut grids = GridWeather::new(wind_grid).map_err(|e| WeatherProblem::Grid(e.0))?;

        if want.currents {
            match same_dataset_first(&fields, FieldQuantity::CurrentMps, start, &wind) {
                Some(c) => {
                    let g = read_set(
                        src,
                        &c.field_id,
                        area,
                        departure_ms,
                        c.last_valid_ms,
                        Quantity::Current,
                    )?;
                    grids = grids
                        .with_current(g)
                        .map_err(|e| WeatherProblem::Grid(e.0))?;
                    used.push(c.field_id);
                }
                None => notes.push("No current forecast: currents are not used.".to_string()),
            }
        }

        if want.waves {
            let hs = same_dataset_first(&fields, FieldQuantity::WaveHeightM, start, &wind);
            let dir = same_dataset_first(&fields, FieldQuantity::WaveDirMeanFromDeg, start, &wind);
            match (hs, dir) {
                (Some(hs), Some(dir)) => {
                    let h = read_set(
                        src,
                        &hs.field_id,
                        area,
                        departure_ms,
                        hs.last_valid_ms,
                        Quantity::WaveHeight,
                    )?;
                    let d = read_set(
                        src,
                        &dir.field_id,
                        area,
                        departure_ms,
                        dir.last_valid_ms,
                        Quantity::WaveDirection,
                    )?;
                    grids = grids
                        .with_waves(h, d)
                        .map_err(|e| WeatherProblem::Grid(e.0))?;
                    used.push(hs.field_id);
                    used.push(dir.field_id);
                }
                _ => notes.push(
                    "No wave forecast: speed not reduced for waves, wave limits not checked"
                        .to_string(),
                ),
            }
        }

        Ok(FieldWeather {
            grids,
            wind,
            choices,
            used,
            notes,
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

    fn covers(&self, t_ms: i64, with_current: bool) -> Coverage {
        self.grids.covers(t_ms, with_current)
    }
}
