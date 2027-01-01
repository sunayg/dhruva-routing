// SPDX-License-Identifier: GPL-3.0-or-later
//! The block that offers a missing forecast, its page and the Wind page's
//! button (design marks-and-forecast §3).

use super::*;
use dhruva_plugin_sdk::dhruva::plugin::fields::Bbox;
use routing_plugin::forecast::{GetError, Offer, Phase, Refused};
use routing_plugin::job::BoatSpec;

/// The plugin's clock for the asks.
const W: i64 = 5_000_000;
const NONE_LINE: &str = "No wind forecast for this trip";

fn far() -> Pos {
    Pos {
        lat_deg: 50.0,
        lon_deg: 0.0,
    }
}

fn no_wind() -> Env {
    let mut env = ready_env();
    env.forecasts.clear();
    env
}

fn motor(mut env: Env) -> Env {
    env.boats
        .choose_spec(&MemFiles::new(), BoatSpec::Motor { cruise_kn: 6.0 })
        .unwrap();
    env
}

fn fc(id: &str, model: &str, run_h_ago: i64, ends_h: i64) -> ForecastInfo {
    ForecastInfo {
        model: model.into(),
        run_time_ms: T0 - run_h_ago * H,
        last_valid_ms: T0 + ends_h * H,
        ..forecast(id)
    }
}

fn offer(id: &str, title: &str, ends_h: i64) -> Offer {
    Offer {
        id: id.into(),
        title: title.into(),
        about: "2 days".into(),
        ends_ms: T0 + ends_h * H,
        size_bytes: 140_000,
        supplier: "Weather".into(),
    }
}

/// A model with a finish set.
fn going(env: &Env, to: Pos) -> Model {
    let mut m = Model::new();
    m.act(env, "to", place(to, None));
    m
}

/// What the glue does after a draw: asks if one is due. The ask's number.
fn sync(m: &mut Model, env: &Env, wall: i64, n: u64) -> bool {
    m.forecast_sync(env, wall);
    let due = m.forecast().pending();
    if due {
        m.forecast().asked(Ok(n), wall);
    }
    due
}

/// A model that has offers for `env`.
fn offered(env: &Env, to: Pos, list: Vec<Offer>) -> Model {
    let mut m = going(env, to);
    assert!(sync(&mut m, env, W, 1));
    m.forecast().offers(1, false, 0, list);
    m
}

fn two() -> Vec<Offer> {
    vec![offer("o1", "GFS", 48), offer("o2", "ECMWF", 96)]
}

fn downloading(env: &Env) -> Model {
    let mut m = offered(env, there(), two());
    m.act(env, "fcget", UiAction::Press);
    m.forecast().got(Ok(()));
    m
}

fn block_ids(n: &Node) -> Vec<String> {
    ids(n).into_iter().filter(|i| i.starts_with("fc")).collect()
}

fn lack_line(n: &Node) -> String {
    match &find(n, "fclack").expect("the block").kind {
        UiKind::Status(s) => s.text.clone(),
        UiKind::Rows(r) => {
            let row = &r.rows[0];
            format!("{} {}", row.title, detail(n, "fclack", &row.id))
        }
        other => panic!("{other:?}"),
    }
}

/// What stands at the right of a row.
fn size_of(n: &Node, id: &str, row: &str) -> String {
    match &row_of(n, id, row).value {
        Some(Cell::Text(t)) => t.clone(),
        other => panic!("{other:?}"),
    }
}

fn label(n: &Node, id: &str) -> String {
    button(n, id).label.clone()
}

