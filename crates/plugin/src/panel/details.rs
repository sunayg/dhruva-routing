// SPDX-License-Identifier: GPL-3.0-or-later
//! One route: when it arrives, whether the way was checked, and the rest.

use super::*;
use crate::job::{self, Over, WarningOut};
use crate::routes::Found;
use crate::way::Way;

/// Rows of the hour by hour list.
const MAX_HOUR_ROWS: usize = 24;
/// A row about every this long.
const ROW_EVERY_MS: i64 = 2 * HOUR_MS;
/// Stops shown.
const MAX_STOP_ROWS: usize = MAX_STOPS;

/// A forecast of the publisher and model the route used. The dataset is
/// no help: it carries the run's date. (An opened file's does not: see
/// `its_wind`.)
pub(super) fn same_model(f: &Found, w: &ForecastInfo) -> bool {
    let used = &f.summary.wind;
    w.publisher == used.publisher && w.model == used.model
}

/// A forecast newer than the one the route used.
pub(super) fn newer_wind<'a>(f: &Found, env: &'a Env) -> Option<&'a ForecastInfo> {
    let had = f.wind_run_ms?;
    env.all_winds()
        .filter(|w| same_model(f, w))
        .filter(|w| w.run_time_ms > had)
        .max_by_key(|w| w.run_time_ms)
}

/// The most wind along the route, and when.
pub(super) fn top_wind(s: &Summary) -> Option<(f64, i64)> {
    // (a route kept from before has only what it met at its points)
    let at_points = || {
        s.route
            .iter()
            .filter_map(|p| Some((p.tws_kn?, p.time_ms)))
            .max_by(|a, b| a.0.total_cmp(&b.0))
    };
    s.top_wind.or_else(at_points).filter(|_| s.wind_looked_at)
}

/// How far short of the end a route stops, if it does.
pub(super) fn short_of(s: &Summary) -> Option<f64> {
    (s.status == "forecast-ended").then(|| s.short_nm.unwrap_or(0.0))
}

fn dark_at(s: &Summary, code: &str, at_ms: i64) -> bool {
    let hit = |w: &WarningOut| w.code == code && w.time_ms == Some(at_ms);
    s.warnings.iter().any(hit)
}

pub(super) fn arrives_dark(s: &Summary) -> bool {
    s.arrival_ms
        .is_some_and(|at| dark_at(s, "night-arrival", at))
}

pub(super) fn leaves_dark(s: &Summary) -> bool {
    dark_at(s, "night-departure", s.departure_ms)
}

/// Warnings as lines. Those that hold a time are said without it, and those
/// the check line already says are left out.
fn warning_lines(s: &Summary) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for w in &s.warnings {
        let line = match w.code.as_str() {
            "depth-not-checked" | "night-arrival" | "route-hits-hazard" => continue,
            // a row of its own, with the time
            "currents-end" => continue,
            // said with the arrival, in one line
            "night-departure" if leaves_dark(s) => continue,
            "night-departure" => text::LEAVES_DARK.to_string(),
            "legs-past-forecast" => text::PAST_FORECAST.to_string(),
            _ => w.text.clone(),
        };
        if !out.contains(&line) {
            out.push(line);
        }
    }
    out
}

fn figure(id: &str, title: &str, value: Cell) -> UiRow {
    UiRow {
        value: Some(value),
        ..pick_row(id, title, Vec::new(), false)
    }
}

/// How long the legs with the motor on take. (A stay is no leg: the next
/// one starts again at its place. Nor is a wait at anchor.)
fn motor_ms(s: &Summary) -> i64 {
    let legs = job::legs(&s.route).filter(|(_, _, b)| b.motor);
    legs.map(|(_, a, b)| b.time_ms - a.time_ms).sum()
}

/// How long the route lies at anchor, all its waits together.
fn anchor_ms(s: &Summary) -> i64 {
    let waits = job::waits(&s.route);
    waits.iter().map(|w| w.to_ms - w.from_ms).sum()
}

