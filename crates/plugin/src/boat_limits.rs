// SPDX-License-Identifier: GPL-3.0-or-later
//! The most wind and the highest waves of each boat (routing method design
//! §6), how long a tack and a gybe take it, and whether it uses its motor or
//! its anchor. The plugin keeps them, one set for a boat.

use crate::job::{BoatSpec, MotorSpec, RunSpec};
use crate::keep::Files;
use isochrone::config::Config;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

const FILE: &str = "boat-limits.json";
/// Least, most and step of the wind limit, knots.
pub const WIND_KN: (f64, f64, f64) = (10.0, 60.0, 1.0);
/// Least, most and step of the wave limit, metres.
pub const WAVES_M: (f64, f64, f64) = (0.5, 15.0, 0.5);
/// Least, most and step of the time for a tack or a gybe, minutes. Not
/// less: a turn that costs nearly nothing is taken every few hundred metres.
pub const TURN_MIN: (f64, f64, f64) = (0.5, 15.0, 0.5);
/// Least, most and step of the downwind limit, degrees off the wind.
pub const DOWNWIND_DEG: (f64, f64, f64) = (120.0, 180.0, 5.0);
/// Least, most and step of the speed below which the motor is used, knots.
pub const MOTOR_BELOW_KN: (f64, f64, f64) = (0.5, 10.0, 0.5);
/// Least, most and step of the speed under motor, knots.
pub const MOTOR_KN: (f64, f64, f64) = (1.0, 15.0, 0.5);
/// Least, most and step of the deepest water to anchor in, metres.
pub const ANCHOR_DEPTH_M: (f64, f64, f64) = (3.0, 50.0, 1.0);

#[derive(Clone, Copy, Debug, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct BoatLimits {
    pub most_wind_kn: f64,
    pub highest_waves_m: f64,
    /// Time for a tack, minutes.
    pub tack_min: f64,
    /// Time for a gybe, minutes.
    pub gybe_min: f64,
    /// A sailing boat is steered no farther off the wind than this, degrees.
    pub downwind_deg: f64,
    /// A sailing boat uses its motor in light wind.
    pub motor: bool,
    /// It motors when it would sail slower than this, knots.
    pub motor_below_kn: f64,
    /// Its speed under motor, knots.
    pub motor_kn: f64,
    /// A sailing boat may wait at anchor.
    pub anchor: bool,
    /// The deepest water it anchors in, metres.
    pub anchor_deepest_m: f64,
}

impl Default for BoatLimits {
    fn default() -> BoatLimits {
        BoatLimits {
            most_wind_kn: 30.0,
            highest_waves_m: 4.0,
            tack_min: 1.0,
            gybe_min: 1.0,
            downwind_deg: 160.0,
            motor: false,
            motor_below_kn: 3.0,
            motor_kn: 5.0,
            anchor: false,
            anchor_deepest_m: 15.0,
        }
    }
}

/// `v` inside the range; one that is no number is the usual.
fn held(v: f64, (min, max, _): (f64, f64, f64), usual: f64) -> f64 {
    if v.is_finite() {
        v.clamp(min, max)
    } else {
        usual
    }
}

impl BoatLimits {
    pub fn held(self) -> BoatLimits {
        let usual = BoatLimits::default();
        BoatLimits {
            most_wind_kn: held(self.most_wind_kn, WIND_KN, usual.most_wind_kn),
            highest_waves_m: held(self.highest_waves_m, WAVES_M, usual.highest_waves_m),
            tack_min: held(self.tack_min, TURN_MIN, usual.tack_min),
            gybe_min: held(self.gybe_min, TURN_MIN, usual.gybe_min),
            downwind_deg: held(self.downwind_deg, DOWNWIND_DEG, usual.downwind_deg),
            motor: self.motor,
            motor_below_kn: held(self.motor_below_kn, MOTOR_BELOW_KN, usual.motor_below_kn),
            motor_kn: held(self.motor_kn, MOTOR_KN, usual.motor_kn),
            anchor: self.anchor,
            anchor_deepest_m: held(
                self.anchor_deepest_m,
                ANCHOR_DEPTH_M,
                usual.anchor_deepest_m,
            ),
        }
    }
}

/// What a boat's limits are kept under. Every motor boat is the one motor
/// boat, whatever its speed.
fn key(boat: &BoatSpec) -> String {
    match boat {
        BoatSpec::Typical(id) => format!("typical:{id}"),
        BoatSpec::File(name) => format!("file:{name}"),
        BoatSpec::Motor { .. } => "motor".to_string(),
    }
}

/// The limits of all the boats, as kept.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Kept {
    boats: BTreeMap<String, BoatLimits>,
    /// What was kept could not be read, and every boat has the usual ones.
    pub unreadable: bool,
}

impl Kept {
    pub fn load(files: &dyn Files) -> Kept {
        if !files.exists(FILE) {
            return Kept::default();
        }
        let read = files
            .read(FILE)
            .ok()
            .and_then(|b| serde_json::from_slice(&b).ok());
        match read {
            Some(boats) => Kept {
                boats,
                unreadable: false,
            },
            None => Kept {
                unreadable: true,
                ..Kept::default()
            },
        }
    }

