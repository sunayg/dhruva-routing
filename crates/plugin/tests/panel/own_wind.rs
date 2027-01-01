// SPDX-License-Identifier: GPL-3.0-or-later
//! Which wind the chart draws: the one the route shown was found with.

use super::result::{env_of, found, shown};
use super::*;
use dhruva_plugin_sdk::dhruva::plugin::fields::{
    Bbox, FieldInfo, FieldLevel, FieldMeta, FieldQuantity,
};
use routing_plugin::job::BoatSpec;
use routing_plugin::panel::{Miss, OwnWind, WindPick};
use routing_plugin::text;

/// A 10 m wind field of the store.
fn field(id: &str, dataset: &str, model: &str, run_time_ms: i64) -> FieldInfo {
    FieldInfo {
        id: id.into(),
        publisher: "org.dhruva.weather".into(),
        meta: FieldMeta {
            dataset: dataset.into(),
            quantity: FieldQuantity::WindMps,
            level: FieldLevel::HeightM(10.0),
            part: 0,
            run_time_ms,
            valid_times_ms: vec![T0 - 6 * H, T0 + 40 * H],
            source: model.into(),
        },
        area: Bbox {
            south_deg: 45.0,
            west_deg: -10.0,
            north_deg: 55.0,
            east_deg: 5.0,
        },
        columns: 2,
        rows: 2,
        shown: false,
    }
}

/// The field the routes of `env_of` were found with, under a new id.
fn gfs(id: &str) -> FieldInfo {
    field(id, "gfs-00", "GFS 0.25°", T0 - 3 * H)
}

fn ecmwf(id: &str) -> FieldInfo {
    field(id, "ecmwf-00", "ECMWF", T0 - 5 * H)
}

fn only(id: &str) -> OwnWind {
    OwnWind::Only(Some(id.into()))
}

const NONE: OwnWind = OwnWind::Only(None);

fn with_store(mut env: Env, fields: Vec<FieldInfo>) -> Env {
    env.store_fields = Some(fields);
    env
}

/// Route A found with GFS, route B with ECMWF.
fn two_routes() -> Env {
    let mut env = ready_env();
    let a = found(result_summary(), T0, 7);
    let mut b = found(result_summary(), T0 + 3 * H, 8);
    b.summary.wind.dataset = "ecmwf-00".into();
    b.summary.wind.model = "ECMWF".into();
    b.summary.wind.run_time_ms = T0 - 5 * H;
    env.routes.add(a).unwrap();
    env.routes.add(b).unwrap();
    env
}

fn hint<'a>(n: &'a Node, name: &str) -> Option<&'a str> {
    let found = n.hints.iter().find(|(k, _)| k == name);
    found.map(|(_, v)| v.as_str())
}

fn mine(m: &Model, env: &Env) -> bool {
    hint(&m.drawn(env), "fields") == Some("mine")
}

#[test]
fn the_picked_route_says_which_wind_and_not_the_newest_or_the_first() {
    let mut env = with_store(two_routes(), vec![ecmwf("field-2"), gfs("field-9")]);
    let m = shown();
    assert_eq!(m.chart_wind(&env), only("field-9"));
    env.routes.pick('B');
    assert_eq!(m.chart_wind(&env), only("field-2"));
    // on the plan too: the routes are still on the chart
    assert_eq!(Model::new().chart_wind(&env), only("field-2"));
}

#[test]
fn a_newer_run_or_another_model_is_not_the_routes_wind() {
    let newer = field("w1", "gfs-00", "GFS 0.25°", T0 + 3 * H);
    let other_model = field("w1", "gfs-00", "ICON", T0 - 3 * H);
    let mut other_publisher = gfs("w1");
    other_publisher.publisher = "org.example.weather".into();
    let mut other_part = gfs("w1");
    other_part.meta.part = 1;
    let mut gusts = gfs("w1");
    gusts.meta.level = FieldLevel::Surface;
    for f in [newer, other_model, other_publisher, other_part, gusts] {
        let env = with_store(env_of(1), vec![f.clone()]);
        assert_eq!(shown().chart_wind(&env), OwnWind::Gone, "{f:?}");
    }
}

