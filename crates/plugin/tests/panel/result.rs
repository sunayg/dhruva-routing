// SPDX-License-Identifier: GPL-3.0-or-later
//! The run, the results, the details, comparing and each problem.

use super::*;
use routing_plugin::job::{BatchSpec, WindSpec};
use routing_plugin::keep::{Files, load_plan, save_plan};
use routing_plugin::panel::{Miss, WindPick, round_5_min};
use routing_plugin::way::Way;

const MIN: i64 = 60_000;

pub(super) fn found(mut s: Summary, departure_ms: i64, hours: i64) -> Found {
    let shift = departure_ms - s.departure_ms;
    for p in &mut s.route {
        p.time_ms += shift;
    }
    for p in &mut s.draft.points {
        p.time_ms += shift;
    }
    s.departure_ms = departure_ms;
    s.arrival_ms = Some(departure_ms + hours * H);
    let mut spec: RunSpec = serde_json::from_str(&uniform_w_spec("")).unwrap();
    spec.departure_ms = departure_ms;
    spec.wind = WindSpec::Field("w1".into());
    s.wind = forecast("w1");
    routing_plugin::limits::Limits::default().apply(&mut spec);
    routing_plugin::boat_limits::Kept::default().apply(&mut spec);
    Found::of(spec, s, &Boats::default(), T0)
}

/// `n` routes, leaving 3 h apart, each a little slower.
pub(super) fn env_of(n: i64) -> Env {
    let mut env = ready_env();
    let s = result_summary();
    for i in 0..n {
        env.routes
            .add(found(s.clone(), T0 + i * 3 * H, 7 + i))
            .unwrap();
    }
    env
}

/// One route, changed by `f`.
pub(super) fn env_one(f: impl FnOnce(&mut Found)) -> Env {
    let mut env = ready_env();
    let mut r = found(result_summary(), T0, 7);
    f(&mut r);
    env.routes.add(r).unwrap();
    env
}

pub(super) fn shown() -> Model {
    let mut m = Model::new();
    m.finish(true, &[], false);
    m
}

fn page(env: &Env) -> Node {
    shown().drawn(env)
}

fn value(n: &Node, id: &str, row: &str) -> Option<Cell> {
    row_of(n, id, row).value.clone()
}

/// Every word a page shows, cells of words too.
fn words_on(n: &Node) -> Vec<String> {
    let mut out = all_texts(n);
    fn cells(n: &Node, out: &mut Vec<String>) {
        if let UiKind::Rows(r) = &n.kind {
            out.push(r.label.clone());
            for row in &r.rows {
                out.push(row.title.clone());
                for c in row.detail.iter().chain(&row.value) {
                    if let Cell::Text(t) = c {
                        out.push(t.clone());
                    }
                }
            }
        }
        n.children.iter().for_each(|c| cells(c, out));
    }
    cells(n, &mut out);
    out
}

fn specs(effects: &[Effect]) -> BatchSpec {
    match effects {
        [Effect::Start(b)] => b.clone(),
        other => panic!("{other:?}"),
    }
}

// -------------------------------------------------------------------- run

#[test]
fn a_run_says_finding_route_and_how_far_with_the_hosts_cancel() {
    let mut m = Model::new();
    let env = ready_env();
    m.start_run(7);
    m.run_report(None, "Loading weather…");
    let t = m.drawn(&env);
    assert_eq!(ids(&t), ["stage", "sub", "progress", "isochrones"]);
    assert_eq!(all_texts(&t)[0], "Finding route");
    assert_eq!(all_texts(&t)[1], "Loading weather…");
    match &find(&t, "progress").unwrap().kind {
        UiKind::Progress(p) => {
            assert_eq!(p.job, Some(7), "the host's Cancel is on this");
            assert_eq!(p.fraction, None);
        }
        other => panic!("{other:?}"),
    }
    m.run_report(Some(0.5), "38 nm to go · 30 s left");
    let t = m.drawn(&env);
    assert_eq!(all_texts(&t)[..2], ["Finding route", "50%"]);
}

#[test]
fn progress_says_route_2_of_4() {
    let mut m = Model::new();
    m.start_run(1);
    m.run_report(Some(0.3), "Finding route 2 of 4");
    let t = m.drawn(&ready_env());
    assert_eq!(all_texts(&t)[..2], ["Finding route 2 of 4", "30%"]);
}

#[test]
fn a_press_while_running_changes_nothing() {
    let mut m = Model::new();
    let env = ready_env();
    m.start_run(1);
    assert!(m.act(&env, "find", UiAction::Press).is_empty());
    assert_eq!(
        ids(&m.drawn(&env)),
        ["stage", "sub", "progress", "isochrones"]
    );
}

// ----------------------------------------------------------------- details

#[test]
fn one_route_shows_details_two_show_the_list() {
    let one = page(&env_of(1));
    assert!(
        has(&one, "figures") && !has(&one, "routes"),
        "{:?}",
        ids(&one)
    );
    assert!(!has(&one, "back"), "nothing to go back to");
    assert_eq!(button(&one, "clear").label, "Clear");
    let two = page(&env_of(2));
    assert!(
        has(&two, "routes") && !has(&two, "figures"),
        "{:?}",
        ids(&two)
    );
}

#[test]
fn each_route_found_is_brought_into_view_once() {
    let id = |env: &Env| find(&page(env), "figures").unwrap().id.clone();
    let env = env_of(1);
    let t = page(&env);
    let f = find(&t, "figures").unwrap();
    assert!(
        f.hints
            .iter()
            .any(|h| h == &("fit".into(), routing_plugin::layers::ROUTE.into()))
    );
    assert_eq!(id(&env), id(&env), "the same route keeps its id");
    let again = env_one(|f| f.found_ms += MIN);
    assert_ne!(id(&env), id(&again), "found again: a new id");
}

#[test]
fn the_figures_are_arrive_time_and_distance_typed() {
    let env = env_of(1);
    let t = page(&env);
    let f = find(&t, "figures").unwrap();
    assert!(f.hints.iter().any(|h| h == &("look".into(), "big".into())));
    let titles: Vec<_> = list(&t, "figures")
        .rows
        .iter()
        .map(|r| r.title.as_str())
        .collect();
    assert_eq!(titles, ["Arrive about", "Time", "Distance"]);
    assert!(matches!(value(&t, "figures", "arrive"), Some(Cell::Time(a)) if a == T0 + 7 * H));
    assert!(matches!(value(&t, "figures", "time"), Some(Cell::Text(t)) if t == "7 h"));
    assert!(matches!(
        value(&t, "figures", "distance"),
        Some(Cell::Number((_, Quantity::DistanceNm)))
    ));
}

#[test]
fn the_check_line_comes_right_after_the_figures() {
    for (way, start) in [
        (
            Way::Clear,
            "Clear of land and shallow water on your charts.",
        ),
        (Way::DepthUnknown { nm: 0.2 }, "Depth not known for 1 nm."),
        (Way::NotChecked, "Not checked for land or depth."),
    ] {
        let env = env_one(|f| f.summary.way = way);
        let t = page(&env);
        let at = ids(&t).iter().position(|i| i == "figures").unwrap();
        assert_eq!(ids(&t)[at + 1], "way");
        // only a way fully checked is not a warning: quiet small print,
        // with no sign
        match &find(&t, "way").unwrap().kind {
            UiKind::Text(s) if way == Way::Clear => {
                assert!(s.text.starts_with(start), "{}", s.text);
                assert_eq!(s.style, TextStyle::Caption);
            }
            UiKind::Status(s) if way != Way::Clear => {
                assert!(s.text.starts_with(start), "{}", s.text);
                assert!(matches!(s.level, Level::Warning));
            }
            other => panic!("{other:?}"),
        }
    }
}

#[test]
fn an_arrival_is_never_rounded_earlier() {
    assert_eq!(round_5_min(T0), T0);
    assert_eq!(round_5_min(T0 + 1), T0 + 5 * MIN);
    assert_eq!(round_5_min(T0 + 5 * MIN - 1), T0 + 5 * MIN);
    assert_eq!(round_5_min(-1), 0);
    let at = T0 + 7 * H + 2 * MIN + 1;
    let env = env_one(|f| f.summary.arrival_ms = Some(at));
    let t = page(&env);
    assert!(
        matches!(value(&t, "figures", "arrive"), Some(Cell::Time(a)) if a == T0 + 7 * H + 5 * MIN)
    );
    assert!(matches!(value(&t, "figures", "time"), Some(Cell::Text(t)) if t == "7 h 2 min"));
}

#[test]
fn wind_by_hand_no_wind_and_the_dark_are_said() {
    let env = env_one(|f| {
        f.spec.wind = WindSpec::Hand {
            tws_kn: 12.0,
            from_deg: 225.0,
        }
    });
    let t = page(&env);
    assert_eq!(status_text(&t, "byhand"), "Wind set by hand");
    assert_eq!(row_of(&t, "wind", "used").title, "Wind used");
    let env = env_one(|f| f.summary.wind_looked_at = false);
    let t = page(&env);
    assert_eq!(status_text(&t, "nowindused"), "Wind not checked");
    assert!(!has(&t, "wind"));
    let env = env_one(|f| {
        f.summary.warnings = vec![routing_plugin::job::WarningOut {
            code: "night-arrival".into(),
            text: "Arrive End after dark (Wed 23:40 UTC)".into(),
            leg: None,
            lat_deg: None,
            lon_deg: None,
            time_ms: f.summary.arrival_ms,
        }]
    });
    let t = page(&env);
    assert_eq!(status_text(&t, "dark"), "Arrives in the dark");
}

