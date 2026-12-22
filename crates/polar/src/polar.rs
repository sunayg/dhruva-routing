// SPDX-License-Identifier: GPL-3.0-or-later
// Ported from weather_routing_pi src/Polar.cpp and include/Polar.h.
// Copyright (C) 2016 by Sean D'Epagnier (GPL-3.0-or-later).

//! A sail polar with the interpolation of the classic plugin.

use crate::region::Region;
use crate::table::{ParseError, Table, TableKind};
use crate::util::{deg2rad, heading_180, interp_value, positive_degrees, rad2deg};

const DEGREES: usize = 360;

/// Why a speed could not be given (classic `PolarSpeedStatus`, without
/// `Success`), plus [`SpeedStatus::BadInput`] for a NaN or infinite input.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SpeedStatus {
    /// Success, as the classic status code 0. Used by
    /// [`Boat::find_best_polar_status`](crate::Boat::find_best_polar_status).
    Success,
    NegativeWindSpeed,
    NoPolarData,
    /// Too close to the wind: under the polar's first angle.
    AngleTooLow,
    /// Too far downwind: over the polar's last angle.
    AngleTooHigh,
    WindTooLight,
    WindTooStrong,
    /// A faulty polar gave a negative speed.
    NegativeResult,
    InvalidSailConfiguration,
    BadInput,
}

impl core::fmt::Display for SpeedStatus {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.write_str(match self {
            SpeedStatus::Success => "Calculation successful",
            SpeedStatus::NegativeWindSpeed => "Invalid negative wind speed",
            SpeedStatus::NoPolarData => "No polar data available",
            SpeedStatus::AngleTooLow => "Sailing too close to the wind",
            SpeedStatus::AngleTooHigh => "Sailing too far downwind",
            SpeedStatus::WindTooLight => "Wind too light",
            SpeedStatus::WindTooStrong => "Wind too strong for sail plan",
            SpeedStatus::NegativeResult => "Invalid negative boat speed (faulty polar data)",
            SpeedStatus::InvalidSailConfiguration => {
                "No suitable sail configuration for wind conditions"
            }
            SpeedStatus::BadInput => "Angle or wind speed is not a number",
        })
    }
}

/// Indexes into the best-VMG angles.
pub const STARBOARD_UPWIND: usize = 0;
pub const PORT_UPWIND: usize = 1;
pub const STARBOARD_DOWNWIND: usize = 2;
pub const PORT_DOWNWIND: usize = 3;

#[derive(Debug, Clone)]
struct WindSpeed {
    /// `float tws` in the classic: the wind speed of the column, kept as
    /// the nearest `f32`.
    tws: f32,
    /// As the file says; NaN where the cell was blank. `f32`, as the
    /// classic `std::vector<float>`.
    orig: Vec<f32>,
    /// `orig` with the blanks estimated (also `f32`).
    speeds: Vec<f32>,
    /// Best VMG angles (deg, relative to the wind), see [`STARBOARD_UPWIND`]. f32 as the classic.
    vmg: [f32; 4],
}

/// A sail polar: boat speed through the water for a true wind angle (to
/// the wind, 0–180, the same on both tacks) and a true wind speed.
#[derive(Debug, Clone)]
pub struct Polar {
    /// The name given when it was read.
    pub file_name: String,
    /// Added to this polar's speed when the boat picks the fastest one
    /// (classic `m_crossoverpercentage`): 0.05 for "5 %".
    pub cross_over_percentage: f64,
    /// The area of (TWA, TWS) where this polar is the one to use. `None`:
    /// the boat file gave no contour.
    pub cross_over: Option<Region>,
    /// The classic "standalone" contour (where the polar can sail at all).
    pub standalone: Option<Region>,
    /// Angles of the rows (deg to the wind).
    degree_steps: Vec<f64>,
    winds: Vec<WindSpeed>,
    degree_step_index: [usize; DEGREES],
}

