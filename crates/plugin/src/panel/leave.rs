// SPDX-License-Identifier: GPL-3.0-or-later
//! When to leave: now, or a day and a time.
//!
//! The plugin does not know the person's zone, so it works out no day and
//! no clock time. It sends a moment in one control, which the app draws
//! (now or a picked time, the days, the time, any date), and gets a moment
//! back.

use super::*;

/// The clock time "Pick a time" starts at, the next day.
const FIRST_CLOCK: &str = "06:00";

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
        let at = self.plan.leave_ms.unwrap_or(env.now_ms);
        let now = if self.plan.leave_ms.is_none() {
            "yes"
        } else {
            "no"
        };
        let mut when = node(
            "when",
            UiKind::DateTime(UiDateTime {
                // the back line names the page
                label: String::new(),
                utc_ms: at,
            }),
        )
        .hint("look", "when")
        .hint("now", now)
        .hint("first", FIRST_CLOCK);
        if let Some(end) = wind_ends_ms(&self.plan, env) {
            when = when.hint("until", end.to_string());
        }
        let mut c = vec![back(text::WHEN_TO_LEAVE), when];
        c.extend(self.leave_caption(env, at));
        c.push(btn("done", text::DONE, ButtonStyle::Primary).hint("pin", "bottom"));
        column("root", c)
    }

    /// How long until then and where the wind ends, or why the time can't
    /// be used. A list of one line, the only node that holds a time in
    /// words. With Now picked the button says it, so only the wind's end
    /// is here, and nothing if that is not known.
    fn leave_caption(&self, env: &Env, at: i64) -> Option<Node> {
        let end = wind_ends_ms(&self.plan, env);
        let until = |end: Option<i64>| {
            end.map_or_else(Vec::new, |end| {
                vec![words(text::WIND_UNTIL), Cell::Time(end)]
            })
        };
        let line = if at < env.now_ms - LATE_MS {
            pick_row("line", text::TIME_PASSED, Vec::new(), true)
        } else if end.is_some_and(|end| at > end) {
            pick_row("line", text::LEAVE_BEFORE_WIND_ENDS, until(end), true)
        } else if self.plan.leave_ms.is_none() {
            pick_row("line", "", until(Some(end?)), false)
        } else {
            let min = (at - env.now_ms + 30_000) / 60_000;
            pick_row("line", &text::in_time(min), until(end), false)
        };
        Some(rows("caption", "", vec![line], None))
    }

    /// A moment from the control. One close to the plugin's clock is Now.
    pub(super) fn act_leave(&mut self, env: &Env, id: &str, a: UiAction) {
        if let ("when", UiAction::SetDateTime(ms)) = (id, a) {
            let now = ms.abs_diff(env.now_ms) <= LATE_MS.unsigned_abs();
            self.plan.leave_ms = (!now).then_some(ms);
        }
    }
}
