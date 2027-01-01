// SPDX-License-Identifier: GPL-3.0-or-later
//! The plan page.

use super::*;

fn why(m: &Model, env: &Env) -> Option<String> {
    let off = off_of(&m.drawn(env), "find");
    assert_eq!(off, m.why_off(env), "the button says why it is off");
    off
}

#[test]
fn the_plan_is_one_list_from_top_to_bottom() {
    let env = ready_env();
    let mut m = Model::new();
    let t = m.drawn(&env);
    assert_eq!(ids(&t), ["from", "to", "line", "settings", "find"]);
    set_to(&mut m, &env);
    let t = m.drawn(&env);
    assert_eq!(
        ids(&t),
        ["from", "to", "addStop", "line", "settings", "find"]
    );
    let rows: Vec<_> = list(&t, "settings")
        .rows
        .iter()
        .map(|r| (r.id.as_str(), r.title.as_str()))
        .collect();
    assert_eq!(
        rows,
        [
            ("leave", "Leave"),
            ("boat", "Boat"),
            ("wind", "Wind"),
            ("limits", "Limits")
        ]
    );
    assert_eq!(detail(&t, "settings", "leave"), "Now");
    assert_eq!(detail(&t, "settings", "boat"), "cruiser.pol");
    assert!(detail(&t, "settings", "wind").starts_with("GFS 0.25° 21Z, "));
    assert_eq!(
        detail(&t, "settings", "limits"),
        "0.1 nm off land, your chart's safety depth"
    );
    assert_eq!(button(&t, "find").label, "Find route");
}

#[test]
fn from_is_the_boat_until_another_place_is_set() {
    let env = ready_env();
    let mut m = Model::new();
    let from = |t: &Node| match &find(t, "from").unwrap().kind {
        UiKind::Position(p) => (p.label.clone(), p.at.map(|a| a.lat_deg), p.name.clone()),
        other => panic!("{other:?}"),
    };
    let t = m.drawn(&env);
    assert_eq!(
        from(&t),
        ("From".into(), Some(50.0), Some("The boat".into()))
    );
    assert!(!has(&t, "useboat"));
    m.act(&env, "from", named(51.0, -2.0, Some("Falmouth")));
    let t = m.drawn(&env);
    assert_eq!(
        from(&t),
        ("From".into(), Some(51.0), Some("Falmouth".into()))
    );
    assert_eq!(button(&t, "useboat").label, "The boat");
    m.act(&env, "useboat", UiAction::Press);
    assert_eq!(from(&m.drawn(&env)).1, Some(50.0));
}

#[test]
fn route_here_fills_to_clears_the_stops_and_shows_the_plan() {
    let env = ready_env();
    let mut m = Model::new();
    set_to(&mut m, &env);
    m.act(&env, "addStop", named(50.0, -4.0, None));
    m.act(&env, "back", UiAction::Press);
    open(&mut m, &env, "boat");
    m.route_here(
        LatLon {
            lat_deg: 49.5,
            lon_deg: -3.0,
        },
        Some(" Old Quay ".into()),
    );
    assert_eq!(m.plan().to.map(|p| p.lat_deg), Some(49.5));
    assert_eq!(m.plan().to_name.as_deref(), Some("Old Quay"));
    assert!(m.plan().rows.is_empty() && m.plan().from.is_none());
    assert!(has(&m.drawn(&env), "find"), "the plan is shown");
    // during a run it changes nothing
    m.start_run(1);
    m.route_here(
        LatLon {
            lat_deg: 40.0,
            lon_deg: -3.0,
        },
        None,
    );
    assert_eq!(m.plan().to.map(|p| p.lat_deg), Some(49.5));
    assert!(has(&m.drawn(&env), "progress"));
}

// ------------------------------------------------------- why it is off

#[test]
fn why_off_is_the_spec_line() {
    let env = ready_env();
    let mut m = Model::new();
    assert_eq!(why(&m, &env).as_deref(), Some("Pick where to go"));
    assert!(matches!(
        button(&m.drawn(&env), "find").style,
        ButtonStyle::Normal
    ));
    set_to(&mut m, &env);
    assert_eq!(why(&m, &env), None);
    assert!(matches!(
        button(&m.drawn(&env), "find").style,
        ButtonStyle::Primary
    ));

    let mut land = env.clone();
    land.bad = vec![(there(), Verdict::OnLand)];
    assert_eq!(why(&m, &land).as_deref(), Some(""), "said in To's own line");

    let stop = Pos {
        lat_deg: 50.0,
        lon_deg: -4.0,
    };
    m.act(&env, "addStop", place(stop, Some("Cowes")));
    m.act(&env, "back", UiAction::Press);
    let mut land = env.clone();
    land.bad = vec![(stop, Verdict::OnLand)];
    assert_eq!(
        why(&m, &land).as_deref(),
        Some(""),
        "said in the stop's own line"
    );

    let mut no_fix = env.clone();
    no_fix.boat_fix = None;
    assert_eq!(why(&m, &no_fix).as_deref(), Some("No boat position"));
    let mut no_boat = env.clone();
    no_boat.boats = Boats::default();
    assert_eq!(why(&m, &no_boat).as_deref(), Some("Pick your boat"));
    let mut no_wind = env.clone();
    no_wind.forecasts.clear();
    assert_eq!(why(&m, &no_wind).as_deref(), Some("Needs wind"));

    let mut late = Model::new();
    set_to(&mut late, &env);
    open(&mut late, &env, "leave");
    late.act(&env, "when", UiAction::SetDateTime(T0 - H));
    late.act(&env, "back", UiAction::Press);
    assert_eq!(why(&late, &env).as_deref(), Some("That time has passed"));

    let mut then = env.clone();
    then.other_times = std::mem::take(&mut then.forecasts);
    assert_eq!(why(&m, &then).as_deref(), Some("No wind at that time"));

    let mut full = env.clone();
    let mut one = Model::new();
    set_to(&mut one, &env);
    full.routes = routes_of(&one, &env, 6);
    assert_eq!(
        why(&one, &full).as_deref(),
        Some("6 routes is the most. Remove one first")
    );
}

