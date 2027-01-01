// SPDX-License-Identifier: GPL-3.0-or-later
//! The most wind and the highest waves of each boat (routing method design
//! §6). The plugin keeps them, one pair for a boat.

use crate::job::{BoatSpec, RunSpec};
use crate::keep::Files;
use isochrone::config::Config;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

const FILE: &str = "boat-limits.json";
/// Least, most and step of the wind limit, knots.
pub const WIND_KN: (f64, f64, f64) = (10.0, 60.0, 1.0);
/// Least, most and step of the wave limit, metres.
pub const WAVES_M: (f64, f64, f64) = (0.5, 15.0, 0.5);

#[derive(Clone, Copy, Debug, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct BoatLimits {
    pub most_wind_kn: f64,
    pub highest_waves_m: f64,
}

impl Default for BoatLimits {
    fn default() -> BoatLimits {
        BoatLimits {
            most_wind_kn: 30.0,
            highest_waves_m: 4.0,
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
        other(spec.max_wind_kn, l.most_wind_kn) || other(spec.max_waves_m, l.highest_waves_m)
    }

    /// Puts the limits of the request's boat in it.
    pub fn apply(&self, spec: &mut RunSpec) {
        let l = self.of(&spec.boat);
        spec.max_wind_kn = Some(l.most_wind_kn);
        spec.max_waves_m = Some(l.highest_waves_m);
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
}
