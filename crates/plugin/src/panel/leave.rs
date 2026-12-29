// SPDX-License-Identifier: GPL-3.0-or-later
//! When to leave.

use super::*;

impl Model {
    pub(super) fn leave_row(&self, env: &Env) -> UiRow {
        let (detail, warn) = match self.plan.leave_ms {
            None => (vec![words(text::NOW)], false),
            Some(t) => {
                let mut d = vec![Cell::Time(t)];
                let bad = if t < env.now_ms - LATE_MS {
                    Some(text::TIME_PASSED)
                } else if wind_ends_ms(&self.plan, env).is_some_and(|end| t > end) {
                    Some(text::AFTER_WIND)
                } else {
                    None
                };
                d.extend(bad.map(words));
                (d, bad.is_some())
            }
        };
        pick_row("leave", text::LEAVE, detail, warn)
    }

    pub(super) fn leave_tree(&self, env: &Env) -> Node {
        let when = node(
            "date",
            UiKind::DateTime(UiDateTime {
                label: text::LEAVE.to_string(),
                utc_ms: self.plan.leave_ms.unwrap_or(env.now_ms),
            }),
        );
        column("root", vec![back(text::WHEN_TO_LEAVE), when])
    }

    pub(super) fn act_leave(&mut self, _env: &Env, id: &str, a: UiAction) {
        if let ("date", UiAction::SetDateTime(ms)) = (id, a) {
            self.plan.leave_ms = Some(ms);
        }
    }
}