/// Each wait at anchor, from when to when, and once what to check. No depth:
/// the charts say only where a depth area begins (10 to 20 m reads as 10).
fn wait_rows(f: &Found) -> Vec<Node> {
    let list: Vec<UiRow> = job::waits(&f.summary.route)
        .iter()
        .enumerate()
        .map(|(i, w)| {
            let detail = vec![
                Cell::Time(round_5_min(w.from_ms)),
                words(text::ANCHOR_TO),
                Cell::Time(round_5_min(w.to_ms)),
            ];
            pick_row(&format!("w{i}"), text::ANCHOR, detail, false)
        })
        .collect();
    if list.is_empty() {
        return Vec::new();
    }
    vec![
        facts("waits", "", list),
        caption("anchorCheck", text::ANCHOR_CHECK),
    ]
}

/// `leave`: say when it leaves too. The id is new for each route found, so
/// that the app brings each into view once.
fn figures(f: &Found, leave: bool) -> Node {
    let s = &f.summary;
    let real_ms = s
        .arrival_ms
        .or_else(|| s.route.last().map(|p| p.time_ms))
        .unwrap_or(s.departure_ms);
    let min = trip_min(s.departure_ms, real_ms);
    // an arrival is "about"; where the forecast ends is exact
    let (end, end_ms) = if s.arrival_ms.is_some() {
        (text::ARRIVE_ABOUT, round_5_min(real_ms))
    } else {
        (text::FORECAST_ENDS, real_ms)
    };
    let mut list = vec![
        figure("arrive", end, Cell::Time(end_ms)),
        figure("time", text::TIME, words(&text::duration(min))),
        figure(
            "distance",
            text::DISTANCE,
            Cell::Number((s.distance_nm, Quantity::DistanceNm)),
        ),
    ];
    // (named in the value: a folded panel shows the values alone)
    let motored = motor_ms(s);
    if motored > 0 {
        let min = words(&text::motor_for(trip_min(0, motored)));
        list.push(figure("motor", "", min));
    }
    let anchored = anchor_ms(s);
    if anchored > 0 {
        let min = words(&text::anchor_mark(trip_min(0, anchored)));
        list.push(figure("anchor", "", min));
    }
    // in the figures too: a low panel shows nothing else, and must not pass
    // the forecast's end off as an arrival
    if let Some(nm) = short_of(s) {
        list.insert(
            0,
            UiRow {
                value: Some(words(&text::forecast_ends_short(nm))),
                ..pick_row("stops", "", Vec::new(), true)
            },
        );
    }
    if !job::motor_needed(&s.route).is_empty() {
        list.insert(
            0,
            UiRow {
                value: Some(words(text::MOTOR_NEEDED)),
                ..pick_row("needsMotor", "", Vec::new(), true)
            },
        );
    }
    if s.over.is_some() {
        list.insert(
            0,
            UiRow {
                value: Some(words(text::OVER_SHORT)),
                ..pick_row("over", "", Vec::new(), true)
            },
        );
    }
    if leave {
        list.insert(0, figure("leave", text::LEAVE, Cell::Time(s.departure_ms)));
    }
    facts(&format!("figures#{}{}", f.found_ms, f.letter), "", list)
        .hint("look", "big")
        .hint("fit", crate::layers::ROUTE)
}

/// The stops the route reaches, when it gets there and when it leaves.
fn stops_at(s: &Summary) -> Option<Node> {
    let list: Vec<UiRow> = s
        .draft
        .points
        .iter()
        .filter(|p| p.kind == "stop" && !p.anchor)
        .take(MAX_STOP_ROWS)
        .enumerate()
        .map(|(i, p)| {
            let stay_s = p.stay_s.unwrap_or(0);
            let mut detail = vec![
                words(text::ARRIVE_ABOUT),
                Cell::Time(round_5_min(p.time_ms)),
                words(text::LEFT),
                // when the plan leaves: the stay is counted from the real
                // arrival, but a short one never reads as leaving before it
                Cell::Time((p.time_ms + stay_s * 1000).max(round_5_min(p.time_ms))),
            ];
            if dark_at(s, "night-arrival", p.time_ms) {
                detail.push(words(text::DARK_AT_STOP));
            }
            let name = p.name.clone().unwrap_or_else(|| text::default_stop(i + 1));
            UiRow {
                value: Some(words(&trip::thin::format_stay(stay_s))),
                ..pick_row(&format!("s{i}"), &name, detail, false)
            }
        })
        .collect();
    (!list.is_empty()).then(|| facts("stopsat", "", list))
}

