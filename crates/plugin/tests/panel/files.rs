// SPDX-License-Identifier: GPL-3.0-or-later
//! Opened GRIB files on the panel (GRIB files design §2): Open file, what
//! came of it, the files' names and the Your files page.

use super::*;
use dhruva_plugin_sdk::dhruva::plugin::fields::Bbox;
use routing_plugin::forecast::Offer;
use routing_plugin::open_file::{Done, Kept, Outcome};
use routing_plugin::opened::Refused;
use routing_plugin::panel::{WindPick, fit};
use routing_plugin::share_files::{ME, NotShared};

const LONG: &str = "gfs-rhode-island.grb2";
const AROUND: [f64; 4] = [45.0, -10.0, 55.0, 5.0];
const ELSEWHERE: [f64; 4] = [30.0, -30.0, 35.0, -20.0];

fn kept(id: &str, name: &str, model: Option<&str>) -> Kept {
    Kept {
        id: id.into(),
        name: name.into(),
        model: model.map(str::to_string),
        wind: true,
        waves: true,
        currents: false,
        ends_ms: T0 + 40 * H,
        areas: vec![AROUND],
        out: None,
    }
}

/// The wind field of an opened file, as the field store lists it.
fn of_file(k: &Kept) -> ForecastInfo {
    ForecastInfo {
        field_id: format!("fld-{}", k.id),
        publisher: ME.into(),
        dataset: k.id.clone(),
        model: k.model.clone().unwrap_or_else(|| k.name.clone()),
        run_time_ms: T0 - 5 * H,
        last_valid_ms: k.ends_ms,
    }
}

/// A boat and a fix, and these files, all of them around the boat.
fn with_files(files: Vec<Kept>) -> Env {
    let mut env = ready_env();
    env.forecasts = files.iter().filter(|k| k.wind).map(of_file).collect();
    env.file_fields = env
        .forecasts
        .iter()
        .map(|f| (f.field_id.clone(), f.dataset.clone()))
        .collect();
    env.opened = files;
    env
}

fn no_wind() -> Env {
    with_files(Vec::new())
}

fn going(env: &Env) -> Model {
    let mut m = Model::new();
    set_to(&mut m, env);
    m
}

fn offers(m: &mut Model, env: &Env, list: Vec<Offer>) {
    m.forecast_sync(env, 5_000_000);
    m.forecast().asked(Ok(1), 5_000_000);
    m.forecast().offers(1, false, 0, list);
}

fn press(m: &mut Model, env: &Env, id: &str) -> Vec<Effect> {
    m.act(env, id, UiAction::Press)
}

fn pick(m: &mut Model, env: &Env, id: &str, row: &str) {
    m.act(env, id, UiAction::PickRow(row.into()));
}

fn opened(id: &str, name: &str) -> Done {
    Done {
        id: id.into(),
        name: name.into(),
        unread: None,
        wind: true,
        waves: false,
        currents: false,
        ends_ms: T0 + 40 * H,
        away: false,
        not_shared: None,
    }
}

fn on_wind_page(env: &Env) -> Model {
    let mut m = going(env);
    open(&mut m, env, "wind");
    m
}

fn on_files_page(env: &Env) -> Model {
    let mut m = on_wind_page(env);
    pick(&mut m, env, "files", "files");
    m
}

#[test]
fn with_no_offers_open_file_is_the_main_button_beside_set_by_hand() {
    let env = no_wind();
    let mut m = going(&env);
    // while it is asked, no button changes its weight under a finger
    let t = m.drawn(&env);
    assert_eq!(button(&t, "openfile").style, ButtonStyle::Normal);
    offers(&mut m, &env, Vec::new());
    let t = m.drawn(&env);
    let b = button(&t, "openfile");
    assert_eq!(b.label, "Open file");
    assert_eq!(b.style, ButtonStyle::Primary);
    assert_eq!(ids(find(&t, "fcbtns").unwrap()), ["openfile", "byhand"]);
    let said = all_texts(&t).join("\n");
    assert!(
        said.contains("Open a GRIB file, or add a weather plugin to download one."),
        "{said}"
    );
    assert_eq!(press(&mut m, &env, "openfile"), [Effect::OpenFile]);
}