impl Polar {
    /// Reads a polar from text. See [`Table::parse_bytes`] for the format.
    pub fn parse(name: &str, text: &str) -> Result<Polar, ParseError> {
        Polar::from_table(&Table::parse(name, text)?)
    }

    /// Reads a polar from bytes, plain or packed with gzip or bzip2.
    pub fn open_bytes(name: &str, bytes: &[u8]) -> Result<Polar, ParseError> {
        Polar::from_table(&Table::open_bytes(name, bytes)?)
    }

    /// Builds a polar from a [`TableKind::Sail`] table and estimates the
    /// blank cells.
    pub fn from_table(t: &Table) -> Result<Polar, ParseError> {
        if t.kind != TableKind::Sail {
            return Err(ParseError::new(&t.name, 0, "not a sail polar (TWA/TWS)"));
        }
        let winds: Vec<WindSpeed> = (0..t.cols.len())
            .map(|i| WindSpeed {
                tws: t.cols[i] as f32,
                orig: (0..t.rows.len()).map(|j| t.cell(j, i) as f32).collect(),
                speeds: Vec::new(),
                vmg: [f32::NAN; 4],
            })
            .collect();
        let mut p = Polar {
            file_name: t.name.clone(),
            cross_over_percentage: 0.0,
            cross_over: None,
            standalone: None,
            degree_steps: t.rows.clone(),
            winds,
            degree_step_index: [0; DEGREES],
        };
        p.update_speeds();
        Ok(p)
    }

    /// The angles of the rows, degrees to the wind.
    pub fn twa_steps(&self) -> &[f64] {
        &self.degree_steps
    }

    /// The wind speeds of the columns, knots.
    pub fn tws_steps(&self) -> Vec<f64> {
        self.winds.iter().map(|w| f64::from(w.tws)).collect()
    }

    /// The speed in the table at row `twa_row` and column `tws_col`, after
    /// estimating (NaN if even that was not possible).
    pub fn table_speed_kn(&self, twa_row: usize, tws_col: usize) -> f64 {
        self.winds
            .get(tws_col)
            .and_then(|w| w.speeds.get(twa_row))
            .map_or(f64::NAN, |&v| f64::from(v))
    }

    /// True if the file left this cell blank (so its speed is an estimate,
    /// or missing if no neighbours allowed one).
    pub fn is_estimated(&self, twa_row: usize, tws_col: usize) -> bool {
        self.winds
            .get(tws_col)
            .and_then(|w| w.orig.get(twa_row))
            .is_none_or(|v| v.is_nan())
    }

    /// All cells the file left blank, as (row, column), by row then column.
    pub fn estimated_cells(&self) -> Vec<(usize, usize)> {
        let mut v = Vec::new();
        for r in 0..self.degree_steps.len() {
            for c in 0..self.winds.len() {
                if self.is_estimated(r, c) {
                    v.push((r, c));
                }
            }
        }
        v
    }

    // ---- wind triangle helpers (Polar::VelocityApparentWind and kin) ----

    /// Apparent wind speed from boat speed `stw_kn`, true wind angle
    /// `w_deg` and true wind speed `vw_kn` (law of cosines; W is flipped by
    /// 180 so that head to wind adds speed).
    pub fn velocity_apparent_wind(stw_kn: f64, w_deg: f64, vw_kn: f64) -> f64 {
        libm::sqrt(
            vw_kn * vw_kn + stw_kn * stw_kn + 2.0 * vw_kn * stw_kn * libm::cos(deg2rad(w_deg)),
        )
    }

    /// Apparent wind angle, signed like `w_deg` (positive on starboard).
    pub fn direction_apparent_wind(aws_kn: f64, stw_kn: f64, w_deg: f64, vw_kn: f64) -> f64 {
        if aws_kn == 0.0 {
            return 0.0; // not defined
        }
        if stw_kn == 0.0 {
            return w_deg; // not moving: apparent wind is true wind
        }
        // slight arithmetic errors can leave the range
        let cos_a = ((aws_kn * aws_kn + stw_kn * stw_kn - vw_kn * vw_kn) / (2.0 * aws_kn * stw_kn))
            .clamp(-1.0, 1.0);
        let ac = libm::acos(cos_a);
        let w = heading_180(w_deg);
        rad2deg(if w > 0.0 { ac } else { -ac })
    }

