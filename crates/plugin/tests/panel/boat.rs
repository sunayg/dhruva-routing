// SPDX-License-Identifier: GPL-3.0-or-later
//! The page "Your boat".

use super::*;
use routing_plugin::boat_limits;
use routing_plugin::job::BoatSpec;
use routing_plugin::keep::Files;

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
    let t = m.drawn(&env);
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
    let t = m.drawn(&env);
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
    let t = m.drawn(&env);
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
    let t = m.drawn(&env);
    assert_eq!(detail(&t, "settings", "boat"), "Pick your boat");
    assert_eq!(off_of(&t, "find").as_deref(), Some("Pick your boat"));
    choose(&mut env, BoatSpec::Typical("cat-40".into()));
    let t = m.drawn(&env);
    assert_eq!(detail(&t, "settings", "boat"), "Catamaran 40 ft");
    assert_eq!(off_of(&t, "find"), None);
}

fn row_of(t: &Node, id: &str) -> (String, f64, (f64, f64, f64), Quantity) {
    let UiKind::Number(n) = &find(t, id).unwrap_or_else(|| panic!("no {id}")).kind else {
        panic!("{id}: a number");
    };
    (n.label.clone(), n.value, (n.min, n.max, n.step), n.quantity)
}

#[test]
fn every_boat_has_its_two_limits() {
    let files = MemFiles::new();
    for b in [
        BoatSpec::Typical("sail-30".into()),
        BoatSpec::Motor { cruise_kn: 6.5 },
        BoatSpec::File("a.pol".into()),
    ] {
        let mut env = ready_env();
        if matches!(b, BoatSpec::File(_)) {
            env.boats = boats(&files, &["a.pol"]);
        } else {
            choose(&mut env, b);
        }
        let t = on_the_page(&env).drawn(&env);
        assert_eq!(
            row_of(&t, "mostWind"),
            (
                "Most wind".into(),
                30.0,
                (10.0, 60.0, 1.0),
                Quantity::SpeedKn
            )
        );
        assert_eq!(
            row_of(&t, "highestWaves"),
            (
                "Highest waves".into(),
                4.0,
                (0.5, 15.0, 0.5),
                Quantity::HeightM
            )
        );
    }
}

#[test]
fn a_limit_is_saved_for_the_chosen_boat() {
    let files = MemFiles::new();
    let mut env = ready_env();
    let sail = BoatSpec::Typical("sail-30".into());
    choose(&mut env, sail.clone());
    let mut m = on_the_page(&env);
    let fx = m.act(&env, "mostWind", UiAction::SetNumber(22.0));
    let [Effect::SaveBoatLimits(b, l)] = &fx[..] else {
        panic!("{fx:?}");
    };
    assert_eq!((b, l.most_wind_kn, l.highest_waves_m), (&sail, 22.0, 4.0));
    boat_limits::save(&files, b, *l).unwrap();
    env.boat_limits = boat_limits::Kept::load(&files);
    let fx = m.act(&env, "highestWaves", UiAction::SetNumber(99.0));
    let [Effect::SaveBoatLimits(_, l)] = &fx[..] else {
        panic!("{fx:?}");
    };
    assert_eq!((l.most_wind_kn, l.highest_waves_m), (22.0, 15.0));
    assert!(
        m.act(&env, "mostWind", UiAction::SetNumber(f64::NAN))
            .is_empty()
    );
    assert_eq!(row_of(&m.drawn(&env), "mostWind").1, 22.0);
    // another boat has its own
    choose(&mut env, BoatSpec::Typical("cat-40".into()));
    assert_eq!(row_of(&m.drawn(&env), "mostWind").1, 30.0);
}

#[test]
fn the_limits_are_in_the_request() {
    let files = MemFiles::new();
    let mut env = ready_env();
    choose(&mut env, BoatSpec::Motor { cruise_kn: 6.0 });
    let l = boat_limits::BoatLimits {
        most_wind_kn: 25.0,
        highest_waves_m: 2.5,
        ..Default::default()
    };
    boat_limits::save(&files, &env.boats.chosen().unwrap(), l).unwrap();
    env.boat_limits = boat_limits::Kept::load(&files);
    let mut m = Model::new();
    set_to(&mut m, &env);
    let ComputeRequest::Ready(spec) = request_compute(m.plan(), &env) else {
        panic!("ready");
    };
    assert_eq!(
        (spec.max_wind_kn, spec.max_waves_m),
        (Some(25.0), Some(2.5))
    );
}

#[test]
fn unreadable_boat_limits_are_said() {
    let files = MemFiles::new();
    files.write("boat-limits.json", b"{nope").unwrap();
    let mut env = ready_env();
    env.boat_limits = boat_limits::Kept::load(&files);
    let said = "Limits could not be read. Using the defaults.";
    let t = on_the_page(&env).drawn(&env);
    assert_eq!(status_text(&t, "limitsBad"), said);
    assert_eq!(status_text(&Model::new().drawn(&env), "limitsBad"), said);
}