#[test]
fn a_stop_shows_when_it_is_reached_and_left() {
    let env = env_one(|f| {
        let mut p = f.summary.draft.points[0].clone();
        p.kind = "stop".into();
        p.name = Some("Cowes".into());
        p.stay_s = Some(12 * 3600);
        p.time_ms = T0 + 2 * H + MIN;
        f.summary.draft.points.insert(1, p);
    });
    let t = page(&env);
    let r = row_of(&t, "stopsat", "s0");
    assert_eq!(r.title, "Cowes");
    let a = T0 + 2 * H + 5 * MIN;
    assert_eq!(
        detail(&t, "stopsat", "s0"),
        // it leaves when the plan does, not 12 h after the rounded arrival
        format!("Arrive about, <{a}>, leave, <{}>", T0 + 14 * H + MIN)
    );
}

#[test]
fn a_stop_never_reads_as_left_before_it_is_reached() {
    let env = env_one(|f| {
        let mut p = f.summary.draft.points[0].clone();
        p.kind = "stop".into();
        p.stay_s = Some(0);
        p.time_ms = T0 + 2 * H + MIN;
        f.summary.draft.points.insert(1, p);
    });
    let a = T0 + 2 * H + 5 * MIN;
    assert_eq!(
        detail(&page(&env), "stopsat", "s0"),
        format!("Arrive about, <{a}>, leave, <{a}>")
    );
}

#[test]
fn the_wind_used_is_named_with_its_age_when_found() {
    let env = env_of(1);
    let t = page(&env);
    assert_eq!(detail(&t, "wind", "used"), "3 h old when found");
    assert!(matches!(value(&t, "wind", "used"), Some(Cell::Text(n)) if n.starts_with("GFS")));
    let strongest = row_of(&t, "wind", "strongest");
    assert_eq!(strongest.title, "Strongest wind");
    assert!(matches!(
        strongest.value,
        Some(Cell::Number((_, Quantity::SpeedKn)))
    ));
}

#[test]
fn hour_by_hour_is_typed_and_says_when_depth_is_unknown() {
    let mut env = env_of(1);
    let mut s = env.routes.picked().unwrap().summary.clone();
    for p in &mut s.route {
        p.depth_unchecked = false;
    }
    let end = s.route.len() - 1;
    s.route[end].depth_unchecked = true;
    env.routes = Routes::default();
    env.routes.add(found(s, T0, 7)).unwrap();
    let t = page(&env);
    assert!(matches!(&find(&t, "hours").unwrap().kind, UiKind::Section(s) if s == "Hour by hour"));
    let rows = &list(&t, "hourrows").rows;
    assert!(!rows.is_empty() && rows.len() <= 24);
    assert!(rows.iter().all(|r| matches!(r.detail[0], Cell::Time(_))));
    assert!(matches!(rows[0].level, Level::Info));
    // mid-line, after the time: "Thu 04:01, wind 12.0 kn"
    assert!(matches!(&rows[0].detail[1], Cell::Text(t) if t == "wind"));
    let last = rows.last().unwrap();
    assert!(matches!(last.level, Level::Warning));
    assert!(
        last.detail
            .iter()
            .any(|c| matches!(c, Cell::Text(t) if t == "Depth not known"))
    );
}

#[test]
fn save_proposes_the_picked_route_once() {
    let mut env = env_of(2);
    env.routes.pick('B');
    let mut m = shown();
    assert_eq!(button(&m.drawn(&env), "save").label, "Save B");
    assert_eq!(m.act(&env, "save", UiAction::Press), [Effect::Save('B')]);
    env.routes.set_draft('B', "d1".into());
    assert_eq!(button(&m.drawn(&env), "save").label, "Waiting for your yes");
    assert!(m.act(&env, "save", UiAction::Press).is_empty(), "once");
}

#[test]
fn short_of_the_end_offers_change_first() {
    let env = env_one(|f| {
        f.summary.status = "forecast-ended".into();
        f.summary.arrival_ms = None;
        f.summary.short_nm = Some(6.6);
    });
    let t = page(&env);
    assert_eq!(row_of(&t, "figures", "arrive").title, "Forecast ends");
    assert_eq!(status_text(&t, "short"), "Stops 7 nm short of that place");
    // a low panel shows the big figures only: not as an arrival
    let first = &list(&t, "figures").rows[0];
    assert!(matches!(&first.value, Some(Cell::Text(t)) if t == "Forecast ends, 7 nm short"));
    assert!(matches!(first.level, Level::Warning));
    let pin = find(&t, "pin").unwrap();
    assert_eq!(ids(pin), ["edit", "save"]);
    assert!(matches!(button(&t, "edit").style, ButtonStyle::Primary));
    assert_eq!(button(&t, "save").label, "Save this part");
    let quiet = ("look".to_string(), "quiet".to_string());
    assert!(find(&t, "save").unwrap().hints.contains(&quiet));
}

#[test]
fn newer_wind_offers_find_again() {
    let mut env = env_of(1);
    let mut newer = forecast("w2");
    newer.run_time_ms += 6 * H;
    env.forecasts = vec![newer];
    env.now_ms = T0 + H;
    let mut m = shown();
    let t = m.drawn(&env);
    assert_eq!(status_text(&t, "newer"), "Newer wind forecast available");
    assert_eq!(ids(find(&t, "pin").unwrap()), ["again", "save"]);
    assert_eq!(button(&t, "again").label, "Find again");
    assert_eq!(button(&t, "save").label, "Save");
    match m.act(&env, "again", UiAction::Press).as_slice() {
        [Effect::Again(b, letters)] => {
            assert_eq!(letters, &["A"]);
            assert_eq!(b.runs[0].wind, WindSpec::Field("w2".into()));
            // the old leaving time went by
            assert_eq!(b.runs[0].departure_ms, T0 + H);
        }
        other => panic!("{other:?}"),
    }
}

#[test]
fn a_kept_route_can_be_changed_after_a_restart() {
    let mut env = env_of(1);
    env.boat_fix = None;
    let mut m = shown();
    m.act(&env, "edit", UiAction::Press);
    assert!(m.plan().to.is_some() && m.plan().from.is_some());
    assert!(has(&m.drawn(&env), "find"));
}

#[test]
fn the_trip_time_is_the_real_one_not_the_rounded_arrivals() {
    // arrives 33 min after leaving, as the saved route says
    let env = env_one(|f| f.summary.arrival_ms = Some(T0 + 33 * MIN + 20_000));
    let t = page(&env);
    assert!(matches!(value(&t, "figures", "arrive"), Some(Cell::Time(a)) if a == T0 + 35 * MIN));
    assert!(matches!(value(&t, "figures", "time"), Some(Cell::Text(t)) if t == "33 min"));
    let mut env = env;
    let mut r = found(result_summary(), T0 + H, 1);
    r.summary.arrival_ms = Some(T0 + H + 33 * MIN);
    env.routes.add(r).unwrap();
    let t = page(&env);
    let d = &row_of(&t, "routes", "A").detail;
    assert!(matches!(d[1], Cell::Time(a) if a == T0 + 35 * MIN));
    assert!(matches!(&d[2], Cell::Text(t) if t == "33 min"));
}

/// Every button of a tree.
fn buttons<'a>(n: &'a Node, out: &mut Vec<&'a Node>) {
    if matches!(n.kind, UiKind::Button(_)) {
        out.push(n);
    }
    n.children.iter().for_each(|c| buttons(c, out));
}

#[test]
fn every_save_button_says_so_and_no_other_does() {
    let short = |f: &mut Found| {
        f.summary.status = "forecast-ended".into();
        f.summary.arrival_ms = None;
        f.summary.short_nm = Some(3.0);
    };
    let newer = |mut env: Env| {
        let mut w = forecast("w2");
        w.run_time_ms += 6 * H;
        env.forecasts = vec![w];
        env.now_ms = T0 + H;
        env
    };
    let drafted = |mut env: Env| {
        env.routes.set_draft('A', "d1".into());
        env
    };
    let saved = |mut env: Env| {
        env.routes.set_draft('A', "d1".into());
        env.routes.draft_answered("d1", true);
        env
    };
    let mut two_short = env_of(2);
    let mut r = found(result_summary(), T0, 7);
    short(&mut r);
    two_short.routes.replace('A', r);
    // each state, and whether it offers Save
    let states = [
        ("one", env_of(1), false, true),
        ("one short", env_one(short), false, true),
        ("one newer", newer(env_of(1)), false, true),
        ("one short newer", newer(env_one(short)), false, true),
        ("one in drafts", drafted(env_of(1)), false, false),
        ("one saved", saved(env_of(1)), false, false),
        ("saved newer", newer(saved(env_of(1))), false, false),
        ("list", env_of(2), false, true),
        ("list short", two_short, false, true),
        ("list newer", newer(env_of(2)), false, true),
        ("list in drafts", drafted(env_of(2)), false, false),
        ("list saved", saved(env_of(2)), false, false),
        ("details of many", env_of(2), true, true),
        ("details newer", newer(env_of(2)), true, true),
    ];
    for (name, env, details, offers) in states {
        let mut m = shown();
        if details {
            m.act(&env, "details", UiAction::Press);
        }
        let tree = m.drawn(&env);
        let mut all = Vec::new();
        buttons(&tree, &mut all);
        let mut saves = 0;
        for b in all {
            let UiKind::Button(ref u) = b.kind else {
                unreachable!()
            };
            let hinted = b.hints.contains(&("saves".into(), "route".into()));
            let mut m = shown();
            if details {
                m.act(&env, "details", UiAction::Press);
            }
            let does = matches!(
                m.act(&env, &b.id, UiAction::Press).as_slice(),
                [Effect::Save(_)]
            );
            assert_eq!(hinted, does, "{name}: {}", u.label);
            if hinted {
                saves += 1;
                assert_eq!(u.label.split(' ').next(), Some("Save"), "{name}");
                assert_eq!(b.off, None, "{name}");
            }
        }
        assert_eq!(saves, usize::from(offers), "{name}");
    }
}