/// `n` routes of the trip the model plans.
fn routes_of(m: &Model, env: &Env, n: usize) -> Routes {
    let ComputeRequest::Ready(spec) = request_compute(m.plan(), env) else {
        panic!("not ready: {:?}", m.why_off(env));
    };
    let mut r = Routes::default();
    for _ in 0..n {
        let f = Found::of(spec.clone(), result_summary(), &env.boats, env.now_ms);
        r.add(f).unwrap();
    }
    r
}

#[test]
fn a_place_on_land_is_said_on_its_line() {
    let mut env = ready_env();
    let mut m = Model::new();
    m.act(&env, "from", named(50.1, -5.1, None));
    set_to(&mut m, &env);
    m.act(&env, "addStop", named(50.0, -4.0, None));
    m.act(&env, "back", UiAction::Press);
    env.bad = refused(m.plan().places(), Verdict::OnLand);
    let t = m.drawn(&env);
    for id in ["fromLand", "toLand"] {
        assert_eq!(status_text(&t, id), "On land. Pick a place on the water");
    }
    assert_eq!(detail(&t, "stops", "stop0"), "Point 1, On land. Move it");
    assert_eq!(row_of(&t, "stops", "stop0").level, Level::Warning);
}

#[test]
fn a_new_trip_warns_before_it_clears() {
    let mut env = ready_env();
    let mut m = Model::new();
    set_to(&mut m, &env);
    env.routes = routes_of(&m, &env, 2);
    assert!(!has(&m.drawn(&env), "newtrip"), "the same trip");
    m.act(&env, "to", named(49.0, -3.0, None));
    let t = m.drawn(&env);
    assert_eq!(
        status_text(&t, "newtrip"),
        "New trip. This clears the 2 routes you found."
    );
    assert_eq!(why(&m, &env), None, "a full list does not stop a new trip");
}

#[test]
fn a_press_on_find_route_asks_the_host_to_start_the_job() {
    let mut m = Model::new();
    let env = ready_env();
    set_to(&mut m, &env);
    match &m.act(&env, "find", UiAction::Press)[..] {
        [Effect::Start(b)] => {
            assert_eq!(b.runs.len(), 1);
            assert_eq!(b.runs[0].end, there());
        }
        other => panic!("{other:?}"),
    }
    assert!(!has(&m.drawn(&env), "note"));
    // a press that is blocked starts nothing and says nothing: the button
    // was already off, with its reason
    let mut m2 = Model::new();
    assert!(m2.act(&env, "find", UiAction::Press).is_empty());
    assert!(!has(&m2.drawn(&env), "note"), "no warning after the press");
}

#[test]
fn leave_now_is_the_time_of_the_press() {
    let mut m = Model::new();
    let mut env = ready_env();
    set_to(&mut m, &env);
    env.now_ms = T0 + 3 * H;
    match &m.act(&env, "find", UiAction::Press)[..] {
        [Effect::Start(b)] => assert_eq!(b.runs[0].departure_ms, T0 + 3 * H),
        other => panic!("{other:?}"),
    }
}

#[test]
fn a_time_that_went_by_while_open_is_refused_at_the_press() {
    let mut m = Model::new();
    let mut env = ready_env();
    set_to(&mut m, &env);
    open(&mut m, &env, "leave");
    m.act(&env, "when", UiAction::SetDateTime(T0 + H));
    m.act(&env, "back", UiAction::Press);
    assert_eq!(why(&m, &env), None);
    // the panel stands open for two hours
    env.now_ms = T0 + 2 * H;
    assert!(m.act(&env, "find", UiAction::Press).is_empty());
    assert_eq!(why(&m, &env).as_deref(), Some("That time has passed"));
    assert_eq!(
        detail(&m.drawn(&env), "settings", "leave"),
        format!("<{}>, That time has passed", T0 + H)
    );
}