/// Where and when each stretch over the limits starts.
fn over_rows(s: &Summary, over: &Over) -> Vec<UiRow> {
    let mut starts = vec![(over.at, over.at_ms)];
    let mut was = true;
    // the first is known to the slice; the others to their leg's start
    for w in s.route.windows(2).filter(|w| w[1].time_ms > over.at_ms) {
        if w[1].over && !was {
            let (lat_deg, lon_deg) = (w[0].lat_deg, w[0].lon_deg);
            starts.push((Pos { lat_deg, lon_deg }, w[0].time_ms));
        }
        was = w[1].over;
    }
    start_rows("o", text::OVER_FROM, starts)
}

/// Where and when each stretch that needs the motor starts, and why.
fn motor_needed_rows(s: &Summary) -> Vec<Node> {
    let starts = job::motor_needed(&s.route);
    if starts.is_empty() {
        return Vec::new();
    }
    vec![
        facts("motorAt", "", start_rows("d", text::MOTOR_NEEDED, starts)),
        caption("motorWhy", text::MOTOR_NEEDED_WHY),
    ]
}

fn start_rows(id: &str, title: &str, starts: Vec<(Pos, i64)>) -> Vec<UiRow> {
    let row = |(i, (at, ms)): (usize, (Pos, i64))| {
        let at = Cell::Position(LatLon {
            lat_deg: at.lat_deg,
            lon_deg: at.lon_deg,
        });
        UiRow {
            value: Some(Cell::Time(ms)),
            ..pick_row(&format!("{id}{i}"), title, vec![at], false)
        }
    };
    let most = MAX_STOP_ROWS;
    starts.into_iter().take(most).enumerate().map(row).collect()
}

/// Strongest wind, and the wind the route was found with.
fn wind_facts(f: &Found) -> Option<Node> {
    let s = &f.summary;
    let (kn, at) = top_wind(s)?;
    let hand = match f.spec.wind {
        WindSpec::Hand { tws_kn, from_deg } => Some((tws_kn, from_deg)),
        _ => None,
    };
    let strongest = UiRow {
        value: Some(Cell::Number((kn, Quantity::SpeedKn))),
        ..pick_row(
            "strongest",
            text::STRONGEST_WIND,
            if hand.is_some() {
                Vec::new()
            } else {
                vec![Cell::Time(at)]
            },
            false,
        )
    };
    let detail = match (hand, f.wind_run_ms) {
        (Some((kn, deg)), _) => vec![
            Cell::Number((kn, Quantity::SpeedKn)),
            words(text::WIND_FROM),
            Cell::Number((deg, Quantity::BearingDegTrue)),
        ],
        (None, Some(run)) => {
            let h = ((f.found_ms - run).max(0) + HOUR_MS / 2) / HOUR_MS;
            vec![words(&text::hours_old_when_found(h))]
        }
        (None, None) => Vec::new(),
    };
    let file = f.wind_file.as_deref().map(words);
    let detail = file.into_iter().chain(detail).collect();
    let used = UiRow {
        value: Some(words(&f.wind)),
        ..pick_row("used", text::WIND_USED, detail, false)
    };
    Some(facts("wind", "", vec![strongest, used]))
}

