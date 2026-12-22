// SPDX-License-Identifier: GPL-3.0-or-later
// Written for Dhruva (design routing-plugin §5.2); no upstream code.

//! The speed model of a power boat: a cruise speed, optional wave and wind
//! tables, and comfort limits.

use crate::table::Table;

/// A power boat profile.
///
/// - `cruise_kn`: speed through the water in flat water and calm air.
/// - `burn_l_h`: fuel burn at that speed. Used as fixed, even when waves
///   slow the boat.
/// - `wave_table`: `Hs\ANGLE` table of speed factors. **With no table the
///   speed is not reduced for waves** ([`PowerProfile::wave_loss_modelled`]
///   says which).
/// - `wind_table`: `Tws\ANGLE` table of factors for boats that slow in a
///   head wind.
/// - limits: `None` means no limit. `max_hs_head_m` applies to waves within
///   45° of the bow, `max_hs_beam_m` to waves from 45° (not included) to
///   135° (included) off the bow. Following seas have only `max_hs_m`.
/// - `tank_l`, `reserve_l`: fuel on board and the part to keep (0 = not
///   given).
#[derive(Debug, Clone)]
pub struct PowerProfile {
    pub cruise_kn: f64,
    pub burn_l_h: f64,
    pub wave_table: Option<Table>,
    pub wind_table: Option<Table>,
    pub max_hs_m: Option<f64>,
    pub max_hs_head_m: Option<f64>,
    pub max_hs_beam_m: Option<f64>,
    pub max_tws_kn: Option<f64>,
    pub tank_l: f64,
    pub reserve_l: f64,
}

/// The angle between the heading and the direction something comes from,
/// folded to 0 (on the bow) .. 180 (astern), the same on both sides.
pub fn angle_off_bow_deg(heading_deg: f64, from_deg: f64) -> f64 {
    let mut d = libm::fmod(from_deg - heading_deg, 360.0);
    if d < 0.0 {
        d += 360.0;
    }
    if d > 180.0 {
        d = 360.0 - d;
    }
    d
}

/// How the waves meet the boat, by the angle between the heading and the
/// direction they come from (the classes the profile's limits use).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum WaveClass {
    /// Within 45° of the bow (45° included). Also used when the height is
    /// known and the direction is not.
    Head,
    /// From 45° (not included) to 135° (included) off the bow.
    Beam,
    /// More than 135° off the bow.
    Following,
}

/// The class of waves coming from `from_deg` (true) for a boat heading
/// `heading_deg` (true). A direction that is not a number counts as head
/// seas, as [`PowerProfile::speed_kn`] does. `None` for a heading or a
/// direction that is infinite.
pub fn wave_class(heading_deg: f64, from_deg: f64) -> Option<WaveClass> {
    if !heading_deg.is_finite() || from_deg.is_infinite() {
        return None;
    }
    if from_deg.is_nan() {
        return Some(WaveClass::Head);
    }
    let a = angle_off_bow_deg(heading_deg, from_deg);
    Some(if a <= 45.0 {
        WaveClass::Head
    } else if a <= 135.0 {
        WaveClass::Beam
    } else {
        WaveClass::Following
    })
}

impl PowerProfile {
    /// True if the profile has a wave table, so the speed falls in waves.
    /// If false, [`PowerProfile::speed_kn`] gives the cruise speed in any
    /// sea that is within the limits, and the panel should say so.
    pub fn wave_loss_modelled(&self) -> bool {
        self.wave_table.is_some()
    }

    /// True if the profile has a wave table or any wave-height limit, so a
    /// run needs a wave forecast to apply it.
    pub fn uses_waves(&self) -> bool {
        self.wave_table.is_some()
            || self.max_hs_m.is_some()
            || self.max_hs_head_m.is_some()
            || self.max_hs_beam_m.is_some()
    }

    /// True if the profile has a wind table or a wind limit, so a run needs
    /// the wind. With neither, the wind is not used at all.
    pub fn uses_wind(&self) -> bool {
        self.wind_table.is_some() || self.max_tws_kn.is_some()
    }

    /// Speed through the water, knots, on `heading_deg` (true), with
    /// `wind` = (true wind speed kn, direction it comes from, true deg) and
    /// `waves` = (significant wave height m, direction they come from, true
    /// deg). `None` for no wind or no waves. A wave direction of NaN means
    /// the height is known but not the direction: the waves are taken as
    /// head seas, for the head limit and the wave table.
    ///
    /// Returns `None` when the boat may not go: over a limit, past the last
    /// row of a table, or a number that is not finite or is negative.
    /// Tables are interpolated bilinearly by the angle off the bow; before
    /// the first row, the first row holds.
    pub fn speed_kn(
        &self,
        heading_deg: f64,
        wind: Option<(f64, f64)>,
        waves: Option<(f64, f64)>,
    ) -> Option<f64> {
        if !heading_deg.is_finite() || !self.cruise_kn.is_finite() || self.cruise_kn < 0.0 {
            return None;
        }
        let mut factor = 1.0;
        if let Some((tws_kn, from_deg)) = wind {
            if !tws_kn.is_finite() || tws_kn < 0.0 || !from_deg.is_finite() {
                return None;
            }
            if self.max_tws_kn.is_some_and(|m| tws_kn > m) {
                return None;
            }
            if let Some(t) = &self.wind_table {
                factor *= t.interpolate(tws_kn, angle_off_bow_deg(heading_deg, from_deg))?;
            }
        }
        if let Some((hs_m, from_deg)) = waves {
            if !hs_m.is_finite() || hs_m < 0.0 || from_deg.is_infinite() {
                return None;
            }
            // Height known, direction missing (NaN): the worst case, head
            // seas, so no limit is ever dropped.
            let a = if from_deg.is_nan() {
                0.0
            } else {
                angle_off_bow_deg(heading_deg, from_deg)
            };
            if self.max_hs_m.is_some_and(|m| hs_m > m) {
                return None;
            }
            if a <= 45.0 {
                if self.max_hs_head_m.is_some_and(|m| hs_m > m) {
                    return None;
                }
            } else if a <= 135.0 && self.max_hs_beam_m.is_some_and(|m| hs_m > m) {
                return None;
            }
            if let Some(t) = &self.wave_table {
                factor *= t.interpolate(hs_m, a)?;
            }
        }
        Some(self.cruise_kn * factor)
    }
}
