// SPDX-License-Identifier: GPL-3.0-or-later
//! Other leaving times or another forecast for the same trip, and finding
//! old routes again.

use super::details::{newer_wind, same_model};
use super::*;
use crate::routes::{Found, more_times};

/// The forecast a route used, as it is listed now: its field id starts
/// again with the app, so it is found by what it is. None: it is gone.
pub(super) fn its_wind<'a>(f: &Found, env: &'a Env) -> Option<&'a ForecastInfo> {
    let used = &f.summary.wind;
    // those over the route's start first
    let alike = || {
        env.route_winds
            .iter()
            .chain(env.all_winds())
            .filter(|w| same_model(f, w) && Some(w.run_time_ms) == f.wind_run_ms)
            // another file of the same model and run is not it
            .filter(|w| w.publisher != ME || w.dataset == used.dataset)
    };
    // the very field; else the most like it (another area, another end)
    alike().find(|w| w.field_id == used.field_id).or_else(|| {
        alike().min_by_key(|w| {
            (
                w.dataset != used.dataset,
                w.last_valid_ms != used.last_valid_ms,
            )
        })
    })
}

/// A route's request to run again: with the limits of now and, if it used a
/// forecast, with `wind`.
fn request(f: &Found, env: &Env, wind: Option<&ForecastInfo>) -> RunSpec {
    let mut spec = f.spec.clone();
    if let (WindSpec::Field(_) | WindSpec::Best, Some(w)) = (&spec.wind, wind) {
        spec.wind = WindSpec::Field(w.field_id.clone());
    }
    env.limits.apply(&mut spec);
    env.boat_limits.apply(&mut spec);
    spec
}

/// A leaving time that has gone by is now.
fn not_before_now(spec: &mut RunSpec, env: &Env) {
    if spec.departure_ms < env.now_ms {
        spec.departure_ms = env.now_ms;
        spec.left_now = true;
    }
}

/// The request to compare a route with: the same forecast, never another.
fn to_compare(f: &Found, env: &Env) -> Option<RunSpec> {
    let wind = its_wind(f, env);
    let needs = matches!(f.spec.wind, WindSpec::Field(_) | WindSpec::Best);
    (wind.is_some() || !needs).then(|| request(f, env, wind))
}

/// The leaving times still to be tried around route `f`.
fn times(f: &Found, env: &Env, gap_h: u32) -> Vec<i64> {
    let have: Vec<i64> = env
        .routes
        .all()
        .iter()
        .filter(|o| o.boat == f.boat && o.wind == f.wind && o.wind_file == f.wind_file)
        .map(|o| o.spec.departure_ms)
        .collect();
    let ends = match f.spec.wind {
        WindSpec::Hand { .. } | WindSpec::None => None,
        _ => Some(its_wind(f, env).map_or(f.summary.wind.last_valid_ms, |w| w.last_valid_ms)),
    };
    let room = MAX_ROUTES.saturating_sub(env.routes.all().len());
    more_times(&have, f.spec.departure_ms, gap_h, env.now_ms, ends, room)
}

/// A forecast for the start other than the one `f` used.
fn other_wind<'a>(f: &Found, env: &'a Env) -> Option<&'a ForecastInfo> {
    if !matches!(f.spec.wind, WindSpec::Field(_) | WindSpec::Best) {
        return None;
    }
    env.forecasts.iter().find(|w| !same_model(f, w))
}

impl Model {
    /// Finds these routes again, each in its own place. A leaving time that
    /// has gone by is now.
    pub(super) fn again(&mut self, env: &Env, routes: Vec<&Found>) -> Vec<Effect> {
        let mut runs: Vec<RunSpec> = Vec::new();
        // the routes each run stands for
        let mut letters: Vec<String> = Vec::new();
        for f in routes {
            let mut spec = request(f, env, newer_wind(f, env));
            not_before_now(&mut spec, env);
            match runs.iter().position(|r| *r == spec) {
                Some(i) => letters[i].push(f.letter),
                None => {
                    runs.push(spec);
                    letters.push(f.letter.to_string());
                }
            }
        }
        if runs.is_empty() {
            return Vec::new();
        }
        vec![Effect::Again(BatchSpec { runs }, letters)]
    }

