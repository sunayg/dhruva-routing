// SPDX-License-Identifier: GPL-3.0-or-later
//! The Isochrones switch.

use super::*;

/// `n` routes; those named in `lined` have kept lines.
fn env_of(n: i64, lined: &[char]) -> Env {
    let mut env = ready_env();
    let s = result_summary();
    for i in 0..n {
        let mut spec: RunSpec = serde_json::from_str(&uniform_w_spec("")).unwrap();
        spec.departure_ms += i * H;
        env.routes
            .add(Found::of(spec, s.clone(), &Boats::default(), T0 + i))
            .unwrap();
    }
    env.lined = lined.to_vec();
    env
}

fn results() -> Model {
    let mut m = Model::new();
    m.finish(true, &[], false);
    m
}

/// The switch on the page, if it has one.
fn switch(n: &Node) -> Option<bool> {
    let n = find(n, "isochrones")?;
    match &n.kind {
        UiKind::Toggle(t) => {
            assert_eq!(t.label, "Isochrones");
            Some(t.on)
        }
        other => panic!("{other:?}"),
    }
}

fn at(n: &Node, id: &str) -> usize {
    let ids = ids(n);
    ids.iter()
        .position(|i| i == id)
        .unwrap_or_else(|| panic!("no {id} in {ids:?}"))
}

#[test]
fn it_is_under_the_progress_bar_while_a_route_is_found() {
    let mut m = Model::new();
    m.start_run(1);
    let t = m.tree(&Env::bare(T0));
    assert_eq!(switch(&t), Some(true), "on at first");
    assert_eq!(at(&t, "isochrones"), at(&t, "progress") + 1);
}

#[test]
fn a_press_while_a_route_is_found_is_taken() {
    let mut m = Model::new();
    m.start_run(1);
    let env = Env::bare(T0);
    let e = m.act(&env, "isochrones", UiAction::SetBool(false));
    assert_eq!(e, [Effect::Isochrones(false)]);
    assert_eq!(switch(&m.tree(&env)), Some(false));
    assert!(m.is_running());
}

#[test]
fn one_route_has_it_right_under_the_warnings() {
    let mut env = env_of(1, &['A']);
    let mut m = results();
    // with warnings and a note
    m.set_note(Level::Warning, "note");
    env.bad = Vec::new();
    let t = m.tree(&env);
    assert_eq!(switch(&t), Some(true));
    let i = at(&t, "isochrones");
    // in sight: the hour by hour table is long
    assert!(i < at(&t, "more") && i < at(&t, "hours"));
    for (k, c) in t.children.iter().enumerate() {
        if matches!(c.kind, UiKind::Status(_)) && c.id != "note" {
            assert!(k < i, "{} below the switch", c.id);
        }
    }
}

#[test]
fn the_list_has_it_behind_the_dots() {
    let env = env_of(2, &['A']);
    let mut m = results();
    let t = m.tree(&env);
    let n = &t.children[at(&t, "isochrones")];
    assert!(n.hints.contains(&("nav".into(), "more".into())));
    // the same switch on the route's own page
    m.act(&env, "isochrones", UiAction::SetBool(false));
    assert_eq!(switch(&m.tree(&env)), Some(false));
    m.act(&env, "details", UiAction::Press);
    assert_eq!(switch(&m.tree(&env)), Some(false));
}

#[test]
fn a_route_with_no_lines_has_no_switch() {
    assert_eq!(switch(&results().tree(&env_of(1, &[]))), None);
    // the picked route is A
    assert_eq!(switch(&results().tree(&env_of(2, &['B']))), None);
}

#[test]
fn the_plan_and_the_problem_pages_have_no_switch() {
    let env = env_of(1, &['A']);
    assert_eq!(switch(&Model::new().tree(&env)), None);
    let mut m = Model::new();
    m.finish(false, &[], false);
    assert_eq!(switch(&m.tree(&env)), None);
}
