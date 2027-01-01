// SPDX-License-Identifier: GPL-3.0-or-later
//! The routes of one trip, up to six, told apart by a letter that stays
//! theirs: kept over a restart, and compared.

use crate::job::{Pos, RunSpec, Summary, WindSpec};
use crate::keep::{Boats, Files};
use crate::text;
use isochrone::geo::{LatLon, gc_distance_nm};
use serde::{Deserialize, Serialize};

pub const MAX_ROUTES: usize = 6;
const FILE: &str = "routes.json";
/// Starts closer than this are the same trip: "From the boat" moves a
/// little at anchor or in a berth.
const SAME_START_NM: f64 = 0.5;
/// The most times offered at once.
const MORE_TIMES: usize = 4;

/// One route found.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct Found {
    /// Given by [`Routes::add`].
    pub letter: char,
    pub spec: RunSpec,
    pub summary: Summary,
    /// The boat's and the wind's names, as the person saw them.
    pub boat: String,
    pub wind: String,
    /// The opened file that wind was from, when it names a model: `wind`
    /// has the model's name.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub wind_file: Option<String>,
    /// The forecast's run, when a forecast was used.
    pub wind_run_ms: Option<i64>,
    pub found_ms: i64,
    /// The draft sent for it: it waits for a yes, or, with `saved`, was
    /// approved and can still be undone. Never kept: drafts are gone after
    /// a restart.
    #[serde(skip)]
    pub draft: Option<String>,
    /// A draft of it was approved.
    #[serde(default)]
    pub saved: bool,
}

impl Found {
    /// A run's result, with the names of what it was made with.
    pub fn of(spec: RunSpec, summary: Summary, boats: &Boats, now_ms: i64) -> Found {
        let (wind, wind_run_ms) = match spec.wind {
            WindSpec::Hand { .. } => (text::WIND_BY_HAND.to_string(), None),
            WindSpec::None => (text::NO_WIND_USED.to_string(), None),
            _ => {
                let w = &summary.wind;
                let hour = w.run_time_ms.div_euclid(3_600_000).rem_euclid(24);
                (text::forecast_name(&w.model, hour), Some(w.run_time_ms))
            }
        };
        Found {
            letter: ' ',
            boat: boats.name_of(&spec.boat),
            spec,
            summary,
            wind,
            wind_file: None,
            wind_run_ms,
            found_ms: now_ms,
            draft: None,
            saved: false,
        }
    }
}

impl Found {
    /// The wind was an opened file's: named as the file and its model are,
    /// also once the file is gone.
    pub fn from_file(&mut self, model: Option<&str>, name: &str) {
        match model {
            Some(m) => {
                self.wind = text::short_model(m).to_string();
                self.wind_file = Some(name.to_string());
            }
            None => self.wind = name.to_string(),
        }
    }
}

/// What a route is best at.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Tag {
    Quickest,
    ArrivesFirst,
    LeastWind,
}

/// No room for another route.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Full;

#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq)]
pub struct Routes {
    /// By letter.
    routes: Vec<Found>,
    picked: Option<char>,
}

fn apart_nm(a: Pos, b: Pos) -> f64 {
    let at = |p: Pos| LatLon {
        lat_deg: p.lat_deg,
        lon_deg: p.lon_deg,
    };
    gc_distance_nm(at(a), at(b))
}

impl Routes {
    pub fn all(&self) -> &[Found] {
        &self.routes
    }

    /// Keeps a route under the first free letter. The first one is picked.
    pub fn add(&mut self, mut found: Found) -> Result<char, Full> {
        let letter = ('A'..='Z')
            .take(MAX_ROUTES)
            .find(|l| self.routes.iter().all(|f| f.letter != *l))
            .ok_or(Full)?;
        found.letter = letter;
        let at = self.routes.partition_point(|f| f.letter < letter);
        self.routes.insert(at, found);
        self.picked.get_or_insert(letter);
        Ok(letter)
    }

    /// Keeps a new result and shows it: another trip starts the list again,
    /// and a full list loses the route found longest ago.
    pub fn keep(&mut self, found: Found) -> char {
        if !self.same_trip(&found.spec) {
            self.clear();
        }
        if self.routes.len() >= MAX_ROUTES {
            self.remove_oldest();
        }
        let letter = self.add(found).expect("there is room");
        self.pick(letter);
        letter
    }

    /// A route found again takes the old one's letter.
    pub fn replace(&mut self, letter: char, mut found: Found) {
        if let Some(f) = self.routes.iter_mut().find(|f| f.letter == letter) {
            found.letter = letter;
            *f = found;
        }
    }

    /// One run found again for all the routes in `letters`: it takes the
    /// first's place, and the others, which would be the same, go.
    pub fn replace_group(&mut self, letters: &str, found: Found) {
        let mut letters = letters.chars();
        let Some(first) = letters.next() else {
            return;
        };
        self.replace(first, found);
        for l in letters {
            let picked = self.picked == Some(l);
            self.remove(l);
            if picked {
                self.pick(first);
            }
        }
    }

    pub fn remove(&mut self, letter: char) {
        self.routes.retain(|f| f.letter != letter);
        if self.picked == Some(letter) {
            self.picked = self.routes.first().map(|f| f.letter);
        }
    }

    /// Takes away the route found longest ago.
    pub fn remove_oldest(&mut self) {
        if let Some(l) = self
            .routes
            .iter()
            .min_by_key(|f| f.found_ms)
            .map(|f| f.letter)
        {
            self.remove(l);
        }
    }

    pub fn clear(&mut self) {
        *self = Routes::default();
    }

    pub fn picked(&self) -> Option<&Found> {
        let l = self.picked?;
        self.routes.iter().find(|f| f.letter == l)
    }

