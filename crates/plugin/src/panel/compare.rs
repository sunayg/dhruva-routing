// SPDX-License-Identifier: GPL-3.0-or-later
//! Other leaving times or another forecast for the same trip, and finding
//! old routes again.

use super::details::newer_wind;
use super::*;
use crate::routes::{Found, more_times};

/// A route's request with the newest run of the forecast it used.
fn refreshed(f: &Found, env: &Env) -> RunSpec {
    let mut spec = f.spec.clone();
    if let (WindSpec::Field(_), Some(w)) = (&spec.wind, newer_wind(f, env)) {
        spec.wind = WindSpec::Field(w.field_id.clone());
    }
    spec
}

/// The leaving times still to be tried around route `f`.
fn times(f: &Found, env: &Env, gap_h: u32) -> Vec<i64> {
    let have: Vec<i64> = env
        .routes
        .all()
        .iter()
        .filter(|o| o.boat == f.boat && o.wind == f.wind)
        .map(|o| o.spec.departure_ms)
        .collect();
    let ends = match f.spec.wind {
        WindSpec::Hand { .. } | WindSpec::None => None,
        _ => Some(newer_wind(f, env).map_or(f.summary.wind.last_valid_ms, |w| w.last_valid_ms)),
    };
    let room = MAX_ROUTES.saturating_sub(env.routes.all().len());
    more_times(&have, f.spec.departure_ms, gap_h, env.now_ms, ends, room)
}

/// A forecast for the start other than the one `f` used.
fn other_wind<'a>(f: &Found, env: &'a Env) -> Option<&'a ForecastInfo> {
    if !matches!(f.spec.wind, WindSpec::Field(_) | WindSpec::Best) {
        return None;
    }
    let used = &f.summary.wind;
    env.forecasts
        .iter()
        .find(|w| w.publisher != used.publisher || w.dataset != used.dataset)
}

impl Model {
    /// Finds these routes again, each in its own place. A leaving time that
    /// has gone by is now.
    pub(super) fn again(&mut self, env: &Env, routes: Vec<&Found>) -> Vec<Effect> {
        let runs: Vec<RunSpec> = routes
            .iter()
            .map(|f| {
                let mut spec = refreshed(f, env);
                spec.departure_ms = spec.departure_ms.max(env.now_ms);
                spec
            })
            .collect();
        if runs.is_empty() {
            return Vec::new();
        }
        let letters = routes.iter().map(|f| f.letter).collect();
        vec![Effect::Again(BatchSpec { runs }, letters)]
    }

    pub(super) fn compare_tree(&self, env: &Env) -> Node {
        let Some(f) = env.routes.picked() else {
            return self.plan_tree(env);
        };
        let every = node(
            "every",
            UiKind::Choice(UiChoice {
                label: text::LEAVING_TIMES.to_string(),
                options: text::APART.iter().map(|s| s.to_string()).collect(),
                selected: self.every as u32,
            }),
        )
        .hint("look", "chips");
        let mut c = vec![back(text::COMPARE), every];
        let room = env.routes.all().len() < MAX_ROUTES;
        let at = times(f, env, GAPS_H[self.every]);
        if !at.is_empty() {
            let list = at
                .iter()
                .map(|t| pick_row(&format!("at{t}"), "", vec![Cell::Time(*t)], false))
                .collect();
            c.push(rows("times", text::LEAVE, list, None));
        }
        let why = if !room {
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
            let all: Vec<&ForecastInfo> = env.all_winds().collect();
            let name = all
                .iter()
                .position(|x| x.field_id == w.field_id)
                .and_then(|i| forecast_names(&all).into_iter().nth(i))
                .unwrap_or_default();
            let detail = vec![
                Cell::Age(Age {
                    since_ms: w.run_time_ms,
                    old_after_ms: None,
                }),
                words(text::ENDS),
                Cell::Time(w.last_valid_ms),
            ];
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
                let spec = refreshed(f, env);
                let runs: Vec<RunSpec> = times(f, env, GAPS_H[self.every])
                    .into_iter()
                    .map(|t| RunSpec {
                        departure_ms: t,
                        ..spec.clone()
                    })
                    .collect();
                if !runs.is_empty() {
                    return vec![Effect::Start(BatchSpec { runs })];
                }
            }
            ("other", UiAction::PickRow(_)) if env.routes.all().len() < MAX_ROUTES => {
                if let Some(w) = other_wind(f, env) {
                    let spec = RunSpec {
                        wind: WindSpec::Field(w.field_id.clone()),
                        departure_ms: f.spec.departure_ms.max(env.now_ms),
                        ..f.spec.clone()
                    };
                    return vec![Effect::Start(BatchSpec { runs: vec![spec] })];
                }
            }
            _ => {}
        }
        Vec::new()
    }
}