#[test]
fn with_no_wind_the_block_says_so_and_offers_a_download() {
    let env = no_wind();
    let mut m = going(&env, there());
    // at once, before anything is answered
    let t = m.drawn(&env);
    assert_eq!(block_ids(&t), ["fclack", "fcbtns", "fcend"]);
    assert_eq!(lack_line(&t), NONE_LINE);
    assert_eq!(label(&t, "byhand"), "Set by hand");
    assert!(!has(&t, "fcget"));
    assert_eq!(off_of(&t, "find").as_deref(), Some("Needs wind"));
    assert!(
        list(&t, "settings").rows.iter().all(|r| r.id != "wind"),
        "the block says it"
    );
    assert!(sync(&mut m, &env, W, 1));
    m.forecast().offers(1, false, 0, two());
    let t = m.drawn(&env);
    assert_eq!(
        block_ids(&t),
        ["fclack", "fcbest", "fcget", "fcbtns", "fcend"]
    );
    assert_eq!(
        ids(&t)[..5],
        ["fclack", "fcbest", "fcget", "fcbtns", "fcend"]
    );
    let row = row_of(&t, "fcbest", "fcoffer");
    assert_eq!(row.title, "GFS");
    assert_eq!(
        detail(&t, "fcbest", "fcoffer"),
        format!("2 days, ends, <{}>", T0 + 48 * H)
    );
    assert_eq!(size_of(&t, "fcbest", "fcoffer"), "0.1 MB");
    assert_eq!(label(&t, "fcget"), "Download");
    assert_eq!(button(&t, "fcget").style, ButtonStyle::Primary);
    assert_eq!(label(&t, "byhand"), "Set by hand");
    assert_eq!(off_of(&t, "find").as_deref(), Some("Needs wind"));
}

#[test]
fn mobile_data_is_said_beside_the_size() {
    let env = no_wind();
    let mut m = going(&env, there());
    sync(&mut m, &env, W, 1);
    m.forecast().offers(1, true, 0, two());
    assert_eq!(
        size_of(&m.drawn(&env), "fcbest", "fcoffer"),
        "0.1 MB mobile data"
    );
}

#[test]
fn download_is_a_get_of_the_offer_shown_and_nothing_else_gets() {
    let env = no_wind();
    let mut m = going(&env, there());
    sync(&mut m, &env, W, 1);
    // nothing to get yet
    assert_eq!(m.act(&env, "fcget", UiAction::Press), Vec::new());
    m.forecast().offers(1, false, 0, two());
    let pressed = m.act(&env, "fcget", UiAction::Press);
    assert_eq!(pressed, vec![Effect::GetForecast(1, "o1".into())]);
}

#[test]
fn a_forecast_that_ends_before_leaving_says_so() {
    let mut env = no_wind();
    env.other_times = vec![fc("gfs", "GFS", 30, -6)];
    let m = going(&env, there());
    let t = m.drawn(&env);
    assert_eq!(
        lack_line(&t),
        format!("GFS ends <{}>, before you leave", T0 - 6 * H)
    );
    assert_eq!(off_of(&t, "find").as_deref(), Some("No wind at that time"));
    assert!(list(&t, "settings").rows.iter().any(|r| r.id == "wind"));
}

#[test]
fn a_forecast_that_ends_before_arrival_says_so_and_find_route_stays() {
    // 192 nm at 4 kn: two days
    let mut env = ready_env();
    env.forecasts = vec![fc("gfs", "GFS · NOAA", 3, 12)];
    let m = going(&env, far());
    let t = m.drawn(&env);
    assert_eq!(
        lack_line(&t),
        format!("GFS ends <{}>, before you arrive", T0 + 12 * H)
    );
    assert_eq!(off_of(&t, "find"), None);
    assert!(list(&t, "settings").rows.iter().any(|r| r.id == "wind"));
}

#[test]
fn a_place_outside_the_forecast_is_said() {
    let mut env = ready_env();
    let area = Bbox {
        south_deg: 49.0,
        west_deg: -6.0,
        north_deg: 51.0,
        east_deg: -4.0,
    };
    env.areas.insert("w1".into(), area);
    let m = going(&env, there());
    let t = m.drawn(&env);
    assert_eq!(lack_line(&t), "GFS 0.25° covers only part of this trip");
    assert_eq!(off_of(&t, "find"), None);
}