#[test]
fn with_offers_download_stays_main_and_open_file_comes_under_it() {
    let env = no_wind();
    let mut m = going(&env);
    let list = vec![Offer {
        id: "o1".into(),
        title: "GFS".into(),
        about: "2 days".into(),
        ends_ms: T0 + 60 * H,
        size_bytes: 100_000,
        supplier: "Weather".into(),
    }];
    offers(&mut m, &env, list);
    let t = m.drawn(&env);
    assert_eq!(button(&t, "fcget").style, ButtonStyle::Primary);
    assert_eq!(button(&t, "openfile").style, ButtonStyle::Normal);
    assert_eq!(ids(find(&t, "fcbtns").unwrap()), ["openfile", "byhand"]);
    let order = ids(&t);
    let at = |id: &str| order.iter().position(|x| x == id).unwrap();
    assert!(at("fcget") < at("fcbtns"), "{order:?}");
}

#[test]
fn the_wind_page_always_has_open_file() {
    let env = ready_env();
    let mut m = on_wind_page(&env);
    let t = m.drawn(&env);
    assert_eq!(button(&t, "openfile").style, ButtonStyle::Normal);
    assert!(!has(&t, "files"), "no files yet");
    assert_eq!(press(&mut m, &env, "openfile"), [Effect::OpenFile]);
    // with no wind at all it is the main button
    let env = no_wind();
    let t = on_wind_page(&env).drawn(&env);
    assert_eq!(button(&t, "openfile").style, ButtonStyle::Primary);
}

#[test]
fn while_a_file_opens_its_progress_is_where_the_press_was() {
    let env = no_wind();
    let mut m = going(&env);
    press(&mut m, &env, "openfile");
    m.open_started(7);
    m.open_report(Some(0.5), "Reading the forecast");
    let t = m.drawn(&env);
    match &find(&t, "opening").unwrap().kind {
        // the job's id: Cancel is the host's
        UiKind::Progress(p) => {
            assert_eq!((p.job, p.fraction), (Some(7), Some(0.5)));
            assert_eq!(p.text, "Reading the forecast");
        }
        other => panic!("{other:?}"),
    }
    assert!(!has(&t, "openfile"));
    assert_eq!(
        off_of(&t, "find").as_deref(),
        Some("A file is being opened")
    );
    let env = ready_env();
    let mut m = on_wind_page(&env);
    press(&mut m, &env, "openfile");
    m.open_started(8);
    let t = m.drawn(&env);
    assert!(has(&t, "opening") && !has(&t, "openfile"));
}

#[test]
fn what_came_of_it_stands_there_until_the_next_press() {
    let env = no_wind();
    let mut m = going(&env);
    press(&mut m, &env, "openfile");
    m.open_ended(Outcome::Refused {
        name: "damaged.grb2".into(),
        why: Refused::Damaged,
    });
    let t = m.drawn(&env);
    assert_eq!(
        status_text(&t, "opened0"),
        "damaged.grb2 is damaged, or not a GRIB file. Not opened."
    );
    // not on another page
    open(&mut m, &env, "boat");
    assert!(!has(&m.drawn(&env), "opened0"));

    // a time is a cell of its own, with no stray comma or full stop
    let env = ready_env();
    let mut m = on_wind_page(&env);
    press(&mut m, &env, "openfile");
    m.open_ended(Outcome::Refused {
        name: "last-week.grb2".into(),
        why: Refused::Ended(T0 - H),
    });
    let t = m.drawn(&env);
    let row = row_of(&t, "opened0", "opened0");
    assert_eq!(row.title, "last-week.grb2 ended");
    assert_eq!(
        detail(&t, "opened0", "opened0"),
        format!("<{}>, Not opened.", T0 - H)
    );
    pick(&mut m, &env, "winds", "hand");
    assert!(!has(&m.drawn(&env), "opened0"));
}

#[test]
fn a_file_with_only_waves_is_said_on_the_plan() {
    let env = no_wind();
    let mut m = going(&env);
    press(&mut m, &env, "openfile");
    let mut d = opened("file-w", "waves.grb2");
    (d.wind, d.waves) = (false, true);
    m.open_ended(Outcome::Opened(d));
    assert_eq!(
        status_text(&m.drawn(&env), "opened0"),
        "waves.grb2 has only waves. Open one with wind too."
    );
}