// -------------------------------------------------------------------- list

#[test]
fn the_lists_cells_are_leave_arrive_time_top_wind() {
    let env = env_of(2);
    let t = page(&env);
    let n = find(&t, "routes").unwrap();
    for h in [
        ("columns", "3"),
        ("heads", "Leave|Arrive|Time|Top wind"),
        ("words", "Leave|Arrive about||top wind"),
        ("look", "board"),
    ] {
        assert!(n.hints.iter().any(|(k, v)| k == h.0 && v == h.1), "{h:?}");
    }
    let r = row_of(&t, "routes", "A");
    assert_eq!(r.title, "A");
    assert!(matches!(r.detail[0], Cell::Time(t) if t == T0));
    assert!(matches!(r.detail[1], Cell::Time(t) if t == T0 + 7 * H));
    assert!(matches!(&r.detail[2], Cell::Text(t) if t == "7 h"));
    assert!(matches!(
        r.value,
        Some(Cell::Number((_, Quantity::SpeedKn)))
    ));
    assert!(r.detail.len() <= 6);
    // then only what tells it apart
    assert!(
        matches!(&r.detail[3], Cell::Text(t) if t == "Quickest"),
        "{}",
        detail(&t, "routes", "A")
    );
    assert_eq!(list(&t, "routes").selected.as_deref(), Some("A"));
    assert_eq!(button(&t, "save").label, "Save A");
    assert_eq!(button(&t, "details").label, "Details");
}

/// What the line over the list says.
fn over(env: &Env) -> String {
    let t = page(env);
    let UiKind::Text(x) = &find(&t, "primary").unwrap().kind else {
        unreachable!()
    };
    x.text.clone()
}

#[test]
fn what_the_routes_share_is_said_once_over_the_list() {
    let env = env_of(2);
    let far = format!("{:.1} nm", env.routes.all()[0].summary.distance_nm);
    let clear = format!("All: {far}, way clear. Not for primary navigation");
    let set = |f: &dyn Fn(&mut Found)| {
        let mut env = env_of(1);
        let mut r = found(result_summary(), T0 + H, 7);
        f(&mut r);
        env.routes.add(r).unwrap();
        env
    };
    let same = set(&|f| f.summary.way = Way::Clear);
    if same.routes.all()[0].summary.way == Way::Clear {
        assert_eq!(over(&same), clear);
        assert!(!detail(&page(&same), "routes", "B").contains("way clear"));
    }
    // one that is not clear says so itself, last, and is the marked one
    let env = set(&|f| f.summary.way = Way::NotChecked);
    assert_eq!(
        over(&env),
        format!("All: {far}. Not for primary navigation")
    );
    let t = page(&env);
    let r = row_of(&t, "routes", "B");
    assert_eq!(r.level, Level::Warning);
    assert!(matches!(r.detail.last(), Some(Cell::Text(t)) if t.starts_with("Way not checked")));
    // another distance: each says its own
    let env = set(&|f| f.summary.distance_nm += 5.0);
    assert!(!over(&env).contains(" nm"), "{}", over(&env));
    assert!(detail(&page(&env), "routes", "A").contains(&far));
}

#[test]
fn the_list_says_which_end_is_in_the_dark() {
    let said = |codes: &[&str]| {
        let mut env = env_of(1);
        let mut r = found(result_summary(), T0 + H, 7);
        r.summary.warnings = codes
            .iter()
            .map(|c| routing_plugin::job::WarningOut {
                code: c.to_string(),
                text: String::new(),
                leg: None,
                lat_deg: None,
                lon_deg: None,
                time_ms: match *c {
                    "night-arrival" => r.summary.arrival_ms,
                    _ => Some(r.summary.departure_ms),
                },
            })
            .collect();
        env.routes.add(r).unwrap();
        let t = page(&env);
        let level = row_of(&t, "routes", "B").level;
        (detail(&t, "routes", "B"), level)
    };
    for (codes, want) in [
        (&["night-departure"][..], "Leaves in the dark"),
        (&["night-arrival"], "Arrives in the dark"),
        (
            &["night-arrival", "night-departure"],
            "Leaves and arrives in the dark",
        ),
    ] {
        let (line, level) = said(codes);
        assert!(line.ends_with(want), "{line}");
        assert_eq!(level, Level::Warning);
    }
    assert!(!said(&[]).0.contains("dark"));
}

#[test]
fn the_details_say_a_dark_start_and_end_in_one_line() {
    let env = env_one(|f| {
        let (leave, arrive) = (f.summary.departure_ms, f.summary.arrival_ms);
        f.summary.warnings = [("night-arrival", arrive), ("night-departure", Some(leave))]
            .into_iter()
            .map(|(code, time_ms)| routing_plugin::job::WarningOut {
                code: code.into(),
                text: code.into(),
                leg: None,
                lat_deg: None,
                lon_deg: None,
                time_ms,
            })
            .collect()
    });
    let words = words_on(&shown().drawn(&env));
    let dark: Vec<_> = words.iter().filter(|w| w.contains("dark")).collect();
    assert_eq!(dark, ["Leaves and arrives in the dark"]);
}

#[test]
fn the_list_goes_back_to_the_plan_and_keeps_its_lesser_actions_behind_the_dots() {
    let env = env_of(3);
    let mut m = shown();
    let t = m.drawn(&env);
    assert_eq!(button(&t, "back").label, "‹ 3 routes");
    let hidden: Vec<&str> = t
        .children
        .iter()
        .filter(|n| n.hints.contains(&("nav".into(), "more".into())))
        .map(|n| n.id.as_str())
        .collect();
    assert_eq!(hidden, ["compare", "removeA", "clear"]);
    assert_eq!(ids(find(&t, "pin").unwrap()), ["save", "details", "edit"]);
    m.act(&env, "back", UiAction::Press);
    assert!(has(&m.drawn(&env), "find") && has(&m.drawn(&env), "backres"));
}

#[test]
fn a_route_that_is_short_has_no_arrival_in_the_list() {
    let mut env = env_of(1);
    let mut r = found(result_summary(), T0 + H, 7);
    r.summary.status = "forecast-ended".into();
    r.summary.arrival_ms = None;
    r.summary.short_nm = Some(3.0);
    env.routes.add(r).unwrap();
    let t = page(&env);
    let d = detail(&t, "routes", "B");
    assert!(d.contains("Stops 3 nm short, wind forecast ends"), "{d}");
    assert!(matches!(&row_of(&t, "routes", "B").detail[1], Cell::Text(t) if t == "–"));
}

#[test]
fn boat_and_wind_are_named_only_where_they_differ() {
    let env = env_of(2);
    let t = page(&env);
    let d = detail(&t, "routes", "A");
    assert!(!d.contains("GFS") && !d.contains("Motor"), "{d}");
    let mut env = env_of(1);
    let mut r = found(result_summary(), T0 + H, 7);
    r.boat = "Motor boat 6 kn".into();
    r.wind = "ICON 06Z".into();
    env.routes.add(r).unwrap();
    let t = page(&env);
    let d = detail(&t, "routes", "B");
    assert!(
        d.contains("Motor boat 6 kn") && d.contains("Wind ICON 06Z"),
        "{d}"
    );
    assert!(detail(&t, "routes", "A").contains("GFS"));
}

#[test]
fn a_row_picks_details_open_and_one_can_be_removed() {
    let mut env = env_of(3);
    let mut m = shown();
    assert_eq!(
        m.act(&env, "routes", UiAction::PickRow("C".into())),
        [Effect::Pick('C')]
    );
    env.routes.pick('C');
    m.act(&env, "details", UiAction::Press);
    let t = m.drawn(&env);
    assert_eq!(button(&t, "back").label, "‹ Route C");
    assert!(has(&t, "figures"));
    assert_eq!(button(&t, "removeC").label, "Remove this route");
    m.act(&env, "back", UiAction::Press);
    let t = m.drawn(&env);
    assert_eq!(button(&t, "removeC").label, "Remove C");
    assert_eq!(
        m.act(&env, "removeC", UiAction::Press),
        [Effect::Remove('C')]
    );
    env.routes.remove('C');
    assert!(has(&m.drawn(&env), "routes"));
    assert_eq!(button(&m.drawn(&env), "clear").label, "Clear all");
    assert_eq!(m.act(&env, "clear", UiAction::Press), [Effect::Clear]);
    assert!(has(&m.drawn(&env), "find"));
}

#[test]
fn every_result_says_not_for_primary_navigation() {
    for env in [env_of(1), env_of(3)] {
        let t = page(&env);
        assert!(
            words_on(&t)
                .iter()
                .any(|w| w.contains("Not for primary navigation")),
            "{:?}",
            words_on(&t)
        );
    }
}

