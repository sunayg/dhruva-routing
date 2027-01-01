// SPDX-License-Identifier: GPL-3.0-or-later
//! Which wind the chart draws while the panel is open: the one the route
//! shown was found with, whatever the weather plugin shows by now. Never
//! another forecast as if it were the route's. Currents and waves are not
//! drawn.

use super::*;
use crate::fields::{Choice, all_winds, wind_choices};
use dhruva_plugin_sdk::dhruva::plugin::fields::FieldInfo;

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub enum OwnWind {
    /// As the person set the chart: nothing is said about it.
    #[default]
    AsItIs,
    /// This field and no other. None: no field at all.
    Only(Option<String>),
    /// The route's forecast is not on this device any more: no field.
    Gone,
}

impl OwnWind {
    /// The field to draw, if there is one.
    pub fn field(&self) -> Option<&str> {
        match self {
            OwnWind::Only(id) => id.as_deref(),
            OwnWind::AsItIs | OwnWind::Gone => None,
        }
    }
}

/// The field with this id, if the store has it.
fn by_id(fields: &[FieldInfo], id: &str) -> OwnWind {
    let there = all_winds(fields).into_iter().any(|w| w.field_id == id);
    OwnWind::Only(there.then(|| id.to_string()))
}

/// The wind of the run being made for `spec`.
pub fn of_run(spec: &RunSpec, fields: &[FieldInfo]) -> OwnWind {
    match &spec.wind {
        WindSpec::Field(id) => by_id(fields, id),
        // what the run itself picks
        WindSpec::Best => {
            let start = geo(spec.start);
            let first = wind_choices(fields, start, spec.departure_ms).into_iter();
            OwnWind::Only(first.map(|w| w.field_id).next())
        }
        WindSpec::Hand { .. } | WindSpec::None => OwnWind::Only(None),
    }
}

/// The wind route `f` was found with. It is looked for by what it is, never
/// by its field id: ids start again with the app, and a field keeps its id
/// when a newer run replaces it. The same run got again, for a wider area or
/// more days, is the same forecast if it has the whole route. None: the list
/// of fields is not known.
pub fn of_route(f: &Found, fields: Option<&[FieldInfo]>) -> Option<OwnWind> {
    let forecast = matches!(f.spec.wind, WindSpec::Field(_) | WindSpec::Best);
    if !forecast || !f.summary.wind_looked_at {
        return Some(OwnWind::Only(None));
    }
    let used = &f.summary.wind;
    let fields = fields?;
    let same_run: Vec<Choice> = all_winds(fields)
        .into_iter()
        .filter(|w| {
            w.publisher == used.publisher
                && w.source == used.model
                && w.run_time_ms == used.run_time_ms
        })
        .collect();
    let found = same_run
        .iter()
        .find(|w| w.dataset == used.dataset)
        .or_else(|| {
            // another opened file of the same model and run is another file
            let mut others = same_run.iter().filter(|w| w.publisher != ME);
            others.find(|w| has_all_of(f, w, fields))
        });
    Some(found.map_or(OwnWind::Gone, |w| OwnWind::Only(Some(w.field_id.clone()))))
}

/// Does this wind have every place of the route, at its time? A file that
/// does not say its run is never taken for another.
fn has_all_of(f: &Found, w: &Choice, fields: &[FieldInfo]) -> bool {
    let Some(at) = fields.iter().find(|x| x.id == w.field_id) else {
        return false;
    };
    w.run_time_ms > 0
        && !f.summary.route.is_empty()
        && f.summary.route.iter().all(|p| {
            let place = GeoLatLon {
                lat_deg: p.lat_deg,
                lon_deg: p.lon_deg,
            };
            (w.first_valid_ms..=w.last_valid_ms).contains(&p.time_ms) && covers(&at.area, place)
        })
}

impl Model {
    /// The wind of the run that starts. `fields`: the store's, if known.
    pub fn set_run_wind(&mut self, spec: Option<&RunSpec>, fields: Option<&[FieldInfo]>) {
        self.run_wind = spec.zip(fields).map(|(s, f)| of_run(s, f));
    }

    /// The run being made, else the route picked, else the plan. None: it
    /// cannot be told now.
    fn wind_now(&self, env: &Env) -> Option<OwnWind> {
        if self.is_running() {
            return self.run_wind.clone();
        }
        let fields = env.store_fields.as_deref();
        if let Some(f) = env.routes.picked() {
            return of_route(f, fields);
        }
        if self.plan.wind == WindPick::Hand {
            return Some(OwnWind::Only(None));
        }
        let fields = fields?;
        Some(match wind_of(&self.plan, env) {
            Wind::Forecast(f) => by_id(fields, &f.field_id),
            Wind::Hand => OwnWind::Only(None),
            // a plan with no wind of its own has nothing to hide another for
            Wind::Calm | Wind::Gone | Wind::Away(_) | Wind::NotThen | Wind::Needs => {
                OwnWind::AsItIs
            }
        })
    }

    /// What the chart is to draw; while that cannot be told, as before.
    pub fn chart_wind(&self, env: &Env) -> OwnWind {
        if let Some(wind) = self.wind_now(env) {
            *self.wind_shown.borrow_mut() = wind;
        }
        self.wind_shown.borrow().clone()
    }
}
