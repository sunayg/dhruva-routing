// SPDX-License-Identifier: GPL-3.0-or-later
//! The places marked on the chart: From, To and the stops.

use super::*;
use dhruva_plugin_sdk::prelude::PluginSymbol;
use routing_plugin::job::{BatchSpec, SideSpec};
use routing_plugin::layers::{Mark, Place};

const FIRST: Pos = Pos {
    lat_deg: 50.0,
    lon_deg: -4.2,
};

/// `(id, label)` of every place marked.
fn marked(m: &Model, env: &Env) -> Vec<(String, String)> {
    m.places(env).into_iter().map(|p| (p.id, p.label)).collect()
}

fn named_marks(list: &[(&str, &str)]) -> Vec<(String, String)> {
    list.iter()
        .map(|(a, b)| (a.to_string(), b.to_string()))
        .collect()
}

fn one(m: &Model, env: &Env, id: &str) -> Place {
    m.places(env)
        .into_iter()
        .find(|p| p.id == id)
        .unwrap_or_else(|| panic!("no mark {id}"))
}

fn add(m: &mut Model, env: &Env, at: Pos, name: Option<&str>, kind: &str) {
    m.act(env, "addStop", place(at, name));
    m.act(env, "kind", UiAction::PickRow(kind.into()));
    m.act(env, "back", UiAction::Press);
}

#[test]
fn from_and_to_are_marked_when_set_and_never_the_boat() {
    let env = ready_env();
    let mut m = Model::new();
    assert!(m.places(&env).is_empty());
    set_to(&mut m, &env);
    // From is unset: the boat, which the app draws
    assert_eq!(marked(&m, &env), named_marks(&[("to", "To")]));
    let to = one(&m, &env, "to");
    assert!(matches!(to.symbol, PluginSymbol::Flag));
    assert_eq!((to.at.lat_deg, to.at.lon_deg), (49.99, -3.4));
    m.act(&env, "from", named(50.1, -5.1, Some("Pier")));
    assert_eq!(
        marked(&m, &env),
        named_marks(&[("from", "From"), ("to", "To")])
    );
    assert!(matches!(one(&m, &env, "from").symbol, PluginSymbol::Dot));
    m.act(&env, "useboat", UiAction::Press);
    assert_eq!(marked(&m, &env), named_marks(&[("to", "To")]));
}

#[test]
fn each_stop_is_a_dot_with_its_name_and_a_gate_has_none() {
    let env = ready_env();
    let mut m = Model::new();
    add(&mut m, &env, FIRST, None, "via");
    add(&mut m, &env, FIRST, Some("Cowes"), "stop");
    add(&mut m, &env, FIRST, Some("East buoy"), "port");
    add(&mut m, &env, FIRST, None, "starboard");
    add(&mut m, &env, FIRST, None, "gate");
    assert_eq!(
        marked(&m, &env),
        named_marks(&[
            ("stop0", "Point 1"),
            ("stop1", "Cowes"),
            ("stop2", "East buoy"),
            ("stop3", "Point 4"),
        ])
    );
    assert!(matches!(one(&m, &env, "stop1").symbol, PluginSymbol::Dot));
    // the round marks keep their circles
    let circles = m
        .marks(&env.routes)
        .into_iter()
        .filter(|k| matches!(k, Mark::Circle { .. }))
        .count();
    assert_eq!(circles, 2);
    m.act(&env, "stops", UiAction::PickRow("stop0".into()));
    m.act(&env, "rm", UiAction::Press);
    assert_eq!(one(&m, &env, "stop0").label, "Cowes");
}

#[test]
fn a_long_name_is_cut() {
    let env = ready_env();
    let mut m = Model::new();
    add(&mut m, &env, FIRST, Some(&"x".repeat(300)), "via");
    assert_eq!(one(&m, &env, "stop0").label, "x".repeat(60));
}

#[test]
fn the_plans_marks_stay_on_every_page_of_the_plan_and_in_a_run() {
    let env = ready_env();
    let mut m = Model::new();
    set_to(&mut m, &env);
    add(&mut m, &env, FIRST, None, "via");
    let want = marked(&m, &env);
    for page in ["leave", "boat", "wind", "limits"] {
        open(&mut m, &env, page);
        assert_eq!(marked(&m, &env), want, "{page}");
        m.act(&env, "back", UiAction::Press);
    }
    m.act(&env, "stops", UiAction::PickRow("stop0".into()));
    assert_eq!(marked(&m, &env), want, "a stop's page");
    m.start_run(1);
    assert_eq!(marked(&m, &env), want, "a run");
    m.finish(
        false,
        &[routing_plugin::panel::Miss {
            status: "no-way".into(),
            message: "no".into(),
        }],
        false,
    );
    assert_eq!(marked(&m, &env), want, "a problem");
}

#[test]
fn route_here_moves_the_mark() {
    let env = ready_env();
    let mut m = Model::new();
    set_to(&mut m, &env);
    add(&mut m, &env, FIRST, None, "via");
    m.route_here(
        LatLon {
            lat_deg: 49.0,
            lon_deg: -3.0,
        },
        None,
    );
    assert_eq!(marked(&m, &env), named_marks(&[("to", "To")]));
    assert_eq!(one(&m, &env, "to").at.lat_deg, 49.0);
}

/// An env with one route found, of a plan with a mark to round and a stop;
/// `from` is where the person set the start, if they did.
fn with_route(from: Option<Pos>) -> Env {
    let mut env = ready_env();
    let mut m = Model::new();
    if let Some(at) = from {
        m.act(&env, "from", place(at, None));
    }
    set_to(&mut m, &env);
    add(&mut m, &env, FIRST, Some("East buoy"), "port");
    add(&mut m, &env, FIRST, None, "stop");
    let [Effect::Start(BatchSpec { runs })] = &m.act(&env, "find", UiAction::Press)[..] else {
        panic!("not started: {:?}", m.why_off(&env));
    };
    let found = Found::of(runs[0].clone(), result_summary(), &env.boats, env.now_ms);
    // two, so there is a list with its details and compare pages
    let mut r = Routes::default();
    r.add(found.clone()).unwrap();
    r.add(found).unwrap();
    env.routes = r;
    env
}

#[test]
fn a_found_route_is_marked_from_its_own_places_even_after_a_restart() {
    // it started at the boat, which has moved since: the start is marked
    for from in [None, Some(here())] {
        let env = with_route(from);
        // a restart: nothing planned
        let mut m = Model::new();
        m.show_routes();
        let want = named_marks(&[
            ("from", "From"),
            ("to", "To"),
            ("stop0", "East buoy"),
            ("stop1", "Stop 2"),
        ]);
        assert_eq!(marked(&m, &env), want);
        assert!(
            matches!(m.marks(&env.routes)[..], [Mark::Circle { radius_nm, .. }] if radius_nm == 0.2),
            "{:?}",
            m.marks(&env.routes)
        );
        m.act(&env, "details", UiAction::Press);
        assert_eq!(marked(&m, &env), want, "details");
        m.act(&env, "back", UiAction::Press);
        m.act(&env, "compare", UiAction::Press);
        assert_eq!(marked(&m, &env), want, "compare");
    }
}

#[test]
fn the_plan_since_is_not_marked_over_a_found_route() {
    let env = with_route(None);
    let mut m = Model::new();
    add(&mut m, &env, here(), Some("Other"), "port");
    m.show_routes();
    assert!(marked(&m, &env).iter().all(|(_, l)| l != "Other"));
    assert_eq!(m.marks(&env.routes).len(), 1, "the route's one circle");
}
