// SPDX-License-Identifier: GPL-3.0-or-later
//! The page of one stop, and its marks on the chart.

use super::*;
use routing_plugin::job::SideSpec;
use routing_plugin::layers::Mark;

const FIRST: Pos = Pos {
    lat_deg: 50.0,
    lon_deg: -4.2,
};
const SECOND: Pos = Pos {
    lat_deg: 50.1,
    lon_deg: -3.9,
};

/// A plan with one stop, on the stop's page.
fn on_the_page(env: &Env) -> Model {
    let mut m = Model::new();
    set_to(&mut m, env);
    m.act(env, "addStop", place(FIRST, None));
    m.act(env, "back", UiAction::Press);
    m.act(env, "stops", UiAction::PickRow("stop0".into()));
    m
}

fn kind(m: &mut Model, env: &Env, k: &str) {
    m.act(env, "kind", UiAction::PickRow(k.into()));
}

#[test]
fn a_stop_is_passed_until_said_otherwise() {
    let env = ready_env();
    let mut m = on_the_page(&env);
    let t = m.drawn(&env);
    assert_eq!(ids(&t), ["back", "kind", "move", "rm"]);
    assert_eq!(button(&t, "back").label, "‹ Point 1");
    let l = list(&t, "kind");
    let kinds: Vec<_> = l.rows.iter().map(|r| r.title.as_str()).collect();
    assert_eq!(
        kinds,
        [
            "Pass here",
            "Stop here",
            "Leave it to port",
            "Leave it to starboard",
            "Go between two places"
        ]
    );
    assert_eq!(l.selected.as_deref(), Some("via"));
    // the other kinds ask for what they need
    kind(&mut m, &env, "stop");
    let t = m.drawn(&env);
    assert_eq!(ids(&t), ["back", "kind", "stay", "move", "rm"]);
    assert_eq!(button(&t, "back").label, "‹ Stop 1");
    for side in ["port", "starboard"] {
        kind(&mut m, &env, side);
        assert_eq!(ids(&m.drawn(&env)), ["back", "kind", "clear", "move", "rm"]);
    }
    kind(&mut m, &env, "gate");
    assert_eq!(
        ids(&m.drawn(&env)),
        ["back", "kind", "second", "move", "rm"]
    );
}

#[test]
fn it_can_be_moved_and_removed() {
    let env = ready_env();
    let mut m = on_the_page(&env);
    m.act(&env, "move", named(50.0, -4.0, Some("Pier A")));
    let t = m.drawn(&env);
    assert_eq!(button(&t, "back").label, "‹ Pier A");
    assert!(matches!(
        &find(&t, "move").unwrap().kind,
        UiKind::Position(p) if p.label == "Move it" && p.name.as_deref() == Some("Pier A")
    ));
    m.act(&env, "rm", UiAction::Press);
    let t = m.drawn(&env);
    assert!(has(&t, "find") && !has(&t, "stops"));
}

#[test]
fn the_plan_says_what_each_stop_is() {
    let env = ready_env();
    let mut m = on_the_page(&env);
    kind(&mut m, &env, "stop");
    m.act(&env, "stay", UiAction::SetNumber(12.0));
    m.act(&env, "back", UiAction::Press);
    let t = m.drawn(&env);
    assert_eq!(row_of(&t, "stops", "stop0").title, "Stop here, 12 h");
    assert_eq!(detail(&t, "stops", "stop0"), "Stop 1");
}

#[test]
fn a_gate_with_one_place_blocks_find_route() {
    let env = ready_env();
    let mut m = on_the_page(&env);
    kind(&mut m, &env, "gate");
    m.act(&env, "back", UiAction::Press);
    assert_eq!(m.why_off(&env).as_deref(), Some("Pick the second place"));
    m.act(&env, "stops", UiAction::PickRow("stop0".into()));
    m.act(&env, "second", place(SECOND, Some("Buoy")));
    m.act(&env, "back", UiAction::Press);
    assert_eq!(m.why_off(&env), None);
}

#[test]
fn the_stops_go_into_the_request() {
    let env = ready_env();
    let mut m = on_the_page(&env);
    kind(&mut m, &env, "starboard");
    m.act(&env, "clear", UiAction::SetNumber(0.5));
    m.act(&env, "back", UiAction::Press);
    m.act(&env, "addStop", named(50.0, -4.0, Some("Yarmouth")));
    m.act(&env, "back", UiAction::Press);
    m.act(&env, "stops", UiAction::PickRow("stop1".into()));
    kind(&mut m, &env, "stop");
    m.act(&env, "stay", UiAction::SetNumber(12.0));
    m.act(&env, "back", UiAction::Press);
    let ComputeRequest::Ready(spec) = request_compute(m.plan(), &env) else {
        panic!("not ready");
    };
    assert!(matches!(
        &spec.waypoints[..],
        [
            WaypointSpec::Round { side: SideSpec::Starboard, clearance_nm, .. },
            WaypointSpec::Stop { stay_h, name: Some(n), .. }
        ] if *clearance_nm == 0.5 && *stay_h == 12.0 && n == "Yarmouth"
    ));
}

// ------------------------------------------------------------------ marks

#[test]
fn marks_are_there_as_soon_as_they_are_set() {
    let env = ready_env();
    let mut m = Model::new();
    assert!(m.marks(&Routes::default()).is_empty());
    m.act(&env, "addStop", place(FIRST, None));
    m.act(&env, "back", UiAction::Press);
    assert!(
        m.marks(&Routes::default()).is_empty(),
        "passing through needs no mark"
    );
    m.act(&env, "stops", UiAction::PickRow("stop0".into()));
    kind(&mut m, &env, "port");
    m.act(&env, "clear", UiAction::SetNumber(0.5));
    assert!(
        matches!(m.marks(&Routes::default())[..], [Mark::Circle { radius_nm, .. }] if radius_nm == 0.5)
    );
    // a gate is its two places
    kind(&mut m, &env, "gate");
    assert!(
        m.marks(&Routes::default()).is_empty(),
        "one place is not a gate yet"
    );
    m.act(&env, "second", place(SECOND, None));
    assert!(matches!(
        m.marks(&Routes::default())[..],
        [Mark::Gate { .. }]
    ));
}
