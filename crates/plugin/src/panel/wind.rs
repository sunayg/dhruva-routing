// SPDX-License-Identifier: GPL-3.0-or-later
//! The wind: a forecast on this device, one set by hand, or for a motor
//! boat none.

use super::*;

const HAND: &str = "hand";
const NONE: &str = "none";
/// Before a forecast's field id in a row id.
const FIELD: &str = "field:";
/// The wind the page sets by hand, knots, and the steps of its direction.
const HAND_SPEEDS_KN: (f64, f64, f64) = (0.0, 100.0, 1.0);
const DIRECTIONS_DEG: (f64, f64, f64) = (0.0, 360.0, 5.0);

/// How old a forecast is and where it ends.
pub(super) fn age_and_end(f: &ForecastInfo) -> [Cell; 3] {
    [
        Cell::Age(Age {
            since_ms: f.run_time_ms,
            old_after_ms: None,
        }),
        words(text::ENDS),
        Cell::Time(f.last_valid_ms),
    ]
}

/// A forecast's source in full, where its name is only the start of it.
pub(super) fn source_line(id: &str, source: &str) -> Option<Node> {
    (text::short_model(source) != source).then(|| caption(id, source))
}

impl Model {
    pub(super) fn wind_row(&self, env: &Env) -> UiRow {
        let (detail, warn) = match wind_of(&self.plan, env) {
            Wind::Forecast(f) => {
                let mut d = vec![words(&self.wind_name(env, f))];
                d.extend(env.file_cell(f));
                d.extend(age_and_end(f));
                (d, false)
            }
            Wind::Hand => (
                vec![
                    Cell::Number((self.plan.hand_kn, Quantity::SpeedKn)),
                    words(text::WIND_FROM),
                    Cell::Number((self.plan.hand_from_deg, Quantity::BearingDegTrue)),
                ],
                false,
            ),
            Wind::Calm => (vec![words(text::NO_WIND_USED)], false),
            Wind::Gone => (vec![words(text::WHY_WIND_GONE)], true),
            Wind::Away(k) => {
                let (title, file) = file_title(k);
                let mut d = vec![words(&title)];
                d.extend(file.map(words));
                d.extend([words(text::ENDS), Cell::Time(k.ends_ms)]);
                (d, true)
            }
            Wind::NotThen => (vec![words(text::NO_WIND_THEN)], true),
            Wind::Needs => (vec![words(text::NEEDS_WIND)], true),
        };
        pick_row("wind", text::WIND, detail, warn)
    }

    /// The forecast's short name, told apart from the others listed.
    fn wind_name(&self, env: &Env, f: &ForecastInfo) -> String {
        let all = env.listed_winds(&places_of(&self.plan, env));
        let at = all.iter().position(|x| x.field_id == f.field_id);
        at.and_then(|i| forecast_names(&all, env).into_iter().nth(i))
            .unwrap_or_default()
    }

