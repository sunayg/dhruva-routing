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
            Wind::NotThen => (vec![words(text::NO_WIND_THEN)], true),
            Wind::Needs => (vec![words(text::NEEDS_WIND)], true),
        };
        pick_row("wind", text::WIND, detail, warn)
    }

    /// The forecast's short name, told apart from the others listed.
    fn wind_name(&self, env: &Env, f: &ForecastInfo) -> String {
        let all = env.listed_winds(&places_of(&self.plan, env));
        let at = all.iter().position(|x| x.field_id == f.field_id);
        at.and_then(|i| forecast_names(&all, &env.areas).into_iter().nth(i))
            .unwrap_or_default()
    }

    pub(super) fn wind_tree(&self, env: &Env) -> Node {
        let all = env.listed_winds(&places_of(&self.plan, env));
        let mut list: Vec<UiRow> = all
            .iter()
            .zip(forecast_names(&all, &env.areas))
            .map(|(f, name)| {
                let mut detail = age_and_end(f).to_vec();
                // those of the second list do not cover the leaving time
                let then = !env.forecasts.iter().any(|x| x.field_id == f.field_id);
                if then {
                    detail.push(words(text::NO_WIND_THEN));
                }
                pick_row(&format!("{FIELD}{}", f.field_id), &name, detail, then)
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
        if self.no_forecast_does(env) {
            c.push(btn("getfc", text::GET_FORECAST, ButtonStyle::Normal));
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
        column("root", c)
    }

    pub(super) fn act_wind(&mut self, env: &Env, id: &str, a: UiAction) {
        match (id, a) {
            ("getfc", UiAction::Press) => self.look_for_forecast(),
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