#[test]
fn an_old_gps_fix_is_said_while_from_is_the_boat_and_not_silently_dropped() {
    let mut m = Model::new();
    let mut env = ready_env();
    env.boat_fix = None;
    env.gps_old = true;
    let t = m.drawn(&env);
    assert_eq!(status_text(&t, "gps"), "No GPS fix");
    env.gps_old = false;
    assert!(!has(&m.drawn(&env), "gps"));
    // a From the person set is used, so there is nothing to say
    env.gps_old = true;
    m.act(&env, "from", named(51.0, -2.0, None));
    assert!(!has(&m.drawn(&env), "gps"));
}

#[test]
fn request_compute_builds_the_job_spec_from_the_plan() {
    let mut m = Model::new();
    let env = ready_env();
    m.act(
        &env,
        "to",
        named(there().lat_deg, there().lon_deg, Some("Cowes")),
    );
    m.act(&env, "addStop", named(50.0, -4.4, Some("Yarmouth")));
    m.act(&env, "back", UiAction::Press);
    m.act(&env, "addStop", named(50.0, -4.0, None));
    m.act(&env, "back", UiAction::Press);
    match request_compute(m.plan(), &env) {
        ComputeRequest::Ready(spec) => {
            assert_eq!(spec.start, here());
            assert_eq!(spec.end, there());
            assert_eq!(spec.end_name.as_deref(), Some("Cowes"));
            assert!(
                matches!(&spec.boat, routing_plugin::job::BoatSpec::File(f) if f.starts_with("polars/")),
                "{:?}",
                spec.boat
            );
            assert_eq!(spec.wind, WindSpec::Field("w1".into()));
            assert!(matches!(
                &spec.waypoints[..],
                [
                    WaypointSpec::Via { name: Some(n), .. },
                    WaypointSpec::Via { name: None, .. }
                ] if n == "Yarmouth"
            ));
            // it is what the job reads
            let json = serde_json::to_string(&spec).unwrap();
            let back: RunSpec = serde_json::from_str(&json).unwrap();
            assert_eq!(back, spec);
        }
        other => panic!("{other:?}"),
    }
}

#[test]
fn a_busy_or_refused_start_is_a_short_status() {
    let env = ready_env();
    let mut m = Model::new();
    set_to(&mut m, &env);
    m.start_refused(true);
    assert_eq!(
        status_text(&m.drawn(&env), "note"),
        "Already finding a route"
    );
    m.start_refused(false);
    assert_eq!(status_text(&m.drawn(&env), "note"), "Cannot start");
    // the note goes when the plan changes
    set_to(&mut m, &env);
    assert!(!has(&m.drawn(&env), "note"));
}

#[test]
fn limits_that_could_not_be_read_are_said() {
    let m = Model::new();
    let mut env = ready_env();
    assert!(!has(&m.drawn(&env), "limitsBad"));
    env.limits.unreadable = true;
    assert_eq!(
        status_text(&m.drawn(&env), "limitsBad"),
        "Limits could not be read. Using the defaults."
    );
}

#[test]
fn the_plan_names_the_winds_age_and_end() {
    let env = ready_env();
    let mut m = Model::new();
    set_to(&mut m, &env);
    let f = forecast("w1");
    assert_eq!(
        detail(&m.drawn(&env), "settings", "wind"),
        format!(
            "GFS 0.25° 21Z, <age {}>, ends, <{}>",
            f.run_time_ms, f.last_valid_ms
        )
    );
    // by hand: what was set
    open(&mut m, &env, "wind");
    m.act(&env, "winds", UiAction::PickRow("hand".into()));
    m.act(&env, "back", UiAction::Press);
    let t = m.drawn(&env);
    assert_eq!(detail(&t, "settings", "wind"), "<12>, from, <225>");
    // and how long until a picked time
    open(&mut m, &env, "leave");
    let at = T0 + 40 * H + 43 * 60_000;
    m.act(&env, "when", UiAction::SetDateTime(at));
    m.act(&env, "back", UiAction::Press);
    assert_eq!(
        detail(&m.drawn(&env), "settings", "leave"),
        format!("<{at}>, in 40 h 43 min")
    );
}

#[test]
fn add_a_stop_opens_that_stops_page() {
    let env = ready_env();
    let mut m = Model::new();
    set_to(&mut m, &env);
    m.act(&env, "addStop", named(50.0, -4.0, Some("Yarmouth")));
    assert_eq!(button(&m.drawn(&env), "back").label, "‹ Yarmouth");
    m.act(&env, "back", UiAction::Press);
    m.act(&env, "addStop", named(50.0, -4.2, None));
    assert_eq!(button(&m.drawn(&env), "back").label, "‹ Point 2");
}

/// Find route is pinned in view: the warning is at the top, not below the
/// fold (dhruva-nav #275).
#[test]
fn the_new_trip_warning_is_the_first_thing_on_the_plan() {
    let mut env = ready_env();
    let mut m = Model::new();
    set_to(&mut m, &env);
    env.routes = routes_of(&m, &env, 2);
    m.act(&env, "to", named(49.0, -3.0, None));
    assert_eq!(ids(&m.drawn(&env))[0], "newtrip");
}