    pub fn pick(&mut self, letter: char) {
        if self.routes.iter().any(|f| f.letter == letter) {
            self.picked = Some(letter);
        }
    }

    /// Picks `letter` if the route picked is over the boat's limits and
    /// that one arrives within them.
    pub fn prefer_within(&mut self, letter: char) {
        let over = self.picked().is_some_and(|f| f.summary.over.is_some());
        let within = |f: &Found| {
            f.letter == letter && f.summary.status == "reached" && f.summary.over.is_none()
        };
        if over && self.routes.iter().any(within) {
            self.pick(letter);
        }
    }

    pub fn set_draft(&mut self, letter: char, id: String) {
        if let Some(f) = self.routes.iter_mut().find(|f| f.letter == letter) {
            f.draft = Some(id);
        }
    }

    /// The person's answer to draft `id`, or its end. True if it was a
    /// route's. "No" after "yes" is the save undone.
    pub fn draft_answered(&mut self, id: &str, approved: bool) -> bool {
        let found = self
            .routes
            .iter_mut()
            .find(|f| f.draft.as_deref() == Some(id));
        let Some(f) = found else {
            return false;
        };
        // the id of an approved draft stays, for an undo
        if !approved {
            f.draft = None;
        }
        f.saved = approved;
        true
    }

    /// Is `spec` another way of making the trip that is kept? The time, the
    /// boat, the wind and the limits may differ; the places may not.
    pub fn same_trip(&self, spec: &RunSpec) -> bool {
        self.routes.first().is_none_or(|f| {
            let had = &f.spec;
            apart_nm(had.start, spec.start) <= SAME_START_NM
                && had.end == spec.end
                && had.via == spec.via
                && had.waypoints == spec.waypoints
        })
    }

    /// At most one tag a route, among those that arrive; none with fewer
    /// than two to compare. A tie goes to the first.
    pub fn tags(&self) -> Vec<(char, Tag)> {
        let mut whole: Vec<(&Found, i64)> = self
            .routes
            .iter()
            .filter(|f| f.summary.status == "reached")
            .filter_map(|f| Some((f, f.summary.arrival_ms?)))
            .collect();
        if whole.len() < 2 {
            return Vec::new();
        }
        // a route over the boat's limits is never best beside one within
        if whole.iter().any(|(f, _)| f.summary.over.is_none()) {
            whole.retain(|(f, _)| f.summary.over.is_none());
        }
        // the most wind along a route that was run with wind
        let top = |f: &Found| {
            let kn = f.summary.route.iter().filter_map(|p| p.tws_kn);
            kn.reduce(f64::max).filter(|_| f.summary.wind_looked_at)
        };
        let winners = [
            (
                whole
                    .iter()
                    .min_by_key(|(f, at)| at - f.summary.departure_ms)
                    .map(|(f, _)| f.letter),
                Tag::Quickest,
            ),
            (
                whole
                    .iter()
                    .min_by_key(|(_, at)| *at)
                    .map(|(f, _)| f.letter),
                Tag::ArrivesFirst,
            ),
            (
                whole
                    .iter()
                    .filter_map(|(f, _)| Some((f.letter, top(f)?)))
                    .min_by(|a, b| a.1.total_cmp(&b.1))
                    .map(|(l, _)| l),
                Tag::LeastWind,
            ),
        ];
        let mut tags: Vec<(char, Tag)> = Vec::new();
        for (letter, tag) in winners {
            if let Some(l) = letter
                && tags.iter().all(|(had, _)| *had != l)
            {
                tags.push((l, tag));
            }
        }
        tags.sort_by_key(|(l, _)| *l);
        tags
    }

    /// The routes that used an older run of this forecast.
    pub fn used_older_wind(&self, publisher: &str, model: &str, run_ms: i64) -> Vec<char> {
        self.routes
            .iter()
            .filter(|f| {
                f.summary.wind.publisher == publisher
                    && f.summary.wind.model == model
                    && f.wind_run_ms.is_some_and(|had| had < run_ms)
            })
            .map(|f| f.letter)
            .collect()
    }

    /// What was kept. A file that does not read whole is no routes.
    pub fn load(files: &dyn Files) -> Routes {
        let mut r: Routes = files
            .read(FILE)
            .ok()
            .and_then(|b| serde_json::from_slice(&b).ok())
            .unwrap_or_default();
        r.routes.sort_by_key(|f| f.letter);
        r.routes.truncate(MAX_ROUTES);
        r
    }

    pub fn save(&self, files: &dyn Files) -> Result<(), String> {
        let bytes = serde_json::to_vec(self).map_err(|e| e.to_string())?;
        files.write(FILE, &bytes)
    }
}

/// Other leaving times to try: `gap_h` apart after `from_ms`, up to 4 and
/// no more than there is `room` for, none that is there already, gone by or
/// past the end of the wind.
pub fn more_times(
    have_ms: &[i64],
    from_ms: i64,
    gap_h: u32,
    now_ms: i64,
    wind_ends_ms: Option<i64>,
    room: usize,
) -> Vec<i64> {
    let gap_ms = i64::from(gap_h) * 3_600_000;
    if gap_ms == 0 {
        return Vec::new();
    }
    // the first step after now: a `from` long gone is not stepped through
    let first = (now_ms.saturating_sub(from_ms) / gap_ms).max(0) + 1;
    (first..first.saturating_add(100))
        .map(|k| from_ms.saturating_add(k.saturating_mul(gap_ms)))
        .take_while(|t| wind_ends_ms.is_none_or(|end| *t < end) && *t < i64::MAX)
        .filter(|t| *t > now_ms && !have_ms.contains(t))
        .take(room.min(MORE_TIMES))
        .collect()
}