#[test]
fn no_result_page_says_utc() {
    let mut envs = vec![env_of(1), env_of(3)];
    envs.push(env_one(|f| {
        f.summary.warnings = ["night-arrival", "night-departure", "legs-past-forecast"]
            .iter()
            .map(|c| routing_plugin::job::WarningOut {
                code: c.to_string(),
                text: "at Wed 23:40 UTC".into(),
                leg: None,
                lat_deg: None,
                lon_deg: None,
                time_ms: Some(T0 + 7 * H),
            })
            .collect()
    }));
    for env in envs {
        let mut m = shown();
        let mut pages = vec![m.drawn(&env)];
        m.act(&env, "compare", UiAction::Press);
        m.act(&env, "more", UiAction::PickRow("compare".into()));
        pages.push(m.drawn(&env));
        for t in pages {
            for w in words_on(&t) {
                assert!(!w.contains("UTC"), "{w}");
            }
        }
    }
}

// ----------------------------------------------------------------- compare

#[test]
fn comparing_offers_times_apart_and_finds_them() {
    let mut env = env_of(1);
    env.forecasts.push({
        let mut f = forecast("i1");
        f.dataset = "icon".into();
        f.model = "ICON".into();
        f
    });
    let mut m = shown();
    m.act(&env, "more", UiAction::PickRow("compare".into()));
    let t = m.drawn(&env);
    let every = find(&t, "every").unwrap();
    assert!(
        every
            .hints
            .iter()
            .any(|h| h == &("look".into(), "chips".into()))
    );
    match &every.kind {
        UiKind::Choice(c) => {
            assert_eq!(c.options, ["1 h apart", "3 h", "6 h", "12 h", "1 day"]);
            assert_eq!(c.selected, 1);
        }
        other => panic!("{other:?}"),
    }
    assert_eq!(list(&t, "times").rows.len(), 4);
    // the back line names the page, so the chips do not
    assert_eq!(button(&t, "back").label, "‹ Leaving times");
    assert!(matches!(&every.kind, UiKind::Choice(c) if c.label.is_empty()));
    assert_eq!(button(&t, "findmore").label, "Find 4 more");
    m.act(&env, "every", UiAction::SetChoice(3));
    let b = specs(&m.act(&env, "findmore", UiAction::Press));
    let at: Vec<i64> = b.runs.iter().map(|r| r.departure_ms - T0).collect();
    assert_eq!(at, [12 * H, 24 * H, 36 * H], "not past the end of the wind");
    let row = &list(&t, "other").rows[0];
    assert!(
        row.title.starts_with("Same trip with ICON"),
        "{}",
        row.title
    );
    let b = specs(&m.act(&env, "other", UiAction::PickRow("other".into())));
    assert_eq!(b.runs[0].wind, WindSpec::Field("i1".into()));
    assert_eq!(b.runs[0].departure_ms, T0);
}

#[test]
fn comparing_with_no_room_is_off() {
    let env = env_of(6);
    let mut m = shown();
    m.act(&env, "compare", UiAction::Press);
    let t = m.drawn(&env);
    assert_eq!(
        off_of(&t, "findmore").as_deref(),
        Some("6 routes is the most. Remove one first")
    );
    assert!(m.act(&env, "findmore", UiAction::Press).is_empty());
}

// ---------------------------------------------------------------- problems

fn miss(status: &str, message: &str) -> Miss {
    Miss {
        status: status.into(),
        message: message.into(),
        detail: None,
        at: None,
    }
}

/// A run that failed inside: the sentence, with the reason kept.
fn internal(reason: &str) -> Miss {
    Miss {
        detail: Some(reason.into()),
        ..miss("error", "Could not find a route. Try again.")
    }
}

#[test]
fn an_internal_error_hides_its_reason_behind_details() {
    let env = ready_env();
    let mut m = Model::new();
    m.finish(false, &[internal("Forecast unusable: grids differ")], false);
    let t = m.drawn(&env);
    assert_eq!(
        status_text(&t, "problem"),
        "Could not find a route. Try again."
    );
    assert_eq!(button(&t, "details").label, "Details");
    assert!(!has(&t, "reason"), "hidden at first: {:?}", ids(&t));
    assert!(has(&t, "edit") && has(&t, "clear"));
    assert!(m.act(&env, "details", UiAction::Press).is_empty());
    let t = m.drawn(&env);
    match &find(&t, "reason").expect("shown").kind {
        UiKind::Text(x) => assert_eq!(x.text, "Forecast unusable: grids differ"),
        other => panic!("{other:?}"),
    }
    m.act(&env, "details", UiAction::Press);
    assert!(!has(&m.drawn(&env), "reason"), "hidden again");
}

#[test]
fn another_problem_has_no_details() {
    let mut m = Model::new();
    m.finish(
        false,
        &[miss("too-big", "Trip too long. Try a shorter one.")],
        false,
    );
    let t = m.drawn(&ready_env());
    assert!(!has(&t, "details") && !has(&t, "reason"), "{:?}", ids(&t));
}

#[test]
fn internal_errors_among_found_routes_only_say_try_again() {
    let mut m = Model::new();
    let env = env_of(2);
    let gone = internal("Bad request: speed");
    m.finish(true, &[gone.clone(), gone], false);
    assert_eq!(
        status_text(&m.drawn(&env), "note"),
        "2 not found. Try again."
    );
}

#[test]
fn no_way_offers_place_and_limits() {
    let mut env = ready_env();
    env.limits.off_land_nm = 0.3;
    let mut m = Model::new();
    m.act(&env, "to", named(49.9, -3.4, Some("Roscoff")));
    m.finish(false, &[miss("blocked", "No way through")], false);
    let t = m.drawn(&env);
    assert_eq!(
        status_text(&t, "problem"),
        "No way found to Roscoff. The routes tried came closer than 0.3 nm to land, or into shallow water."
    );
    match &find(&t, "to").unwrap().kind {
        UiKind::Position(p) => assert_eq!(p.label, "Pick another place"),
        other => panic!("{other:?}"),
    }
    m.act(&env, "limits", UiAction::Press);
    assert!(has(&m.drawn(&env), "off"), "the limits page");
    m.finish(false, &[miss("blocked", "No way through")], false);
    m.act(&env, "to", place(there(), None));
    assert!(has(&m.drawn(&env), "find"), "back to the plan");
}

/// With Use motor off, a way that only the motor gets through is no route.
#[test]
fn a_way_only_by_motor_says_where_and_what_to_change() {
    let env = ready_env();
    let mut m = Model::new();
    m.act(&env, "to", named(49.9, -3.4, Some("Roscoff")));
    let at = Some(Pos {
        lat_deg: 49.8,
        lon_deg: -3.5,
    });
    let needs = Miss {
        at,
        ..miss("needs-motor", "Needs the motor")
    };
    m.finish(false, &[needs], false);
    let t = m.drawn(&env);
    assert_eq!(
        status_text(&t, "problem"),
        "No way to Roscoff under sail alone"
    );
    let row = row_of(&t, "motorAt", "m0");
    assert_eq!(row.title, "Needs the motor");
    assert!(matches!(&row.value, Some(Cell::Position(p)) if p.lat_deg == 49.8));
    assert!(all_texts(&t).contains(&"Turn on Use motor, or change the Downwind limit.".into()));
    m.act(&env, "boat", UiAction::Press);
    assert!(has(&m.drawn(&env), "useMotor"), "the boat's page");
}

#[test]
fn some_not_found_is_said_over_the_routes() {
    let env = env_of(2);
    let mut m = Model::new();
    m.finish(true, &[miss("blocked", "No way through")], false);
    let t = m.drawn(&env);
    assert!(has(&t, "routes"));
    assert_eq!(status_text(&t, "note"), "1 not found: no way through");
}

#[test]
fn a_tap_on_a_line_of_the_chart_picks_its_row() {
    let t = page(&env_of(2));
    let hints = &find(&t, "routes").unwrap().hints;
    assert!(
        hints.iter().any(|(k, v)| k == "chart" && v == "route"),
        "{hints:?}"
    );
}

/// A phone brings the routes into view when the list has a new id.
#[test]
fn the_list_is_fitted_once_for_each_newest_route() {
    let mut env = env_of(2);
    let t = page(&env);
    let list = find(&t, "routes").unwrap();
    assert_eq!(list.id, format!("routes#{T0}"));
    assert!(
        list.hints.iter().any(|(k, v)| k == "fit" && v == "route"),
        "{:?}",
        list.hints
    );
    // picking another row is no new result
    let mut m = shown();
    let pick = UiAction::PickRow("B".into());
    assert_eq!(m.act(&env, &list.id, pick), [Effect::Pick('B')]);
    env.routes.pick('B');
    assert_eq!(find(&m.drawn(&env), "routes").unwrap().id, list.id);
    let mut newer = found(result_summary(), T0 + 9 * H, 7);
    newer.found_ms = T0 + 5;
    env.routes.add(newer).unwrap();
    let newest = find(&page(&env), "routes").unwrap().id.clone();
    assert_eq!(newest, format!("routes#{}", T0 + 5));
}

#[test]
fn cancel_keeps_the_finished_ones() {
    let env = env_of(2);
    let mut m = Model::new();
    m.start_run(1);
    m.finish(true, &[], true);
    assert!(has(&m.drawn(&env), "routes"));
    let mut m = Model::new();
    m.finish(false, &[], true);
    let t = m.drawn(&ready_env());
    assert_eq!(status_text(&t, "note"), "Cancelled");
    assert!(
        has(&t, "find") && !has(&t, "again"),
        "the plan: {:?}",
        ids(&t)
    );
}

