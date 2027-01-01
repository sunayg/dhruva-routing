// SPDX-License-Identifier: GPL-3.0-or-later
//! Several routes of one trip, in one list.

use super::details::{arrives_dark, leaves_dark, newer_wind, short_of, top_wind};
use super::*;
use crate::job;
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
        _ => f.wind_file.clone().unwrap_or_else(|| f.wind.clone()),
    }
}

/// What the routes of a list have in common: said once, over it.
struct Shared {
    boat: bool,
    wind: bool,
    /// How far, as written.
    far: Option<String>,
}

impl Shared {
    fn of(all: &[Found]) -> Shared {
        let far = |f: &Found| text::how_far(f.summary.distance_nm);
        let first = &all[0];
        Shared {
            boat: all.iter().all(|f| f.boat == first.boat),
            wind: all.iter().all(|f| wind_of_route(f) == wind_of_route(first)),
            far: all.iter().all(|f| far(f) == far(first)).then(|| far(first)),
        }
    }

    /// The line over the list. That the way is clear is said only when it is
    /// so for all; a route whose way is not says so itself.
    fn line(&self, all: &[Found]) -> String {
        let clear = all
            .iter()
            .all(|f| f.summary.way == Way::Clear && short_of(&f.summary).is_none());
        let what: Vec<String> = self
            .far
            .clone()
            .into_iter()
            .chain(clear.then(|| text::WAY_CLEAR_SHORT.to_string()))
            .collect();
        text::all_share(&what)
    }
}

/// The most cells the host takes in a row.
const MAX_CELLS: usize = 6;

/// The figures, then only what tells this route apart. What is wrong with it
/// comes last, in one cell: the app marks that one.
fn list_row(f: &Found, tag: Option<Tag>, shared: &Shared, other_limits: bool) -> UiRow {
    let s = &f.summary;
    // a route that stops short arrives nowhere
    let (arrive, time) = match s.arrival_ms {
        Some(at) => {
            let min = trip_min(s.departure_ms, at);
            (Cell::Time(round_5_min(at)), words(&text::duration(min)))
        }
        None => (words(text::NONE_HERE), words(text::NONE_HERE)),
    };
    let short = short_of(s);
    let mut notes = Vec::new();
    let mut say = |t: &str| notes.push(t.to_string());
    if let Some(t) = tag {
        say(tag_word(t));
    }
    if shared.far.is_none() {
        say(&text::how_far(s.distance_nm));
    }
    if !shared.boat {
        say(&f.boat);
    }
    if !shared.wind {
        say(&if s.wind_looked_at {
            text::wind_named(&wind_of_route(f))
        } else {
            text::NO_WIND_USED.to_string()
        });
    }
    if other_limits {
        say(text::OTHER_LIMITS);
    }
    let mut wrong: Vec<String> = s.over.iter().map(|o| o.line(&f.spec)).collect();
    if !job::motor_needed(&s.route).is_empty() {
        wrong.push(text::MOTOR_NEEDED.to_string());
    }
    match short {
        Some(nm) => wrong.push(text::stops_short_of(nm)),
        None if s.way != Way::Clear => wrong.push(way_short(&s.way)),
        None => {}
    }
    match (leaves_dark(s), short.is_none() && arrives_dark(s)) {
        (true, true) => wrong.push(text::DARK_BOTH.to_string()),
        (true, false) => wrong.push(text::LEAVES_DARK.to_string()),
        (false, true) => wrong.push(text::ARRIVES_DARK.to_string()),
        (false, false) => {}
    }
    let warn = !wrong.is_empty();
    let mut detail = vec![Cell::Time(s.departure_ms), arrive, time];
    // The host takes 6 cells a row. The warning keeps the last to itself
    // (the app marks it); the notes that do not fit share one.
    let room = MAX_CELLS - detail.len() - usize::from(warn);
    if notes.len() > room {
        let rest = notes.split_off(room - 1).join(", ");
        notes.push(rest);
    }
    detail.extend(notes.iter().map(|n| words(n)));
    if warn {
        detail.push(words(&wrong.join(", ")));
    }
    let top = match top_wind(s) {
        Some((kn, _)) => Cell::Number((kn, Quantity::SpeedKn)),
        None => words(text::NONE_HERE),
    };
    UiRow {
        value: Some(top),
        ..pick_row(&f.letter.to_string(), &f.letter.to_string(), detail, warn)
    }
}

impl Model {
    pub(super) fn list_tree(&self, env: &Env) -> Node {
        let all = env.routes.all();
        let picked = env.routes.picked();
        let mut c = vec![back(&text::routes_count(all.len()))];
        if all.iter().any(|f| newer_wind(f, env).is_some()) {
            c.push(status("newer", Level::Warning, text::NEWER_WIND));
            c.push(caption("older", text::ALL_USED_OLDER));
            c.push(quiet("again", text::FIND_ALL_AGAIN));
        }
        let chart = picked.and_then(|f| of_route(f, env.store_fields.as_deref()));
        if chart == Some(OwnWind::Gone) {
            c.push(status("windgone", Level::Warning, text::WIND_GONE_ON_CHART));
        }
        let shared = Shared::of(all);
        c.push(caption("primary", &shared.line(all)));
        let tags = env.routes.tags();
        let list = all
            .iter()
            .map(|f| {
                let tag = tags.iter().find(|(l, _)| *l == f.letter).map(|(_, t)| *t);
                let other = env.limits.differ(&f.spec, &env.boat_limits);
                list_row(f, tag, &shared, other)
            })
            .collect();
        let selected = picked.map(|f| f.letter.to_string());
        // a new id for each new route, so a phone brings them into view
        let newest = all.iter().map(|f| f.found_ms).max().unwrap_or(0);
        c.push(
            rows(&format!("routes#{newest}"), "", list, selected)
                .hint("columns", "3")
                .hint("heads", text::HEADS)
                .hint("words", text::WORDS)
                .hint("look", "board")
                // a tap on a route on the chart picks its row
                .hint("chart", crate::layers::ROUTE)
                .hint("fit", crate::layers::ROUTE),
        );
        c.push(more(quiet("compare", text::COMPARE_TIMES)));
        if picked.is_some_and(|f| env.lined.contains(&f.letter)) {
            c.push(more(self.switch()));
        }
        if let Some(f) = picked {
            let id = format!("remove{}", f.letter);
            let label = text::remove_letter(f.letter);
            c.push(more(btn(&id, &label, ButtonStyle::Danger)));
        }
        c.push(more(btn("clear", text::CLEAR_ALL, ButtonStyle::Danger)));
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
            let edit = btn("edit", text::CHANGE, ButtonStyle::Normal);
            c.push(row("pin", vec![save, details, edit]).hint("pin", "bottom"));
        }
        column("root", c)
    }

    pub(super) fn act_list(&mut self, env: &Env, id: &str, a: UiAction) -> Vec<Effect> {
        let Some(f) = env.routes.picked() else {
            return Vec::new();
        };
        // the list's id names its newest route after a '#'
        match (id.split('#').next().unwrap_or(id), a) {
            ("routes", UiAction::PickRow(r)) => {
                if let Some(l) = env.routes.all().iter().find(|f| r == f.letter.to_string()) {
                    return vec![Effect::Pick(l.letter)];
                }
            }
            ("save", UiAction::Press) if can_save(f) => return vec![Effect::Save(f.letter)],
            ("details", UiAction::Press) => self.view = View::Details(f.letter),
            ("compare", UiAction::Press) => self.view = View::Compare,
            ("edit", UiAction::Press) => return self.change(env, f.letter),
            ("clear", UiAction::Press) => return self.clear_routes(env),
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
