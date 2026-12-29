// SPDX-License-Identifier: GPL-3.0-or-later
//! The wind.

use super::*;

impl Model {
    pub(super) fn wind_row(&self, env: &Env) -> UiRow {
        let plan = &self.plan;
        let (detail, warn) = match wind_of(plan, env) {
            Wind::Forecast(f) => (vec![words(&self.wind_name(env, f))], false),
            Wind::Hand => (vec![words(text::WIND_BY_HAND)], false),
            Wind::Calm => (vec![words(text::NO_WIND_USED)], false),
            Wind::Gone => (vec![words(text::WHY_WIND_GONE)], true),
            Wind::NotThen => (vec![words(text::NO_WIND_THEN)], true),
            Wind::Needs => (vec![words(text::NEEDS_WIND)], true),
        };
        pick_row("wind", text::WIND, detail, warn)
    }

    /// The forecast's short name, told apart from the others listed.
    fn wind_name(&self, env: &Env, f: &ForecastInfo) -> String {
        let all: Vec<&ForecastInfo> = env.all_winds().collect();
        let at = all.iter().position(|x| x.field_id == f.field_id);
        at.and_then(|i| forecast_names(&all).into_iter().nth(i))
            .unwrap_or_default()
    }

    pub(super) fn wind_tree(&self, _env: &Env) -> Node {
        column("root", vec![back(text::WIND)])
    }

    pub(super) fn act_wind(&mut self, _env: &Env, _id: &str, _a: UiAction) {}
}