/// A row about every two hours: how the boat sails, the wind and its speed.
/// A row stands for every leg up to the next one, so it says the depth is
/// not known if that is so of any of them. Each wait at anchor has its own.
fn hour_rows(f: &Found) -> Vec<UiRow> {
    let s = &f.summary;
    let mut starts = Vec::new();
    let mut last = i64::MIN;
    for (i, p) in s.route.iter().enumerate() {
        if p.sog_kn.is_none() || (last != i64::MIN && p.time_ms - last < ROW_EVERY_MS) {
            continue;
        }
        last = p.time_ms;
        starts.push(i);
    }
    let waits = job::waits(&s.route);
    let motor = matches!(f.spec.boat, BoatSpec::Motor { .. });
    let mut out = Vec::new();
    for (k, &i) in starts.iter().enumerate().take(MAX_HOUR_ROWS) {
        let p = &s.route[i];
        // the last row kept stands for the rest of the route
        let to = match starts.get(k + 1) {
            Some(&next) if k + 1 < MAX_HOUR_ROWS => next,
            _ => s.route.len() - 1,
        };
        let unknown = s.route[i + 1..=to].iter().any(|q| q.depth_unchecked);
        let title = match p.twa_deg.map(f64::abs) {
            Some(a) if !motor && s.wind_looked_at => {
                if a < 60.0 {
                    text::CLOSE_TO_WIND
                } else if a < 115.0 {
                    text::ACROSS_WIND
                } else {
                    text::WIND_BEHIND
                }
            }
            _ => text::UNDER_WAY,
        };
        let motored = s.route[i + 1..=to].iter().any(|q| q.motor && !q.anchored);
        let mut detail = vec![Cell::Time(p.time_ms)];
        if let Some(tws) = p.tws_kn.filter(|_| s.wind_looked_at) {
            detail.push(words(text::HOUR_WIND));
            detail.push(Cell::Number((tws, Quantity::SpeedKn)));
        }
        if motored {
            detail.push(words(text::MOTORED));
        }
        if unknown {
            detail.push(words(text::DEPTH_NOT_KNOWN));
        }
        out.push(UiRow {
            value: p.sog_kn.map(|v| Cell::Number((v, Quantity::SpeedKn))),
            ..pick_row(&format!("h{i}"), title, detail, unknown)
        });
        // (times are in order, and a wait is never where a row starts)
        let until = starts.get(k + 1).map_or(i64::MAX, |&n| s.route[n].time_ms);
        for w in waits
            .iter()
            .filter(|w| (p.time_ms..until).contains(&w.from_ms))
        {
            let stay = words(&text::duration(trip_min(w.from_ms, w.to_ms)));
            out.push(UiRow {
                value: Some(stay),
                ..pick_row(
                    &format!("ha{}", w.from_ms),
                    text::ANCHOR,
                    vec![Cell::Time(w.from_ms)],
                    false,
                )
            });
        }
    }
    out
}