#[test]
fn each_problem_is_one_status_and_the_buttons_that_fit() {
    for (status, message) in [
        ("route-unsafe", "Land or shallows near 50.12°N 4.30°W"),
        ("charts-failed", "Charts unchecked: busy for 300 s"),
        ("too-big", "Trip too long. Try a shorter one."),
        ("before-forecast", "No wind at that time"),
        ("error", "No wind forecast here"),
    ] {
        let mut m = Model::new();
        m.finish(false, &[miss(status, message)], false);
        let t = m.drawn(&ready_env());
        assert_eq!(status_text(&t, "problem"), message);
        assert!(has(&t, "edit") && has(&t, "clear") && !has(&t, "save"));
    }
}

#[test]
fn a_run_cut_short_by_the_background_says_so_over_the_plan_it_left() {
    let env = ready_env();
    let mut m = Model::new();
    set_to(&mut m, &env);
    let plan = m.plan().clone();
    m.background_stop();
    let t = m.drawn(&env);
    assert_eq!(status_text(&t, "note"), "Stopped when you left Dhruva");
    assert!(has(&t, "find") && !has(&t, "again"), "{:?}", ids(&t));
    assert_eq!(m.plan(), &plan);
}

// ------------------------------------------------------------- review fixes

/// The forecast the routes of `env_of` used, under another id.
fn same_run_as_kept(id: &str) -> ForecastInfo {
    forecast(id)
}

fn icon(id: &str) -> ForecastInfo {
    let mut f = forecast(id);
    f.model = "ICON".into();
    f.dataset = "icon".into();
    f
}

fn compare_page(env: &Env) -> Model {
    let mut m = shown();
    let id = if env.routes.all().len() == 1 {
        "more"
    } else {
        "compare"
    };
    let press = if id == "more" {
        UiAction::PickRow("compare".into())
    } else {
        UiAction::Press
    };
    m.act(env, id, press);
    m
}

/// A real weather plugin's dataset carries the run's date.
#[test]
fn newer_wind_is_told_by_publisher_and_model_not_dataset() {
    let mut env = env_one(|f| f.summary.wind.dataset = "gfs-2026122900".into());
    let mut newer = forecast("w2");
    newer.dataset = "gfs-2026122906".into();
    newer.run_time_ms += 6 * H;
    env.forecasts = vec![newer];
    assert!(has(&page(&env), "newer"));
    let m = compare_page(&env);
    assert!(!has(&m.drawn(&env), "other"), "not another forecast");
}

/// The store's ids start again with the app.
#[test]
fn comparing_uses_the_id_the_routes_wind_has_now() {
    let mut env = env_one(|f| f.spec.wind = WindSpec::Field("fld-1".into()));
    env.forecasts = vec![same_run_as_kept("kept-0"), icon("fld-1")];
    let mut m = compare_page(&env);
    let b = specs(&m.act(&env, "findmore", UiAction::Press));
    assert!(!b.runs.is_empty());
    for r in &b.runs {
        assert_eq!(r.wind, WindSpec::Field("kept-0".into()));
    }
}

#[test]
fn a_gone_forecast_is_said_and_no_other_model_is_run() {
    let mut env = env_one(|f| f.spec.wind = WindSpec::Field("w1".into()));
    env.forecasts = vec![icon("w1")];
    let mut m = compare_page(&env);
    let t = m.drawn(&env);
    assert_eq!(status_text(&t, "gone"), "Forecast gone");
    assert_eq!(off_of(&t, "findmore").as_deref(), Some("Forecast gone"));
    assert!(m.act(&env, "findmore", UiAction::Press).is_empty());
}

#[test]
fn new_runs_use_the_limits_of_now() {
    let mut env = env_one(|_| {});
    env.forecasts.push(icon("i1"));
    env.limits.min_depth_m = Some(5.0);
    env.limits.off_land_nm = 1.0;
    let mut m = compare_page(&env);
    m.drawn(&env);
    let mut runs = specs(&m.act(&env, "findmore", UiAction::Press)).runs;
    runs.extend(specs(&m.act(&env, "other", UiAction::PickRow("other".into()))).runs);
    let mut newer = forecast("w2");
    newer.run_time_ms += 6 * H;
    env.forecasts = vec![newer];
    let mut m = shown();
    match m.act(&env, "again", UiAction::Press).as_slice() {
        [Effect::Again(b, _)] => runs.extend(b.runs.clone()),
        other => panic!("{other:?}"),
    }
    for r in runs {
        assert_eq!(r.min_depth_m, Some(5.0));
        assert_eq!(r.clearance_m, Some(1852.0));
    }
}

#[test]
fn a_route_with_other_limits_says_so_in_the_list() {
    let mut env = env_of(2);
    assert!(!detail(&page(&env), "routes", "A").contains("Other limits"));
    let mut b = env.routes.all()[1].clone();
    b.spec.min_depth_m = Some(5.0);
    env.routes.replace('B', b);
    let t = page(&env);
    assert!(detail(&t, "routes", "B").contains("Other limits"));
    assert!(!detail(&t, "routes", "A").contains("Other limits"));
}

#[test]
fn details_of_a_listed_route_say_when_it_leaves() {
    let env = env_of(2);
    let mut m = shown();
    m.act(&env, "details", UiAction::Press);
    let t = m.drawn(&env);
    let titles: Vec<_> = list(&t, "figures")
        .rows
        .iter()
        .map(|r| r.title.as_str())
        .collect();
    assert_eq!(titles, ["Leave", "Arrive about", "Time", "Distance"]);
    assert!(matches!(value(&t, "figures", "leave"), Some(Cell::Time(a)) if a == T0));
}

#[test]
fn runs_that_have_become_the_same_are_made_once() {
    let mut env = env_of(2);
    env.now_ms = T0 + 10 * H;
    let mut newer = forecast("w2");
    newer.run_time_ms += 6 * H;
    env.forecasts = vec![newer];
    let mut m = shown();
    match m.act(&env, "again", UiAction::Press).as_slice() {
        [Effect::Again(b, letters)] => {
            assert_eq!(b.runs.len(), 1);
            assert_eq!(letters, &["AB"]);
        }
        other => panic!("{other:?}"),
    }
}

#[test]
fn a_new_trip_the_person_was_not_told_of_does_not_start() {
    let mut env = env_of(3);
    let mut m = Model::new();
    let end = env.routes.all()[0].spec.end;
    m.act(&env, "to", place(end, None));
    assert!(!has(&m.drawn(&env), "newtrip"));
    // the boat moves before the press
    env.boat_fix = Some(Pos {
        lat_deg: 50.0,
        lon_deg: -4.9,
    });
    assert!(m.act(&env, "find", UiAction::Press).is_empty());
    assert!(has(&m.drawn(&env), "newtrip"));
    specs(&m.act(&env, "find", UiAction::Press));
}

#[test]
fn a_blocked_run_not_by_land_or_depth_says_only_no_way() {
    let env = ready_env();
    let mut m = Model::new();
    m.act(&env, "to", named(49.9, -3.4, Some("Roscoff")));
    m.finish(false, &[miss("no-way", "No way through")], false);
    let t = m.drawn(&env);
    assert_eq!(status_text(&t, "problem"), "No way through to Roscoff");
    assert!(has(&t, "to") && has(&t, "limits"));
}

#[test]
fn what_the_run_could_not_use_is_said() {
    let env = env_one(|f| f.summary.notes = vec!["No wave data".into()]);
    let t = page(&env);
    let at = ids(&t).iter().position(|i| i == "way").unwrap();
    assert_eq!(ids(&t)[at + 1], "note0");
    assert_eq!(status_text(&t, "note0"), "No wave data");
    // on the details of a listed route too
    let mut env = env_of(2);
    let mut a = env.routes.all()[0].clone();
    a.summary.notes = vec!["No wave data".into()];
    env.routes.replace('A', a);
    let mut m = shown();
    m.act(&env, "details", UiAction::Press);
    assert_eq!(status_text(&m.drawn(&env), "note0"), "No wave data");
}

#[test]
fn a_second_tap_on_remove_removes_nothing_more() {
    let mut env = env_of(3);
    let mut m = shown();
    m.act(&env, "details", UiAction::Press);
    assert_eq!(
        m.act(&env, "removeA", UiAction::Press),
        [Effect::Remove('A')]
    );
    env.routes.remove('A');
    assert!(m.act(&env, "removeA", UiAction::Press).is_empty());
    assert_eq!(env.routes.all().len(), 2);
}

#[test]
fn the_plan_of_a_cut_run_comes_back() {
    let mut env = ready_env();
    let mut m = Model::new();
    set_to(&mut m, &env);
    open(&mut m, &env, "wind");
    m.act(&env, "winds", UiAction::PickRow("field:w1".into()));
    m.act(&env, "back", UiAction::Press);
    let spec = specs(&m.act(&env, "find", UiAction::Press)).runs[0].clone();
    let files = MemFiles::new();
    save_plan(&files, &m.plan_to_keep(&env, &spec));

    // the app starts again: the same forecast has another id
    let mut after = Model::new();
    after.restore_plan(load_plan(&files).unwrap(), &[icon("w1"), forecast("w9")]);
    assert_eq!(after.plan().to, m.plan().to);
    assert_eq!(after.plan().wind, WindPick::Field("w9".into()));

    // it is gone: said, never another
    let mut after = Model::new();
    after.restore_plan(load_plan(&files).unwrap(), &[icon("w1")]);
    env.forecasts = vec![icon("w1")];
    assert_eq!(after.why_off(&env).as_deref(), Some("Forecast gone"));
}