#[test]
fn the_same_run_got_again_is_the_routes_wind_if_it_has_the_whole_route() {
    let m = shown();
    let again = field("w2", "gfs-wide", "GFS 0.25°", T0 - 3 * H);
    let env = with_store(env_of(1), vec![again.clone()]);
    assert_eq!(m.chart_wind(&env), only("w2"));
    // its own dataset goes first
    let env = with_store(env, vec![again.clone(), gfs("w1")]);
    assert_eq!(m.chart_wind(&env), only("w1"));
    let mut elsewhere = again.clone();
    elsewhere.area.north_deg = 46.0;
    let mut too_short = again.clone();
    too_short.meta.valid_times_ms = vec![T0 - 6 * H, T0 + H];
    for f in [elsewhere, too_short] {
        let env = with_store(env_of(1), vec![f]);
        assert_eq!(m.chart_wind(&env), OwnWind::Gone);
    }
    // files that do not say their run may be of any
    let mut env = ready_env();
    let mut f = found(result_summary(), T0, 7);
    f.summary.wind.run_time_ms = 0;
    env.routes.add(f).unwrap();
    let env = with_store(env, vec![field("w2", "other", "GFS 0.25°", 0)]);
    assert_eq!(m.chart_wind(&env), OwnWind::Gone);
}

#[test]
fn another_opened_file_of_the_same_model_and_run_is_not_the_routes_wind() {
    let m = shown();
    let opened = |id: &str, dataset: &str| {
        let mut f = field(id, dataset, "GFS 0.25°", T0 - 3 * H);
        f.publisher = routing_plugin::share_files::ME.into();
        f
    };
    let mut env = ready_env();
    let mut f = found(result_summary(), T0, 7);
    f.summary.wind.publisher = routing_plugin::share_files::ME.into();
    f.summary.wind.dataset = "file-1".into();
    env.routes.add(f).unwrap();
    let both = vec![opened("w2", "file-2"), opened("w1", "file-1")];
    let env = with_store(env, both);
    assert_eq!(m.chart_wind(&env), only("w1"));
    // the file was removed: the other one covers the route and is not it
    let env = with_store(env, vec![opened("w2", "file-2")]);
    assert_eq!(m.chart_wind(&env), OwnWind::Gone);
}

#[test]
fn a_replaced_field_that_keeps_its_id_is_gone() {
    let m = shown();
    let env = with_store(env_of(1), vec![gfs("field-1")]);
    assert_eq!(m.chart_wind(&env), only("field-1"));
    // the same id, a newer run in it
    let replaced = field("field-1", "gfs-00", "GFS 0.25°", T0 + 3 * H);
    let env = with_store(env, vec![replaced]);
    assert_eq!(m.chart_wind(&env), OwnWind::Gone);
}

#[test]
fn a_gone_forecast_is_said_on_the_details_and_the_list_and_nothing_else_drawn() {
    for n in [1, 2] {
        let env = with_store(env_of(n), vec![ecmwf("field-2")]);
        let t = shown().drawn(&env);
        assert_eq!(status_text(&t, "windgone"), text::WIND_GONE_ON_CHART);
        assert_eq!(hint(&t, "fields"), Some("mine"));
        assert_eq!(shown().chart_wind(&env).field(), None);
        let there = with_store(env, vec![gfs("field-1")]);
        assert!(!has(&shown().drawn(&there), "windgone"));
    }
    // the details of one of several
    let env = with_store(env_of(2), Vec::new());
    let mut m = shown();
    m.act(&env, "details", UiAction::Press);
    assert!(has(&m.drawn(&env), "windgone"));
}

#[test]
fn on_the_list_the_line_is_about_the_picked_route() {
    let mut env = with_store(two_routes(), vec![gfs("field-1")]);
    assert!(!has(&shown().drawn(&env), "windgone"));
    env.routes.pick('B');
    assert!(has(&shown().drawn(&env), "windgone"));
}

