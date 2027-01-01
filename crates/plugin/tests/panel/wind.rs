// SPDX-License-Identifier: GPL-3.0-or-later
//! The page "Wind", and what the plan says with none.

use super::*;
use dhruva_plugin_sdk::dhruva::plugin::fields::Bbox;
use routing_plugin::job::BoatSpec;

fn fc(id: &str, model: &str, run_h_ago: i64) -> ForecastInfo {
    ForecastInfo {
        field_id: id.into(),
        publisher: "org.example.wx".into(),
        dataset: format!("{id}-ds"),
        model: model.into(),
        run_time_ms: T0 - run_h_ago * H,
        last_valid_ms: T0 + 40 * H,
    }
}

fn env_fc(list: Vec<ForecastInfo>) -> Env {
    env_with(ready_env().boats, list, Some(here()))
}

fn motor(mut env: Env) -> Env {
    env.boats
        .choose_spec(&MemFiles::new(), BoatSpec::Motor { cruise_kn: 6.0 })
        .unwrap();
    env
}

fn on_the_page(env: &Env) -> Model {
    let mut m = Model::new();
    set_to(&mut m, env);
    open(&mut m, env, "wind");
    m
}

fn wind_of(m: &Model, env: &Env) -> WindSpec {
    match request_compute(m.plan(), env) {
        ComputeRequest::Ready(spec) => spec.wind,
        other => panic!("{other:?}"),
    }
}

fn pick(m: &mut Model, env: &Env, row: &str) {
    m.act(env, "winds", UiAction::PickRow(row.into()));
}

#[test]
fn the_forecasts_have_their_age_and_end_and_hand_comes_last() {
    let env = env_fc(vec![fc("gfs", "GFS", 3), fc("icon", "ICON", 6)]);
    let m = on_the_page(&env);
    let t = m.drawn(&env);
    assert_eq!(ids(&t), ["back", "winds", "note_saved"]);
    let l = list(&t, "winds");
    // the back line names the page, so the list does not
    assert_eq!(button(&t, "back").label, "‹ Wind");
    assert_eq!(l.label, "");
    let names: Vec<_> = l.rows.iter().map(|r| r.title.as_str()).collect();
    assert_eq!(names, ["GFS 21Z", "ICON 18Z", "Set by hand"]);
    assert_eq!(l.selected.as_deref(), Some("field:gfs"));
    assert_eq!(
        detail(&t, "winds", "field:gfs"),
        format!("<age {}>, ends, <{}>", T0 - 3 * H, T0 + 40 * H)
    );
    assert_eq!(detail(&t, "winds", "hand"), "The same wind all the way");
}

#[test]
fn a_chosen_forecast_stays_chosen_when_a_newer_run_changes_the_list_order() {
    let before = env_fc(vec![fc("gfs", "GFS", 3), fc("icon", "ICON", 6)]);
    let mut m = on_the_page(&before);
    assert_eq!(wind_of(&m, &before), WindSpec::Field("gfs".into()));
    pick(&mut m, &before, "field:icon");
    let after = env_fc(vec![
        fc("gfs-new", "GFS", 0),
        fc("gfs", "GFS", 3),
        fc("icon", "ICON", 6),
    ]);
    assert_eq!(wind_of(&m, &after), WindSpec::Field("icon".into()));
    assert_eq!(
        list(&m.drawn(&after), "winds").selected.as_deref(),
        Some("field:icon")
    );
}

#[test]
fn a_picked_wind_that_is_gone_is_said_and_never_switched() {
    let before = env_fc(vec![fc("gfs", "GFS", 3), fc("icon", "ICON", 6)]);
    let mut m = on_the_page(&before);
    pick(&mut m, &before, "field:icon");
    let after = env_fc(vec![fc("gfs", "GFS", 3)]);
    assert_eq!(
        request_compute(m.plan(), &after),
        ComputeRequest::Blocked("Forecast gone".into())
    );
    let t = m.drawn(&after);
    assert_eq!(status_text(&t, "gone"), "Forecast gone");
    assert_eq!(list(&t, "winds").selected, None);
    m.act(&after, "back", UiAction::Press);
    let t = m.drawn(&after);
    assert_eq!(detail(&t, "settings", "wind"), "Forecast gone");
    assert_eq!(row_of(&t, "settings", "wind").level, Level::Warning);
    open(&mut m, &after, "wind");
    pick(&mut m, &after, "field:gfs");
    assert_eq!(wind_of(&m, &after), WindSpec::Field("gfs".into()));
}

#[test]
fn a_forecast_that_does_not_cover_the_leaving_time_says_so() {
    let mut env = env_fc(Vec::new());
    env.other_times = vec![fc("gfs", "GFS", 3)];
    let m = on_the_page(&env);
    let t = m.drawn(&env);
    let d = detail(&t, "winds", "field:gfs");
    assert!(d.ends_with(", No wind at that time"), "{d}");
    assert_eq!(row_of(&t, "winds", "field:gfs").level, Level::Warning);
    assert_eq!(off_of_plan(m, &env), Some("No wind at that time".into()));
}

fn off_of_plan(mut m: Model, env: &Env) -> Option<String> {
    m.act(env, "back", UiAction::Press);
    off_of(&m.drawn(env), "find")
}

#[test]
fn runs_of_one_model_are_told_apart() {
    let env = env_fc(vec![fc("a", "GFS", 3), fc("b", "GFS", 27)]);
    let t = on_the_page(&env).drawn(&env);
    let l = list(&t, "winds");
    assert_ne!(l.rows[0].title, l.rows[1].title);
}