#[test]
fn undo_is_offered_right_after_clear_and_gone_at_the_next_press() {
    let mut env = env_of(3);
    let mut m = shown();
    assert_eq!(m.act(&env, "clear", UiAction::Press), [Effect::Clear]);
    env.routes.clear();
    let t = m.drawn(&env);
    assert_eq!(status_text(&t, "cleared"), "3 routes cleared");
    assert_eq!(button(&t, "undo").label, "Undo");
    assert_eq!(m.act(&env, "undo", UiAction::Press), [Effect::Unclear]);
    let env = env_of(3);
    assert!(has(&m.drawn(&env), "routes"));

    let mut m = shown();
    m.act(&env, "clear", UiAction::Press);
    let mut env = env;
    env.routes.clear();
    m.act(&env, "useboat", UiAction::Press);
    assert!(!has(&m.drawn(&env), "undo"));
    assert!(m.act(&env, "undo", UiAction::Press).is_empty());
}

/// The result, what is wrong with it, its wind; then what can be set.
#[test]
fn a_route_says_its_result_before_its_settings() {
    let mut env = env_of(1);
    env.lined = vec!['A'];
    let ids = ids(&shown().drawn(&env));
    let at = |id: &str| {
        ids.iter()
            .position(|x| x == id)
            .unwrap_or_else(|| panic!("{id}"))
    };
    assert!(at("figures") < at("wind"));
    assert!(at("wind") < at("more"));
    assert!(at("hours") < at("isochrones"));
    assert!(at("isochrones") < at("clear"));
}

/// After a restart the plan is empty, and Compare can still start a run.
#[test]
fn a_run_from_an_empty_plan_keeps_the_runs_places() {
    let env = env_of(1);
    let mut m = shown();
    let spec = env.routes.all()[0].spec.clone();
    let files = MemFiles::new();
    save_plan(&files, &m.plan_to_keep(&env, &spec));
    let mut after = Model::new();
    after.restore_plan(load_plan(&files).unwrap(), &[]);
    assert_eq!(after.plan().to, Some(spec.end));
}

/// A plan kept by an older version does not say where the person was: the
/// app still opens on the routes.
#[test]
fn a_plan_kept_without_where_it_was_left_still_loads() {
    let env = env_of(1);
    let mut m = shown();
    let spec = env.routes.all()[0].spec.clone();
    let files = MemFiles::new();
    save_plan(&files, &m.plan_to_keep(&env, &spec));
    let name = files.names().remove(0);
    let mut kept: serde_json::Value = serde_json::from_slice(&files.read(&name).unwrap()).unwrap();
    kept.as_object_mut().unwrap().remove("planning");
    files
        .write(&name, &serde_json::to_vec(&kept).unwrap())
        .unwrap();
    let mut after = shown();
    after.restore_plan(load_plan(&files).unwrap(), &[]);
    assert_eq!(after.plan().to, Some(spec.end));
    assert!(has(&after.drawn(&env), "figures"), "still on the route");
}

// ------------------------------------------------------------------ drafts

#[test]
fn a_dismissed_draft_can_be_saved_again() {
    let mut env = env_of(1);
    env.routes.set_draft('A', "d1".into());
    env.routes.draft_answered("d1", false);
    let mut m = shown();
    assert_eq!(button(&m.drawn(&env), "save").label, "Save as route");
    assert_eq!(m.act(&env, "save", UiAction::Press), [Effect::Save('A')]);
}

#[test]
fn an_approved_one_says_saved() {
    for n in [1, 2] {
        let mut env = env_of(n);
        env.routes.set_draft('A', "d1".into());
        env.routes.draft_answered("d1", true);
        let mut m = shown();
        let t = m.drawn(&env);
        assert_eq!(button(&t, "save").label, "Saved");
        assert!(off_of(&t, "save").is_some(), "off");
        assert!(m.act(&env, "save", UiAction::Press).is_empty());
    }
}

#[test]
fn an_undone_save_can_be_saved_again() {
    for n in [1, 2] {
        let mut env = env_of(n);
        env.routes.set_draft('A', "d1".into());
        env.routes.draft_answered("d1", true);
        // the app takes the save back
        assert!(env.routes.draft_answered("d1", false));
        let mut m = shown();
        assert!(button(&m.drawn(&env), "save").label.starts_with("Save "));
        assert_eq!(m.act(&env, "save", UiAction::Press), [Effect::Save('A')]);
        // once
        assert!(!env.routes.draft_answered("d1", false));
    }
}

// ------------------------------------------------------------------ change

/// The stops of a route, gate and all.
fn marked_waypoints() -> Vec<routing_plugin::job::WaypointSpec> {
    serde_json::from_str(
        r#"[{"kind":"stop","at":{"lat_deg":50.0,"lon_deg":-4.4},"name":"Cowes","stay_h":2.0},
            {"kind":"between","a":{"lat_deg":50.0,"lon_deg":-4.0},
             "b":{"lat_deg":49.9,"lon_deg":-4.0},"clearance_nm":0.3,"name":"Nab – Owers"}]"#,
    )
    .unwrap()
}

#[test]
fn change_takes_the_picked_routes_time_boat_and_wind() {
    let mut env = env_of(2);
    env.forecasts.push(icon("i1"));
    let motor = routing_plugin::job::BoatSpec::Motor { cruise_kn: 6.0 };
    let mut b = found(result_summary(), T0 + 5 * H, 7);
    b.spec.boat = motor.clone();
    b.spec.wind = WindSpec::Field("old-id".into());
    b.spec.waypoints = marked_waypoints();
    b.spec.end_name = Some("Roscoff".into());
    b.summary.wind = icon("old-id");
    b.wind_run_ms = Some(b.summary.wind.run_time_ms);
    env.routes.add(b.clone()).unwrap();
    env.routes.pick('C');
    // another plan was made since
    let mut m = Model::new();
    m.act(&env, "to", named(49.0, -3.0, Some("Elsewhere")));
    m.finish(true, &[], false);
    let effects = m.act(&env, "edit", UiAction::Press);
    assert_eq!(effects, [Effect::ChooseBoat(motor)]);
    let p = m.plan();
    assert_eq!(p.leave_ms, Some(T0 + 5 * H));
    assert_eq!(p.wind, WindPick::Field("i1".into()), "the id it has now");
    assert_eq!(p.to_name.as_deref(), Some("Roscoff"));
    assert_eq!(p.rows.len(), 2);
    // the same places: another way of making the same trip
    let ComputeRequest::Ready(spec) = request_compute(p, &env) else {
        panic!("{:?}", m.why_off(&env));
    };
    assert_eq!(spec.waypoints, b.spec.waypoints);
    assert_eq!((spec.start, spec.end), (b.spec.start, b.spec.end));
}

#[test]
fn change_keeps_now_wind_by_hand_and_says_a_gone_forecast() {
    let mut env = env_one(|f| {
        f.spec.left_now = true;
        f.spec.wind = WindSpec::Hand {
            tws_kn: 9.0,
            from_deg: 90.0,
        };
    });
    env.now_ms = T0 + H;
    let mut m = shown();
    m.act(&env, "edit", UiAction::Press);
    assert_eq!(m.plan().leave_ms, None, "it left Now");
    assert_eq!(m.plan().wind, WindPick::Hand);
    assert_eq!((m.plan().hand_kn, m.plan().hand_from_deg), (9.0, 90.0));

    let mut env = env_one(|_| {});
    env.forecasts = vec![icon("w1")];
    let mut m = shown();
    m.act(&env, "edit", UiAction::Press);
    assert_eq!(m.why_off(&env).as_deref(), Some("Forecast gone"));
}

#[test]
fn a_route_that_left_now_is_told_from_one_with_a_picked_time() {
    let env = ready_env();
    let mut m = Model::new();
    set_to(&mut m, &env);
    let runs = specs(&m.act(&env, "find", UiAction::Press)).runs;
    assert!(runs[0].left_now);
    open(&mut m, &env, "leave");
    m.act(&env, "when", UiAction::SetDateTime(T0 + H));
    m.act(&env, "back", UiAction::Press);
    let runs = specs(&m.act(&env, "find", UiAction::Press)).runs;
    assert!(!runs[0].left_now);
    // compared times are picked times
    let mut env = env_one(|f| f.spec.left_now = true);
    env.forecasts.push(icon("i1"));
    let mut m = compare_page(&env);
    let runs = specs(&m.act(&env, "findmore", UiAction::Press)).runs;
    assert!(runs.iter().all(|r| !r.left_now), "{runs:?}");
}

#[test]
fn two_hand_winds_can_be_told_apart() {
    let hand = |f: &mut Found, tws_kn, from_deg| {
        f.spec.wind = WindSpec::Hand { tws_kn, from_deg };
        f.wind = "Set by hand".into();
    };
    let mut env = env_one(|f| hand(f, 12.0, 225.0));
    let mut b = found(result_summary(), T0, 7);
    hand(&mut b, 18.0, 45.0);
    env.routes.add(b).unwrap();
    let t = page(&env);
    let (a, b) = (detail(&t, "routes", "A"), detail(&t, "routes", "B"));
    assert!(a.contains("Wind 12 kn from 225°"), "{a}");
    assert!(b.contains("Wind 18 kn from 045°"), "{b}");
    // the same hand wind tells nothing apart
    let mut env = env_one(|f| hand(f, 12.0, 225.0));
    let mut b = found(result_summary(), T0 + H, 7);
    hand(&mut b, 12.0, 225.0);
    env.routes.add(b).unwrap();
    assert!(!detail(&page(&env), "routes", "B").contains("kn from"));
}

