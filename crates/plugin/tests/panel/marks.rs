// SPDX-License-Identifier: GPL-3.0-or-later
//! The places marked on the chart: From, To and the stops.

use super::*;
use dhruva_plugin_sdk::prelude::PluginSymbol;
use routing_plugin::job::BatchSpec;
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
fn each_stop_is_a_dot_with_its_name_and_a_gate_until_it_is_a_line() {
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
            ("stop4", "Point 5"),
        ])
    );
    // its second place makes the gate a line, which needs no dot
    m.act(&env, "stops", UiAction::PickRow("stop4".into()));
    m.act(
        &env,
        "second",
        place(
            Pos {
                lat_deg: 50.01,
                lon_deg: -4.2,
            },
            None,
        ),
    );
    assert_eq!(m.places(&env).len(), 4);
    m.act(&env, "back", UiAction::Press);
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
            detail: None,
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

// ------------------------------------------------------------ bad places

fn second() -> Pos {
    Pos {
        lat_deg: 50.1,
        lon_deg: -3.9,
    }
}

/// From, To and one stop, none of them the same place.
fn three(env: &Env) -> Model {
    let mut m = Model::new();
    m.act(env, "from", named(50.1, -5.1, None));
    set_to(&mut m, env);
    add(&mut m, env, FIRST, Some("Cowes"), "via");
    m
}

#[test]
fn a_place_the_run_would_refuse_is_said_at_once() {
    let cases = [
        (
            Verdict::TooShallow,
            "Too shallow. Pick deeper water",
            "Too shallow. Move it",
            "Pick deeper water",
            "Cowes is too shallow",
            "too shallow",
        ),
        (
            Verdict::TooClose,
            "Closer than 0.1 nm to land or shallow water",
            "Closer than 0.1 nm to land or shallow water",
            "Pick a place further off land",
            "Cowes is too close to land",
            "too close to land",
        ),
        (
            Verdict::OnLand,
            "On land. Pick a place on the water",
            "On land. Move it",
            "Pick a place on the water",
            "Cowes is on land",
            "on land",
        ),
    ];
    for (why, end_line, stop_line, off, stop_off, mark) in cases {
        let mut env = ready_env();
        let mut m = three(&env);
        let from = m.plan().from.unwrap();
        for (at, id, label) in [(from, "fromLand", "From"), (there(), "toLand", "To")] {
            env.bad = vec![(at, why)];
            let t = m.tree(&env);
            assert_eq!(status_text(&t, id), end_line);
            assert_eq!(off_of(&t, "find").as_deref(), Some(off));
            let p = one(&m, &env, &label.to_lowercase());
            assert!(p.bad);
            assert_eq!(p.label, format!("{label}: {mark}"));
        }
        env.bad = vec![(FIRST, why)];
        let t = m.tree(&env);
        assert!(!has(&t, "fromLand") && !has(&t, "toLand"));
        assert_eq!(detail(&t, "stops", "stop0"), stop_line);
        assert_eq!(row_of(&t, "stops", "stop0").level, Level::Warning);
        assert_eq!(off_of(&t, "find").as_deref(), Some(stop_off));
        assert_eq!(one(&m, &env, "stop0").label, format!("Cowes: {mark}"));
        assert!(!one(&m, &env, "to").bad);
        // the stop's own page says it too
        m.act(&env, "stops", UiAction::PickRow("stop0".into()));
        assert_eq!(status_text(&m.tree(&env), "moveLand"), stop_line);
    }
}

#[test]
fn round_marks_and_gate_ends_are_bad_only_on_land() {
    let mut env = ready_env();
    for kind in ["port", "starboard", "gate"] {
        let mut m = Model::new();
        set_to(&mut m, &env);
        add(&mut m, &env, FIRST, Some("Buoy"), kind);
        if kind == "gate" {
            m.act(&env, "stops", UiAction::PickRow("stop0".into()));
            m.act(&env, "second", place(second(), None));
            m.act(&env, "back", UiAction::Press);
        }
        for why in [Verdict::TooShallow, Verdict::TooClose] {
            env.bad = refused(vec![FIRST, second()], why);
            assert_eq!(m.why_off(&env), None, "{kind}");
            let t = m.tree(&env);
            assert_eq!(row_of(&t, "stops", "stop0").level, Level::Info, "{kind}");
            assert!(m.places(&env).iter().all(|p| !p.bad), "{kind}");
            m.act(&env, "stops", UiAction::PickRow("stop0".into()));
            let t = m.tree(&env);
            assert!(!has(&t, "moveLand") && !has(&t, "secondLand"), "{kind}");
            m.act(&env, "back", UiAction::Press);
        }
        env.bad = vec![(FIRST, Verdict::OnLand)];
        assert_eq!(m.why_off(&env).as_deref(), Some("Buoy is on land"));
        env.bad.clear();
    }
    // the gate's second end, under its own control
    let mut m = Model::new();
    add(&mut m, &env, FIRST, None, "gate");
    set_to(&mut m, &env);
    m.act(&env, "stops", UiAction::PickRow("stop0".into()));
    m.act(&env, "second", place(second(), None));
    env.bad = vec![(second(), Verdict::OnLand)];
    let t = m.tree(&env);
    assert_eq!(status_text(&t, "secondLand"), "On land. Move it");
    assert!(!has(&t, "moveLand"));
}

