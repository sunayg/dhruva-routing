// SPDX-License-Identifier: GPL-3.0-or-later
//! The run, the results, the details, comparing and each problem.

use super::*;
use routing_plugin::job::{BatchSpec, WindSpec};
use routing_plugin::panel::{Miss, round_5_min};
use routing_plugin::way::Way;

const MIN: i64 = 60_000;

fn found(mut s: Summary, departure_ms: i64, hours: i64) -> Found {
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
    Found::of(spec, s, &Boats::default(), T0)
}

/// `n` routes, leaving 3 h apart, each a little slower.
fn env_of(n: i64) -> Env {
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
fn env_one(f: impl FnOnce(&mut Found)) -> Env {
    let mut env = ready_env();
    let mut r = found(result_summary(), T0, 7);
    f(&mut r);
    env.routes.add(r).unwrap();
    env
}

fn shown() -> Model {
    let mut m = Model::new();
    m.finish(true, &[], false);
    m
}

fn page(env: &Env) -> Node {
    shown().tree(env)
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
    let t = m.tree(&env);
    assert_eq!(ids(&t), ["stage", "sub", "progress"]);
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
    let t = m.tree(&env);
    assert_eq!(all_texts(&t)[..2], ["Finding route", "50%"]);
}

#[test]
fn progress_says_route_2_of_4() {
    let mut m = Model::new();
    m.start_run(1);
    m.run_report(Some(0.3), "Finding route 2 of 4");
    let t = m.tree(&ready_env());
    assert_eq!(all_texts(&t)[..2], ["Finding route 2 of 4", "30%"]);
}

#[test]
fn a_press_while_running_changes_nothing() {
    let mut m = Model::new();
    let env = ready_env();
    m.start_run(1);
    assert!(m.act(&env, "find", UiAction::Press).is_empty());
    assert_eq!(ids(&m.tree(&env)), ["stage", "sub", "progress"]);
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
    assert_eq!(titles, ["Arrive", "Time", "Distance"]);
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
        (Way::Clear, "Clear of land and shallow water."),
        (Way::DepthUnknown { nm: 0.2 }, "Depth not known for 1 nm."),
        (Way::NotChecked, "Not checked for land or depth."),
    ] {
        let env = env_one(|f| f.summary.way = way);
        let t = page(&env);
        let at = ids(&t).iter().position(|i| i == "figures").unwrap();
        assert_eq!(ids(&t)[at + 1], "way");
        match &find(&t, "way").unwrap().kind {
            UiKind::Status(s) => {
                assert!(s.text.starts_with(start), "{}", s.text);
                // only a way fully checked is not a warning
                assert_eq!(matches!(s.level, Level::Info), way == Way::Clear);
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
    assert!(matches!(value(&t, "figures", "time"), Some(Cell::Text(t)) if t == "7 h 5 min"));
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
    assert_eq!(status_text(&t, "byhand"), "Uses wind you set by hand");
    assert_eq!(row_of(&t, "wind", "used").title, "Wind used");
    let env = env_one(|f| f.summary.wind_looked_at = false);
    let t = page(&env);
    assert_eq!(status_text(&t, "nowindused"), "Wind not looked at");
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
        p.time_ms = T0 + 2 * H + 1;
        f.summary.draft.points.insert(1, p);
    });
    let t = page(&env);
    let r = row_of(&t, "stopsat", "s0");
    assert_eq!(r.title, "Cowes");
    let a = T0 + 2 * H + 5 * MIN;
    assert_eq!(
        detail(&t, "stopsat", "s0"),
        format!("Arrive, <{a}>, leave, <{}>", a + 12 * H)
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
    assert_eq!(button(&m.tree(&env), "save").label, "Save B as route");
    assert_eq!(m.act(&env, "save", UiAction::Press), [Effect::Save('B')]);
    env.routes.set_drafted('B');
    assert_eq!(button(&m.tree(&env), "save").label, "In drafts");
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
    let t = m.tree(&env);
    assert_eq!(status_text(&t, "newer"), "There is a newer wind forecast");
    assert_eq!(ids(find(&t, "pin").unwrap()), ["again", "save"]);
    assert_eq!(button(&t, "again").label, "Find again");
    assert_eq!(button(&t, "save").label, "Save");
    match m.act(&env, "again", UiAction::Press).as_slice() {
        [Effect::Again(b, letters)] => {
            assert_eq!(letters, &['A']);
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
    assert!(has(&m.tree(&env), "find"));
}

// -------------------------------------------------------------------- list

#[test]
fn the_lists_cells_are_leave_arrive_time_top_wind() {
    let env = env_of(2);
    let t = page(&env);
    let n = find(&t, "routes").unwrap();
    for h in [("columns", "3"), ("heads", "Leave|Arrive|Time|Top wind")] {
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
    assert!(detail(&t, "routes", "A").contains("Quickest"));
    assert_eq!(list(&t, "routes").selected.as_deref(), Some("A"));
    assert_eq!(button(&t, "save").label, "Save A as route");
    assert_eq!(button(&t, "details").label, "Details");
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
    assert!(d.contains("stops 3 nm short"), "{d}");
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
    let t = m.tree(&env);
    assert_eq!(button(&t, "back").label, "‹ Route C");
    assert!(has(&t, "figures"));
    assert_eq!(button(&t, "remove").label, "Remove this route");
    m.act(&env, "back", UiAction::Press);
    let t = m.tree(&env);
    assert_eq!(button(&t, "remove").label, "Remove C");
    assert_eq!(
        m.act(&env, "remove", UiAction::Press),
        [Effect::Remove('C')]
    );
    env.routes.remove('C');
    assert!(has(&m.tree(&env), "routes"));
    assert_eq!(button(&m.tree(&env), "clear").label, "Clear all");
    assert_eq!(m.act(&env, "clear", UiAction::Press), [Effect::Clear]);
    assert!(has(&m.tree(&env), "find"));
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
        let mut pages = vec![m.tree(&env)];
        m.act(&env, "compare", UiAction::Press);
        m.act(&env, "more", UiAction::PickRow("compare".into()));
        pages.push(m.tree(&env));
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
    let t = m.tree(&env);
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
    let t = m.tree(&env);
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
    }
}

#[test]
fn no_way_offers_place_and_limits() {
    let mut env = ready_env();
    env.limits.off_land_nm = 0.3;
    let mut m = Model::new();
    m.act(&env, "to", named(49.9, -3.4, Some("Roscoff")));
    m.finish(false, &[miss("blocked", "No way through")], false);
    let t = m.tree(&env);
    assert_eq!(
        status_text(&t, "problem"),
        "No way through to Roscoff. Every way in is closer than 0.3 nm to land, or too shallow."
    );
    match &find(&t, "to").unwrap().kind {
        UiKind::Position(p) => assert_eq!(p.label, "Pick another place"),
        other => panic!("{other:?}"),
    }
    m.act(&env, "limits", UiAction::Press);
    assert!(has(&m.tree(&env), "off"), "the limits page");
    m.finish(false, &[miss("blocked", "No way through")], false);
    m.act(&env, "to", place(there(), None));
    assert!(has(&m.tree(&env), "find"), "back to the plan");
}

#[test]
fn some_not_found_is_said_over_the_routes() {
    let env = env_of(2);
    let mut m = Model::new();
    m.finish(true, &[miss("blocked", "No way through")], false);
    let t = m.tree(&env);
    assert!(has(&t, "routes"));
    assert_eq!(status_text(&t, "note"), "1 not found: no way through");
}

#[test]
fn a_miss_over_the_routes_writes_no_time() {
    let env = env_of(2);
    for status in ["before-forecast", "forecast-ended"] {
        let mut m = Model::new();
        m.finish(
            true,
            &[miss(status, "Forecast starts Wed 06:00 UTC")],
            false,
        );
        let t = m.tree(&env);
        assert_eq!(status_text(&t, "note"), "1 not found: no wind at that time");
    }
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

#[test]
fn cancel_keeps_the_finished_ones() {
    let env = env_of(2);
    let mut m = Model::new();
    m.start_run(1);
    m.finish(true, &[], true);
    assert!(has(&m.tree(&env), "routes"));
    let mut m = Model::new();
    m.finish(false, &[], true);
    let t = m.tree(&ready_env());
    assert_eq!(status_text(&t, "problem"), "Cancelled");
    assert_eq!(button(&t, "again").label, "Compute again");
}

#[test]
fn each_problem_is_one_status_and_the_buttons_that_fit() {
    for (status, message, shown) in [
        ("route-unsafe", "Land or shallows near 50.12°N 4.30°W", None),
        ("charts-failed", "Charts unchecked: busy for 300 s", None),
        ("too-big", "Too big: larger step or area", None),
        (
            "before-forecast",
            "Forecast starts Wed 06:00 UTC",
            Some("No wind at that time"),
        ),
        ("error", "No wind forecast here", None),
    ] {
        let mut m = Model::new();
        m.finish(false, &[miss(status, message)], false);
        let t = m.tree(&ready_env());
        assert_eq!(status_text(&t, "problem"), shown.unwrap_or(message));
        assert!(has(&t, "edit") && has(&t, "clear") && !has(&t, "save"));
    }
}

#[test]
fn a_run_cut_short_by_the_background_says_so_and_offers_run_again() {
    let env = ready_env();
    let mut m = Model::new();
    m.background_stop();
    let t = m.tree(&env);
    assert_eq!(status_text(&t, "problem"), "Stopped: app in background");
    assert_eq!(button(&t, "again").label, "Run again");
    assert!(has(&t, "clear"));
}
