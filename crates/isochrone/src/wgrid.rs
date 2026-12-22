// SPDX-License-Identifier: GPL-3.0-or-later
//! The `.wgrid` file, version 1 (see `docs/wgrid.md`).
//!
//! The reader works on a byte slice (callers open files), checks every size
//! and limit before it allocates, and returns an error that names the
//! problem. It never panics, whatever the input.

use core::fmt;

pub const MAGIC: &[u8; 4] = b"WGRD";
pub const VERSION: u32 = 1;
/// Fixed part of the header: magic, version, quantity, components, four
/// bounds and three sizes.
pub const HEADER_LEN: usize = 4 + 4 * 3 + 4 * 8 + 3 * 4;

pub const MAX_COLUMNS: u32 = 10_000;
pub const MAX_ROWS: u32 = 10_000;
pub const MAX_STEPS: u32 = 2_000;
pub const MAX_VALUES: u64 = 200_000_000;

/// What a grid holds.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Quantity {
    /// Wind (u east, v north), m/s.
    Wind,
    /// Sea current (u east, v north), m/s.
    Current,
    /// Significant wave height, m.
    WaveHeight,
    /// Mean wave direction, degrees true, the direction waves come from.
    WaveDirection,
}

impl Quantity {
    pub fn code(self) -> u32 {
        match self {
            Quantity::Wind => 1,
            Quantity::Current => 2,
            Quantity::WaveHeight => 3,
            Quantity::WaveDirection => 4,
        }
    }

    pub fn from_code(code: u32) -> Option<Quantity> {
        match code {
            1 => Some(Quantity::Wind),
            2 => Some(Quantity::Current),
            3 => Some(Quantity::WaveHeight),
            4 => Some(Quantity::WaveDirection),
            _ => None,
        }
    }

    /// 2 for vectors (u, v), 1 for scalars.
    pub fn components(self) -> u32 {
        match self {
            Quantity::Wind | Quantity::Current => 2,
            _ => 1,
        }
    }
}

/// Why a grid was refused. The text names the problem.
#[derive(Clone, Debug, PartialEq)]
pub enum WgridError {
    /// The data ends before the header or the body is complete.
    Truncated { needed: u64, have: u64 },
    /// The data length is not the length the header asks for.
    BadLength { expected: u64, have: u64 },
    /// Any other refused field; the text says which.
    Invalid(String),
}

impl fmt::Display for WgridError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            WgridError::Truncated { needed, have } => {
                write!(
                    f,
                    "wgrid: file is truncated: need {needed} bytes, have {have}"
                )
            }
            WgridError::BadLength { expected, have } => {
                write!(
                    f,
                    "wgrid: file length is {have} bytes, header asks for exactly {expected}"
                )
            }
            WgridError::Invalid(s) => write!(f, "wgrid: {s}"),
        }
    }
}

impl std::error::Error for WgridError {}

fn invalid<T>(s: impl Into<String>) -> Result<T, WgridError> {
    Err(WgridError::Invalid(s.into()))
}

/// One quantity on a regular lat/lon grid over several time steps.
#[derive(Clone, Debug, PartialEq)]
pub struct Grid {
    pub quantity: Quantity,
    /// Centre of the southern row, degrees.
    pub south_deg: f64,
    /// Centre of the western column, degrees.
    pub west_deg: f64,
    /// Centre of the northern row, degrees.
    pub north_deg: f64,
    /// Centre of the eastern column, degrees.
    pub east_deg: f64,
    pub columns: u32,
    pub rows: u32,
    /// UTC milliseconds, strictly increasing.
    pub step_times_ms: Vec<i64>,
    /// For each step, for each component, `rows × columns` values row by
    /// row, row 0 the south row, column 0 the west column. `NaN` is no data.
    pub values: Vec<f32>,
}