#[test]
fn the_plan_and_the_list_name_the_model_and_the_file() {
    let named = kept("file-a", LONG, Some("NCEP GFS · public domain"));
    let bare = kept("file-b", "biscay.grb2", None);
    let mut env = with_files(vec![named.clone(), bare]);
    env.forecasts.push(forecast("w1"));
    let mut m = going(&env);
    let t = m.drawn(&env);
    let age = T0 - 5 * H;
    let end = T0 + 40 * H;
    assert_eq!(
        detail(&t, "settings", "wind"),
        format!("GFS, {LONG}, <age {age}>, ends, <{end}>")
    );
    open(&mut m, &env, "wind");
    let t = m.drawn(&env);
    let list = list(&t, "winds");
    let titles: Vec<&str> = list.rows.iter().map(|r| r.title.as_str()).collect();
    // another's forecast is as before
    assert_eq!(
        titles,
        ["GFS", "biscay.grb2", "GFS 0.25° 21Z", "Set by hand"]
    );
    assert_eq!(
        detail(&t, "winds", "field:fld-file-b"),
        format!("<age {age}>, ends, <{end}>")
    );
    assert_eq!(row_of(&t, "files", "files").title, "Your files");
    assert_eq!(detail(&t, "files", "files"), "2 files opened here");
}

#[test]
fn two_files_of_one_run_are_both_listed_and_picked() {
    let env = with_files(vec![
        kept("file-a", "a.grb2", Some("GFS")),
        kept("file-b", "b.grb2", Some("GFS")),
    ]);
    let mut env = env;
    let area = Bbox {
        south_deg: 45.0,
        west_deg: -10.0,
        north_deg: 55.0,
        east_deg: 5.0,
    };
    env.areas = env
        .forecasts
        .iter()
        .map(|f| (f.field_id.clone(), area))
        .collect();
    let mut m = on_wind_page(&env);
    let t = m.drawn(&env);
    assert_eq!(list(&t, "winds").rows.len(), 3, "both, and by hand");
    pick(&mut m, &env, "winds", "field:fld-file-b");
    assert_eq!(m.plan().wind, WindPick::Field("fld-file-b".into()));
}

#[test]
fn a_chosen_file_that_ends_early_or_is_elsewhere_is_named_in_the_warning() {
    let mut early = kept("file-a", "gfs-tonight.grb2", Some("GFS"));
    early.ends_ms = T0 + 2 * H;
    let env = with_files(vec![early]);
    let mut m = Model::new();
    m.act(
        &env,
        "to",
        place(
            Pos {
                lat_deg: 50.0,
                lon_deg: 0.0,
            },
            None,
        ),
    );
    let t = m.drawn(&env);
    let row = row_of(&t, "fclack", "fcends");
    assert_eq!(row.title, "gfs-tonight.grb2 ends");
    assert_eq!(
        detail(&t, "fclack", "fcends"),
        format!("<{}>, before you arrive", T0 + 2 * H)
    );
    open(&mut m, &env, "wind");
    let said = detail(&m.drawn(&env), "winds", "field:fld-file-a");
    assert!(said.ends_with("Before you arrive"), "{said}");

    // chosen, then From moved off it
    let mut far = kept("file-a", "biscay.grb2", Some("GFS"));
    let env = with_files(vec![far.clone()]);
    let mut m = going(&env);
    m.use_wind(&of_file(&far));
    far.areas = vec![ELSEWHERE];
    let mut env = with_files(vec![far.clone()]);
    env.forecasts.clear();
    let t = m.drawn(&env);
    assert_eq!(
        status_text(&t, "fclack"),
        "biscay.grb2 does not cover your start"
    );
    assert!(detail(&t, "settings", "wind").starts_with("GFS, biscay.grb2"));
    assert_eq!(off_of(&t, "find").as_deref(), Some("Needs wind"));
    open(&mut m, &env, "wind");
    let t = m.drawn(&env);
    assert_eq!(
        status_text(&t, "gone"),
        "biscay.grb2 does not cover your start"
    );
}