#[test]
fn a_wind_that_does_for_the_trip_shows_no_block_and_asks_nothing() {
    let env = ready_env();
    let mut m = going(&env, there());
    assert!(block_ids(&m.drawn(&env)).is_empty());
    assert!(!sync(&mut m, &env, W, 1));
    assert_eq!(m.forecast().phase(), &Phase::None);
}

#[test]
fn nothing_is_asked_without_a_start_and_a_finish() {
    let env = no_wind();
    let mut m = Model::new();
    assert!(!sync(&mut m, &env, W, 1));
    assert!(block_ids(&m.drawn(&env)).is_empty());
    let mut nowhere = no_wind();
    nowhere.boat_fix = None;
    let mut m = going(&nowhere, there());
    assert!(!sync(&mut m, &nowhere, W, 1));
    assert!(block_ids(&m.drawn(&nowhere)).is_empty());
}

#[test]
fn a_motor_boat_and_wind_by_hand_need_no_forecast() {
    let env = motor(no_wind());
    let mut m = going(&env, there());
    assert!(!sync(&mut m, &env, W, 1));
    assert!(block_ids(&m.drawn(&env)).is_empty());
    let env = no_wind();
    let mut m = going(&env, there());
    m.act(&env, "byhand", UiAction::Press);
    assert_eq!(m.plan().wind, routing_plugin::panel::WindPick::Hand);
    assert!(!sync(&mut m, &env, W, 1));
    let t = m.drawn(&env);
    assert!(block_ids(&t).is_empty());
    assert_eq!(off_of(&t, "find"), None);
}

#[test]
fn a_motor_boat_with_a_chosen_forecast_hears_when_it_ends_early() {
    let mut env = motor(ready_env());
    env.forecasts = vec![fc("gfs", "GFS", 3, 12)];
    let mut m = going(&env, far());
    // not chosen: it can go without
    assert!(block_ids(&m.drawn(&env)).is_empty());
    open(&mut m, &env, "wind");
    m.act(&env, "winds", UiAction::PickRow("field:gfs".into()));
    m.act(&env, "back", UiAction::Press);
    assert!(lack_line(&m.drawn(&env)).ends_with("before you arrive"));
}

#[test]
fn with_no_supplier_it_says_what_to_add() {
    let env = no_wind();
    let m = offered(&env, there(), Vec::new());
    let t = m.drawn(&env);
    assert_eq!(block_ids(&t), ["fclack", "fcline", "fcbtns", "fcend"]);
    assert!(
        all_texts(&t)
            .contains(&"Open a GRIB file, or add a weather plugin to download one.".into())
    );
    assert_eq!(label(&t, "byhand"), "Set by hand");
    assert!(!has(&t, "fcget") && !has(&t, "fcagain"));
}

#[test]
fn an_ask_that_is_refused_is_as_no_supplier() {
    let env = no_wind();
    let mut m = going(&env, there());
    m.forecast_sync(&env, W);
    m.forecast().asked(Err(Refused::Never), W);
    assert!(
        all_texts(&m.drawn(&env))
            .contains(&"Open a GRIB file, or add a weather plugin to download one.".into())
    );
}

#[test]
fn a_busy_supplier_is_said_with_try_again() {
    let env = no_wind();
    let mut m = going(&env, there());
    sync(&mut m, &env, W, 1);
    m.forecast().offers(1, false, 1, Vec::new());
    let t = m.drawn(&env);
    assert_eq!(
        status_text(&t, "fcline"),
        "The weather plugin is busy. Try again soon."
    );
    assert_eq!(label(&t, "fcagain"), "Try again");
    assert_eq!(label(&t, "byhand"), "Set by hand");
    m.act(&env, "fcagain", UiAction::Press);
    assert!(sync(&mut m, &env, W + 2_000, 2));
}

#[test]
fn a_get_refused_as_busy_says_so_under_the_offer() {
    let env = no_wind();
    let mut m = offered(&env, there(), two());
    m.forecast().got(Err(GetError::Busy));
    let t = m.drawn(&env);
    assert_eq!(
        block_ids(&t),
        ["fclack", "fcbest", "fcline", "fcget", "fcbtns", "fcend"]
    );
    assert_eq!(label(&t, "fcget"), "Try again");
}