#[test]
fn the_gone_line_follows_the_newer_lines() {
    let mut env = with_store(env_of(1), Vec::new());
    let mut newer = forecast("w2");
    newer.run_time_ms = T0 + 3 * H;
    env.forecasts = vec![newer];
    let ids = ids(&shown().drawn(&env));
    let at = ids.iter().position(|i| i == "older").unwrap();
    assert_eq!(ids[at + 1], "windgone", "{ids:?}");
}

#[test]
fn while_the_list_is_unknown_what_was_drawn_stays_and_nothing_is_gone() {
    let env = with_store(env_of(1), vec![gfs("field-1")]);
    let m = shown();
    assert!(mine(&m, &env));
    let mut unknown = env;
    unknown.store_fields = None;
    assert_eq!(m.chart_wind(&unknown), only("field-1"));
    assert!(mine(&m, &unknown));
    assert!(!has(&m.drawn(&unknown), "windgone"));
    // nothing drawn before: nothing is said of the chart
    assert!(!mine(&shown(), &unknown));
    // a plan with a forecast cannot be told either
    assert!(!mine(&Model::new(), &ready_env()));
}

#[test]
fn a_route_with_wind_by_hand_or_none_draws_no_forecast_and_misses_none() {
    let mut by_hand = found(result_summary(), T0, 7);
    by_hand.spec.wind = WindSpec::Hand {
        tws_kn: 12.0,
        from_deg: 225.0,
    };
    let mut motor = found(result_summary(), T0, 7);
    motor.spec.wind = WindSpec::None;
    motor.summary.wind_looked_at = false;
    for f in [by_hand, motor] {
        let mut env = ready_env();
        env.routes.add(f).unwrap();
        for fields in [Some(vec![gfs("w1")]), None] {
            env.store_fields = fields;
            let m = shown();
            assert_eq!(m.chart_wind(&env), NONE);
            assert!(mine(&m, &env));
            assert!(!has(&m.drawn(&env), "windgone"));
        }
    }
}

#[test]
fn the_plan_draws_the_forecast_it_uses() {
    // automatic
    let env = with_store(ready_env(), vec![ecmwf("other"), gfs("w1")]);
    assert_eq!(Model::new().chart_wind(&env), only("w1"));
    // chosen
    let mut two = ready_env();
    two.forecasts = vec![forecast("w1"), forecast("w2")];
    two.forecasts[1].model = "ECMWF".into();
    let two = with_store(two, vec![gfs("w1"), ecmwf("w2")]);
    let mut m = Model::new();
    open(&mut m, &two, "wind");
    m.act(&two, "winds", UiAction::PickRow("field:w2".into()));
    assert_eq!(m.chart_wind(&two), only("w2"));
    // one the store does not have: no other is drawn for it
    let copy = with_store(ready_env(), vec![ecmwf("other")]);
    assert_eq!(Model::new().chart_wind(&copy), NONE);
    // by hand
    let mut m = Model::new();
    open(&mut m, &env, "wind");
    m.act(&env, "winds", UiAction::PickRow("hand".into()));
    assert_eq!(m.chart_wind(&env), NONE);
    assert!(mine(&m, &env));
}

#[test]
fn a_plan_with_no_wind_to_use_says_nothing_of_the_chart() {
    let store = vec![gfs("w1")];
    let needs = with_store(
        env_with(boats(&MemFiles::new(), &["c.pol"]), vec![], Some(here())),
        store.clone(),
    );
    let mut not_then = needs.clone();
    not_then.other_times = vec![forecast("w1")];
    // a motor boat needs none
    let mut motor = needs.clone();
    motor
        .boats
        .choose_spec(&MemFiles::new(), BoatSpec::Motor { cruise_kn: 6.0 })
        .unwrap();
    for env in [needs, not_then, motor] {
        let m = Model::new();
        assert_eq!(m.chart_wind(&env), OwnWind::AsItIs);
        assert!(!mine(&m, &env));
    }
    // the picked one is gone
    let env = with_store(ready_env(), store);
    let mut m = Model::new();
    open(&mut m, &env, "wind");
    m.act(&env, "winds", UiAction::PickRow("field:w1".into()));
    let mut gone = env;
    gone.forecasts.clear();
    assert_eq!(m.chart_wind(&gone), OwnWind::AsItIs);
    assert!(!mine(&m, &gone));
}