#[test]
fn the_files_page_lists_each_file_with_remove() {
    let a = kept("file-a", "a.grb2", Some("GFS"));
    let mut b = kept("file-b", "waves.grb2", None);
    (b.wind, b.out) = (false, Some(NotShared::NoRoom));
    let mut c = kept("file-c", "biscay.grb2", None);
    (c.waves, c.areas) = (false, vec![ELSEWHERE]);
    let mut env = with_files(vec![a.clone(), b, c]);
    env.forecasts.retain(|f| f.dataset == "file-a");
    let mut m = on_files_page(&env);
    let t = m.drawn(&env);
    let end = T0 + 40 * H;
    assert_eq!(row_of(&t, "file:file-a", "file-a").title, "a.grb2");
    assert_eq!(
        detail(&t, "file:file-a", "file-a"),
        format!("Wind and waves, ends, <{end}>")
    );
    assert_eq!(
        detail(&t, "file:file-b", "file-b"),
        format!("Waves, ends, <{end}>, Not in use: no room. Remove another file.")
    );
    assert_eq!(row_of(&t, "file:file-b", "file-b").level, Level::Warning);
    assert_eq!(
        detail(&t, "file:file-c", "file-c"),
        format!("Wind, ends, <{end}>, Does not cover your start")
    );
    assert_eq!(button(&t, "del:file-a").label, "Remove");
    assert_eq!(button(&t, "openfile").label, "Open file");
    assert_eq!(
        press(&mut m, &env, "del:file-a"),
        [Effect::RemoveFile("file-a".into())]
    );
    // still the files, and back is the Wind page
    let t = m.drawn(&env);
    assert!(has(&t, "file:file-b"));
    press(&mut m, &env, "back");
    assert!(has(&m.drawn(&env), "winds"));
}

#[test]
fn removing_the_plans_file_goes_back_to_the_automatic_rule() {
    let a = kept("file-a", "a.grb2", Some("GFS"));
    let env = with_files(vec![a.clone()]);
    let mut m = on_files_page(&env);
    m.use_wind(&of_file(&a));
    press(&mut m, &env, "del:file-a");
    assert_eq!(m.plan().wind, WindPick::Auto);
    assert_eq!(m.wanted_file(), None);
    // nothing left
    let env = no_wind();
    let t = m.drawn(&env);
    assert!(all_texts(&t).iter().any(|s| s == "No files opened"));
    // a press that crosses with the removal does nothing
    assert!(press(&mut m, &env, "del:file-a").is_empty());
}

#[test]
fn a_route_names_the_model_and_the_file() {
    let mut env = result::env_of(1);
    let mut f = env.routes.all()[0].clone();
    f.summary.wind.publisher = ME.into();
    f.summary.wind.model = "NCEP GFS".into();
    f.wind = "NCEP GFS".into();
    f.wind_file = Some(LONG.into());
    env.routes = Routes::default();
    env.routes.add(f).unwrap();
    let t = result::shown().drawn(&env);
    match &row_of(&t, "wind", "used").value {
        Some(Cell::Text(v)) => assert_eq!(v, "NCEP GFS"),
        other => panic!("{:?}", other.is_some()),
    }
    assert!(detail(&t, "wind", "used").starts_with(&format!("{LONG}, ")));
}

/// Names no row can be broken by: long, with no space, and right to left.
fn awkward() -> Vec<String> {
    let long = format!("{}.grb2", "x".repeat(195));
    let rtl = format!("{}.grb2", "\u{645}\u{644}\u{641}".repeat(65));
    vec![long, rtl]
}

