// SPDX-License-Identifier: GPL-3.0-or-later
//! The limits of a route: how far off land, how deep, and what is looked
//! at. The person changes them in the panel, and the plugin keeps them.

use crate::job::RunSpec;
use crate::keep::Files;
use serde::{Deserialize, Serialize};
use serde_json::Value;

const FILE: &str = "limits.json";
/// Deepest least depth taken, metres.
const MAX_DEPTH_M: f64 = 50.0;
/// Furthest off land taken, nautical miles.
const MAX_OFF_LAND_NM: f64 = 5.0;
const M_PER_NM: f64 = 1852.0;

#[derive(Clone, Copy, Debug, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct Limits {
    /// Clearance from land and dangers, nautical miles.
    pub off_land_nm: f64,
    /// Depth the boat needs, metres. None: the chart's safety depth. A run
    /// never goes under the chart's, whatever is set here.
    pub min_depth_m: Option<f64>,
    pub avoid_unknown: bool,
    pub currents: bool,
    pub waves: bool,
    /// What was kept could not be read, and these are the usual ones.
    #[serde(skip)]
    pub unreadable: bool,
}

/// The least depth a run goes by: what is set, but never under the chart's
/// safety depth, where that can be read.
pub fn run_min_depth_m(set_m: f64, chart_m: Option<f64>) -> f64 {
    set_m.max(chart_m.unwrap_or(0.0))
}

impl Default for Limits {
    fn default() -> Limits {
        Limits {
            off_land_nm: 0.1,
            min_depth_m: None,
            avoid_unknown: false,
            currents: false,
            waves: false,
            unreadable: false,
        }
    }
}

impl Limits {
    /// Numbers held inside their ranges; one that is no number is the usual.
    fn held(mut self) -> Limits {
        self.off_land_nm = if self.off_land_nm.is_finite() {
            self.off_land_nm.clamp(0.0, MAX_OFF_LAND_NM)
        } else {
            Limits::default().off_land_nm
        };
        self.min_depth_m = self
            .min_depth_m
            .filter(|d| d.is_finite() && *d > 0.0)
            .map(|d| d.min(MAX_DEPTH_M));
        self
    }

    /// What was kept. The first time, what was set on the settings page of
    /// an older version (`old_json`) is taken over and kept.
    pub fn load(files: &dyn Files, old_json: Option<&str>) -> Limits {
        if files.exists(FILE) {
            return match files
                .read(FILE)
                .ok()
                .and_then(|b| serde_json::from_slice::<Limits>(&b).ok())
            {
                Some(l) => l.held(),
                None => Limits {
                    unreadable: true,
                    ..Limits::default()
                },
            };
        }
        let Some(old) = old_json.and_then(Limits::from_old) else {
            return Limits::default();
        };
        // not kept (a full disk): taken over again next time
        let _ = old.save(files);
        old
    }

    fn from_old(json: &str) -> Option<Limits> {
        let v: Value = serde_json::from_str(json).ok()?;
        let o = v.as_object().filter(|o| !o.is_empty())?;
        let d = Limits::default();
        let flag = |k: &str| o.get(k).and_then(Value::as_bool);
        let num = |k: &str| o.get(k).and_then(Value::as_f64);
        let l = Limits {
            off_land_nm: num("clearance_nm").unwrap_or(d.off_land_nm),
            min_depth_m: num("min_depth_m"),
            avoid_unknown: flag("avoid_unknown").unwrap_or(d.avoid_unknown),
            currents: flag("currents").unwrap_or(d.currents),
            waves: flag("waves").unwrap_or(d.waves),
            unreadable: false,
        };
        Some(l.held())
    }

    pub fn save(&self, files: &dyn Files) -> Result<(), String> {
        let bytes = serde_json::to_vec(&self.held()).map_err(|e| e.to_string())?;
        files.write(FILE, &bytes)
    }

    /// Was `spec` asked with limits other than these?
    pub fn differ(&self, spec: &RunSpec, boats: &crate::boat_limits::Kept) -> bool {
        let mut now = spec.clone();
        self.apply(&mut now);
        // a number that has been through a file may be a hair off
        let other = |a: Option<f64>, b: Option<f64>| match (a, b) {
            (Some(a), Some(b)) => (a - b).abs() > 1e-6,
            (a, b) => a != b,
        };
        boats.differ(spec)
            || now.currents != spec.currents
            || now.waves != spec.waves
            || now.avoid_unknown != spec.avoid_unknown
            || other(now.min_depth_m, spec.min_depth_m)
            || other(now.clearance_m, spec.clearance_m)
    }

    /// The clearance a run keeps, metres.
    pub fn clearance_m(&self) -> f64 {
        self.held().off_land_nm * M_PER_NM
    }

    /// Puts the limits in a request.
    pub fn apply(&self, spec: &mut RunSpec) {
        let l = self.held();
        spec.currents = l.currents;
        spec.waves = l.waves;
        spec.min_depth_m = l.min_depth_m;
        spec.clearance_m = Some(l.clearance_m());
        spec.avoid_unknown = l.avoid_unknown;
    }
}