#[test]
fn a_download_shows_how_far_and_can_be_cancelled() {
    let env = no_wind();
    let mut m = downloading(&env);
    let t = m.drawn(&env);
    assert_eq!(block_ids(&t), ["fclack", "fcbar", "fccancel", "fcend"]);
    match &find(&t, "fcbar").unwrap().kind {
        UiKind::Progress(p) => assert_eq!(
            (p.job, p.fraction, p.text.as_str()),
            (None, None, "Downloading GFS")
        ),
        other => panic!("{other:?}"),
    }
    m.forecast().progress(Some(0.25), "step 1 of 4");
    match &find(&m.drawn(&env), "fcbar").unwrap().kind {
        UiKind::Progress(p) => {
            assert_eq!((p.fraction, p.text.as_str()), (Some(0.25), "step 1 of 4"))
        }
        other => panic!("{other:?}"),
    }
    assert_eq!(label(&t, "fccancel"), "Cancel");
    assert_eq!(
        m.act(&env, "fccancel", UiAction::Press),
        vec![Effect::CancelForecast(1)]
    );
    m.forecast().stopped();
    assert_eq!(label(&m.drawn(&env), "fcget"), "Download");
}

#[test]
fn a_failed_download_shows_the_suppliers_line_once() {
    let env = no_wind();
    let mut m = downloading(&env);
    m.forecast().failed("No internet. Nothing was downloaded.");
    let t = m.drawn(&env);
    let all = all_texts(&t);
    let said = all.iter().filter(|s| s.contains("Nothing was")).count();
    assert_eq!(said, 1, "{all:?}");
    assert_eq!(
        status_text(&t, "fcline"),
        "No internet. Nothing was downloaded."
    );
    assert_eq!(label(&t, "fcget"), "Try again");
    assert_eq!(label(&t, "byhand"), "Set by hand");
    assert_eq!(
        m.act(&env, "fcget", UiAction::Press),
        vec![Effect::GetForecast(1, "o1".into())]
    );
}

#[test]
fn an_offer_that_ends_before_arrival_says_so() {
    let env = no_wind();
    let m = offered(&env, far(), vec![offer("o1", "GFS", 30)]);
    let t = m.drawn(&env);
    assert_eq!(
        detail(&t, "fcbest", "fcoffer"),
        format!("2 days, ends, <{}>, before you arrive", T0 + 30 * H)
    );
    assert_eq!(row_of(&t, "fcbest", "fcoffer").level, Level::Warning);
    // with nothing else to say of it, as the design words it
    let mut bare = offer("o1", "GFS", 30);
    bare.about = String::new();
    let m = offered(&env, far(), vec![bare]);
    assert_eq!(
        detail(&m.drawn(&env), "fcbest", "fcoffer"),
        format!("Ends, <{}>, before you arrive", T0 + 30 * H)
    );
}

#[test]
fn the_row_opens_the_other_offers_and_picking_one_returns() {
    let env = no_wind();
    let mut m = offered(&env, there(), two());
    m.act(&env, "fcbest", UiAction::PickRow("fcoffer".into()));
    let t = m.drawn(&env);
    assert_eq!(ids(&t), ["back", "from0", "offers0"]);
    assert_eq!(button(&t, "back").label, "‹ Forecast");
    assert!(all_texts(&t).contains(&"From the Weather plugin".into()));
    let l = list(&t, "offers0");
    assert_eq!(l.selected.as_deref(), Some("o1"));
    assert_eq!(l.rows[1].title, "ECMWF");
    assert_eq!(size_of(&t, "offers0", "o2"), "0.1 MB");
    m.act(&env, "offers0", UiAction::PickRow("o2".into()));
    let t = m.drawn(&env);
    assert_eq!(row_of(&t, "fcbest", "fcoffer").title, "ECMWF");
    assert_eq!(
        m.act(&env, "fcget", UiAction::Press),
        vec![Effect::GetForecast(1, "o2".into())]
    );
}