#[test]
fn a_sailing_boat_has_its_two_turn_times() {
    let files = MemFiles::new();
    let mut env = ready_env();
    let sail = BoatSpec::Typical("sail-30".into());
    choose(&mut env, sail.clone());
    let mut m = on_the_page(&env);
    let t = m.drawn(&env);
    assert_eq!(
        row_of(&t, "tackTime"),
        (
            "Time for a tack".into(),
            1.0,
            (0.5, 15.0, 0.5),
            Quantity::DurationMin
        )
    );
    assert_eq!(
        row_of(&t, "gybeTime"),
        (
            "Time for a gybe".into(),
            1.0,
            (0.5, 15.0, 0.5),
            Quantity::DurationMin
        )
    );
    let all = ids(&t);
    let at = all.iter().position(|i| i == "highestWaves").unwrap();
    assert_eq!(all[at + 1..at + 3], ["tackTime", "gybeTime"]);
    assert_eq!(all[at + 3], "downwindLimit");
    let fx = m.act(&env, "tackTime", UiAction::SetNumber(3.0));
    let [Effect::SaveBoatLimits(b, l)] = &fx[..] else {
        panic!("{fx:?}");
    };
    assert_eq!((b, l.tack_min, l.gybe_min), (&sail, 3.0, 1.0));
    boat_limits::save(&files, b, *l).unwrap();
    env.boat_limits = boat_limits::Kept::load(&files);
    let fx = m.act(&env, "gybeTime", UiAction::SetNumber(0.0));
    let [Effect::SaveBoatLimits(_, l)] = &fx[..] else {
        panic!("{fx:?}");
    };
    assert_eq!((l.tack_min, l.gybe_min), (3.0, 0.5));
    assert!(
        m.act(&env, "gybeTime", UiAction::SetNumber(f64::NAN))
            .is_empty()
    );
    assert_eq!(row_of(&m.drawn(&env), "tackTime").1, 3.0);
}

#[test]
fn a_motor_boat_has_no_turn_times() {
    let mut env = ready_env();
    choose(&mut env, BoatSpec::Motor { cruise_kn: 6.5 });
    let t = on_the_page(&env).drawn(&env);
    assert!(find(&t, "highestWaves").is_some());
    assert!(find(&t, "tackTime").is_none() && find(&t, "gybeTime").is_none());
    assert!(find(&t, "downwindLimit").is_none());
}

#[test]
fn a_sailing_boat_may_use_its_motor() {
    let env = ready_env();
    let mut m = on_the_page(&env);
    let t = m.drawn(&env);
    let all = ids(&t);
    let at = all.iter().position(|i| i == "downwindLimit").unwrap();
    assert_eq!(all[at + 1], "useMotor");
    let UiKind::Toggle(s) = &find(&t, "useMotor").unwrap().kind else {
        panic!("a switch");
    };
    assert_eq!((s.label.as_str(), s.on), ("Use motor", false));
    assert!(!has(&t, "motorBelow") && !has(&t, "motorKn"));
    let boat = env.boats.chosen().unwrap();
    let mut l = boat_limits::BoatLimits {
        motor: true,
        ..Default::default()
    };
    assert_eq!(
        m.act(&env, "useMotor", UiAction::SetBool(true)),
        [Effect::SaveBoatLimits(boat.clone(), l)]
    );

    let mut env = ready_env();
    let files = MemFiles::new();
    boat_limits::save(&files, &boat, l).unwrap();
    env.boat_limits = boat_limits::Kept::load(&files);
    let t = m.drawn(&env);
    for (id, label, value) in [
        ("motorBelow", "Motor when slower than", 3.0),
        ("motorKn", "Speed under motor", 5.0),
    ] {
        let UiKind::Number(n) = &find(&t, id).unwrap().kind else {
            panic!("{id}");
        };
        assert_eq!((n.label.as_str(), n.value), (label, value));
        assert!(matches!(n.quantity, Quantity::SpeedKn));
    }
    l.motor_below_kn = 2.0;
    assert_eq!(
        m.act(&env, "motorBelow", UiAction::SetNumber(2.0)),
        [Effect::SaveBoatLimits(boat.clone(), l)]
    );
}

#[test]
fn a_motor_boat_has_no_motor_switch() {
    let mut env = first_time();
    choose(&mut env, BoatSpec::Motor { cruise_kn: 6.5 });
    let t = on_the_page(&env).drawn(&env);
    assert!(!has(&t, "useMotor") && !has(&t, "motorKn"));
}