    /// Same, from the boat speed (the classic two-argument overload).
    pub fn direction_apparent_wind_from_stw(stw_kn: f64, w_deg: f64, vw_kn: f64) -> f64 {
        let aws = Polar::velocity_apparent_wind(stw_kn, w_deg, vw_kn);
        Polar::direction_apparent_wind(aws, stw_kn, w_deg, vw_kn)
    }

    /// True wind speed from apparent wind speed, boat speed and true angle.
    pub fn velocity_true_wind(aws_kn: f64, stw_kn: f64, w_deg: f64) -> f64 {
        let (a, b, c) = (
            1.0,
            2.0 * stw_kn * libm::cos(deg2rad(w_deg)),
            stw_kn * stw_kn - aws_kn * aws_kn,
        );
        let det = b * b - 4.0 * a * c;
        (-b + libm::sqrt(det)) / (2.0 * a)
    }

    /// True wind speed from apparent wind speed and apparent angle
    /// (`VelocityTrueWind2`).
    pub fn velocity_true_wind2(aws_kn: f64, stw_kn: f64, a_deg: f64) -> f64 {
        libm::sqrt(
            aws_kn * aws_kn + stw_kn * stw_kn - 2.0 * aws_kn * stw_kn * libm::cos(deg2rad(a_deg)),
        )
    }

    // ---- reading cells ----

    /// Fills the blank cells (`UpdateSpeeds`).
    fn update_speeds(&mut self) {
        for w in &mut self.winds {
            w.speeds = w.orig.clone();
        }
        // The classic loops `while (InterpolateSpeeds());` and would not
        // stop if a fill came out NaN. Here a pass only counts when it
        // filled a cell, and the number of passes has a cap.
        let cap = self.winds.len() * self.degree_steps.len() + 2;
        for _ in 0..cap {
            if !self.interpolate_speeds() {
                break;
            }
        }
        self.update_degree_step_lookup();
        for i in 0..self.winds.len() {
            self.winds[i].vmg = self.calculate_vmg(i);
        }
    }