/// Checks everything except the times and values; returns the value count.
fn check_header(
    quantity: Quantity,
    bounds: [f64; 4],
    columns: u32,
    rows: u32,
    steps: u32,
) -> Result<u64, WgridError> {
    let [south, west, north, east] = bounds;
    let lat_ok = |v: f64| v.is_finite() && (-90.0..=90.0).contains(&v);
    let lon_ok = |v: f64| v.is_finite() && (-180.0..=180.0).contains(&v);
    if !lat_ok(south) {
        return invalid(format!("south_deg {south} is not a latitude in -90..90"));
    }
    if !lon_ok(west) {
        return invalid(format!("west_deg {west} is not a longitude in -180..180"));
    }
    if !lat_ok(north) {
        return invalid(format!("north_deg {north} is not a latitude in -90..90"));
    }
    if !lon_ok(east) {
        return invalid(format!("east_deg {east} is not a longitude in -180..180"));
    }
    if south >= north {
        return invalid(format!("south_deg {south} must be below north_deg {north}"));
    }
    if west >= east {
        return invalid(format!(
            "west_deg {west} must be below east_deg {east} (a grid cannot cross 180 degrees in version 1)"
        ));
    }
    if !(2..=MAX_COLUMNS).contains(&columns) {
        return invalid(format!("columns {columns} is outside 2..={MAX_COLUMNS}"));
    }
    if !(2..=MAX_ROWS).contains(&rows) {
        return invalid(format!("rows {rows} is outside 2..={MAX_ROWS}"));
    }
    if !(1..=MAX_STEPS).contains(&steps) {
        return invalid(format!("steps {steps} is outside 1..={MAX_STEPS}"));
    }
    // Each factor is within its cap, so the product fits u64 easily.
    let n =
        u64::from(columns) * u64::from(rows) * u64::from(steps) * u64::from(quantity.components());
    if n > MAX_VALUES {
        return invalid(format!(
            "too many values: {n} is over the limit of {MAX_VALUES}"
        ));
    }
    Ok(n)
}

fn check_times(times: &[i64]) -> Result<(), WgridError> {
    for (i, w) in times.windows(2).enumerate() {
        if w[1] <= w[0] {
            return invalid(format!(
                "step times must be strictly increasing: step {} ({}) is not after step {} ({})",
                i + 1,
                w[1],
                i,
                w[0]
            ));
        }
    }
    Ok(())
}

/// Checks a whole grid, values included.
fn validate(
    quantity: Quantity,
    bounds: [f64; 4],
    columns: u32,
    rows: u32,
    times: &[i64],
    values: &[f32],
) -> Result<(), WgridError> {
    let steps = u32::try_from(times.len())
        .map_err(|_| WgridError::Invalid("steps does not fit in 32 bits".into()))?;
    let n = check_header(quantity, bounds, columns, rows, steps)?;
    check_times(times)?;
    if values.len() as u64 != n {
        return invalid(format!("expected {n} values, got {}", values.len()));
    }
    if let Some(i) = values.iter().position(|v| v.is_infinite()) {
        return invalid(format!("value {i} is infinite (use NaN for no data)"));
    }
    Ok(())
}

impl Grid {
    /// Builds a grid and checks it as the reader would. `bounds` is
    /// `[south, west, north, east]` in degrees.
    pub fn new(
        quantity: Quantity,
        bounds: [f64; 4],
        columns: u32,
        rows: u32,
        step_times_ms: Vec<i64>,
        values: Vec<f32>,
    ) -> Result<Grid, WgridError> {
        validate(quantity, bounds, columns, rows, &step_times_ms, &values)?;
        Ok(Grid {
            quantity,
            south_deg: bounds[0],
            west_deg: bounds[1],
            north_deg: bounds[2],
            east_deg: bounds[3],
            columns,
            rows,
            step_times_ms,
            values,
        })
    }

    pub fn steps(&self) -> usize {
        self.step_times_ms.len()
    }

    pub fn components(&self) -> usize {
        self.quantity.components() as usize
    }

    /// Row spacing in degrees.
    pub fn dj_deg(&self) -> f64 {
        (self.north_deg - self.south_deg) / f64::from(self.rows - 1)
    }

    /// Column spacing in degrees.
    pub fn di_deg(&self) -> f64 {
        (self.east_deg - self.west_deg) / f64::from(self.columns - 1)
    }

    /// One value; `NaN` for any index outside the grid.
    pub fn value(&self, step: usize, comp: usize, row: usize, col: usize) -> f32 {
        if step >= self.steps()
            || comp >= self.components()
            || row >= self.rows as usize
            || col >= self.columns as usize
        {
            return f32::NAN;
        }
        let plane = self.rows as usize * self.columns as usize;
        let at = (step * self.components() + comp) * plane + row * self.columns as usize + col;
        self.values.get(at).copied().unwrap_or(f32::NAN)
    }