#[test]
fn every_new_state_keeps_within_the_hosts_limits() {
    let mut files: Vec<Kept> = (0..20)
        .map(|i| kept(&format!("file-{i}"), &awkward()[i % 2], None))
        .collect();
    for (i, k) in files.iter_mut().enumerate() {
        k.out = Some(NotShared::NoRoom);
        k.areas = vec![ELSEWHERE];
        k.currents = true;
        k.ends_ms = T0 + (i as i64 % 2 + 1) * H;
        if i % 3 == 0 {
            k.model = Some(awkward()[i % 2].clone());
        }
    }
    let env = with_files(files.clone());
    // `drawn` asserts the limits before anything is cut
    let check = |m: &Model| {
        m.drawn(&env);
        assert_eq!(bounds::over_limits(&fit(m.tree(&env))), None);
    };
    check(&going(&env));
    check(&on_wind_page(&env));
    check(&on_files_page(&env));
    for name in awkward() {
        let refusals = [
            Refused::TooBig,
            Refused::TooMuch,
            Refused::Damaged,
            Refused::Unread,
            Refused::NothingUseful,
            Refused::Ended(T0 - H),
            Refused::NoRoom,
            Refused::DeviceFull,
            Refused::NotSaved,
        ];
        let mut outcomes: Vec<Outcome> = refusals
            .into_iter()
            .map(|why| Outcome::Refused {
                name: name.clone(),
                why,
            })
            .collect();
        let mut d = opened("file-0", &name);
        (d.wind, d.waves, d.currents, d.unread) = (false, true, true, Some((3, 40)));
        outcomes.push(Outcome::Opened(d));
        outcomes.push(Outcome::NoPicker);
        for o in outcomes {
            let mut m = on_wind_page(&env);
            press(&mut m, &env, "openfile");
            m.open_ended(o);
            check(&m);
        }
        let mut m = on_wind_page(&env);
        press(&mut m, &env, "openfile");
        m.open_started(1);
        m.open_report(None, &format!("Opening {name}"));
        check(&m);
        // chosen and elsewhere
        let mut m = going(&env);
        m.use_wind(&of_file(&files[0]));
        let mut gone = env.clone();
        gone.forecasts.clear();
        m.drawn(&gone);
    }
}

/// Another file of the same model and run is not the one a route used.
#[test]
fn a_route_of_a_removed_file_is_not_run_with_another() {
    let mut other = kept("file-b", "b.grb2", Some("NCEP GFS"));
    other.ends_ms = T0 + 40 * H;
    let mut env = result::env_of(1);
    let mut f = env.routes.all()[0].clone();
    let w = of_file(&other);
    f.summary.wind.publisher = ME.into();
    f.summary.wind.model = w.model.clone();
    f.summary.wind.dataset = "file-a".into();
    f.wind_run_ms = Some(w.run_time_ms);
    f.wind_file = Some("a.grb2".into());
    env.routes = Routes::default();
    env.routes.add(f).unwrap();
    env.forecasts = vec![w];
    env.route_winds = env.forecasts.clone();
    env.opened = vec![other];
    let mut m = result::shown();
    pick(&mut m, &env, "more", "compare");
    assert_eq!(status_text(&m.drawn(&env), "gone"), "Forecast gone");
}

#[test]
fn a_file_the_store_has_not_got_is_not_in_use() {
    let end = T0 + 40 * H;
    let no_room = "Not in use: no room. Remove another file.";
    for (out, others, said) in [
        (NotShared::Refused, true, "Not in use"),
        (NotShared::NotAllowed, true, "Not in use"),
        (NotShared::DiskFull, true, no_room),
        // there is no other file to remove
        (NotShared::DiskFull, false, "Not in use"),
        (NotShared::NoRoom, false, "Not in use"),
    ] {
        let mut a = kept("file-a", "a.grb2", Some("GFS"));
        a.out = Some(out);
        let mut files = vec![a];
        if others {
            files.push(kept("file-b", "b.grb2", None));
        }
        let env = with_files(files);
        let m = on_files_page(&env);
        let t = m.drawn(&env);
        assert_eq!(
            detail(&t, "file:file-a", "file-a"),
            format!("Wind and waves, ends, <{end}>, {said}"),
            "{out:?} {others}"
        );
        assert_eq!(row_of(&t, "file:file-a", "file-a").level, Level::Warning);
    }
}

/// Presses Open file on a page and lets the job end so.
fn after_opening(from: fn(&Env) -> Model, env: &Env, outcome: Outcome) -> Node {
    let mut m = from(env);
    press(&mut m, env, "openfile");
    m.open_started(7);
    m.open_ended(outcome);
    m.drawn(env)
}

/// The words of the lines the last Open file left on the page.
fn lines(t: &Node) -> Vec<String> {
    match find(t, "opened0").map(|n| &n.kind) {
        Some(UiKind::Status(s)) => vec![s.text.clone()],
        _ => Vec::new(),
    }
}

