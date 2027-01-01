// SPDX-License-Identifier: GPL-3.0-or-later
//! The page "Limits".

use super::*;
use routing_plugin::limits::Limits;

fn on_the_page(env: &Env) -> Model {
    let mut m = Model::new();
    set_to(&mut m, env);
    open(&mut m, env, "limits");
    m
}

fn saved(fx: Vec<Effect>) -> Limits {
    match &fx[..] {
        [Effect::SaveLimits(l)] => *l,
        other => panic!("{other:?}"),
    }
}

fn number_of(t: &Node, id: &str) -> (String, f64) {
    match &find(t, id).unwrap().kind {
        UiKind::Number(n) => (n.label.clone(), n.value),
        _ => panic!("{id}: not a number"),
    }
}

fn text_of(t: &Node, id: &str) -> String {
    match &find(t, id).unwrap().kind {
        UiKind::Text(x) => x.text.clone(),
        _ => panic!("{id}: not a text"),
    }
}

#[test]
fn the_limits_are_on_one_page() {
    let env = ready_env();
    let t = on_the_page(&env).drawn(&env);
    assert_eq!(
        ids(&t),
        [
            "back",
            "off",
            "depth",
            "depthNote",
            "unknown",
            "currents",
            "waves"
        ]
    );
    assert_eq!(number_of(&t, "off"), ("Keep off land".into(), 0.1));
    assert_eq!(number_of(&t, "depth"), ("Least depth".into(), 0.0));
    assert_eq!(
        text_of(&t, "depthNote"),
        "0 means your chart's safety depth"
    );
    let toggles: Vec<_> = ["unknown", "currents", "waves"]
        .iter()
        .map(|id| match &find(&t, id).unwrap().kind {
            UiKind::Toggle(x) => (x.label.clone(), x.on),
            _ => panic!("{id}"),
        })
        .collect();
    assert_eq!(
        toggles,
        [
            ("Avoid unknown depth".into(), false),
            ("Use currents".into(), false),
            ("Use waves".into(), false)
        ]
    );
}

#[test]
fn a_change_is_kept() {
    let mut env = ready_env();
    let mut m = on_the_page(&env);
    env.limits = saved(m.act(&env, "off", UiAction::SetNumber(0.5)));
    env.limits = saved(m.act(&env, "depth", UiAction::SetNumber(3.0)));
    env.limits = saved(m.act(&env, "unknown", UiAction::SetBool(true)));
    env.limits = saved(m.act(&env, "currents", UiAction::SetBool(true)));
    env.limits = saved(m.act(&env, "waves", UiAction::SetBool(true)));
    assert_eq!(
        env.limits,
        Limits {
            off_land_nm: 0.5,
            min_depth_m: Some(3.0),
            avoid_unknown: true,
            currents: true,
            waves: true,
            unreadable: false,
        }
    );
    let t = m.drawn(&env);
    assert_eq!(
        text_of(&t, "depthNote"),
        "Never less than your chart's safety depth"
    );
    // 0 is the chart's own again
    env.limits = saved(m.act(&env, "depth", UiAction::SetNumber(0.0)));
    assert_eq!(env.limits.min_depth_m, None);
    assert!(m.act(&env, "off", UiAction::SetNumber(f64::NAN)).is_empty());
    m.act(&env, "back", UiAction::Press);
    assert_eq!(
        detail(&m.drawn(&env), "settings", "limits"),
        "0.5 nm off land, your chart's safety depth"
    );
}

#[test]
fn a_change_after_an_unreadable_file_is_kept_as_read() {
    let mut env = ready_env();
    env.limits.unreadable = true;
    let mut m = on_the_page(&env);
    assert!(!saved(m.act(&env, "waves", UiAction::SetBool(true))).unreadable);
}