/// A route of the plan as Find route asks for it.
fn found_from(m: &mut Model, env: &Env) -> Found {
    let spec = specs(&m.act(env, "find", UiAction::Press)).runs.remove(0);
    Found::of(spec, result_summary(), &env.boats, T0)
}

/// Five miles north of `here`.
fn sailed_on() -> Pos {
    Pos {
        lat_deg: 50.083,
        lon_deg: -5.0,
    }
}

#[test]
fn change_gives_back_the_boat_after_sailing_on() {
    let mut env = ready_env();
    let mut m = Model::new();
    set_to(&mut m, &env);
    let route = found_from(&mut m, &env);
    env.routes.add(route).unwrap();
    env.boat_fix = Some(sailed_on());
    let mut m = shown();
    m.act(&env, "edit", UiAction::Press);
    assert_eq!(m.plan().from, None, "From the boat, not where it was");
}

#[test]
fn change_keeps_a_picked_from_near_the_boat_and_its_name() {
    let mut env = ready_env();
    let mut m = Model::new();
    set_to(&mut m, &env);
    // a mark a cable from the boat
    let mark = Pos {
        lat_deg: 50.0015,
        lon_deg: -5.0,
    };
    m.act(&env, "from", place(mark, Some("Fairway")));
    let route = found_from(&mut m, &env);
    env.routes.add(route).unwrap();
    // another plan was made since
    let mut m = Model::new();
    m.act(&env, "from", named(49.0, -3.0, Some("Elsewhere")));
    m.finish(true, &[], false);
    m.act(&env, "edit", UiAction::Press);
    assert_eq!(m.plan().from, Some(mark));
    assert_eq!(m.plan().from_name.as_deref(), Some("Fairway"));
}

/// The boat is outside the forecast's area: only the route's start has it.
fn env_away() -> Env {
    let mut env = env_one(|_| {});
    env.route_winds = std::mem::take(&mut env.forecasts);
    env.boat_fix = Some(Pos {
        lat_deg: 40.0,
        lon_deg: -30.0,
    });
    env
}

#[test]
fn change_finds_the_wind_where_the_route_starts() {
    let env = env_away();
    let mut m = shown();
    m.act(&env, "edit", UiAction::Press);
    assert_eq!(m.plan().wind, WindPick::Field("w1".into()));
}

#[test]
fn compare_finds_the_wind_where_the_route_starts() {
    let env = env_away();
    let mut m = compare_page(&env);
    assert!(!has(&m.drawn(&env), "gone"));
    let runs = specs(&m.act(&env, "findmore", UiAction::Press)).runs;
    assert_eq!(runs[0].wind, WindSpec::Field("w1".into()));
}

#[test]
fn the_routes_own_field_is_used_among_alike_forecasts() {
    // another area of the same model and run is listed first
    let mut env = env_one(|_| {});
    env.forecasts = vec![forecast("other"), forecast("w1")];
    let mut m = shown();
    m.act(&env, "edit", UiAction::Press);
    assert_eq!(m.plan().wind, WindPick::Field("w1".into()));
    let mut m = compare_page(&env);
    let runs = specs(&m.act(&env, "findmore", UiAction::Press)).runs;
    assert_eq!(runs[0].wind, WindSpec::Field("w1".into()));
}

#[test]
fn with_new_ids_the_forecast_that_ends_as_the_used_one_is_taken() {
    // the ids started again, and "w1" now names another model
    let mut env = env_one(|_| {});
    let mut short = forecast("a");
    short.last_valid_ms -= 10 * H;
    env.forecasts = vec![short, forecast("b"), icon("w1")];
    let mut m = shown();
    m.act(&env, "edit", UiAction::Press);
    assert_eq!(m.plan().wind, WindPick::Field("b".into()));
}

#[test]
fn a_saved_route_with_newer_wind_still_offers_find_again() {
    let mut env = env_of(1);
    env.routes.set_draft('A', "d1".into());
    env.routes.draft_answered("d1", true);
    let mut newer = forecast("w2");
    newer.run_time_ms += 6 * H;
    env.forecasts = vec![newer];
    let mut m = shown();
    let t = m.drawn(&env);
    assert_eq!(status_text(&t, "newer"), "Newer wind forecast available");
    assert_eq!(ids(find(&t, "pin").unwrap()), ["again", "save", "edit"]);
    assert_eq!(button(&t, "save").label, "Saved");
    assert!(matches!(
        m.act(&env, "again", UiAction::Press).as_slice(),
        [Effect::Again(..)]
    ));
}

#[test]
fn a_bad_end_says_which_and_offers_another_place_for_it() {
    let env = ready_env();
    let said = "The boat is closer than 0.1 nm to land, or in shallow water";
    for (status, button) in [("bad-start", "from"), ("bad-end", "to")] {
        let mut m = Model::new();
        m.act(&env, "to", named(49.9, -3.4, Some("Roscoff")));
        m.finish(false, &[miss(status, said)], false);
        let t = m.drawn(&env);
        assert_eq!(status_text(&t, "problem"), said);
        match &find(&t, button).unwrap().kind {
            UiKind::Position(p) => assert_eq!(p.label, "Pick another place"),
            other => panic!("{other:?}"),
        }
        assert!(has(&t, "limits") && has(&t, "edit"));
        m.act(&env, button, named(50.1, -4.5, Some("Fowey")));
        assert!(has(&m.drawn(&env), "find"), "back to the plan");
        let (at, name) = if button == "from" {
            (m.plan().from, m.plan().from_name.as_deref())
        } else {
            (m.plan().to, m.plan().to_name.as_deref())
        };
        assert_eq!((at.unwrap().lat_deg, name), (50.1, Some("Fowey")));
    }
}

#[test]
fn a_bad_stop_is_moved_from_the_problem() {
    let env = ready_env();
    let mut m = Model::new();
    m.act(&env, "to", named(49.9, -3.4, None));
    m.act(&env, "addStop", named(50.0, -4.0, None));
    m.act(&env, "back", UiAction::Press);
    m.finish(false, &[miss("bad-stop-0", "Stop 1 is by land")], false);
    let t = m.drawn(&env);
    assert!(has(&t, "stopAt") && has(&t, "limits"));
    m.act(&env, "stopAt", named(50.2, -4.1, Some("Fowey")));
    assert_eq!(m.plan().rows[0].at.lat_deg, 50.2);
    assert_eq!(m.plan().rows[0].at_name.as_deref(), Some("Fowey"));
    assert!(has(&m.drawn(&env), "find"));
}

#[test]
fn a_bad_end_among_found_routes_keeps_its_name() {
    let mut m = Model::new();
    let env = env_of(2);
    m.finish(true, &[miss("bad-end", "Roscoff is by land")], false);
    assert_eq!(
        status_text(&m.drawn(&env), "note"),
        "1 not found: Roscoff is by land"
    );
}

#[test]
fn a_part_route_in_the_list_saves_as_quietly_as_on_its_page() {
    let mut env = env_of(2);
    let mut a = env.routes.all()[0].clone();
    a.summary.status = "forecast-ended".into();
    a.summary.arrival_ms = None;
    a.summary.short_nm = Some(3.0);
    env.routes.replace('A', a);
    env.routes.pick('A');
    let mut m = shown();
    let t = m.drawn(&env);
    assert_eq!(button(&t, "save").label, "Save this part");
    let quiet = ("look".to_string(), "quiet".to_string());
    assert!(find(&t, "save").unwrap().hints.contains(&quiet));
    assert_eq!(m.act(&env, "save", UiAction::Press), [Effect::Save('A')]);
}

#[test]
fn a_long_forecast_name_is_short_and_its_source_is_still_said() {
    let source = "DWD ICON 0.25° · DWD, CC BY 4.0 · via example.org";
    let mut env = env_of(1);
    let mut w = forecast("w1");
    w.model = source.into();
    let mut spec = env.routes.all()[0].spec.clone();
    spec.wind = WindSpec::Field("w1".into());
    let mut s = env.routes.all()[0].summary.clone();
    s.wind = w.clone();
    let r = Found::of(spec, s, &Boats::default(), T0);
    assert_eq!(r.wind, "DWD ICON 0.25° 21Z");
    env.routes = Routes::default();
    env.routes.add(r).unwrap();
    env.forecasts = vec![w];
    let t = page(&env);
    assert!(
        words_on(&t).contains(&source.to_string()),
        "the route's page"
    );
    let mut m = Model::new();
    set_to(&mut m, &env);
    open(&mut m, &env, "wind");
    let t = m.drawn(&env);
    assert_eq!(list(&t, "winds").rows[0].title, "DWD ICON 0.25° 21Z");
    assert!(words_on(&t).contains(&source.to_string()), "the wind page");
}

// ------------------------------------------------------ over the limits

const OVER_LINE: &str = "Over your limits for 4 h, up to 38 kn";

fn make_over(f: &mut Found) {
    f.spec.max_wind_kn = Some(30.0);
    f.spec.max_waves_m = Some(4.0);
    f.summary.over = Some(Over {
        hours: 4.0,
        max_wind_kn: 38.0,
        max_waves_m: Some(2.0),
        at: here(),
        at_ms: T0 + H,
    });
}