    pub(super) fn wind_tree(&self, env: &Env) -> Node {
        let all = env.listed_winds(&places_of(&self.plan, env));
        let mut list: Vec<UiRow> = all
            .iter()
            .zip(forecast_names(&all, env))
            .map(|(f, name)| {
                let mut detail: Vec<Cell> = env.file_cell(f).into_iter().collect();
                detail.extend(age_and_end(f));
                // those of the second list do not cover the leaving time
                let then = !env.forecasts.iter().any(|x| x.field_id == f.field_id);
                // what an opened file lacks for this trip
                let lacks = env.file_of(f).and_then(|_| self.short_of_trip(f, env));
                if then {
                    detail.push(words(text::NO_WIND_THEN));
                } else {
                    detail.extend(lacks.map(words));
                }
                let warn = then || lacks.is_some();
                pick_row(&format!("{FIELD}{}", f.field_id), &name, detail, warn)
            })
            .collect();
        list.push(pick_row(
            HAND,
            text::WIND_BY_HAND,
            vec![words(text::SAME_WIND)],
            false,
        ));
        if env.motor() {
            list.push(pick_row(
                NONE,
                text::NO_WIND_USED,
                vec![words(text::MOTOR_WITHOUT)],
                false,
            ));
        }
        let wind = wind_of(&self.plan, env);
        let chosen = match (&wind, &self.plan.wind) {
            (Wind::Forecast(f), _) => Some(format!("{FIELD}{}", f.field_id)),
            (Wind::Hand, _) => Some(HAND.to_string()),
            (Wind::Calm, _) => Some(NONE.to_string()),
            (Wind::NotThen, WindPick::Field(id)) => {
                let picked = env.all_winds().find(|f| &f.field_id == id);
                let places = places_of(&self.plan, env);
                let shown = picked.and_then(|f| env.covering(f, &places));
                let id = shown.map_or(id, |f| &f.field_id);
                Some(format!("{FIELD}{id}"))
            }
            _ => None,
        };
        let mut c = vec![back(text::WIND)];
        if matches!(wind, Wind::Gone) {
            c.push(status("gone", Level::Warning, text::WHY_WIND_GONE));
        }
        if let Wind::Away(k) = wind {
            let line = text::file_not_at_start(&k.name);
            c.push(status("gone", Level::Warning, &line));
        }
        // the back line names the page
        c.push(rows("winds", "", list, chosen));
        // right under the row that brings them
        if matches!(wind, Wind::Hand) {
            c.push(number(
                "hand_kn",
                text::SPEED,
                self.plan.hand_kn,
                HAND_SPEEDS_KN,
                Quantity::SpeedKn,
            ));
            c.push(number(
                "hand_from",
                text::FROM,
                self.plan.hand_from_deg,
                DIRECTIONS_DEG,
                Quantity::BearingDegTrue,
            ));
        }
        c.extend(self.open_part(env));
        // the main button where there is no wind to sail by
        let style = if matches!(wind, Wind::Hand | Wind::Forecast(_) | Wind::Calm) {
            ButtonStyle::Normal
        } else {
            ButtonStyle::Primary
        };
        c.extend(self.open_button(style));
        if self.no_forecast_does(env) {
            c.push(btn("getfc", text::GET_FORECAST, ButtonStyle::Normal));
        }
        if !env.opened.is_empty() {
            let line = words(&text::files_opened(env.opened.len()));
            let row = pick_row("files", text::YOUR_FILES, vec![line], false);
            c.push(rows("files", "", vec![row], None).hint("opens", "more"));
        }
        let mut sources: Vec<&str> = Vec::new();
        for f in &all {
            if !sources.contains(&f.model.as_str()) {
                sources.push(&f.model);
            }
        }
        for (i, source) in sources.into_iter().enumerate() {
            c.extend(source_line(&format!("source{i}"), source));
        }
        c.push(caption("note_saved", text::SAVED_FORECASTS));
        if let Some((level, t)) = &self.note {
            c.push(status("note", *level, t));
        }
        column("root", c)
    }

    pub(super) fn act_wind(&mut self, env: &Env, id: &str, a: UiAction) {
        match (id, a) {
            ("getfc", UiAction::Press) => self.look_for_forecast(),
            ("files", UiAction::PickRow(_)) => self.view = View::Files,
            ("winds", UiAction::PickRow(r)) => {
                // the person's own pick stands, whatever was downloaded
                (self.landed, self.wanted) = (false, false);
                if r == HAND {
                    self.plan.wind = WindPick::Hand;
                } else if r == NONE && env.motor() {
                    self.plan.wind = WindPick::None;
                } else if let Some(f) = env
                    .all_winds()
                    .find(|f| r.strip_prefix(FIELD) == Some(f.field_id.as_str()))
                {
                    self.sought = Some(WindId::of(f));
                    self.plan.wind = WindPick::Field(f.field_id.clone());
                }
            }
            ("hand_kn", UiAction::SetNumber(kn)) if kn.is_finite() => {
                self.plan.hand_kn = kn.clamp(HAND_SPEEDS_KN.0, HAND_SPEEDS_KN.1);
            }
            ("hand_from", UiAction::SetNumber(deg)) if deg.is_finite() => {
                self.plan.hand_from_deg = deg.rem_euclid(360.0);
            }
            _ => {}
        }
    }
}