    pub fn of(&self, boat: &BoatSpec) -> BoatLimits {
        self.boats
            .get(&key(boat))
            .copied()
            .unwrap_or_default()
            .held()
    }

    /// Was `spec` asked with limits other than its boat's now?
    pub fn differ(&self, spec: &RunSpec) -> bool {
        let l = self.of(&spec.boat);
        let other = |a: Option<f64>, b: f64| a.is_none_or(|a| (a - b).abs() > 1e-6);
        // a plan from before there were turn times used the usual ones, and
        // a motor boat never turns
        let usual = BoatLimits::default();
        let turns = !matches!(spec.boat, BoatSpec::Motor { .. });
        let turned = |s: Option<f64>, min: f64, usual: f64| {
            turns && (s.unwrap_or(usual * 60.0) - min * 60.0).abs() > 1e-6
        };
        let motored = match (spec.motor, l.motor && turns) {
            (None, false) => false,
            (Some(m), true) => {
                other(Some(m.below_kn), l.motor_below_kn) || other(Some(m.kn), l.motor_kn)
            }
            _ => true,
        };
        let anchored = match (spec.anchor, l.anchor && turns) {
            (None, false) => false,
            (Some(m), true) => other(Some(m), l.anchor_deepest_m),
            _ => true,
        };
        let downwind = spec.downwind_deg.or(Some(usual.downwind_deg));
        motored
            || (turns && other(downwind, l.downwind_deg))
            || anchored
            || other(spec.max_wind_kn, l.most_wind_kn)
            || other(spec.max_waves_m, l.highest_waves_m)
            || turned(spec.tack_s, l.tack_min, usual.tack_min)
            || turned(spec.gybe_s, l.gybe_min, usual.gybe_min)
    }

    /// Puts the limits of the request's boat in it.
    pub fn apply(&self, spec: &mut RunSpec) {
        let l = self.of(&spec.boat);
        spec.max_wind_kn = Some(l.most_wind_kn);
        spec.max_waves_m = Some(l.highest_waves_m);
        spec.tack_s = Some(l.tack_min * 60.0);
        spec.gybe_s = Some(l.gybe_min * 60.0);
        let sails = !matches!(spec.boat, BoatSpec::Motor { .. });
        spec.downwind_deg = sails.then_some(l.downwind_deg);
        spec.needed_motor_kn = sails.then_some(l.motor_kn);
        spec.motor = (l.motor && sails).then_some(MotorSpec {
            below_kn: l.motor_below_kn,
            kn: l.motor_kn,
        });
        spec.anchor = (l.anchor && sails).then_some(l.anchor_deepest_m);
    }
}

pub fn load(files: &dyn Files, boat: &BoatSpec) -> BoatLimits {
    Kept::load(files).of(boat)
}

pub fn save(files: &dyn Files, boat: &BoatSpec, l: BoatLimits) -> Result<(), String> {
    let mut kept = Kept::load(files);
    kept.boats.insert(key(boat), l.held());
    let bytes = serde_json::to_vec(&kept.boats).map_err(|e| e.to_string())?;
    files.write(FILE, &bytes)
}

/// The request's limits as walls of a search. A request with none (an old
/// plan) leaves the settings as they are.
pub fn set_walls(spec: &RunSpec, cfg: &mut Config) {
    let usual = BoatLimits::default();
    if let Some(kn) = spec.max_wind_kn {
        cfg.max_true_wind_kn = held(kn, WIND_KN, usual.most_wind_kn);
    }
    if let Some(m) = spec.max_waves_m {
        cfg.max_swell_m = held(m, WAVES_M, usual.highest_waves_m);
    }
    let turn = (TURN_MIN.0 * 60.0, TURN_MIN.1 * 60.0, TURN_MIN.2 * 60.0);
    if let Some(s) = spec.tack_s {
        cfg.tacking_time_s = held(s, turn, usual.tack_min * 60.0);
    }
    if let Some(s) = spec.gybe_s {
        cfg.jibing_time_s = held(s, turn, usual.gybe_min * 60.0);
    }
    if let Some(deg) = spec.downwind_deg {
        cfg.to_deg = held(deg, DOWNWIND_DEG, usual.downwind_deg);
    }
    if let Some(kn) = spec.needed_motor_kn {
        cfg.motor_speed_kn = held(kn, MOTOR_KN, usual.motor_kn);
    }
    if let Some(m) = spec.motor {
        cfg.use_motor = true;
        cfg.motor_speed_threshold_kn = held(m.below_kn, MOTOR_BELOW_KN, usual.motor_below_kn);
        cfg.motor_speed_kn = held(m.kn, MOTOR_KN, usual.motor_kn);
    }
    if let Some(m) = spec.anchor {
        cfg.anchor_deepest_m = Some(held(m, ANCHOR_DEPTH_M, usual.anchor_deepest_m));
    }
}