impl Model {
    /// One route. `of_many`: there is a list to go back to.
    pub(super) fn details_tree(&self, env: &Env, f: &Found, of_many: bool) -> Node {
        let s = &f.summary;
        let newer = newer_wind(f, env).is_some();
        let short = short_of(s);
        let mut c = Vec::new();
        if of_many {
            c.push(back(&text::route_letter(f.letter)));
        }
        // over the limits: the first thing said
        if let Some(over) = &s.over {
            c.insert(0, status("over", Level::Warning, &over.line(&f.spec)));
        }
        if newer {
            c.push(status("newer", Level::Warning, text::NEWER_WIND));
            c.push(caption("older", text::USED_OLDER));
        }
        if of_route(f, env.store_fields.as_deref()) == Some(OwnWind::Gone) {
            c.push(status("windgone", Level::Warning, text::WIND_GONE_ON_CHART));
        }
        if env.limits.differ(&f.spec, &env.boat_limits) {
            c.push(status("limits", Level::Warning, text::OTHER_LIMITS));
        }
        c.push(figures(f, of_many));
        if let Some(over) = &s.over {
            c.push(facts("overat", "", over_rows(s, over)));
        }
        c.extend(motor_needed_rows(s));
        // a way checked and clear is not a warning: small print, with no
        // sign or bold, which a status has
        let line = text::way_line(&s.way);
        c.push(if s.way == Way::Clear {
            caption("way", &line)
        } else {
            status("way", Level::Warning, &line)
        });
        for (i, line) in s.notes.iter().enumerate() {
            c.push(status(&format!("note{i}"), Level::Warning, line));
        }
        if s.waves_unchecked && f.spec.max_waves_m.is_some() {
            c.push(caption("wavesnot", text::WAVES_NOT_CHECKED));
        }
        let ended = s.warnings.iter().find(|w| w.code == "currents-end");
        if let Some(at_ms) = ended.and_then(|w| w.time_ms) {
            let row = UiRow {
                value: Some(Cell::Time(at_ms)),
                ..pick_row("currents", text::NO_CURRENTS_AFTER, Vec::new(), true)
            };
            c.push(facts("currentsend", "", vec![row]));
        }
        if let Some(nm) = short {
            let to = f.spec.end_name.as_deref().unwrap_or(text::THAT_PLACE);
            c.push(status("short", Level::Warning, &text::stops_short(nm, to)));
            c.push(caption("why_short", text::WIND_ENDS_FIRST));
        }
        if matches!(f.spec.wind, WindSpec::Hand { .. }) {
            c.push(status("byhand", Level::Warning, text::USES_HAND_WIND));
        } else if !s.wind_looked_at {
            c.push(status("nowindused", Level::Warning, text::WIND_NOT_LOOKED));
        }
        let dark = match (leaves_dark(s), short.is_none() && arrives_dark(s)) {
            (true, true) => Some(text::DARK_BOTH),
            (true, false) => Some(text::LEAVES_DARK),
            (false, true) => Some(text::ARRIVES_DARK),
            (false, false) => None,
        };
        if let Some(words) = dark {
            c.push(status("dark", Level::Warning, words));
        }
        let warnings = warning_lines(s);
        // a note said above is not said twice
        let more = warnings.iter().filter(|w| !s.notes.contains(w));
        for (i, line) in more.enumerate() {
            c.push(status(&format!("warn{i}"), Level::Warning, line));
        }
        c.extend(wait_rows(f));
        c.extend(stops_at(s));
        c.extend(wind_facts(f));
        // the forecast's licence asks for it to be named
        c.extend(super::wind::source_line("source", &s.wind.model));
        if !of_many {
            let compare = pick_row("compare", text::COMPARE_TIMES, Vec::new(), false);
            c.push(rows("more", "", vec![compare], None).hint("opens", "more"));
        }
        c.push(Node::new(
            "hours",
            UiKind::Section(text::HOUR_BY_HOUR.to_string()),
            vec![facts("hourrows", "", hour_rows(f))],
        ));
        // how the chart draws it comes after what it is
        if env.lined.contains(&f.letter) {
            c.push(self.switch());
        }
        c.push(if of_many {
            let id = format!("remove{}", f.letter);
            btn(&id, text::REMOVE_THIS, ButtonStyle::Danger)
        } else {
            quiet("clear", text::CLEAR)
        });
        if let Some((level, t)) = &self.note {
            c.push(status("note", *level, t));
        }

        let normal = |id, label| btn(id, label, ButtonStyle::Normal);
        let main = |id, label| btn(id, label, ButtonStyle::Primary);
        let buttons = if let Some(sent) = sent(f) {
            let mut b = vec![sent, normal("edit", text::CHANGE)];
            // saved is done with; the newer wind is still worth a look
            if newer && f.saved {
                b.insert(0, main("again", text::FIND_AGAIN));
            }
            b
        } else if newer {
            let save = save_btn(text::SAVE, ButtonStyle::Normal).hint("look", "quiet");
            vec![main("again", text::FIND_AGAIN), save]
        } else if short.is_some() {
            let save = save_btn(text::SAVE_PART, ButtonStyle::Normal).hint("look", "quiet");
            vec![main("edit", text::CHANGE), save]
        } else {
            vec![
                save_btn(text::SAVE_AS_ROUTE, ButtonStyle::Primary),
                normal("edit", text::CHANGE),
            ]
        };
        c.push(row("pin", buttons).hint("pin", "bottom"));
        column("root", c)
    }

    pub(super) fn act_details(
        &mut self,
        env: &Env,
        letter: char,
        id: &str,
        a: UiAction,
    ) -> Vec<Effect> {
        let Some(f) = env.routes.all().iter().find(|f| f.letter == letter) else {
            return Vec::new();
        };
        match (id, a) {
            ("save", UiAction::Press) if can_save(f) => return vec![Effect::Save(letter)],
            ("edit", UiAction::Press) => return self.change(env, letter),
            ("again", UiAction::Press) if newer_wind(f, env).is_some() => {
                return self.again(env, vec![f]);
            }
            ("more", UiAction::PickRow(_)) => self.view = View::Compare,
            ("clear", UiAction::Press) => return self.clear_routes(env),
            _ => {}
        }
        Vec::new()
    }
}