#[test]
fn wind_by_hand_has_a_speed_and_a_direction() {
    let env = env_fc(vec![fc("gfs", "GFS", 3)]);
    let mut m = on_the_page(&env);
    assert!(!has(&m.drawn(&env), "hand_kn"));
    pick(&mut m, &env, "hand");
    let t = m.drawn(&env);
    assert_eq!(
        ids(&t),
        ["back", "winds", "hand_kn", "hand_from", "note_saved"]
    );
    m.act(&env, "hand_kn", UiAction::SetNumber(15.0));
    m.act(&env, "hand_from", UiAction::SetNumber(360.0));
    m.act(&env, "hand_from", UiAction::SetNumber(f64::NAN));
    assert_eq!(
        wind_of(&m, &env),
        WindSpec::Hand {
            tws_kn: 15.0,
            from_deg: 0.0
        }
    );
    m.act(&env, "back", UiAction::Press);
    assert_eq!(
        detail(&m.drawn(&env), "settings", "wind"),
        "<15>, from, <0>"
    );
}

#[test]
fn no_wind_shows_the_block_and_the_way_out() {
    let env = env_fc(Vec::new());
    let mut m = Model::new();
    set_to(&mut m, &env);
    let t = m.drawn(&env);
    assert_eq!(
        status_text(&t, "nowind"),
        "No wind forecast here. Get one from a weather plugin."
    );
    assert_eq!(button(&t, "byhand").label, "Set wind");
    assert!(
        list(&t, "settings").rows.iter().all(|r| r.id != "wind"),
        "the block says it"
    );
    assert_eq!(off_of(&t, "find").as_deref(), Some("Needs wind"));
    m.act(&env, "byhand", UiAction::Press);
    let t = m.drawn(&env);
    assert!(!has(&t, "nowind"));
    assert_eq!(off_of(&t, "find"), None);
    // with no start there is nothing to miss yet
    let mut nowhere = env.clone();
    nowhere.boat_fix = None;
    assert!(!has(&Model::new().drawn(&nowhere), "nowind"));
}

#[test]
fn a_motor_boat_needs_no_wind() {
    let env = motor(env_fc(Vec::new()));
    let mut m = Model::new();
    set_to(&mut m, &env);
    let t = m.drawn(&env);
    assert!(!has(&t, "nowind"));
    assert_eq!(detail(&t, "settings", "wind"), "No wind");
    assert_eq!(wind_of(&m, &env), WindSpec::None);
    open(&mut m, &env, "wind");
    let t = m.drawn(&env);
    assert_eq!(detail(&t, "winds", "none"), "Not needed for a motor boat");
    assert_eq!(list(&t, "winds").selected.as_deref(), Some("none"));
}

#[test]
fn going_without_is_for_motor_boats_only() {
    let with = env_fc(vec![fc("gfs", "GFS", 3)]);
    let sail = on_the_page(&with).drawn(&with);
    assert!(list(&sail, "winds").rows.iter().all(|r| r.id != "none"));
    let motored = motor(with.clone());
    let mut m = on_the_page(&motored);
    // a forecast is used unless the person says to go without
    assert_eq!(wind_of(&m, &motored), WindSpec::Field("gfs".into()));
    pick(&mut m, &motored, "none");
    assert_eq!(wind_of(&m, &motored), WindSpec::None);
    // then a sailing boat needs wind again
    assert_eq!(
        request_compute(m.plan(), &with),
        ComputeRequest::Blocked("Needs wind".into())
    );
}

fn area(south: f64, west: f64, north: f64, east: f64) -> Bbox {
    Bbox {
        south_deg: south,
        west_deg: west,
        north_deg: north,
        east_deg: east,
    }
}

/// Two downloads of one run: one stops short of To, one has all the trip.
fn two_areas(wide_east: f64) -> Env {
    let mut env = env_fc(vec![fc("small", "GFS", 3), fc("wide", "GFS", 3)]);
    env.areas
        .insert("small".into(), area(47.0, -7.0, 53.0, -4.5));
    env.areas
        .insert("wide".into(), area(47.0, -7.0, 53.0, wide_east));
    env
}

fn winds_of(t: &Node) -> Vec<String> {
    let rows = &list(t, "winds").rows;
    rows.iter().map(|r| r.title.clone()).collect()
}

#[test]
fn one_run_over_two_areas_is_one_row_that_covers_the_trip() {
    let env = two_areas(0.0);
    let mut m = on_the_page(&env);
    assert_eq!(winds_of(&m.drawn(&env)), ["GFS 21Z", "Set by hand"]);
    assert_eq!(wind_of(&m, &env), WindSpec::Field("wide".into()));
    // picked before To was: the one that covers the trip is used
    m.act(&env, "winds", UiAction::PickRow("field:small".into()));
    assert_eq!(wind_of(&m, &env), WindSpec::Field("wide".into()));
    assert_eq!(
        list(&m.drawn(&env), "winds").selected.as_deref(),
        Some("field:wide")
    );
}

#[test]
fn areas_that_do_not_cover_the_trip_are_told_apart() {
    // neither reaches To
    let env = two_areas(-4.0);
    let mut m = on_the_page(&env);
    assert_eq!(
        winds_of(&m.drawn(&env)),
        [
            "GFS 21Z, east to 5°W",
            "GFS 21Z, east to 4°W",
            "Set by hand"
        ]
    );
    // and the one picked stays picked
    m.act(&env, "winds", UiAction::PickRow("field:small".into()));
    assert_eq!(wind_of(&m, &env), WindSpec::Field("small".into()));
}