#[test]
fn two_suppliers_are_each_named() {
    let env = no_wind();
    let mut other = offer("o9", "ICON", 96);
    other.supplier = "Grib mail".into();
    let mut m = offered(&env, there(), vec![other, offer("o1", "GFS", 48)]);
    m.act(&env, "fcbest", UiAction::PickRow("fcoffer".into()));
    let t = m.drawn(&env);
    assert_eq!(ids(&t), ["back", "from0", "offers0", "from1", "offers1"]);
    assert!(all_texts(&t).contains(&"From the Grib mail plugin".into()));
}

#[test]
fn the_wind_page_has_get_forecast_when_no_forecast_does() {
    // one that does: no button
    let env = ready_env();
    let mut m = going(&env, there());
    open(&mut m, &env, "wind");
    assert!(!has(&m.drawn(&env), "getfc"));
    // set by hand with none: the button, the offers, and then the block
    let env = no_wind();
    let mut m = going(&env, there());
    m.act(&env, "byhand", UiAction::Press);
    open(&mut m, &env, "wind");
    assert_eq!(label(&m.drawn(&env), "getfc"), "Get forecast");
    m.act(&env, "getfc", UiAction::Press);
    assert!(sync(&mut m, &env, W, 1));
    let t = m.drawn(&env);
    assert_eq!(button(&t, "back").label, "‹ Forecast");
    assert_eq!(lack_line(&t), NONE_LINE);
    m.forecast().offers(1, false, 0, two());
    m.act(&env, "offers0", UiAction::PickRow("o1".into()));
    let t = m.drawn(&env);
    assert_eq!(label(&t, "fcget"), "Download");
    assert_eq!(m.plan().wind, routing_plugin::panel::WindPick::Auto);
}

#[test]
fn looking_at_the_offers_and_going_back_changes_nothing() {
    let env = no_wind();
    let mut m = going(&env, there());
    m.act(&env, "byhand", UiAction::Press);
    open(&mut m, &env, "wind");
    m.act(&env, "getfc", UiAction::Press);
    m.act(&env, "back", UiAction::Press);
    assert_eq!(m.plan().wind, routing_plugin::panel::WindPick::Hand);
    assert!(block_ids(&m.drawn(&env)).is_empty());
}

#[test]
fn a_motor_boat_can_get_one_from_the_wind_page() {
    let env = motor(no_wind());
    let mut m = going(&env, there());
    open(&mut m, &env, "wind");
    m.act(&env, "getfc", UiAction::Press);
    assert!(sync(&mut m, &env, W, 1));
    m.forecast().offers(1, false, 0, two());
    m.act(&env, "offers0", UiAction::PickRow("o1".into()));
    assert_eq!(label(&m.drawn(&env), "fcget"), "Download");
}

#[test]
fn after_a_download_a_wind_that_does_the_trip_is_used() {
    // a newer run that ends too soon, and the one downloaded
    let mut env = ready_env();
    env.forecasts = vec![fc("short", "GFS", 1, 12)];
    let mut m = offered(&env, far(), two());
    m.act(&env, "fcget", UiAction::Press);
    m.forecast().got(Ok(()));
    m.forecast_done();
    // done comes before the field is listed: still said, and asked again
    assert!(sync(&mut m, &env, W + 2_000, 2));
    assert!(lack_line(&m.drawn(&env)).ends_with("before you arrive"));
    // now it is there, an older run
    env.forecasts.push(fc("long", "ECMWF", 9, 96));
    m.forecast_sync(&env, W + 4_000);
    assert!(block_ids(&m.drawn(&env)).is_empty());
    assert_eq!(request_wind(&m, &env), WindSpec::Field("long".into()));
}

fn request_wind(m: &Model, env: &Env) -> WindSpec {
    match request_compute(m.plan(), env) {
        ComputeRequest::Ready(spec) => spec.wind,
        other => panic!("{other:?}"),
    }
}

