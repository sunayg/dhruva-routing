// SPDX-License-Identifier: GPL-3.0-or-later
//! The plugin's settings page (review item 1): currents, waves, depth,
//! clearance and unknown depth. The app draws the page from the schema; the
//! plugin reads the values with `settings.get` each time the panel is made
//! and puts them in the request.

use crate::job::RunSpec;
use crate::text;
use serde_json::{Value, json};

/// What the person set (or the defaults).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Settings {
    pub currents: bool,
    pub waves: bool,
    /// Depth the boat needs, metres. 0: the chart's own safety depth.
    pub min_depth_m: f64,
    /// Clearance from land and dangers, nautical miles.
    pub clearance_nm: f64,
    pub avoid_unknown: bool,
}

impl Default for Settings {
    fn default() -> Settings {
        Settings {
            currents: false,
            waves: false,
            min_depth_m: 0.0,
            clearance_nm: 0.1,
            avoid_unknown: false,
        }
    }
}

/// Deepest minimum depth the page takes, metres.
const MAX_DEPTH_M: f64 = 50.0;
/// Largest clearance the page takes, nautical miles.
const MAX_CLEARANCE_NM: f64 = 5.0;
const M_PER_NM: f64 = 1852.0;

impl Settings {
    /// Settings from the host's JSON. A missing value or one of the wrong
    /// type is the default; numbers are held inside the schema's ranges.
    pub fn parse(json: &str) -> Settings {
        let d = Settings::default();
        let Ok(v) = serde_json::from_str::<Value>(json) else {
            return d;
        };
        let flag = |k: &str, d: bool| v.get(k).and_then(Value::as_bool).unwrap_or(d);
        let num = |k: &str, d: f64, max: f64| {
            v.get(k)
                .and_then(Value::as_f64)
                .filter(|x| x.is_finite())
                .map_or(d, |x| x.clamp(0.0, max))
        };
        Settings {
            currents: flag("currents", d.currents),
            waves: flag("waves", d.waves),
            min_depth_m: num("min_depth_m", d.min_depth_m, MAX_DEPTH_M),
            clearance_nm: num("clearance_nm", d.clearance_nm, MAX_CLEARANCE_NM),
            avoid_unknown: flag("avoid_unknown", d.avoid_unknown),
        }
    }

    /// Puts the settings in a request. A minimum depth of 0 leaves the
    /// request without one: the chart's own safety depth is used (the run
    /// takes the deeper of the two, so a setting can only raise it).
    pub fn apply(&self, spec: &mut RunSpec) {
        spec.currents = self.currents;
        spec.waves = self.waves;
        spec.min_depth_m = (self.min_depth_m > 0.0).then_some(self.min_depth_m);
        spec.clearance_m = Some(self.clearance_nm * M_PER_NM);
        spec.avoid_unknown = self.avoid_unknown;
    }
}

/// The settings page, as the JSON Schema subset of the plugin design
/// (types, title, description, default, minimum, maximum and a unit).
pub fn schema() -> String {
    let d = Settings::default();
    json!({
        "type": "object",
        "properties": {
            "currents": {
                "type": "boolean",
                "title": text::SET_CURRENTS,
                "default": d.currents,
            },
            "waves": {
                "type": "boolean",
                "title": text::SET_WAVES,
                "default": d.waves,
            },
            "min_depth_m": {
                "type": "number",
                "title": text::SET_MIN_DEPTH,
                "description": text::SET_MIN_DEPTH_NOTE,
                "x-unit": "m",
                "minimum": 0,
                "maximum": MAX_DEPTH_M,
                "default": d.min_depth_m,
            },
            "clearance_nm": {
                "type": "number",
                "title": text::SET_CLEARANCE,
                "x-unit": "nm",
                "minimum": 0,
                "maximum": MAX_CLEARANCE_NM,
                "default": d.clearance_nm,
            },
            "avoid_unknown": {
                "type": "boolean",
                "title": text::SET_AVOID_UNKNOWN,
                "default": d.avoid_unknown,
            },
        },
    })
    .to_string()
}
