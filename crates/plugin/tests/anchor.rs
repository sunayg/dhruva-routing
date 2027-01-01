// SPDX-License-Identifier: GPL-3.0-or-later
//! Waiting at anchor: the boat's setting, and a route with a wait in it. A
//! wait is two points at one place and is no leg.

mod common;

use common::*;
use dhruva_plugin_sdk::prelude::*;
use isochrone::config::{BoatModel, Config};
use isochrone::geo::LatLon;
use isochrone::position::DataMask;
use isochrone::result::{Finish, RoutePoint};
use polar::PowerProfile;
use routing_plugin::boat_limits::{ANCHOR_DEPTH_M, BoatLimits, Kept, load, save, set_walls};
use routing_plugin::drafts::route_draft;
use routing_plugin::job::{
    BoatSpec, DraftPt, RoutePt, RunSpec, Summary, Wait, draft_of, legs, route_points, run_compute,
    waits,
};
use routing_plugin::keep::{Files, MemFiles};
use routing_plugin::layers::routes_features;
use routing_plugin::routes::{Found, Routes};
use routing_plugin::way::{Way, way_of};
use trip::{
    Draft, DraftKind, LegResult, OverLimits, PointKind, TripOutcome, TripPoint, TripStatus,
};

const H: i64 = 3_600_000;

fn typical() -> BoatSpec {
    BoatSpec::Typical("sail-35".into())
}

fn spec(extra: &str) -> RunSpec {
    serde_json::from_str(&uniform_w_spec(extra)).unwrap()
}

fn anchoring(deepest_m: f64) -> BoatLimits {
    BoatLimits {
        anchor: true,
        anchor_deepest_m: deepest_m,
        ..BoatLimits::default()
    }
}

#[test]
fn anchoring_is_off_at_first_and_15_m() {
    let l = load(&MemFiles::new(), &typical());
    assert_eq!((l.anchor, l.anchor_deepest_m), (false, 15.0));
    assert_eq!(ANCHOR_DEPTH_M, (3.0, 50.0, 1.0));
    assert_eq!(anchoring(1.0).held().anchor_deepest_m, 3.0);
    assert_eq!(anchoring(900.0).held().anchor_deepest_m, 50.0);
    assert_eq!(anchoring(f64::NAN).held().anchor_deepest_m, 15.0);
}

#[test]
fn each_boat_keeps_its_anchor_and_an_old_file_loads() {
    let files = MemFiles::new();
    save(&files, &typical(), anchoring(8.0)).unwrap();
    // read again, as after a restart
    assert_eq!(load(&files, &typical()), anchoring(8.0));
    assert!(!load(&files, &BoatSpec::Typical("sail-30".into())).anchor);

    let old = br#"{"typical:sail-35":{"most_wind_kn":25.0,"highest_waves_m":3.0}}"#;
    files.write("boat-limits.json", old).unwrap();
    let l = load(&files, &typical());
    assert_eq!(l.most_wind_kn, 25.0);
    assert_eq!((l.anchor, l.anchor_deepest_m), (false, 15.0));
}

#[test]
fn a_sailing_boats_request_has_the_depth_and_a_motor_boats_none() {
    let files = MemFiles::new();
    let motor = BoatSpec::Motor { cruise_kn: 6.0 };
    save(&files, &typical(), anchoring(8.0)).unwrap();
    save(&files, &motor, anchoring(8.0)).unwrap();
    let kept = Kept::load(&files);
    let mut s = spec("");
    s.boat = typical();
    kept.apply(&mut s);
    assert_eq!(s.anchor, Some(8.0));
    s.boat = motor;
    kept.apply(&mut s);
    assert_eq!(s.anchor, None);
}

#[test]
fn an_old_plan_loads_and_a_changed_setting_is_another_plan() {
    let mut s = spec("");
    assert_eq!(s.anchor, None);
    s.boat = typical();
    let files = MemFiles::new();
    let off = Kept::load(&files);
    off.apply(&mut s);
    assert!(!off.differ(&s));
    save(&files, &typical(), anchoring(15.0)).unwrap();
    let on = Kept::load(&files);
    assert!(on.differ(&s), "switched on");
    on.apply(&mut s);
    assert!(!on.differ(&s));
    assert!(off.differ(&s), "switched off");
    save(&files, &typical(), anchoring(9.0)).unwrap();
    assert!(Kept::load(&files).differ(&s), "another depth");
}

#[test]
fn the_search_is_told_the_depth() {
    let model = BoatModel::Power(PowerProfile {
        cruise_kn: 6.0,
        burn_l_h: 0.0,
        wave_table: None,
        wind_table: None,
        max_hs_m: None,
        max_hs_head_m: None,
        max_hs_beam_m: None,
        max_tws_kn: None,
        tank_l: 0.0,
        reserve_l: 0.0,
    });
    let mut cfg = Config::new_route_defaults(model);
    let mut s = spec("");
    set_walls(&s, &mut cfg);
    assert_eq!(cfg.anchor_deepest_m, None);
    s.anchor = Some(8.0);
    set_walls(&s, &mut cfg);
    assert_eq!(cfg.anchor_deepest_m, Some(8.0));
}

