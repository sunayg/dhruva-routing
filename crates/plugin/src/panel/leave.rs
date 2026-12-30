// SPDX-License-Identifier: GPL-3.0-or-later
//! When to leave: now, or a day and a time.
//!
//! The plugin does not know the person's zone. So a day is a row with a
//! time in it, which the app writes in that zone, and never a day's name
//! made here. "Tomorrow 06:00" is by the zone of the start's longitude,
//! which is what the person's clock says to within an hour or two, and the
//! app shows what it came to.

use super::*;

/// The most days offered.
const MAX_DAYS: i64 = 10;
/// The hour "Pick a time" starts at, the next day.
const FIRST_HOUR: i64 = 6;

/// Tomorrow 06:00 by the start's longitude.
fn tomorrow_six(plan: &Plan, env: &Env) -> i64 {
    let lon = start_of(plan, env).map_or(0.0, |p| p.lon_deg);
    // a longitude is within ±180, so the zone within ±12
    let zone_ms = (lon / 15.0).round() as i64 * HOUR_MS;
    let tomorrow = (env.now_ms + zone_ms).div_euclid(DAY_MS) + 1;
    tomorrow * DAY_MS + FIRST_HOUR * HOUR_MS - zone_ms
}

/// The picked time of day on each day from the first still to come to the
/// end of the wind.
fn days(plan: &Plan, env: &Env, at_ms: i64) -> Vec<i64> {
    let back = (at_ms - (env.now_ms - LATE_MS)).div_euclid(DAY_MS);
    let first = at_ms - back * DAY_MS;
    let end = wind_ends_ms(plan, env);
    (0..MAX_DAYS)
        .map(|i| first + i * DAY_MS)
        .take_while(|t| end.is_none_or(|end| *t <= end))
        .collect()
}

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
                let min = (t - env.now_ms + 30_000) / 60_000;
                let until = (bad.is_none() && min > 0).then(|| words(&text::in_time(min)));
                d.extend(bad.map(words).or(until));
                (d, bad.is_some())
            }
        };
        pick_row("leave", text::LEAVE, detail, warn)
    }

    pub(super) fn leave_tree(&self, env: &Env) -> Node {
        let mode = node(
            "mode",
            UiKind::Choice(UiChoice {
                label: text::LEAVE.to_string(),
                options: vec![text::NOW.to_string(), text::PICK_A_TIME.to_string()],
                selected: u32::from(self.plan.leave_ms.is_some()),
            }),
        );
        let mut c = vec![back(text::WHEN_TO_LEAVE), mode];
        if let Some(at) = self.plan.leave_ms {
            let list = days(&self.plan, env, at)
                .into_iter()
                .map(|t| pick_row(&format!("day{t}"), "", vec![Cell::Time(t)], false))
                .collect();
            c.push(rows("days", text::DAY, list, Some(format!("day{at}"))));
            let when = |id: &str, label: &str| {
                node(
                    id,
                    UiKind::DateTime(UiDateTime {
                        label: label.to_string(),
                        utc_ms: at,
                    }),
                )
                .hint("look", "row")
            };
            c.push(when("time", text::TIME).hint("look", "time"));
            c.push(when("date", text::ANY_DATE));
            c.push(self.leave_caption(env, at));
        }
        c.push(btn("done", text::DONE, ButtonStyle::Primary).hint("pin", "bottom"));
        column("root", c)
    }

    /// How long until then and where the wind ends, or why the time can't
    /// be used. A list of one line, the only node that holds a time in
    /// words.
    fn leave_caption(&self, env: &Env, at: i64) -> Node {
        let end = wind_ends_ms(&self.plan, env);
        let until = |end: Option<i64>| {
            end.map_or_else(Vec::new, |end| {
                vec![words(text::WIND_UNTIL), Cell::Time(end)]
            })
        };
        let line = if at < env.now_ms - LATE_MS {
            pick_row("when", text::TIME_PASSED, Vec::new(), true)
        } else if end.is_some_and(|end| at > end) {
            pick_row("when", text::LEAVE_BEFORE_WIND_ENDS, until(end), true)
        } else {
            let min = (at - env.now_ms + 30_000) / 60_000;
            pick_row("when", &text::in_time(min), until(end), false)
        };
        rows("caption", "", vec![line], None)
    }

    pub(super) fn act_leave(&mut self, env: &Env, id: &str, a: UiAction) {
        match (id, a) {
            ("mode", UiAction::SetChoice(0)) => self.plan.leave_ms = None,
            ("mode", UiAction::SetChoice(_)) if self.plan.leave_ms.is_none() => {
                self.plan.leave_ms = Some(tomorrow_six(&self.plan, env));
            }
            ("days", UiAction::PickRow(r)) => {
                if let Some(t) = r.strip_prefix("day").and_then(|t| t.parse().ok()) {
                    self.plan.leave_ms = Some(t);
                }
            }
            ("time" | "date", UiAction::SetDateTime(ms)) => self.plan.leave_ms = Some(ms),
            _ => {}
        }
    }
}