#[test]
fn a_found_route_has_no_bad_marks() {
    let mut env = with_route(Some(here()));
    env.bad = refused(vec![here(), there(), FIRST], Verdict::OnLand);
    let mut m = Model::new();
    m.show_routes();
    let places = m.places(&env);
    assert!(places.iter().all(|p| !p.bad), "{places:?}");
    assert_eq!(places[0].label, "From");
}

// --------------------------------------------------------------- dragging

/// The layer a place can be dragged on, if it can.
fn drags_on<'a>(t: &'a Node, id: &str) -> Option<&'a str> {
    let n = find(t, id).unwrap_or_else(|| panic!("no node {id}"));
    n.hints
        .iter()
        .find(|(k, _)| k == "chart")
        .map(|(_, v)| v.as_str())
}

#[test]
fn the_places_set_can_be_dragged_on_the_chart() {
    let env = ready_env();
    let mut m = Model::new();
    let t = m.tree(&env);
    // the boat is not moved, and there is nothing at To yet
    assert_eq!((drags_on(&t, "from"), drags_on(&t, "to")), (None, None));
    set_to(&mut m, &env);
    let t = m.tree(&env);
    assert_eq!(
        (drags_on(&t, "from"), drags_on(&t, "to")),
        (None, Some("limits"))
    );
    assert_eq!(drags_on(&t, "addStop"), None);
    m.act(&env, "from", named(50.1, -5.1, None));
    assert_eq!(drags_on(&m.tree(&env), "from"), Some("limits"));
    m.act(&env, "addStop", place(FIRST, None));
    let t = m.tree(&env);
    assert_eq!(drags_on(&t, "move"), Some("limits"));
    m.act(&env, "kind", UiAction::PickRow("gate".into()));
    assert_eq!(drags_on(&m.tree(&env), "second"), None);
    m.act(&env, "second", place(second(), None));
    assert_eq!(drags_on(&m.tree(&env), "second"), Some("limits"));
}

#[test]
fn a_problem_page_has_nothing_to_drag() {
    let env = ready_env();
    let mut m = Model::new();
    set_to(&mut m, &env);
    m.start_run(1);
    m.finish(
        false,
        &[routing_plugin::panel::Miss {
            status: "bad-end".into(),
            message: "no".into(),
            detail: None,
        }],
        false,
    );
    assert_eq!(drags_on(&m.tree(&env), "to"), None);
}

/// A drag comes as a place with no name.
#[test]
fn a_dragged_place_loses_its_name_and_takes_its_mark_along() {
    let mut env = ready_env();
    env.bad = vec![(there(), Verdict::TooShallow)];
    let mut m = Model::new();
    m.act(&env, "to", place(here(), Some("Cowes")));
    m.act(&env, "from", named(50.1, -5.1, Some("Pier")));
    add(&mut m, &env, here(), Some("Rock"), "via");
    m.act(&env, "to", place(there(), None));
    m.act(&env, "from", named(50.2, -5.2, None));
    m.act(&env, "stops", UiAction::PickRow("stop0".into()));
    m.act(&env, "move", place(FIRST, None));
    m.act(&env, "back", UiAction::Press);
    let plan = m.plan();
    assert_eq!((&plan.from_name, &plan.to_name), (&None, &None));
    assert_eq!(plan.rows[0].at_name, None);
    let to = one(&m, &env, "to");
    assert_eq!(
        (to.at.lat_deg, to.label.as_str()),
        (49.99, "To: too shallow")
    );
    assert_eq!(one(&m, &env, "from").at.lat_deg, 50.2);
    assert_eq!(one(&m, &env, "stop0").label, "Point 1");
}