// ------------------------------------------------------------------ a route

fn pt(lon_deg: f64, hours: f64) -> RoutePt {
    RoutePt {
        lat_deg: 50.0,
        lon_deg,
        time_ms: T0 + (hours * H as f64) as i64,
        depth_unchecked: false,
        over: false,
        motor: false,
        motor_needed: false,
        anchored: false,
        tws_kn: Some(10.0),
        twd_deg: None,
        twa_deg: None,
        sog_kn: Some(5.0),
    }
}

/// Two legs with a wait of 4 h between them.
fn waiting() -> Vec<RoutePt> {
    let mut arrive = pt(-4.5, 2.0);
    (arrive.tws_kn, arrive.sog_kn) = (None, None);
    let leave = RoutePt {
        anchored: true,
        ..pt(-4.5, 6.0)
    };
    vec![pt(-5.0, 0.0), arrive, leave, pt(-4.0, 8.0)]
}

#[test]
fn a_wait_is_no_leg() {
    let r = waiting();
    let ends: Vec<usize> = legs(&r).map(|(i, _, _)| i).collect();
    assert_eq!(ends, [1, 3]);
    let w = waits(&r);
    assert_eq!(w.len(), 1);
    let Wait { at, from_ms, to_ms } = w[0];
    assert_eq!((at.lat_deg, at.lon_deg), (50.0, -4.5));
    assert_eq!((from_ms, to_ms), (T0 + 2 * H, T0 + 6 * H));
}

#[test]
fn the_check_of_the_way_does_not_count_a_wait() {
    // every leg unchecked: the wait's own points say nothing
    let mut r = waiting();
    r[1].depth_unchecked = true;
    r[3].depth_unchecked = true;
    assert_eq!(way_of(&r, false), Way::NotChecked);
    let mut r = waiting();
    r[2].depth_unchecked = true;
    assert_eq!(way_of(&r, false), Way::Clear);
}

fn found(route: Vec<RoutePt>) -> Found {
    let h = FakeHost::uniform_w();
    let mut s: Summary = run_compute(&h, &uniform_w_spec("")).unwrap().summary;
    s.status = "reached".into();
    s.departure_ms = route[0].time_ms;
    s.arrival_ms = route.last().map(|p| p.time_ms);
    s.route = route;
    Found {
        wind_file: None,
        letter: ' ',
        spec: spec(""),
        summary: s,
        boat: "Sailing boat 35 ft".into(),
        wind: "ICON 06Z".into(),
        wind_run_ms: Some(T0),
        found_ms: T0,
        draft: None,
        saved: false,
    }
}

fn lines(f: Found) -> Vec<(ColourRole, Vec<(f64, f64)>)> {
    let mut routes = Routes::default();
    routes.add(f).unwrap();
    routes_features(&routes)
        .iter()
        .filter_map(|t| match &t.feature.geometry {
            Geometry::Polyline(p) => Some((
                t.feature.role,
                p.points.iter().map(|q| (q.lat_deg, q.lon_deg)).collect(),
            )),
            _ => None,
        })
        .collect()
}

#[test]
fn the_line_goes_through_the_anchorage_once() {
    let mut r = waiting();
    r[1].depth_unchecked = true;
    r[3].depth_unchecked = true;
    let all = lines(found(r));
    // dashed all along, with no solid scrap at the anchorage
    assert_eq!(all.len(), 1, "{all:?}");
    assert_eq!(all[0].0, ColourRole::Caution);
    assert_eq!(all[0].1, [(50.0, -5.0), (50.0, -4.5), (50.0, -4.0)]);
}

#[test]
fn the_boat_lies_at_the_anchorage_through_the_wait() {
    let mut routes = Routes::default();
    routes.add(found(waiting())).unwrap();
    let f = routes_features(&routes);
    let boat = |ms: i64| {
        f.iter()
            .filter(|t| t.from_ms <= ms && ms <= t.to_ms)
            .find_map(|t| match &t.feature.geometry {
                Geometry::Point(p) => Some((p.at, p.rotation_deg)),
                _ => None,
            })
            .expect("a boat")
    };
    for ms in [T0 + 2 * H, T0 + 4 * H, T0 + 6 * H - 1] {
        let (at, course) = boat(ms);
        assert_eq!((at.lat_deg, at.lon_deg), (50.0, -4.5), "{ms}");
        // still heading the way it came in, not north
        assert!((course - 90.0).abs() < 1.0, "{course}");
    }
}

fn draft_pt(kind: &str, name: Option<&str>, stay_s: Option<i64>, anchor: bool) -> DraftPt {
    DraftPt {
        lat_deg: 50.0,
        lon_deg: -4.5,
        time_ms: T0,
        kind: kind.into(),
        name: name.map(String::from),
        stay_s,
        anchor,
    }
}

