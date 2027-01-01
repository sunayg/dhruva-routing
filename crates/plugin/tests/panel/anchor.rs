// SPDX-License-Identifier: GPL-3.0-or-later
//! Use anchor on the boat's page, and a route with waits on its page and on
//! the chart.

use super::*;
use routing_plugin::boat_limits::{self, BoatLimits};
use routing_plugin::job::{BoatSpec, DraftPt, RoutePt, WindSpec};

fn boat_page(env: &Env) -> (Model, Node) {
    let mut m = Model::new();
    set_to(&mut m, env);
    open(&mut m, env, "boat");
    let t = m.drawn(env);
    (m, t)
}

#[test]
fn use_anchor_comes_after_the_motor_and_the_depth_only_with_it() {
    let env = ready_env();
    let boat = env.boats.chosen().unwrap();
    let (mut m, t) = boat_page(&env);
    let all = ids(&t);
    let at = all.iter().position(|i| i == "useMotor").unwrap();
    assert_eq!(all[at + 1], "useAnchor");
    let UiKind::Toggle(s) = &find(&t, "useAnchor").unwrap().kind else {
        panic!("a switch");
    };
    assert_eq!((s.label.as_str(), s.on), ("Use anchor", false));
    assert!(!has(&t, "anchorDepth"));
    let mut l = BoatLimits {
        anchor: true,
        ..Default::default()
    };
    assert_eq!(
        m.act(&env, "useAnchor", UiAction::SetBool(true)),
        [Effect::SaveBoatLimits(boat.clone(), l)]
    );

    // with the motor on, still after its rows
    let mut env = ready_env();
    let files = MemFiles::new();
    l.motor = true;
    boat_limits::save(&files, &boat, l).unwrap();
    env.boat_limits = boat_limits::Kept::load(&files);
    let (mut m, t) = boat_page(&env);
    let all = ids(&t);
    let at = all.iter().position(|i| i == "motorKn").unwrap();
    assert_eq!(all[at + 1..at + 3], ["useAnchor", "anchorDepth"]);
    let UiKind::Number(n) = &find(&t, "anchorDepth").unwrap().kind else {
        panic!("a number");
    };
    assert_eq!(n.label, "Deepest to anchor");
    assert_eq!((n.value, n.min, n.max, n.step), (15.0, 3.0, 50.0, 1.0));
    assert!(matches!(n.quantity, Quantity::DepthM));
    l.anchor_deepest_m = 8.0;
    assert_eq!(
        m.act(&env, "anchorDepth", UiAction::SetNumber(8.0)),
        [Effect::SaveBoatLimits(boat.clone(), l)]
    );
}

#[test]
fn a_motor_boat_has_no_anchor_switch() {
    let mut env = ready_env();
    env.boats
        .choose_spec(&MemFiles::new(), BoatSpec::Motor { cruise_kn: 6.0 })
        .unwrap();
    let (_, t) = boat_page(&env);
    assert!(!has(&t, "useAnchor") && !has(&t, "anchorDepth"));
}

// ------------------------------------------------------------------ a route

const MIN: i64 = 60_000;

fn pt(i: usize, time_ms: i64, anchored: bool) -> RoutePt {
    RoutePt {
        lat_deg: 50.0,
        lon_deg: -5.0 + i as f64 * 0.1,
        time_ms,
        depth_unchecked: false,
        over: false,
        // (a wait is never under motor, whatever its points say)
        motor: true,
        motor_needed: false,
        anchored,
        tws_kn: Some(8.0),
        twd_deg: None,
        twa_deg: Some(90.0),
        sog_kn: Some(4.0),
    }
}

/// A route of one-hour legs with a wait of each length, minutes, between.
fn with_waits(waits_min: &[i64]) -> Env {
    let mut env = ready_env();
    let mut s = result_summary();
    let mut t = T0;
    let mut route = vec![pt(0, t, false)];
    let mut draft = vec![draft_pt(0, t, "start", None, false)];
    for (k, &min) in waits_min.iter().enumerate() {
        t += H;
        let mut arrive = pt(k + 1, t, false);
        (arrive.tws_kn, arrive.sog_kn, arrive.twa_deg) = (None, None, None);
        route.push(arrive);
        draft.push(draft_pt(k + 1, t, "stop", Some(min * 60), true));
        t += min * MIN;
        route.push(pt(k + 1, t, true));
    }
    t += H;
    route.push(pt(waits_min.len() + 1, t, false));
    draft.push(draft_pt(waits_min.len() + 1, t, "end", None, false));
    s.status = "reached".into();
    s.departure_ms = T0;
    s.arrival_ms = Some(t);
    s.route = route;
    s.draft.points = draft;
    let mut spec: RunSpec = serde_json::from_str(&uniform_w_spec("")).unwrap();
    spec.wind = WindSpec::Field("w1".into());
    spec.anchor = Some(12.0);
    s.wind = forecast("w1");
    env.routes
        .add(Found::of(spec, s, &Boats::default(), T0))
        .unwrap();
    env
}

fn draft_pt(i: usize, time_ms: i64, kind: &str, stay_s: Option<i64>, anchor: bool) -> DraftPt {
    DraftPt {
        lat_deg: 50.0,
        lon_deg: -5.0 + i as f64 * 0.1,
        time_ms,
        kind: kind.into(),
        name: anchor.then(|| "Anchor".to_string()),
        stay_s,
        anchor,
    }
}