    /// One pass over the blank cells (`InterpolateSpeeds`). Returns true if
    /// it filled any. Cells are filled in place, angles in the outer loop.
    fn interpolate_speeds(&mut self) -> bool {
        let mut ret = false;
        let (nw, nd) = (self.winds.len(), self.degree_steps.len());
        for j in 0..nd {
            for i in 0..nw {
                if !self.winds[i].speeds[j].is_nan() {
                    continue;
                }
                // first try higher and lower wind speed
                let mut done = false;
                'wind: for i0 in (0..i).rev() {
                    if self.winds[i0].speeds[j].is_nan() {
                        continue;
                    }
                    for i1 in i + 1..nw {
                        if !self.winds[i1].speeds[j].is_nan() {
                            let v = interp_value(
                                f64::from(self.winds[i].tws),
                                f64::from(self.winds[i0].tws),
                                f64::from(self.winds[i1].tws),
                                f64::from(self.winds[i0].speeds[j]),
                                f64::from(self.winds[i1].speeds[j]),
                            );
                            // stored as `float`
                            self.winds[i].speeds[j] = v as f32;
                            ret |= !v.is_nan();
                            done = true;
                            break 'wind;
                        }
                    }
                }
                if done {
                    continue;
                }
                // now higher and lower angle
                'angle: for j0 in (0..j).rev() {
                    if self.winds[i].speeds[j0].is_nan() {
                        continue;
                    }
                    for j1 in j + 1..nd {
                        if !self.winds[i].speeds[j1].is_nan() {
                            let v = self.estimate_between_angles(i, j, j0, j1);
                            self.winds[i].speeds[j] = v as f32;
                            ret |= !v.is_nan();
                            break 'angle;
                        }
                    }
                }
            }
        }
        ret
    }

    /// The angle estimate: "sailboat transform", stw = sin(A/2) * x.
    fn estimate_between_angles(&self, i: usize, j: usize, j0: usize, j1: usize) -> f64 {
        let (w0, w1) = (self.degree_steps[j0], self.degree_steps[j1]);
        let w = self.degree_steps[j];
        let vw = f64::from(self.winds[i].tws);
        let vb0 = f64::from(self.winds[i].speeds[j0]);
        let vb1 = f64::from(self.winds[i].speeds[j1]);
        let va0 = Polar::velocity_apparent_wind(vb0, w0, vw);
        // (upstream uses vb0 here, not vb1; kept)
        let va1 = Polar::velocity_apparent_wind(vb0, w1, vw);
        let a0 = Polar::direction_apparent_wind(va0, vb0, w0, vw);
        let a1 = Polar::direction_apparent_wind(va1, vb1, w1, vw);

        let x0 = vb0 / libm::sin(deg2rad(a0 / 2.0));
        let x1 = vb1 / libm::sin(deg2rad(a1 / 2.0));

        let mut a = a0;
        let mut stw = vb1;
        let mut c = 0;
        while c < 24 {
            let x = interp_value(a, a0, a1, x0, x1);
            let last_vb = libm::sin(deg2rad(a / 2.0)) * x;
            if (last_vb - stw).abs() < 0.001 {
                break;
            }
            stw = last_vb;
            let aws = Polar::velocity_apparent_wind(stw, w, vw);
            a = Polar::direction_apparent_wind(aws, stw, w, vw);
            c += 1;
        }
        // if the iteration falls outside the range, use simple interpolation
        if a < a0 || a > a1 || c == 24 {
            interp_value(w, w0, w1, vb0, vb1)
        } else {
            stw
        }
    }

    fn update_degree_step_lookup(&mut self) {
        let n = self.degree_steps.len();
        let mut wi = 0usize;
        for d in 0..DEGREES {
            while wi + 1 < n {
                if d as f64 <= self.degree_steps[wi + 1] {
                    break;
                }
                wi += 1;
            }
            self.degree_step_index[d] = wi;
        }
    }

    /// The two wind-speed columns around `tws_kn` (`ClosestVWi`): the first
    /// column from the second on whose speed is over `tws_kn`, and the one
    /// before it; the last two if there is none.
    pub fn closest_tws_index(&self, tws_kn: f64) -> (usize, usize) {
        let n = self.winds.len();
        if n == 0 {
            return (0, 0);
        }
        for (i, w) in self.winds.iter().enumerate().take(n - 1).skip(1) {
            if f64::from(w.tws) > tws_kn {
                return (i - 1, i);
            }
        }
        let vw2 = n - 1;
        (if vw2 > 0 { vw2 - 1 } else { 0 }, vw2)
    }

    // ---- speed ----

    /// Boat speed through the water, knots: `None` if the polar says the
    /// boat cannot sail at this angle and wind speed (angle under the first
    /// or over the last row, wind outside the table's first and last wind
    /// speed, or no value). Interpolated bilinearly as the classic
    /// `Polar::Speed` with `bound = true`. `twa_deg` is relative to the
    /// wind; 0–360 is read as port or starboard, the same speed.
    pub fn speed_kn(&self, twa_deg: f64, tws_kn: f64) -> Option<f64> {
        match self.speed(twa_deg, tws_kn, true, false) {
            Ok(v) if !v.is_nan() => Some(v),
            _ => None,
        }
    }

    /// The classic `Polar::Speed`, with its status.
    ///
    /// - `bound`: refuse a wind speed outside the table. With `false` the
    ///   edge columns are extended in a straight line.
    /// - `optimize_tacking`: if the angle lies between the best upwind and
    ///   downwind VMG angles, sail the VMG angle and return the speed made
    ///   good along the asked course. The angle limits do not apply then.
    ///
    /// The `Ok` value is NaN when the table has no value there.
    pub fn speed(
        &self,
        twa_deg: f64,
        tws_kn: f64,
        bound: bool,
        optimize_tacking: bool,
    ) -> Result<f64, SpeedStatus> {
        if !twa_deg.is_finite() || !tws_kn.is_finite() {
            return Err(SpeedStatus::BadInput);
        }
        if tws_kn < 0.0 {
            return Err(SpeedStatus::NegativeWindSpeed);
        }
        if self.degree_steps.is_empty() || self.winds.is_empty() {
            return Err(SpeedStatus::NoPolarData);
        }
        let mut twa = positive_degrees(twa_deg);
        // assume symmetric
        if twa > 180.0 {
            twa = 360.0 - twa;
        }
        if !optimize_tacking {
            if twa < self.degree_steps[0] {
                return Err(SpeedStatus::AngleTooLow);
            } else if twa > self.degree_steps[self.degree_steps.len() - 1] {
                return Err(SpeedStatus::AngleTooHigh);
            }
        }
        let tws = tws_kn;
        if bound {
            if tws < f64::from(self.winds[0].tws) {
                return Err(SpeedStatus::WindTooLight);
            } else if tws > f64::from(self.winds[self.winds.len() - 1].tws) {
                return Err(SpeedStatus::WindTooStrong);
            }
        }

        let idx = (libm::floor(twa) as i64).clamp(0, DEGREES as i64 - 1) as usize;
        let w1i = self.degree_step_index[idx];
        let mut w2i = w1i + 1;
        if w2i > self.degree_steps.len() - 1 {
            w2i = w1i;
        }
        let (w1, w2) = (self.degree_steps[w1i], self.degree_steps[w2i]);

        let (vw1i, vw2i) = self.closest_tws_index(tws);
        let (ws1, ws2) = (&self.winds[vw1i], &self.winds[vw2i]);

        if optimize_tacking {
            let mut vmg_w = twa as f32;
            if self.vmg_angle(ws1, ws2, tws as f32, &mut vmg_w) {
                // sail the optimal angle and project onto the asked course
                let s = self.speed(vmg_w as f64, tws, bound, false)?;
                return Ok(s * libm::cos(deg2rad(vmg_w as f64)) / libm::cos(deg2rad(twa)));
            }
        }

        let (vw1, vw2) = (f64::from(ws1.tws), f64::from(ws2.tws));
        let (vb11, vb12) = (f64::from(ws1.speeds[w1i]), f64::from(ws1.speeds[w2i]));
        let (vb21, vb22) = (f64::from(ws2.speeds[w1i]), f64::from(ws2.speeds[w2i]));

        let vb1 = interp_value(tws, vw1, vw2, vb11, vb21);
        let vb2 = interp_value(tws, vw1, vw2, vb12, vb22);
        let stw = interp_value(twa, w1, w2, vb1, vb2);

        if stw < 0.0 {
            // faulty polars can extrapolate to a negative speed
            return Err(SpeedStatus::NegativeResult);
        }
        Ok(stw)
    }

    // ---- best VMG ----

    /// The best-VMG angles for a true wind speed (`GetVMGTrueWind`), in
    /// degrees to the wind: `[starboard upwind, port upwind, starboard
    /// downwind, port downwind]` (the indexes [`STARBOARD_UPWIND`] and so
    /// on). Port angles are 360 minus starboard. NaN where `tws_kn` is
    /// outside the two columns found.
    pub fn vmg_true_wind(&self, tws_kn: f64) -> [f32; 4] {
        let mut out = [f32::NAN; 4];
        if self.winds.is_empty() {
            return out;
        }
        let (a, b) = self.closest_tws_index(tws_kn);
        let (ws1, ws2) = (&self.winds[a], &self.winds[b]);
        let (vw1, vw2) = (f64::from(ws1.tws), f64::from(ws2.tws));
        for (i, o) in out.iter_mut().enumerate() {
            if tws_kn < vw1 || tws_kn > vw2 || tws_kn.is_nan() {
                *o = f32::NAN;
            } else {
                *o = interp_value(tws_kn, vw1, vw2, ws1.vmg[i] as f64, ws2.vmg[i] as f64) as f32;
            }
        }
        out
    }

    /// The best angles to the wind for upwind and downwind VMG at this true
    /// wind speed, degrees relative to the wind (0–180, starboard tack; the
    /// port tack is 360 minus these). NaN where the polar does not cover
    /// the wind speed.
    pub fn best_vmg_angles(&self, tws_kn: f64) -> (f64, f64) {
        let v = self.vmg_true_wind(tws_kn);
        (v[STARBOARD_UPWIND] as f64, v[STARBOARD_DOWNWIND] as f64)
    }

    /// `VMGAngle`: true if `w` was moved to a best VMG angle.
    fn vmg_angle(&self, ws1: &WindSpeed, ws2: &WindSpeed, vw: f32, w: &mut f32) -> bool {
        let (v1, v2) = (ws1.vmg, ws2.vmg);
        if *w >= v1[STARBOARD_UPWIND]
            && *w >= v2[STARBOARD_UPWIND]
            && *w <= v1[STARBOARD_DOWNWIND]
            && *w <= v2[STARBOARD_DOWNWIND]
        {
            return false;
        }
        if *w >= v1[PORT_DOWNWIND]
            && *w >= v2[PORT_DOWNWIND]
            && *w <= v1[PORT_UPWIND]
            && *w <= v2[PORT_UPWIND]
        {
            return false;
        }
        let vmg = self.vmg_true_wind(vw as f64);
        if *w < vmg[STARBOARD_UPWIND] || *w > vmg[PORT_UPWIND] {
            *w = vmg[STARBOARD_UPWIND];
            true
        } else {
            // (classic: the downwind branch tests `W > X && W < X` and can
            // never be true; kept)
            false
        }
    }

    /// `CalculateVMG` for wind column `vwi`.
    fn calculate_vmg(&self, vwi: usize) -> [f32; 4] {
        let ws = &self.winds[vwi];
        // limits for port/starboard upwind/downwind
        const LIMITS: [[f64; 2]; 4] = [[0.0, 90.0], [270.0, 360.0], [90.0, 180.0], [180.0, 270.0]];
        let mut values = [f32::NAN; 4];
        for i in 0..4 {
            let upwind = if i < 2 { 1.0 } else { -1.0 };
            let mut max_vb = 0.0;
            let mut max_w = f64::NAN;
            let mut max_wi = 0usize;
            for (wi, &w) in self.degree_steps.iter().enumerate() {
                if w < LIMITS[i][0] || w > LIMITS[i][1] {
                    continue;
                }
                // original speed before optimizing
                let stw = upwind * libm::cos(deg2rad(w)) * f64::from(ws.speeds[wi]);
                if stw > max_vb {
                    max_vb = stw;
                    max_w = w;
                    max_wi = wi;
                }
            }

            // interpolate the best vmg (it often lies between entries)
            if !max_w.is_nan() {
                let n = self.degree_steps.len();
                let wi1 = if max_wi > 0 { max_wi - 1 } else { max_wi };
                let wi2 = if max_wi < n - 1 { max_wi + 1 } else { max_wi };
                let ds = self.degree_steps[max_wi];
                let mut step = (ds - self.degree_steps[wi1])
                    .abs()
                    .max((ds - self.degree_steps[wi2]).abs())
                    / 4.0;
                // (the loop halves the step each time; bounded by 64 rounds)
                let mut rounds = 0;
                while step > 2e-3 && rounds < 64 {
                    let w1 = (max_w - step).max(LIMITS[i][0]);
                    let w2 = (max_w + step).min(LIMITS[i][1]);
                    let vb1 = upwind
                        * libm::cos(deg2rad(w1))
                        * self
                            .speed(w1, f64::from(ws.tws), true, false)
                            .unwrap_or(f64::NAN);
                    let vb2 = upwind
                        * libm::cos(deg2rad(w2))
                        * self
                            .speed(w2, f64::from(ws.tws), true, false)
                            .unwrap_or(f64::NAN);
                    if vb1 > vb2 {
                        max_w = (w1 + max_w) / 2.0;
                    }
                    if vb1 < vb2 {
                        max_w = (w2 + max_w) / 2.0;
                    }
                    step /= 2.0;
                    rounds += 1;
                }
            }
            values[i] = max_w as f32;
        }

        // for symmetric polars
        if self.degree_steps[self.degree_steps.len() - 1] <= 180.0 {
            values[PORT_UPWIND] = 360.0f32 - values[STARBOARD_UPWIND];
            values[PORT_DOWNWIND] = 360.0f32 - values[STARBOARD_DOWNWIND];
        }
        values
    }

    // ---- cross-over ----

    /// The checks `InsideCrossOverContour` makes before it looks at the
    /// contour. Returns the angle and wind speed to test (as `f32`, as the
    /// classic).
    pub(crate) fn cross_over_precheck(
        &self,
        twa_deg: f64,
        tws_kn: f64,
        optimize_tacking: bool,
    ) -> Result<(f32, f32), SpeedStatus> {
        if self.winds.is_empty() || self.degree_steps.is_empty() {
            return Err(SpeedStatus::NoPolarData);
        }
        let mut twa = twa_deg as f32;
        let mut tws = tws_kn as f32;
        if optimize_tacking {
            let (a, b) = self.closest_tws_index(tws as f64);
            let (ws1, ws2) = (&self.winds[a], &self.winds[b]);
            self.vmg_angle(ws1, ws2, tws, &mut twa);
        }
        if tws < 0.0 {
            return Err(SpeedStatus::NegativeWindSpeed);
        }
        if (tws as f64) < f64::from(self.winds[0].tws) {
            return Err(SpeedStatus::WindTooLight);
        }
        if (tws as f64) > f64::from(self.winds[self.winds.len() - 1].tws) {
            return Err(SpeedStatus::WindTooStrong);
        }
        // normalize for symmetry (0-180 degrees)
        twa = twa.abs();
        if twa > 180.0 {
            twa -= 180.0;
        }
        if (twa as f64) < self.degree_steps[0] {
            return Err(SpeedStatus::AngleTooLow);
        }
        if (twa as f64) > self.degree_steps[self.degree_steps.len() - 1] {
            return Err(SpeedStatus::AngleTooHigh);
        }
        // yeah motor boat...
        if tws == 0.0 {
            tws = 0.01;
        }
        Ok((twa, tws))
    }

    /// `InsideCrossOverContour`: is this the polar to use for this angle and
    /// wind speed? `Err` says why not. A polar with no contour
    /// ([`Polar::cross_over`] is `None`) is never inside; [`Boat`](crate::Boat)
    /// decides for those.
    pub fn inside_cross_over(
        &self,
        twa_deg: f64,
        tws_kn: f64,
        optimize_tacking: bool,
    ) -> Result<(), SpeedStatus> {
        let (twa, tws) = self.cross_over_precheck(twa_deg, tws_kn, optimize_tacking)?;
        match &self.cross_over {
            Some(r) if r.contains(twa, tws) => Ok(()),
            _ => Err(SpeedStatus::InvalidSailConfiguration),
        }
    }

    pub(crate) fn min_max_angle(&self) -> Option<(f64, f64)> {
        Some((*self.degree_steps.first()?, *self.degree_steps.last()?))
    }

    pub(crate) fn min_max_tws(&self) -> Option<(f64, f64)> {
        Some((
            f64::from(self.winds.first()?.tws),
            f64::from(self.winds.last()?.tws),
        ))
    }
}
