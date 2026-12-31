// SPDX-License-Identifier: GPL-3.0-or-later
//! Several routes of one trip, in one list.

use super::details::{arrives_dark, newer_wind, short_of, top_wind};
use super::*;
use crate::routes::{Found, Tag};
use crate::way::Way;

fn tag_word(t: Tag) -> &'static str {
    match t {
        Tag::Quickest => text::QUICKEST,
        Tag::ArrivesFirst => text::ARRIVES_FIRST,
        Tag::LeastWind => text::LEAST_WIND,
    }
}

fn way_short(way: &Way) -> String {
    match way {
        Way::Clear => text::WAY_CLEAR_SHORT.to_string(),
        Way::DepthUnknown { nm } => text::depth_unknown_short(*nm),
        Way::NotChecked => text::WAY_NOT_CHECKED_SHORT.to_string(),
    }
}

/// The wind of a route as it tells routes apart: one set by hand is what
/// was set.
fn wind_of_route(f: &Found) -> String {
    match f.spec.wind {
        WindSpec::Hand { tws_kn, from_deg } => text::hand_wind(tws_kn, from_deg),
        _ => f.wind.clone(),
    }
}

/// The second line's boat and wind are only for what tells routes apart.
fn list_row(
    f: &Found,
    tag: Option<Tag>,
    boats_differ: bool,
    winds_differ: bool,
    other_limits: bool,
) -> UiRow {
    let s = &f.summary;
    // a route that stops short arrives nowhere
    let (arrive, time) = match s.arrival_ms {
        Some(at) => {
            let min = trip_min(s.departure_ms, at);
            (Cell::Time(round_5_min(at)), words(&text::duration(min)))
        }
        None => (words(text::NONE_HERE), words(text::NONE_HERE)),
    };
    let mut detail = vec![Cell::Time(s.departure_ms), arrive, time];
    detail.push(Cell::Number((s.distance_nm, Quantity::DistanceNm)));
    let short = short_of(s);
    // mid-line, after the distance
    let mut rest: Vec<String> = tag.map(|t| tag_word(t).to_string()).into_iter().collect();
    rest.push(match short {
        Some(nm) => text::stops_short_of(nm),
        None => way_short(&s.way),
    });
    if short.is_none() && arrives_dark(s) {
        rest.push(text::DARK_SHORT.to_string());
    }
    if boats_differ {
        rest.push(f.boat.clone());
    }
    if winds_differ {
        rest.push(if s.wind_looked_at {
            text::wind_named(&wind_of_route(f))
        } else {
            text::NO_WIND_USED.to_string()
        });
    }
    if other_limits {
        rest.push(text::OTHER_LIMITS.to_string());
    }
    detail.push(words(&rest.join(", ")));
    let top = match top_wind(s) {
        Some((kn, _)) => Cell::Number((kn, Quantity::SpeedKn)),
        None => words(text::NONE_HERE),
    };
    let warn = short.is_some() || s.way != Way::Clear;
    UiRow {
        value: Some(top),
        ..pick_row(&f.letter.to_string(), &f.letter.to_string(), detail, warn)
    }
}

impl Model {
    pub(super) fn list_tree(&self, env: &Env) -> Node {
        let all = env.routes.all();
        let picked = env.routes.picked();
        let mut c = Vec::new();
        if all.iter().any(|f| newer_wind(f, env).is_some()) {
            c.push(status("newer", Level::Warning, text::NEWER_WIND));
            c.push(caption("older", text::ALL_USED_OLDER));
            c.push(quiet("again", text::FIND_ALL_AGAIN));
        }
        let boats_differ = all.iter().any(|f| f.boat != all[0].boat);
        let winds_differ = all
            .iter()
            .any(|f| wind_of_route(f) != wind_of_route(&all[0]));
        let tags = env.routes.tags();
        let list = all
            .iter()
            .map(|f| {
                let tag = tags.iter().find(|(l, _)| *l == f.letter).map(|(_, t)| *t);
                let other = env.limits.differ(&f.spec);
                list_row(f, tag, boats_differ, winds_differ, other)
            })
            .collect();
        let selected = picked.map(|f| f.letter.to_string());
        c.push(
            rows("routes", "", list, selected)
                .hint("columns", "3")
                .hint("heads", text::HEADS)
                // a tap on a route on the chart picks its row
                .hint("chart", crate::layers::ROUTE),
        );
        c.push(caption("primary", text::NOT_PRIMARY));
        if picked.is_some_and(|f| env.lined.contains(&f.letter)) {
            c.push(self.switch());
        }
        c.push(quiet("compare", text::COMPARE_TIMES));
        c.push(quiet("edit", text::CHANGE));
        if let Some(f) = picked {
            let id = format!("remove{}", f.letter);
            c.push(btn(
                &id,
                &text::remove_letter(f.letter),
                ButtonStyle::Danger,
            ));
        }
        c.push(quiet("clear", text::CLEAR_ALL));
        if let Some((level, t)) = &self.note {
            c.push(status("note", *level, t));
        }
        if let Some(f) = picked {
            // a route that stops short is saved quietly, as on its own page
            let save = sent(f).unwrap_or_else(|| {
                if short_of(&f.summary).is_some() {
                    save_btn(text::SAVE_PART, ButtonStyle::Normal).hint("look", "quiet")
                } else {
                    save_btn(&text::save_letter(f.letter), ButtonStyle::Primary)
                }
            });
            let details = btn("details", text::DETAILS, ButtonStyle::Normal);
            c.push(row("pin", vec![save, details]).hint("pin", "bottom"));
        }
        column("root", c)
    }

    pub(super) fn act_list(&mut self, env: &Env, id: &str, a: UiAction) -> Vec<Effect> {
        let Some(f) = env.routes.picked() else {
            return Vec::new();
        };
        match (id, a) {
            ("routes", UiAction::PickRow(r)) => {
                if let Some(l) = env.routes.all().iter().find(|f| r == f.letter.to_string()) {
                    return vec![Effect::Pick(l.letter)];
                }
            }
            ("save", UiAction::Press) if can_save(f) => return vec![Effect::Save(f.letter)],
            ("details", UiAction::Press) => self.view = View::Details(f.letter),
            ("compare", UiAction::Press) => self.view = View::Compare,
            ("edit", UiAction::Press) => return self.change(env, f.letter),
            ("clear", UiAction::Press) => {
                self.view = View::Plan;
                return vec![Effect::Clear];
            }
            ("again", UiAction::Press) => {
                let older = env
                    .routes
                    .all()
                    .iter()
                    .filter(|f| newer_wind(f, env).is_some());
                return self.again(env, older.collect());
            }
            _ => {}
        }
        Vec::new()
    }
}