fn shown() -> Model {
    let mut m = Model::new();
    m.finish(true, &[], false);
    m
}

fn text_of(c: &Cell) -> &str {
    match c {
        Cell::Text(t) => t,
        other => panic!("{other:?}"),
    }
}

/// A way that only the motor gets through says so, where, and why.
#[test]
fn a_route_says_where_it_needs_the_motor() {
    let mut env = with_waits(&[30]);
    let mut f = env.routes.all()[0].clone();
    for p in &mut f.summary.route[1..] {
        p.motor_needed = !p.anchored;
    }
    let from = f.summary.route[0].time_ms;
    env.routes = Default::default();
    env.routes.add(f).unwrap();
    let t = shown().drawn(&env);
    let low = row_of(&t, "figures", "needsMotor");
    assert_eq!(text_of(low.value.as_ref().unwrap()), "Needs the motor");
    let rows = &list(&t, "motorAt").rows;
    assert_eq!(rows[0].title, "Needs the motor");
    assert!(matches!(rows[0].value, Some(Cell::Time(ms)) if ms == from));
    assert!(matches!(rows[0].detail.as_slice(), [Cell::Position(_)]));
    assert!(
        all_texts(&t)
            .iter()
            .any(|s| s.starts_with("Can't be sailed"))
    );
}

#[test]
fn a_route_says_how_long_at_anchor_and_each_wait() {
    let env = with_waits(&[250, 30]);
    let t = shown().drawn(&env);
    let row = row_of(&t, "figures", "anchor");
    // named in the value: a folded panel shows the values alone
    assert_eq!(row.title, "");
    assert_eq!(text_of(row.value.as_ref().unwrap()), "Anchor 4 h 40 min");

    let waits = &list(&t, "waits").rows;
    assert_eq!(waits.len(), 2);
    // no depth: the charts say only where a depth area begins
    assert_eq!(waits[0].title, "Anchor");
    assert!(
        matches!(
            waits[0].detail.as_slice(),
            [Cell::Time(a), Cell::Text(to), Cell::Time(b)]
                if *a == T0 + H && to == "to" && *b == T0 + H + 250 * MIN
        ),
        "{:?}",
        waits[0].detail
    );
    let said = all_texts(&t);
    let check = "Check the depth, the bottom and no-anchoring areas on the chart.";
    assert_eq!(said.iter().filter(|s| *s == check).count(), 1, "{said:?}");
    let all = ids(&t);
    let at = all.iter().position(|i| i == "waits").unwrap();
    assert_eq!(all[at + 1], "anchorCheck");
}

#[test]
fn motor_time_and_the_stops_leave_a_wait_out() {
    let env = with_waits(&[240]);
    let t = shown().drawn(&env);
    // two legs of an hour, and not the four at anchor
    let motor = row_of(&t, "figures", "motor").value.as_ref().unwrap();
    assert_eq!(text_of(motor), "Motor 2 h");
    // not one of the trip's own stops
    assert!(!has(&t, "stopsat"));
    // hour by hour has the wait, from when and how long, in its place
    let rows = &list(&t, "hourrows").rows;
    let titles: Vec<&str> = rows.iter().map(|r| r.title.as_str()).collect();
    assert_eq!(titles, ["Across the wind", "Anchor", "Across the wind"]);
    assert!(matches!(rows[1].detail.as_slice(), [Cell::Time(ms)] if *ms == T0 + H));
    assert_eq!(text_of(rows[1].value.as_ref().unwrap()), "4 h");
}

#[test]
fn a_route_with_no_wait_says_nothing_of_anchoring() {
    let env = with_waits(&[]);
    let t = shown().drawn(&env);
    assert!(!has(&t, "waits") && !has(&t, "anchorCheck"));
    assert!(!list(&t, "figures").rows.iter().any(|r| r.id == "anchor"));
}

#[test]
fn the_chart_marks_each_anchorage_as_it_marks_a_stop() {
    let env = with_waits(&[250, 30]);
    let mut m = shown();
    m.act(&env, "from", named(50.0, -5.0, None));
    let places = m.places(&env);
    let marks: Vec<_> = places
        .iter()
        .filter(|p| p.id.starts_with("anchor"))
        .collect();
    let labels: Vec<_> = marks.iter().map(|p| p.label.as_str()).collect();
    assert_eq!(labels, ["Anchor 4 h 10 min", "Anchor 30 min"]);
    for p in marks {
        assert_eq!(p.symbol, PluginSymbol::Dot);
        assert!(!p.bad);
    }
    assert_eq!(
        places
            .iter()
            .filter(|p| p.symbol == PluginSymbol::Dot)
            .count(),
        3
    );
}

#[test]
fn six_waits_keep_within_the_hosts_limits() {
    let env = with_waits(&[30, 60, 90, 120, 150, 180]);
    let m = shown();
    // `drawn` holds the page to the host's limits as it is
    let t = m.drawn(&env);
    assert_eq!(list(&t, "waits").rows.len(), 6);
    let page = format!("{:?}", t.flatten());
    assert_eq!(format!("{:?}", fit(m.drawn(&env)).flatten()), page);
    assert_eq!(
        m.places(&env)
            .iter()
            .filter(|p| p.id.starts_with("anchor"))
            .count(),
        6
    );
}
