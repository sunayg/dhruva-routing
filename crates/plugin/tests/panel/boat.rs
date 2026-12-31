// SPDX-License-Identifier: GPL-3.0-or-later
//! The page "Your boat".

use super::*;
use routing_plugin::job::BoatSpec;

fn on_the_page(env: &Env) -> Model {
    let mut m = Model::new();
    set_to(&mut m, env);
    open(&mut m, env, "boat");
    m
}

/// The env with no boat chosen, as the first time.
fn first_time() -> Env {
    let mut env = ready_env();
    env.boats = Boats::default();
    env
}

fn choose(env: &mut Env, b: BoatSpec) {
    env.boats.choose_spec(&MemFiles::new(), b).unwrap();
}

#[test]
fn the_typical_boats_and_a_motor_boat_are_listed_with_none_chosen() {
    let env = first_time();
    let m = on_the_page(&env);
    let t = m.tree(&env);
    assert_eq!(ids(&t), ["back", "boats", "note_typical", "open"]);
    let l = list(&t, "boats");
    let names: Vec<_> = l.rows.iter().map(|r| r.title.as_str()).collect();
    assert_eq!(
        names,
        [
            "Sailing boat 30 ft",
            "Sailing boat 35 ft",
            "Sailing boat 40 ft",
            "Catamaran 40 ft",
            "Motor boat"
        ]
    );
    assert_eq!(l.selected, None, "no boat is chosen for the person");
    // the back line names the page, so the list does not
    assert_eq!(button(&t, "back").label, "‹ Your boat");
    assert_eq!(l.label, "");
    assert_eq!(detail(&t, "boats", "motor"), "One steady speed");
    assert_eq!(button(&t, "open").label, "Open polar file");
}

#[test]
fn a_pick_chooses_that_boat() {
    let env = first_time();
    let mut m = on_the_page(&env);
    assert_eq!(
        m.act(&env, "boats", UiAction::PickRow("sail-35".into())),
        [Effect::ChooseBoat(BoatSpec::Typical("sail-35".into()))]
    );
    assert_eq!(
        m.act(&env, "boats", UiAction::PickRow("motor".into())),
        [Effect::ChooseBoat(BoatSpec::Motor { cruise_kn: 8.0 })]
    );
    assert!(
        m.act(&env, "boats", UiAction::PickRow("gone".into()))
            .is_empty()
    );
    assert_eq!(m.act(&env, "open", UiAction::Press), [Effect::PickBoat]);
}

#[test]
fn a_motor_boat_has_its_speed() {
    let mut env = first_time();
    choose(&mut env, BoatSpec::Motor { cruise_kn: 6.5 });
    let mut m = on_the_page(&env);
    let t = m.tree(&env);
    assert_eq!(list(&t, "boats").selected.as_deref(), Some("motor"));
    let UiKind::Number(n) = &find(&t, "speed").unwrap().kind else {
        panic!("a speed");
    };
    assert_eq!((n.label.as_str(), n.value), ("Speed", 6.5));
    assert_eq!(
        m.act(&env, "speed", UiAction::SetNumber(7.0)),
        [Effect::ChooseBoat(BoatSpec::Motor { cruise_kn: 7.0 })]
    );
    assert!(
        m.act(&env, "speed", UiAction::SetNumber(f64::NAN))
            .is_empty()
    );
    // picked again after another boat, it is the speed set before
    choose(&mut env, BoatSpec::Typical("sail-30".into()));
    assert_eq!(
        m.act(&env, "boats", UiAction::PickRow("motor".into())),
        [Effect::ChooseBoat(BoatSpec::Motor { cruise_kn: 7.0 })]
    );
}

#[test]
fn the_persons_polar_files_are_listed_after_them() {
    let files = MemFiles::new();
    let mut env = ready_env();
    env.boats = boats(&files, &["a.pol", "b.pol"]);
    let mut m = on_the_page(&env);
    let t = m.tree(&env);
    let l = list(&t, "boats");
    assert_eq!(l.rows.len(), 7);
    assert_eq!(l.rows[5].title, "a.pol");
    assert_eq!(l.selected.as_deref(), Some(l.rows[6].id.as_str()));
    assert_eq!(detail(&t, "boats", &l.rows[5].id), "From your file");
    let fx = m.act(&env, "boats", UiAction::PickRow(l.rows[5].id.clone()));
    assert!(
        matches!(&fx[..], [Effect::ChooseBoat(BoatSpec::File(f))] if f.ends_with("a.pol")),
        "{fx:?}"
    );
}

#[test]
fn the_plan_names_the_boat() {
    let mut env = first_time();
    let mut m = Model::new();
    set_to(&mut m, &env);
    let t = m.tree(&env);
    assert_eq!(detail(&t, "settings", "boat"), "Pick your boat");
    assert_eq!(off_of(&t, "find").as_deref(), Some("Pick your boat"));
    choose(&mut env, BoatSpec::Typical("cat-40".into()));
    let t = m.tree(&env);
    assert_eq!(detail(&t, "settings", "boat"), "Catamaran 40 ft");
    assert_eq!(off_of(&t, "find"), None);
}
