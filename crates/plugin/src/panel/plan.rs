// SPDX-License-Identifier: GPL-3.0-or-later
//! The plan: one list from where to where, and Find route.

use super::*;

/// What a stop's line says about it.
fn kind_line(r: &Row) -> String {
    match r.kind {
        StopKind::Via => text::KIND_VIA.to_string(),
        StopKind::Stop => text::stop_stay(r.stay_h),
        StopKind::Port => text::KIND_PORT.to_string(),
        StopKind::Starboard => text::KIND_STARBOARD.to_string(),
        StopKind::Gate => text::KIND_GATE.to_string(),
    }
}

/// Rows as lines of a form, each opening its page.
fn form(id: &str, list: Vec<UiRow>) -> Node {
    rows(id, "", list, None)
        .hint("opens", "more")
        .hint("look", "field")
}

/// A place still to be picked, as a button.
fn add_place(id: &str, label: &str) -> Node {
    let kind = UiKind::Position(UiPosition {
        label: label.to_string(),
        at: None,
        name: None,
    });
    node(id, kind).hint("look", "add")
}

impl Model {
    pub(super) fn plan_tree(&self, env: &Env) -> Node {
        let plan = &self.plan;
        let start = start_of(plan, env);
        let mut c = Vec::new();
        let kept = !env.routes.all().is_empty() && !new_trip(plan, env);
        if let Some(n) = self.cleared {
            c.push(status("cleared", Level::Info, &text::cleared(n)));
            c.push(quiet("undo", text::UNDO));
        }
        // first, where it is seen: Find route below is always in view
        if new_trip(plan, env) {
            self.warned.set(true);
            let n = env.routes.all().len();
            c.push(status("newtrip", Level::Info, &text::new_trip(n)));
        }
        if kept {
            c.push(quiet(
                "backres",
                &text::back_to_routes(env.routes.all().len()),
            ));
        }
        let block = self.forecast_block(env);
        // with no wind at all, the block says what the Wind row would
        let no_wind = self.lack(env).is_some() && matches!(wind_of(plan, env), Wind::Needs);
        c.extend(block);
        let from_name = match plan.from {
            None => Some(text::THE_BOAT),
            Some(_) => plan.from_name.as_deref(),
        };
        // the boat's own position is not the person's to drag
        let from = position("from", text::FROM, start, from_name);
        c.push(on_chart(from, plan.from.is_some()));
        if plan.from.is_none() && env.gps_old {
            c.push(status("gps", Level::Warning, text::GPS_OLD));
        }
        if let Some(line) = plan.from.and_then(|f| env.pick_line(env.verdict(f))) {
            c.push(status("fromLand", Level::Warning, &line));
        }
        if plan.from.is_some() {
            c.push(quiet("useboat", text::THE_BOAT));
        }
        if !plan.rows.is_empty() {
            let list = plan
                .rows
                .iter()
                .enumerate()
                .map(|(i, r)| {
                    let line = env.move_line(env.verdict_of(r));
                    let bad = line.is_some();
                    // as From and To are: what it is, then where
                    let mut detail = vec![words(&r.name(i))];
                    detail.extend(line.as_deref().map(words));
                    pick_row(&format!("stop{i}"), &kind_line(r), detail, bad)
                })
                .collect();
            c.push(form("stops", list));
        }
        let to = position("to", text::TO, plan.to, plan.to_name.as_deref());
        c.push(on_chart(to, plan.to.is_some()));
        if let Some(line) = plan.to.and_then(|t| env.pick_line(env.verdict(t))) {
            c.push(status("toLand", Level::Warning, &line));
        }
        if plan.to.is_some() && plan.rows.len() < MAX_STOPS {
            c.push(add_place("addStop", text::ADD_STOP));
        }
        c.push(line("line"));
        c.push(self.settings_rows(env, no_wind));
        // Find route is greyed out with its reason, not warned about after
        // a press.
        let why = match self.opening {
            Some(_) => Some(text::ROUTE_OFF_OPEN.to_string()),
            None => why_off(plan, env),
        };
        let label = if kept {
            text::FIND_AND_COMPARE
        } else {
            text::FIND_ROUTE
        };
        c.push(
            btn(
                "find",
                label,
                if why.is_none() {
                    ButtonStyle::Primary
                } else {
                    ButtonStyle::Normal
                },
            )
            .off_if(why)
            .hint("pin", "bottom"),
        );
        if let Some((level, t)) = &self.note {
            c.push(status("note", *level, t));
        }
        if env.limits.unreadable || env.boat_limits.unreadable {
            c.push(status("limitsBad", Level::Warning, text::LIMITS_UNREADABLE));
        }
        column("root", c)
    }

    /// Leave, Boat, Wind and Limits: each opens its page.
    fn settings_rows(&self, env: &Env, no_wind: bool) -> Node {
        let plan = &self.plan;
        let mut list = vec![self.leave_row(env)];
        let boat = env.boats.chosen().map(|b| env.boats.name_of(&b));
        list.push(pick_row(
            "boat",
            text::BOAT,
            vec![words(boat.as_deref().unwrap_or(text::UNKNOWN_BOAT))],
            false,
        ));
        if !no_wind {
            list.push(self.wind_row(env));
        }
        let l = &env.limits;
        let mut limits = vec![words(&text::off_land(l.off_land_nm))];
        limits.push(words(&match l.min_depth_m {
            Some(m) => text::at_least_deep(m),
            None => text::CHART_DEPTH.to_string(),
        }));
        list.push(pick_row("limits", text::LIMITS, limits, false));
        let _ = plan;
        form("settings", list)
    }

    pub(super) fn act_plan(&mut self, env: &Env, id: &str, a: UiAction) -> Vec<Effect> {
        match (id, a) {
            ("from", UiAction::SetPosition(p)) => {
                self.plan.from = Some(pos(p.at));
                self.plan.from_name = clean_name(p.name);
            }
            ("useboat", UiAction::Press) => {
                self.plan.from = None;
                self.plan.from_name = None;
            }
            ("to", UiAction::SetPosition(p)) => {
                self.plan.to = Some(pos(p.at));
                self.plan.to_name = clean_name(p.name);
            }
            ("addStop", UiAction::SetPosition(p)) if self.plan.rows.len() < MAX_STOPS => {
                self.plan.rows.push(Row::new(pos(p.at), clean_name(p.name)));
                // what to do there is the next thing to say
                self.view = View::Stop(self.plan.rows.len() - 1);
            }
            ("stops", UiAction::PickRow(r)) => {
                if let Some(i) = r.strip_prefix("stop").and_then(|i| i.parse().ok())
                    && i < self.plan.rows.len()
                {
                    self.view = View::Stop(i);
                }
            }
            ("settings", UiAction::PickRow(r)) => match r.as_str() {
                "leave" => self.view = View::Leave,
                "boat" => self.view = View::Boat,
                "wind" => {
                    self.ask_anew_if_none();
                    self.view = View::Wind;
                }
                "limits" => self.view = View::Limits,
                _ => {}
            },
            ("backres", UiAction::Press) => self.view = View::Results,
            ("find", UiAction::Press) => return self.compute_press(env),
            (_, a) => return self.act_offer(env, id, a),
        }
        Vec::new()
    }
}