#[test]
fn the_saved_route_says_where_to_anchor_and_how_long() {
    let mut f = found(waiting());
    f.summary.draft.points = vec![
        draft_pt("start", Some("Start"), Some(3600), true),
        draft_pt("stop", Some("Anchor"), Some(4 * 3600), true),
        draft_pt("end", Some("End"), None, false),
    ];
    let d = route_draft(&f.summary, &f.spec).unwrap();
    let names: Vec<_> = d.points.iter().map(|p| p.name.as_deref()).collect();
    assert_eq!(
        names,
        [
            Some("Start, stop 1 h"),
            Some("Anchor, stop 4 h"),
            Some("End")
        ]
    );
}

#[test]
fn a_route_kept_from_before_loads_without_anchors() {
    let p: DraftPt = serde_json::from_str(
        r#"{"lat_deg":1.0,"lon_deg":2.0,"time_ms":0,"kind":"turn","name":null}"#,
    )
    .unwrap();
    assert!(!p.anchor);
    let p: RoutePt = serde_json::from_str(r#"{"lat_deg":1.0,"lon_deg":2.0,"time_ms":0}"#).unwrap();
    assert!(!p.anchored);
}

// ------------------------------------------------------------- from the trip

fn engine_point(lon_deg: f64, hours: i64, anchored: bool) -> RoutePoint {
    RoutePoint {
        node: None,
        depth: 0,
        time_ms: T0 + hours * H,
        at: LatLon {
            lat_deg: 50.0,
            lon_deg,
        },
        leg: None,
        fuel_used_l: None,
        tacked: false,
        jibed: false,
        sail_plan_changed: false,
        depth_unchecked: true,
        anchored,
        data_mask: DataMask::MOTOR_USED.0,
    }
}

fn leg_result(route: Vec<RoutePoint>) -> LegResult {
    LegResult {
        index: 0,
        to_waypoint: None,
        from: route[0].at,
        departure_ms: T0,
        arrival_ms: route.last().map(|p| p.time_ms),
        finish: Finish::Reached,
        route,
        isochrones: Vec::new(),
        warnings: Vec::new(),
        counts: Default::default(),
        work: Default::default(),
        distance_nm: 0.0,
        max_tws_kn: 0.0,
        max_hs_m: None,
        fuel_l: None,
        // every pair said to be over, the wait's among them
        over: Some(OverLimits {
            legs: vec![0, 1, 2],
            hours: 1.0,
            max_tws_kn: 40.0,
            max_hs_m: None,
            at: LatLon {
                lat_deg: 50.0,
                lon_deg: -5.0,
            },
            at_ms: T0,
        }),
        waves_unchecked: false,
        top_wind: None,
    }
}

#[test]
fn nothing_is_sailed_into_the_leaving_end_of_a_wait() {
    let r = route_points(&[leg_result(vec![
        engine_point(-5.0, 0, false),
        engine_point(-4.5, 2, false),
        engine_point(-4.5, 6, true),
        engine_point(-4.0, 8, false),
    ])]);
    let said: Vec<_> = r
        .iter()
        .map(|p| (p.anchored, p.over, p.motor, p.depth_unchecked))
        .collect();
    assert_eq!(said[2], (true, false, false, false));
    assert_eq!(said[1], (false, true, true, true));
    assert_eq!(said[3], (false, true, true, true));
}

#[test]
fn a_wait_at_a_trips_own_stop_is_in_its_stay() {
    let at = |lon_deg| LatLon {
        lat_deg: 50.0,
        lon_deg,
    };
    let point = |lon_deg, kind, anchor_s| trip::DraftPoint {
        at: at(lon_deg),
        time_ms: T0,
        kind,
        name: None,
        note: None,
        anchor_s,
    };
    let out = TripOutcome {
        status: TripStatus::Complete,
        legs: Vec::new(),
        not_routed: Vec::new(),
        warnings: Vec::new(),
        fuel_total_l: None,
        gates: Vec::new(),
        points: vec![TripPoint {
            waypoint: Some(0),
            name: "Cowes".into(),
            kind: PointKind::Stop,
            at: at(-4.5),
            arrival_ms: T0,
            departure_ms: T0 + H,
        }],
        draft: Draft {
            name: String::new(),
            note: String::new(),
            points: vec![
                point(-5.0, DraftKind::Start, Some(1800)),
                point(-4.5, DraftKind::Stop, Some(7200)),
                point(-4.2, DraftKind::Stop, Some(7200)),
                point(-4.0, DraftKind::End, None),
            ],
        },
        partial_isochrones: Vec::new(),
    };
    let said: Vec<_> = draft_of(&out)
        .points
        .iter()
        .map(|p| (p.kind.clone(), p.stay_s, p.anchor))
        .collect();
    assert_eq!(
        said,
        [
            ("start".to_string(), Some(1800), true),
            ("stop".to_string(), Some(7200), false),
            ("stop".to_string(), Some(7200), true),
            ("end".to_string(), None, false),
        ]
    );
}
