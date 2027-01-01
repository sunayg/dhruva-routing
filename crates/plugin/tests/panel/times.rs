// SPDX-License-Identifier: GPL-3.0-or-later
//! The time the panel is about: the picked route's, as hints on the root,
//! so the app's time bar runs from leaving to arriving.

use super::result::{env_of, env_one, shown};
use super::*;
use routing_plugin::layers::{ROUTE, routes_features};
use routing_plugin::panel::Miss;

/// The root's time hints, by name.
fn times(n: &Node) -> Vec<(&str, &str)> {
    n.hints
        .iter()
        .filter(|(k, _)| k.starts_with("time-"))
        .map(|(k, v)| (k.as_str(), v.as_str()))
        .collect()
}

/// The page says the times of the route under `letter`.
fn assert_says(page: &str, n: &Node, env: &Env, letter: char) {
    let f = env.routes.all().iter().find(|f| f.letter == letter);
    let route = &f.unwrap().summary.route;
    let from = route.first().unwrap().time_ms.to_string();
    let to = route.last().unwrap().time_ms.to_string();
    assert_eq!(
        times(n),
        [
            ("time-from", from.as_str()),
            ("time-to", to.as_str()),
            ("time-at", ROUTE)
        ],
        "{page}"
    );
}

#[test]
fn every_page_with_the_routes_on_the_chart_says_the_picked_routes_times() {
    let two = env_of(2);
    let mut m = shown();
    let list = m.drawn(&two);
    assert!(has(&list, "routes"), "the list");
    assert_says("list", &list, &two, 'A');
    m.act(&two, "details", UiAction::Press);
    assert_says("details", &m.drawn(&two), &two, 'A');

    let one = env_of(1);
    let mut m = shown();
    assert_says("one route", &m.drawn(&one), &one, 'A');
    m.act(&one, "more", UiAction::PickRow("compare".into()));
    let compare = m.drawn(&one);
    assert!(has(&compare, "every"), "the compare page");
    assert_says("compare", &compare, &one, 'A');

    // the plan and its pages, with the routes still on the chart
    let mut m = Model::new();
    let plan = m.drawn(&one);
    assert!(has(&plan, "find"), "the plan");
    assert_says("plan", &plan, &one, 'A');
    open(&mut m, &one, "leave");
    let leave = m.drawn(&one);
    assert!(has(&leave, "when"), "the leave page");
    assert_says("leave", &leave, &one, 'A');
}

/// The boat is what the time bar moves, so the two have the same ends: the
/// route's own times, not the arrival that is said, and not rounded.
#[test]
fn the_times_are_the_boats_first_and_last() {
    let env = env_one(|_| {});
    let summary = &env.routes.all()[0].summary;
    let last = summary.route.last().unwrap().time_ms;
    assert_ne!(summary.arrival_ms, Some(last), "the two differ here");
    let boat: Vec<_> = routes_features(&env.routes)
        .into_iter()
        .filter(|t| matches!(t.feature.geometry, Geometry::Point(_)))
        .collect();
    let (from, to) = (boat[0].from_ms, boat.last().unwrap().to_ms);
    let (from, to) = (from.to_string(), to.to_string());
    assert_eq!(
        times(&shown().drawn(&env))[..2],
        [("time-from", from.as_str()), ("time-to", to.as_str())]
    );
}

#[test]
fn a_route_that_stops_where_the_forecast_ends_runs_to_where_it_stops() {
    let env = env_one(|f| {
        let route = &mut f.summary.route;
        assert!(route.len() > 2);
        route.truncate(route.len() / 2 + 1);
        f.summary.arrival_ms = None;
    });
    assert_says("stops short", &shown().drawn(&env), &env, 'A');
}

#[test]
fn the_times_follow_the_picked_route() {
    let mut env = env_of(2);
    let mut m = shown();
    let first = m.drawn(&env);
    m.act(&env, "details", UiAction::Press);
    // another is picked while the first one's page shows
    env.routes.pick('B');
    assert_says("details of A", &m.drawn(&env), &env, 'B');
    let list = shown().drawn(&env);
    assert_says("list", &list, &env, 'B');
    assert_ne!(times(&first), times(&list), "the routes leave apart");
}

#[test]
fn with_no_route_there_are_no_times() {
    let env = ready_env();
    assert_eq!(times(&Model::new().drawn(&env)), [], "the plan");
    // the routes were cleared under the results page
    assert_eq!(times(&shown().drawn(&env)), [], "cleared");
}

#[test]
fn while_a_search_runs_there_are_no_times() {
    let env = env_of(1);
    let mut m = Model::new();
    m.start_run(1);
    assert_eq!(times(&m.drawn(&env)), []);
    // and they are back when it ends with none found
    let miss = Miss {
        status: "blocked".into(),
        message: "No way through".into(),
        detail: None,
        at: None,
    };
    m.finish(true, &[miss], false);
    assert_says("after the run", &m.drawn(&env), &env, 'A');
}

#[test]
fn a_route_with_no_stretch_of_time_gives_no_times() {
    let empty = env_one(|f| f.summary.route.clear());
    assert_eq!(times(&shown().drawn(&empty)), [], "no points");
    let one = env_one(|f| f.summary.route.truncate(1));
    assert_eq!(times(&shown().drawn(&one)), [], "one point");
    let still = env_one(|f| {
        let at = f.summary.route[0].time_ms;
        f.summary.route.iter_mut().for_each(|p| p.time_ms = at);
    });
    assert_eq!(times(&shown().drawn(&still)), [], "all at one time");
}