#[test]
fn over_details_open_with_the_line_and_where() {
    let env = env_one(make_over);
    let t = page(&env);
    assert_eq!(ids(&t)[0], "over");
    assert_eq!(status_text(&t, "over"), OVER_LINE);
    let r = row_of(&t, "overat", "o0");
    assert_eq!(r.title, "Over from");
    assert!(matches!(r.value, Some(Cell::Time(t)) if t == T0 + H));
    // the app writes a position its own way
    assert!(matches!(&r.detail[0], Cell::Position(p) if p.lat_deg == 50.0));
    // a low panel shows the big figures and nothing else
    let first = &list(&t, "figures").rows[0];
    assert!(matches!(&first.value, Some(Cell::Text(t)) if t == "Over your limits"));
    assert!(matches!(first.level, Level::Warning));
}

#[test]
fn every_stretch_over_the_limits_is_listed() {
    let env = env_one(|f| {
        make_over(f);
        let start = f.summary.route[0].clone();
        f.summary.route = (0..8)
            .map(|k| {
                let mut p = start.clone();
                p.time_ms = T0 + k * H;
                p.over = [2, 3, 6].contains(&k);
                p
            })
            .collect();
    });
    let t = page(&env);
    let from: Vec<i64> = list(&t, "overat")
        .rows
        .iter()
        .map(|r| match r.value {
            Some(Cell::Time(ms)) => (ms - T0) / H,
            _ => panic!("no time"),
        })
        .collect();
    assert_eq!(from, [1, 5]);
}

/// The wind between two points of the route may be more than at either.
#[test]
fn the_strongest_wind_is_that_of_the_whole_way() {
    let env = env_one(|f| f.summary.top_wind = Some((38.0, T0 + H)));
    let t = page(&env);
    let r = row_of(&t, "wind", "strongest");
    assert!(matches!(r.value, Some(Cell::Number((kn, _))) if kn == 38.0));
    assert!(matches!(r.detail[0], Cell::Time(t) if t == T0 + H));
}

#[test]
fn over_words_for_waves_and_minutes() {
    let line = |f: &dyn Fn(&mut Over)| {
        let env = env_one(|r| {
            make_over(r);
            f(r.summary.over.as_mut().unwrap());
        });
        status_text(&page(&env), "over")
    };
    assert_eq!(
        line(&|o| o.max_waves_m = Some(5.0)),
        "Over your limits for 4 h, up to 38 kn and 5 m"
    );
    assert_eq!(
        line(&|o| {
            o.max_wind_kn = 25.0;
            o.max_waves_m = Some(4.5);
            o.hours = 0.75;
        }),
        "Over your limits for 45 min, waves up to 4.5 m"
    );
}

#[test]
fn an_over_route_is_marked_in_the_list_and_never_ranked_first() {
    let mut env = env_of(3);
    // the first is the quickest and arrives first, but is over
    let mut routes = Routes::default();
    for (i, f) in env.routes.all().to_vec().into_iter().enumerate() {
        let mut f = f;
        if i == 0 {
            make_over(&mut f);
        }
        routes.add(f).unwrap();
    }
    env.routes = routes;
    assert!(env.routes.tags().iter().all(|(l, _)| *l != 'A'));
    let t = page(&env);
    let row = row_of(&t, "routes", "A");
    assert!(matches!(row.level, Level::Warning));
    assert!(detail(&t, "routes", "A").contains(OVER_LINE));
    assert!(!detail(&t, "routes", "B").contains("Over your"));
}

#[test]
fn a_route_within_limits_is_picked_over_one_that_is_not() {
    let mut routes = env_of(2).routes;
    let mut over = routes.all()[0].clone();
    make_over(&mut over);
    let within = routes.all()[1].clone();
    routes = Routes::default();
    routes.add(over).unwrap();
    let b = routes.add(within).unwrap();
    routes.prefer_within(b);
    assert_eq!(routes.picked().unwrap().letter, b);
    // never the other way
    routes.prefer_within('A');
    assert_eq!(routes.picked().unwrap().letter, b);
}

#[test]
fn wave_limit_not_checked_is_said_once_as_a_note() {
    let env = env_one(|f| {
        f.spec.max_waves_m = Some(4.0);
        f.summary.waves_unchecked = true;
    });
    let t = page(&env);
    let said = words_on(&t);
    assert_eq!(
        said.iter()
            .filter(|w| *w == "Wave limit not checked")
            .count(),
        1
    );
    assert!(
        matches!(&find(&t, "wavesnot").unwrap().kind, UiKind::Text(_)),
        "a note, not a warning"
    );
    // no wave limit (an old plan): nothing
    let env = env_one(|f| {
        f.spec.max_waves_m = None;
        f.summary.waves_unchecked = true;
    });
    assert!(!has(&page(&env), "wavesnot"));
}

#[test]
fn currents_that_end_on_the_way_are_said_once_with_the_time() {
    let env = env_one(|f| {
        let w = routing_plugin::job::WarningOut {
            code: "currents-end".into(),
            text: "No currents after".into(),
            leg: None,
            lat_deg: None,
            lon_deg: None,
            time_ms: Some(1_798_952_400_000),
        };
        f.summary.warnings = vec![w];
    });
    let t = page(&env);
    let UiKind::Rows(r) = &find(&t, "currentsend").expect("a row").kind else {
        panic!("rows");
    };
    assert_eq!(r.rows[0].title, "No currents after");
    assert!(matches!(
        r.rows[0].value,
        Some(Cell::Time(1_798_952_400_000))
    ));
    let n = words_on(&t)
        .iter()
        .filter(|w| w.starts_with("No currents"))
        .count();
    assert_eq!(n, 1);
    assert!(!has(&page(&env_one(|_| {})), "currentsend"));
}

#[test]
fn the_chart_button_of_an_over_route_is_a_warning() {
    let env = env_one(make_over);
    let b = &routing_plugin::layers::routes_buttons(&env.routes)[0];
    assert!(matches!(b.level, Level::Warning));
    assert!(matches!(&b.label[0], Cell::Text(t) if t == "Over your limits"));
}

/// With one route there is no list to say it in.
#[test]
fn one_route_found_with_other_limits_says_so_on_its_page() {
    let env = env_one(|_| {});
    assert!(!has(&page(&env), "limits"));
    let env = env_one(|f| f.spec.tack_s = Some(600.0));
    assert_eq!(status_text(&page(&env), "limits"), "Other limits");
}

/// At the app's start no forecast is listed yet: the weather plugin gives it
/// again a little later. The plan must still know which one it had.
#[test]
fn a_forecast_that_is_listed_late_is_found_again() {
    let mut env = ready_env();
    let mut m = Model::new();
    set_to(&mut m, &env);
    open(&mut m, &env, "wind");
    m.act(&env, "winds", UiAction::PickRow("field:w1".into()));
    m.act(&env, "back", UiAction::Press);
    let files = MemFiles::new();
    save_plan(&files, &m.kept_plan(&env));

    let mut after = Model::new();
    after.restore_plan(load_plan(&files).unwrap(), &[]);
    env.forecasts.clear();
    after.find_wind(&[]);
    assert_eq!(after.why_off(&env).as_deref(), Some("Forecast gone"));
    // pressed and kept while it is away, and closed again
    save_plan(&files, &after.kept_plan(&env));
    let mut after = Model::new();
    after.restore_plan(load_plan(&files).unwrap(), &[]);

    env.forecasts = vec![forecast("w9")];
    after.find_wind(&env.forecasts);
    assert_eq!(after.plan().wind, WindPick::Field("w9".into()));
    assert_eq!(after.why_off(&env), None);
}

#[test]
fn change_finds_its_forecast_when_it_is_listed_late() {
    let mut env = env_one(|_| {});
    env.forecasts.clear();
    let mut m = shown();
    m.act(&env, "edit", UiAction::Press);
    env.forecasts = vec![forecast("w9")];
    m.find_wind(&env.forecasts);
    assert_eq!(m.plan().wind, WindPick::Field("w9".into()));

    // another model is never taken for it
    let mut env = env_one(|_| {});
    env.forecasts.clear();
    let mut m = shown();
    m.act(&env, "edit", UiAction::Press);
    let mut other = forecast("w9");
    other.model = "ICON".into();
    env.forecasts = vec![other];
    m.find_wind(&env.forecasts);
    assert_eq!(m.why_off(&env).as_deref(), Some("Forecast gone"));
}

#[test]
fn a_route_says_how_long_and_where_it_motored() {
    let env = env_one(|_| {});
    let t = page(&env);
    assert!(!words_on(&t).iter().any(|w| w.starts_with("Motor")));

    let env = env_one(|f| {
        let r = &mut f.summary.route;
        r.iter_mut().skip(1).for_each(|p| p.motor = true);
    });
    let r = &env.routes.all()[0].summary.route;
    let ms = r.last().unwrap().time_ms - r[0].time_ms;
    let t = page(&env);
    let want = routing_plugin::text::motor_for((ms + 30_000) / 60_000);
    assert!(matches!(value(&t, "figures", "motor"), Some(Cell::Text(x)) if x == want));
    for row in &list(&t, "hourrows").rows {
        let says = |c: &Cell| matches!(c, Cell::Text(x) if x == "Motor");
        assert!(row.detail.iter().any(says), "{:?}", row.detail);
    }
    // the list of several adds nothing
    let mut two = env_of(2);
    let mut b = two.routes.all()[1].clone();
    b.summary.route.iter_mut().for_each(|p| p.motor = true);
    two.routes.replace('B', b);
    assert!(!detail(&page(&two), "routes", "B").contains("Motor"));
}