    /// Reads a `.wgrid` file from memory.
    pub fn parse(bytes: &[u8]) -> Result<Grid, WgridError> {
        let have = bytes.len() as u64;
        if bytes.len() < HEADER_LEN {
            // A wrong magic is the better message when we can see it.
            if bytes.len() >= 4 && &bytes[..4] != MAGIC {
                return invalid("bad magic: not a WGRD file");
            }
            return Err(WgridError::Truncated {
                needed: HEADER_LEN as u64,
                have,
            });
        }
        if &bytes[..4] != MAGIC {
            return invalid("bad magic: not a WGRD file");
        }
        let mut r = Reader { b: bytes, at: 4 };
        let version = r.u32();
        if version != VERSION {
            return invalid(format!(
                "version {version} is not supported (this reader reads version {VERSION})"
            ));
        }
        let q_code = r.u32();
        let Some(quantity) = Quantity::from_code(q_code) else {
            return invalid(format!(
                "quantity {q_code} is unknown (1 wind, 2 current, 3 wave height, 4 wave direction)"
            ));
        };
        let comps = r.u32();
        if comps != quantity.components() {
            return invalid(format!(
                "components {comps} does not fit quantity {q_code} (needs {})",
                quantity.components()
            ));
        }
        let bounds = [r.f64(), r.f64(), r.f64(), r.f64()];
        let columns = r.u32();
        let rows = r.u32();
        let steps = r.u32();
        let n = check_header(quantity, bounds, columns, rows, steps)?;

        // All sizes are within their caps: this cannot overflow.
        let expected = HEADER_LEN as u64 + u64::from(steps) * 8 + n * 4;
        if have < expected {
            return Err(WgridError::Truncated {
                needed: expected,
                have,
            });
        }
        if have > expected {
            return Err(WgridError::BadLength { expected, have });
        }

        let mut times = Vec::with_capacity(steps as usize);
        for _ in 0..steps {
            times.push(r.i64());
        }
        check_times(&times)?;

        let mut values = Vec::with_capacity(n as usize);
        for i in 0..n as usize {
            let v = r.f32();
            if v.is_infinite() {
                return invalid(format!("value {i} is infinite (use NaN for no data)"));
            }
            values.push(v);
        }
        Ok(Grid {
            quantity,
            south_deg: bounds[0],
            west_deg: bounds[1],
            north_deg: bounds[2],
            east_deg: bounds[3],
            columns,
            rows,
            step_times_ms: times,
            values,
        })
    }

    /// Writes the file; for tools and tests.
    pub fn to_bytes(&self) -> Result<Vec<u8>, WgridError> {
        // Check again: the fields are public.
        validate(
            self.quantity,
            [self.south_deg, self.west_deg, self.north_deg, self.east_deg],
            self.columns,
            self.rows,
            &self.step_times_ms,
            &self.values,
        )?;
        let mut out =
            Vec::with_capacity(HEADER_LEN + self.step_times_ms.len() * 8 + self.values.len() * 4);
        out.extend_from_slice(MAGIC);
        out.extend_from_slice(&VERSION.to_le_bytes());
        out.extend_from_slice(&self.quantity.code().to_le_bytes());
        out.extend_from_slice(&self.quantity.components().to_le_bytes());
        for v in [self.south_deg, self.west_deg, self.north_deg, self.east_deg] {
            out.extend_from_slice(&v.to_le_bytes());
        }
        out.extend_from_slice(&self.columns.to_le_bytes());
        out.extend_from_slice(&self.rows.to_le_bytes());
        out.extend_from_slice(&(self.step_times_ms.len() as u32).to_le_bytes());
        for t in &self.step_times_ms {
            out.extend_from_slice(&t.to_le_bytes());
        }
        for v in &self.values {
            out.extend_from_slice(&v.to_le_bytes());
        }
        Ok(out)
    }
}

/// Cursor over bytes whose length the caller has already checked.
struct Reader<'a> {
    b: &'a [u8],
    at: usize,
}

impl Reader<'_> {
    fn take<const N: usize>(&mut self) -> [u8; N] {
        let mut a = [0u8; N];
        if let Some(s) = self.b.get(self.at..self.at + N) {
            a.copy_from_slice(s);
        }
        self.at += N;
        a
    }
    fn u32(&mut self) -> u32 {
        u32::from_le_bytes(self.take())
    }
    fn i64(&mut self) -> i64 {
        i64::from_le_bytes(self.take())
    }
    fn f64(&mut self) -> f64 {
        f64::from_le_bytes(self.take())
    }
    fn f32(&mut self) -> f32 {
        f32::from_le_bytes(self.take())
    }
}