#[test]
fn a_run_draws_the_wind_it_is_made_with() {
    let store = [ecmwf("field-2"), gfs("field-1")];
    let mut spec: RunSpec = serde_json::from_str(&uniform_w_spec("")).unwrap();
    // the routes of before have another
    let env = with_store(two_routes(), store.to_vec());
    let bare = Env::bare(T0);
    let drawn = |spec: &RunSpec| {
        let mut m = shown();
        m.chart_wind(&env);
        m.start_run(1);
        m.set_run_wind(Some(spec), Some(&store));
        // progress is drawn with nothing known
        assert!(mine(&m, &bare));
        m.chart_wind(&bare)
    };
    spec.wind = WindSpec::Field("field-2".into());
    assert_eq!(drawn(&spec), only("field-2"));
    spec.wind = WindSpec::Field("kept-1".into());
    assert_eq!(drawn(&spec), NONE);
    // the newest over the start at the leaving time, as the run picks it
    spec.wind = WindSpec::Best;
    assert_eq!(drawn(&spec), only("field-1"));
    spec.wind = WindSpec::Hand {
        tws_kn: 10.0,
        from_deg: 0.0,
    };
    assert_eq!(drawn(&spec), NONE);
    spec.wind = WindSpec::None;
    assert_eq!(drawn(&spec), NONE);
}

#[test]
fn a_run_whose_wind_cannot_be_told_keeps_what_was_drawn() {
    let env = with_store(env_of(1), vec![gfs("field-1")]);
    let mut m = shown();
    m.chart_wind(&env);
    m.start_run(1);
    let spec: RunSpec = serde_json::from_str(&uniform_w_spec("")).unwrap();
    m.set_run_wind(Some(&spec), None);
    assert_eq!(m.chart_wind(&Env::bare(T0)), only("field-1"));
}

#[test]
fn every_page_asks_for_the_routes_wind_only() {
    let env = with_store(env_of(2), vec![gfs("field-1")]);
    let check = |m: &Model| assert!(mine(m, &env), "{:?}", ids(&m.drawn(&env)));
    check(&shown());
    let mut m = shown();
    m.act(&env, "details", UiAction::Press);
    check(&m);
    let mut m = shown();
    m.act(&env, "compare", UiAction::Press);
    check(&m);
    check(&Model::new());
    for page in ["leave", "boat", "wind", "limits"] {
        let mut m = Model::new();
        open(&mut m, &env, page);
        check(&m);
    }
    let mut m = Model::new();
    m.act(&env, "addStop", place(there(), None));
    check(&m);
    let mut m = Model::new();
    let miss = Miss {
        status: "no-way".into(),
        message: String::new(),
        detail: None,
        at: None,
    };
    m.finish(false, &[miss], false);
    check(&m);
    // and none of them without a route or a wind for the plan
    let bare = with_store(env_with(Boats::default(), vec![], None), Vec::new());
    let mut m = Model::new();
    assert!(!mine(&m, &bare));
    for page in ["leave", "boat", "wind", "limits"] {
        open(&mut m, &bare, page);
        assert!(!mine(&m, &bare), "{page}");
        m.act(&bare, "back", UiAction::Press);
    }
}

#[test]
fn a_chosen_wind_of_another_plan_does_not_change_a_routes() {
    let env = with_store(env_of(1), vec![ecmwf("other"), gfs("field-1")]);
    let mut m = Model::new();
    open(&mut m, &env, "wind");
    m.act(&env, "winds", UiAction::PickRow("hand".into()));
    assert_eq!(m.plan().wind, WindPick::Hand);
    assert_eq!(m.chart_wind(&env), only("field-1"));
}
