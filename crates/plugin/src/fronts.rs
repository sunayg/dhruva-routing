// SPDX-License-Identifier: GPL-3.0-or-later
//! The isochrones of each route found, for the chart. Kept beside the
//! routes in a file of their own: a [`Found`] is copied and compared often.
//! Whatever is wrong with the file, only lines are lost, never a route.

use crate::keep::Files;
use crate::routes::{Found, MAX_ROUTES, Routes};
use serde::{Deserialize, Serialize};
use serde_json::Value;

const FILE: &str = "isochrones.json";
/// The Isochrones switch: `true` or `false`.
const SWITCH_FILE: &str = "show-isochrones.json";

/// A line: `[lat, lon]` points, degrees.
pub type Ring = Vec<[f64; 2]>;
/// The lines of one time.
pub type Front = Vec<Ring>;

/// The most fronts kept of a route: the newest and the older ones drawn.
pub const MAX_FRONTS: usize = 13;
/// The most points of a line, its first again at the end.
pub const MAX_RING_POINTS: usize = 201;
/// The most points kept of a route.
pub const MAX_ROUTE_POINTS: usize = 6_000;
/// More than [`Fronts::save`] ever writes.
const MAX_FILE_BYTES: usize = 2 << 20;

/// The lines of one route. The letter and the time it was found name it: a
/// route found again keeps its letter and never gets the old lines.
#[derive(Clone, Debug, Serialize, Deserialize)]
struct Kept {
    letter: char,
    found_ms: i64,
    fronts: Vec<Front>,
}

/// Is the switch on? It is, unless it was kept as off.
pub fn load_switch(files: &dyn Files) -> bool {
    files
        .read(SWITCH_FILE)
        .ok()
        .and_then(|b| serde_json::from_slice(&b).ok())
        .unwrap_or(true)
}

pub fn save_switch(files: &dyn Files, on: bool) -> Result<(), String> {
    let bytes = serde_json::to_vec(&on).map_err(|e| e.to_string())?;
    files.write(SWITCH_FILE, &bytes)
}

/// What the plugin writes: at most so much, rounded to about a metre.
/// Filled from the newest front back.
fn held(fronts: &[Front]) -> Vec<Front> {
    let round = |v: f64| (v * 1e5).round() / 1e5;
    let mut left = MAX_ROUTE_POINTS;
    let mut out: Vec<Front> = Vec::new();
    for front in fronts.iter().rev().take(MAX_FRONTS) {
        let mut rings = Vec::new();
        for ring in front {
            if (2..=MAX_RING_POINTS.min(left)).contains(&ring.len()) {
                left -= ring.len();
                rings.push(ring.iter().map(|p| [round(p[0]), round(p[1])]).collect());
            }
        }
        if !rings.is_empty() {
            out.push(rings);
        }
    }
    out.reverse();
    out
}

/// Could the plugin have written this?
fn sound(fronts: &[Front]) -> bool {
    let at = |p: &[f64; 2]| {
        // a NaN is in no range
        (-90.0..=90.0).contains(&p[0]) && (-180.0..=180.0).contains(&p[1])
    };
    let rings = || fronts.iter().flatten();
    fronts.len() <= MAX_FRONTS
        && rings().map(Vec::len).sum::<usize>() <= MAX_ROUTE_POINTS
        && rings().all(|r| (2..=MAX_RING_POINTS).contains(&r.len()) && r.iter().all(at))
}

#[derive(Clone, Debug, Default)]
pub struct Fronts {
    kept: Vec<Kept>,
    /// The file does not say this yet.
    changed: bool,
}

impl Fronts {
    /// These lines, which the file does not have (Undo after Clear).
    pub fn unsaved(mut self) -> Fronts {
        self.changed = true;
        self
    }

    /// The lines of a route just found, in the place of those under its
    /// letter.
    pub fn put(&mut self, letter: char, found_ms: i64, fronts: &[Front]) {
        self.kept.retain(|k| k.letter != letter);
        let fronts = held(fronts);
        if !fronts.is_empty() {
            self.kept.push(Kept {
                letter,
                found_ms,
                fronts,
            });
        }
        self.changed = true;
    }

    /// A route's lines; none if it has none.
    pub fn of(&self, f: &Found) -> &[Front] {
        self.kept
            .iter()
            .find(|k| k.letter == f.letter && k.found_ms == f.found_ms)
            .map_or(&[], |k| &k.fronts)
    }

    /// Drops the lines of routes that are gone.
    pub fn prune(&mut self, routes: &Routes) {
        let had = self.kept.len();
        self.kept.retain(|k| {
            let is = |f: &Found| f.letter == k.letter && f.found_ms == k.found_ms;
            routes.all().iter().any(is)
        });
        self.changed |= self.kept.len() != had;
    }

    pub fn load(files: &dyn Files) -> Fronts {
        let list: Vec<Value> = files
            .read(FILE)
            .ok()
            .filter(|b| b.len() <= MAX_FILE_BYTES)
            .and_then(|b| serde_json::from_slice(&b).ok())
            .unwrap_or_default();
        let kept = list
            .into_iter()
            .filter_map(|v| serde_json::from_value::<Kept>(v).ok())
            .filter(|k| sound(&k.fronts))
            .take(MAX_ROUTES)
            .collect();
        Fronts {
            kept,
            changed: false,
        }
    }

    /// Writes the file if it has to; with no lines there is none.
    pub fn save(&mut self, files: &dyn Files) -> Result<(), String> {
        if !self.changed {
            return Ok(());
        }
        if self.kept.is_empty() {
            if files.exists(FILE) {
                files.remove(FILE)?;
            }
        } else {
            let bytes = serde_json::to_vec(&self.kept).map_err(|e| e.to_string())?;
            files.write(FILE, &bytes)?;
        }
        self.changed = false;
        Ok(())
    }
}