#[test]
fn a_file_with_wind_goes_to_the_plan_with_what_there_is_to_say() {
    let env = with_files(vec![kept("file-a", "a.grb2", Some("GFS"))]);
    let mut unread = opened("file-a", "a.grb2");
    unread.unread = Some((3, 40));
    let mut away = opened("file-a", "a.grb2");
    away.away = true;
    for from in [on_wind_page, on_files_page] {
        for (done, said) in [
            (opened("file-a", "a.grb2"), None),
            (
                unread.clone(),
                Some("3 of 40 parts of a.grb2 can't be read."),
            ),
            (away.clone(), Some("a.grb2 does not cover your start")),
        ] {
            for env in [&env, &no_wind()] {
                let t = after_opening(from, env, Outcome::Opened(done.clone()));
                assert!(find(&t, "settings").is_some(), "on the plan");
                assert_eq!(lines(&t), Vec::from_iter(said.map(str::to_string)));
            }
        }
    }
}

#[test]
fn a_refused_file_or_one_without_wind_stays_on_the_page() {
    let env = with_files(vec![kept("file-a", "a.grb2", Some("GFS"))]);
    let refused = Outcome::Refused {
        name: "x.grb2".into(),
        why: Refused::Damaged,
    };
    let mut waves = opened("file-w", "w.grb2");
    waves.wind = false;
    for from in [on_wind_page, on_files_page] {
        for outcome in [
            refused.clone(),
            Outcome::Cancelled,
            Outcome::Opened(waves.clone()),
        ] {
            let t = after_opening(from, &env, outcome);
            assert!(find(&t, "settings").is_none(), "not on the plan");
        }
    }
}

#[test]
fn a_model_named_with_its_centre_alone_has_no_source_line() {
    let named = kept("file-a", "gfs.grb2", Some("NCEP GFS"));
    let env = with_files(vec![named]);
    let mut m = going(&env);
    open(&mut m, &env, "wind");
    let t = m.drawn(&env);
    let texts = all_texts(&t);
    assert!(!texts.iter().any(|x| x.contains("NCEP")), "{texts:?}");
}

#[test]
fn a_gone_choice_does_not_hide_that_another_file_does_the_trip() {
    let (a, b) = (
        kept("file-a", "a.grb2", None),
        kept("file-b", "b.grb2", None),
    );
    let mut env = with_files(vec![a, b]);
    let mut m = going(&env);
    open(&mut m, &env, "wind");
    pick(&mut m, &env, "winds", "field:fld-file-a");
    press(&mut m, &env, "back");
    assert!(find(&m.drawn(&env), "fclack").is_none());
    env = with_files(vec![kept("file-b", "b.grb2", None)]);
    let t = m.drawn(&env);
    assert!(find(&t, "fclack").is_none(), "{:?}", all_texts(&t));
    assert_eq!(detail(&t, "settings", "wind"), "Forecast gone");
    // with no other, it is asked for as before
    env = with_files(vec![]);
    let t = m.drawn(&env);
    assert_eq!(status_text(&t, "fclack"), "No wind forecast for this trip");
}

#[test]
fn get_forecast_shows_only_where_somebody_may_have_one() {
    let env = no_wind();
    let mut m = going(&env);
    open(&mut m, &env, "wind");
    m.forecast_sync(&env, 5_000_000);
    assert!(!has(&m.drawn(&env), "getfc"), "not known yet");
    offers(&mut m, &env, Vec::new());
    assert!(!has(&m.drawn(&env), "getfc"), "nobody has one");
    // a weather plugin may have been added since: the page asks anew
    press(&mut m, &env, "back");
    open(&mut m, &env, "wind");
    m.forecast_sync(&env, 5_000_001);
    assert!(m.forecast().pending());
    m.forecast().asked(Ok(2), 5_000_001);
    // one that did not answer may have one
    m.forecast().offers(2, false, 1, Vec::new());
    assert!(has(&m.drawn(&env), "getfc"));
}

#[test]
fn with_wind_by_hand_the_wind_page_asks_too() {
    let env = no_wind();
    let mut m = going(&env);
    open(&mut m, &env, "wind");
    pick(&mut m, &env, "winds", "hand");
    offers(&mut m, &env, Vec::new());
    assert!(!has(&m.drawn(&env), "getfc"));
    press(&mut m, &env, "back");
    open(&mut m, &env, "wind");
    m.forecast_sync(&env, 5_000_001);
    assert!(m.forecast().pending());
}