    pub(super) fn compare_tree(&self, env: &Env) -> Node {
        let Some(f) = env.routes.picked() else {
            return self.plan_tree(env);
        };
        let every = node(
            "every",
            UiKind::Choice(UiChoice {
                // the back line names the page
                label: String::new(),
                options: text::APART.iter().map(|s| s.to_string()).collect(),
                selected: self.every as u32,
            }),
        )
        .hint("look", "chips");
        let mut c = vec![back(text::LEAVING_TIMES), every];
        let gone = to_compare(f, env).is_none();
        if gone {
            c.push(status("gone", Level::Warning, text::WHY_WIND_GONE));
        }
        let room = env.routes.all().len() < MAX_ROUTES;
        let at = times(f, env, GAPS_H[self.every]);
        if !at.is_empty() {
            let list = at
                .iter()
                .map(|t| pick_row(&format!("at{t}"), "", vec![Cell::Time(*t)], false))
                .collect();
            c.push(facts("times", text::LEAVE, list));
        }
        let why = if gone {
            Some(text::WHY_WIND_GONE)
        } else if !room {
            Some(text::ROUTES_FULL)
        } else if at.is_empty() {
            Some(text::NO_ROOM_FOR_MORE)
        } else {
            None
        };
        let label = match at.len() {
            0 => text::FIND_MORE_NONE.to_string(),
            n => text::find_more(n),
        };
        c.push(btn("findmore", &label, ButtonStyle::Primary).off_if(why.map(str::to_string)));
        if let Some(w) = other_wind(f, env).filter(|_| room) {
            let all = env.listed_winds(&places_of(&self.plan, env));
            let name = all
                .iter()
                .position(|x| x.field_id == w.field_id)
                .and_then(|i| forecast_names(&all, env).into_iter().nth(i))
                .unwrap_or_default();
            let mut detail: Vec<Cell> = env.file_cell(w).into_iter().collect();
            detail.extend(super::wind::age_and_end(w));
            let line = pick_row("other", &text::same_trip_with(&name), detail, false);
            c.push(rows("other", text::ANOTHER_FORECAST, vec![line], None));
        }
        c.push(caption("how", text::OTHER_CHANGES));
        if let Some((level, t)) = &self.note {
            c.push(status("note", *level, t));
        }
        column("root", c)
    }

    pub(super) fn act_compare(&mut self, env: &Env, id: &str, a: UiAction) -> Vec<Effect> {
        let Some(f) = env.routes.picked() else {
            return Vec::new();
        };
        match (id, a) {
            ("every", UiAction::SetChoice(i)) => {
                self.every = (i as usize).min(GAPS_H.len() - 1);
            }
            ("findmore", UiAction::Press) => {
                let Some(spec) = to_compare(f, env) else {
                    return Vec::new();
                };
                let runs: Vec<RunSpec> = times(f, env, GAPS_H[self.every])
                    .into_iter()
                    .map(|t| RunSpec {
                        departure_ms: t,
                        left_now: false,
                        ..spec.clone()
                    })
                    .collect();
                if !runs.is_empty() {
                    return vec![Effect::Start(BatchSpec { runs })];
                }
            }
            ("other", UiAction::PickRow(_)) if env.routes.all().len() < MAX_ROUTES => {
                if let Some(w) = other_wind(f, env) {
                    let mut spec = request(f, env, Some(w));
                    not_before_now(&mut spec, env);
                    return vec![Effect::Start(BatchSpec { runs: vec![spec] })];
                }
            }
            _ => {}
        }
        Vec::new()
    }
}