#[test]
fn of_two_that_do_the_trip_the_newer_run_is_used() {
    let mut env = ready_env();
    env.forecasts = vec![fc("short", "GFS", 1, 12)];
    let mut m = offered(&env, far(), two());
    m.act(&env, "fcget", UiAction::Press);
    m.forecast().got(Ok(()));
    env.forecasts = vec![
        fc("short", "GFS", 1, 12),
        fc("new", "ECMWF", 3, 96),
        fc("old", "ICON", 30, 200),
    ];
    m.forecast_done();
    m.forecast_sync(&env, W + 2_000);
    assert_eq!(request_wind(&m, &env), WindSpec::Field("new".into()));
}

#[test]
fn after_a_download_the_newest_stays_the_pick_when_it_does() {
    let mut env = no_wind();
    let mut m = downloading(&env);
    env.forecasts = vec![fc("new", "GFS", 1, 96), fc("old", "ICON", 9, 120)];
    m.forecast_done();
    m.forecast_sync(&env, W + 2_000);
    assert_eq!(m.plan().wind, routing_plugin::panel::WindPick::Auto);
    assert!(block_ids(&m.drawn(&env)).is_empty());
}

#[test]
fn what_is_asked_for() {
    let mut env = no_wind();
    let mut m = going(&env, far());
    let w = m.forecast_want(&env).unwrap();
    assert_eq!(w.from_ms, T0);
    // 192 nm at 4 kn is two days, and half as much again
    assert!(
        (w.to_ms - (T0 + 72 * H)).abs() < H,
        "{}",
        (w.to_ms - T0) / H
    );
    assert!(w.area.south < 50.0 && w.area.west < -5.0 && w.area.east > 0.0);
    assert!(!w.waves && !w.currents);
    env.limits.waves = true;
    env.limits.currents = true;
    let w = m.forecast_want(&env).unwrap();
    assert!(w.waves && w.currents);
    env.has_waves = true;
    env.has_currents = true;
    let w = m.forecast_want(&env).unwrap();
    assert!(!w.waves && !w.currents);
    // a later leaving time
    m.act(&env, "settings", UiAction::PickRow("leave".into()));
    m.act(&env, "when", UiAction::SetDateTime(T0 + 30 * H));
    m.act(&env, "back", UiAction::Press);
    assert_eq!(m.forecast_want(&env).unwrap().from_ms, T0 + 30 * H);
}

#[test]
fn a_real_change_asks_again_and_a_drifting_boat_does_not() {
    let mut env = no_wind();
    let mut m = going(&env, there());
    assert!(sync(&mut m, &env, W, 1));
    env.boat_fix = Some(Pos {
        lat_deg: 50.001,
        lon_deg: -5.001,
    });
    env.now_ms += 60_000;
    assert!(!sync(&mut m, &env, W + 60_000, 2));
    m.act(&env, "to", place(far(), None));
    assert!(sync(&mut m, &env, W + 61_000, 2));
    // nothing is asked while another page shows
    m.act(&env, "to", place(there(), None));
    open(&mut m, &env, "boat");
    assert!(!sync(&mut m, &env, W + 70_000, 3));
}

#[test]
fn odd_text_from_a_supplier_keeps_the_page_within_its_limits() {
    let env = no_wind();
    let long = "x\n".repeat(5_000);
    let odd: Vec<Offer> = (0..40)
        .map(|i| Offer {
            id: format!("o{i}{long}"),
            title: format!("{i}{long}"),
            about: long.clone(),
            ends_ms: 253_402_300_799_999,
            size_bytes: u64::MAX,
            supplier: long.clone(),
        })
        .collect();
    let mut m = offered(&env, there(), odd);
    m.drawn(&env);
    m.act(&env, "fcbest", UiAction::PickRow("fcoffer".into()));
    m.drawn(&env);
    m.act(&env, "back", UiAction::Press);
    m.act(&env, "fcget", UiAction::Press);
    m.forecast().got(Ok(()));
    m.forecast().progress(Some(7.0), &long);
    m.drawn(&env);
    m.forecast().failed(&long);
    m.drawn(&env);
}
