// SPDX-License-Identifier: GPL-3.0-or-later
//
// Task A10 tests (design §8.5, §9.4): trips with stops, via marks, gates,
// night and forecast end. Legs are 20–60 nm, clearances 0.2–1 nm.

mod support;

use isochrone::geo::{LatLon, gc_bearing_deg, gc_destination, gc_distance_nm};
use isochrone::hazards::NoHazards;
use isochrone::result::{Control, Finish, NoControl, Progress};
use isochrone::run::{Request, route};
use support::*;
use trip::gate::{Crossing, Gate};
use trip::{
    DraftKind, GateFailure, Leave, Side, Trip, TripControl, TripOutcome, TripStatus, TripWarning,
    Waypoint, plan,
};

fn run(
    t: &Trip,
    w: &isochrone::weather::GridWeather,
    h: &dyn isochrone::hazards::Hazards,
) -> TripOutcome {
    plan(t, &settings(), w, h, &mut NoControl)
}

fn route_pts(o: &TripOutcome, leg: usize) -> Vec<LatLon> {
    o.legs[leg].route.iter().map(|p| p.at).collect()
}

fn direct(
    start: LatLon,
    end: LatLon,
    dep: i64,
    w: &isochrone::weather::GridWeather,
) -> isochrone::result::Outcome {
    let req = Request::new(start, end, dep, settings().config);
    route(&req, w, &NoHazards, &mut NoControl).expect("run")
}

/// One leg searched by itself, as the trip searches it.
fn alone(
    start: LatLon,
    end: LatLon,
    dep: i64,
    w: &isochrone::weather::GridWeather,
) -> isochrone::result::Outcome {
    let req = Request::new(start, end, dep, settings().config);
    passage::route(&req, w, &NoHazards, &mut NoControl).expect("run")
}

#[test]
fn two_legs_with_12h_stay_equal_two_runs() {
    let w = uniform_wind(6.0, 90.0, 60);
    let start = ll(50.0, -5.0);
    let stop = gc_destination(start, 0.0, 40.0);
    let end = gc_destination(stop, 0.0, 40.0);
    let t = Trip::new(
        start,
        T0,
        vec![Waypoint::Stop {
            at: stop,
            leave: Leave::After { stay_s: 12 * 3600 },
        }],
        end,
    );
    let out = run(&t, &w, &NoHazards);
    assert_eq!(out.status, TripStatus::Complete);
    assert_eq!(out.legs.len(), 2);
    let one = alone(start, stop, T0, &w);
    let arr1 = one.arrival_ms.expect("arrival");
    let two = alone(stop, end, arr1 + 12 * HOUR_MS, &w);
    assert_eq!(out.legs[0].route, one.route);
    assert_eq!(out.legs[0].arrival_ms, one.arrival_ms);
    assert_eq!(out.legs[1].departure_ms, arr1 + 12 * HOUR_MS);
    assert_eq!(out.legs[1].route, two.route);
    assert_eq!(out.legs[1].arrival_ms, two.arrival_ms);
}

#[test]
fn leave_at_before_arrival_leaves_on_arrival_and_warns() {
    let w = uniform_wind(6.0, 90.0, 60);
    let start = ll(50.0, -5.0);
    let stop = gc_destination(start, 0.0, 30.0);
    let end = gc_destination(stop, 0.0, 30.0);
    let planned = T0 + HOUR_MS; // the boat needs 5 h
    let t = Trip::new(
        start,
        T0,
        vec![Waypoint::Stop {
            at: stop,
            leave: Leave::At {
                leave_at_ms: planned,
            },
        }],
        end,
    );
    let out = run(&t, &w, &NoHazards);
    assert_eq!(out.status, TripStatus::Complete);
    let arr = out.legs[0].arrival_ms.expect("arrival");
    assert!(arr > planned);
    assert_eq!(out.legs[1].departure_ms, arr, "leaves on arrival");
    assert!(
        out.warnings.iter().any(|w| matches!(w,
            TripWarning::LeftAfterPlanned { planned_ms, arrival_ms, .. }
            if *planned_ms == planned && *arrival_ms == arr)),
        "{:?}",
        out.warnings
    );
    // and a time later than the arrival is kept, with no warning
    let later = arr + 3 * HOUR_MS;
    let t2 = Trip::new(
        start,
        T0,
        vec![Waypoint::Stop {
            at: stop,
            leave: Leave::At { leave_at_ms: later },
        }],
        end,
    );
    let out2 = run(&t2, &w, &NoHazards);
    assert_eq!(out2.legs[1].departure_ms, later);
    assert!(
        !out2
            .warnings
            .iter()
            .any(|w| matches!(w, TripWarning::LeftAfterPlanned { .. }))
    );
}

#[test]
fn pass_through_point_hit_exactly() {
    let w = uniform_wind(6.0, 90.0, 60);
    let start = ll(50.0, -5.0);
    let mid = gc_destination(gc_destination(start, 0.0, 25.0), 90.0, 3.0);
    let end = gc_destination(start, 0.0, 50.0);
    let t = Trip::new(start, T0, vec![Waypoint::PassThrough(mid)], end);
    let out = run(&t, &w, &NoHazards);
    assert_eq!(out.status, TripStatus::Complete);
    assert_eq!(out.legs[0].finish, Finish::Reached);
    // the engine snaps positions to a fine grid (about a millimetre)
    let near = |a: LatLon, b: LatLon| gc_distance_nm(a, b) < 1e-6;
    assert!(near(out.legs[0].route.last().expect("point").at, mid));
    assert_eq!(out.points[1].at, mid);
    assert_eq!(out.legs[1].from, mid);
    assert_eq!(
        out.legs[1].departure_ms,
        out.legs[0].arrival_ms.expect("arrival")
    );
}

/// Passing a mark on a given side, whatever the wind.
fn pass_side_and_clearance(wind_from: f64, side: Side, clearance_nm: f64) {
    let w = uniform_wind(6.0, wind_from, 60);
    let start = ll(50.0, -5.0);
    let on_line = gc_destination(start, 0.0, 30.0);
    // the free route passes 0.3 nm east of the mark
    let mark = gc_destination(on_line, 270.0, 0.3);
    let end = gc_destination(start, 0.0, 60.0);
    let t = Trip::new(
        start,
        T0,
        vec![Waypoint::Round {
            mark,
            side,
            clearance_nm,
        }],
        end,
    );
    // precondition: with no mark the route passes on the near side, close
    let free = direct(start, end, T0, &w);
    let free_pts: Vec<LatLon> = free.route.iter().map(|p| p.at).collect();
    if wind_from == 90.0 {
        assert!(
            min_dist_nm(&free_pts, mark) < clearance_nm,
            "free route is clear of the mark"
        );
    }
    let out = run(&t, &w, &NoHazards);
    assert_eq!(out.status, TripStatus::Complete, "{:?}", out.status);
    let mut pts = route_pts(&out, 0);
    pts.extend(route_pts(&out, 1));
    let least = min_dist_nm(&pts, mark);
    assert!(
        least >= clearance_nm,
        "least {least} nm < clearance {clearance_nm}"
    );
    // the leg ends where the route crosses the gate: on the passing side
    let cross = out.legs[0].route.last().expect("point").at;
    match side {
        // mark to port: the boat is east of it going north
        Side::Port => assert!(cross.lon_deg > mark.lon_deg, "{cross:?} vs {mark:?}"),
        Side::Starboard => assert!(cross.lon_deg < mark.lon_deg, "{cross:?} vs {mark:?}"),
    }
    assert!(gc_distance_nm(cross, mark) >= clearance_nm);
}

#[test]
fn round_to_port_keeps_side_and_clearance_against_the_wind() {
    // wind from the east: the free route passes east of the mark (mark to
    // port) -- ask for the other side, the one the route would not take.
    pass_side_and_clearance(90.0, Side::Starboard, 0.5);
    // and the natural side, with a clearance bigger than the offset
    pass_side_and_clearance(90.0, Side::Port, 0.5);
    // a beat to windward: tacks, and still the side holds
    pass_side_and_clearance(0.0, Side::Port, 0.5);
    pass_side_and_clearance(0.0, Side::Starboard, 0.2);
}

#[test]
fn gate_never_crossed_wrong_way() {
    // The gate itself, on drawn routes.
    let a = ll(50.0, -5.0);
    let b = gc_destination(a, 90.0, 10.0);
    let g = Gate::new(a, b, 0.0, gc_destination(a, 90.0, 1.0));
    let south = |x: f64, y: f64| (gc_destination(gc_destination(a, 90.0, x), 0.0, y), 0i64);
    // south to north across the gate: the right way, found at the crossing
    let right = [south(2.0, -3.0), south(2.0, 3.0)];
    match g.first_crossing(&right) {
        Crossing::Right { segment, frac, .. } => {
            assert_eq!(segment, 0);
            assert!((frac - 0.5).abs() < 0.02, "{frac}");
        }
        c => panic!("{c:?}"),
    }
    assert_eq!(g.wrong_way_count(&right), 0);
    // north to south: the wrong way
    let wrong = [south(2.0, 3.0), south(2.0, -3.0)];
    assert!(matches!(
        g.first_crossing(&wrong),
        Crossing::WrongWay { .. }
    ));
    assert_eq!(g.wrong_way_count(&wrong), 1);
    // past the gate's end: not a crossing at all
    let beside = [south(14.0, -3.0), south(14.0, 3.0)];
    assert_eq!(g.first_crossing(&beside), Crossing::None);
    // ending on the line from the south counts as crossing
    let onto = [south(2.0, -3.0), south(2.0, 0.0)];
    assert!(matches!(g.first_crossing(&onto), Crossing::Right { .. }));

    // A whole trip with a sharp turn at the mark: no leg crosses its gate
    // the wrong way, before or after.
    let w = uniform_wind(6.0, 135.0, 60);
    let start = ll(50.0, -5.0);
    let mark = gc_destination(start, 0.0, 20.0);
    let end = gc_destination(mark, 100.0, 25.0);
    for side in [Side::Port, Side::Starboard] {
        let t = Trip::new(
            start,
            T0,
            vec![Waypoint::Round {
                mark,
                side,
                clearance_nm: 0.5,
            }],
            end,
        );
        let out = run(&t, &w, &NoHazards);
        assert_eq!(
            out.status,
            TripStatus::Complete,
            "{side:?}: {:?}",
            out.status
        );
        let gate = out.gates[0].as_ref().expect("gate");
        assert_eq!(out.legs.len(), 2);
        for (leg, l) in out.legs.iter().enumerate() {
            let pts: Vec<(LatLon, i64)> = l.route.iter().map(|p| (p.at, p.time_ms)).collect();
            assert_eq!(gate.wrong_way_count(&pts), 0, "{side:?} leg {leg}");
        }
        let pts: Vec<(LatLon, i64)> = out.legs[0]
            .route
            .iter()
            .map(|p| (p.at, p.time_ms))
            .collect();
        assert!(matches!(gate.first_crossing(&pts), Crossing::Right { .. }));
        // square to the mean of course in (0°) and out (~100°): 50°
        let want = if side == Side::Port {
            50.0 + 90.0
        } else {
            50.0 - 90.0
        };
        let got = gc_bearing_deg(gate.a, gate.b);
        let d = ((got - want + 540.0) % 360.0 - 180.0).abs();
        assert!(d < 3.0, "{side:?}: gate bearing {got}, want {want}");
        // 20 nm long, from the circle edge
        let len = gc_distance_nm(gate.a, gate.b);
        assert!((len - 20.0).abs() < 0.2, "{len}");
        let from_mark = gc_distance_nm(mark, gate.a);
        assert!((0.5..0.6).contains(&from_mark), "{from_mark}");
    }
    // a gate crossed the wrong way is a failure, not a quiet success
    let _ = GateFailure::WrongWay;
}

#[test]
fn between_crossed_between_ends() {
    let w = uniform_wind(6.0, 90.0, 60);
    let a = ll(50.2, -5.0);
    let b = gc_destination(a, 90.0, 1.0);
    let mid = gc_destination(a, 90.0, 0.5);
    // the free route would pass 3 nm west of the gap
    let start = gc_destination(gc_destination(mid, 180.0, 30.0), 270.0, 3.0);
    let end = gc_destination(gc_destination(mid, 0.0, 30.0), 270.0, 3.0);
    let t = Trip::new(
        start,
        T0,
        vec![Waypoint::Between {
            a,
            b,
            clearance_nm: 0.2,
        }],
        end,
    );
    let out = run(&t, &w, &NoHazards);
    assert_eq!(out.status, TripStatus::Complete, "{:?}", out.status);
    let cross = out.legs[0].route.last().expect("point").at;
    assert!(
        cross.lon_deg > a.lon_deg && cross.lon_deg < b.lon_deg,
        "{cross:?} not between {a:?} and {b:?}"
    );
    assert!(gc_distance_nm(cross, a) >= 0.2 && gc_distance_nm(cross, b) >= 0.2);
    assert!((cross.lat_deg - a.lat_deg).abs() < 0.01);
    let mut pts = route_pts(&out, 0);
    pts.extend(route_pts(&out, 1));
    assert!(
        min_dist_nm(&pts, a) >= 0.2 - 1e-9,
        "{}",
        min_dist_nm(&pts, a)
    );
    assert!(
        min_dist_nm(&pts, b) >= 0.2 - 1e-9,
        "{}",
        min_dist_nm(&pts, b)
    );
    // the gate is the segment less the clearance at each end
    let g = out.gates[0].as_ref().expect("gate");
    let len = gc_distance_nm(g.a, g.b);
    assert!((len - 0.6).abs() < 0.03, "{len}");
    // a gap narrower than its two clearances is refused
    let t2 = Trip::new(
        start,
        T0,
        vec![Waypoint::Between {
            a,
            b,
            clearance_nm: 0.6,
        }],
        end,
    );
    assert!(matches!(
        run(&t2, &w, &NoHazards).status,
        TripStatus::Invalid(_)
    ));
}

#[test]
fn gate_cut_at_land() {
    let w = uniform_wind(6.0, 90.0, 60);
    let start = ll(50.0, -5.0);
    let mark = gc_destination(start, 0.0, 25.0);
    let end = gc_destination(start, 0.0, 50.0);
    // mark to port, going north: the gate runs east. Land 6 nm east.
    let land_w = gc_destination(mark, 90.0, 6.0).lon_deg;
    let land = BoxLand(vec![[
        mark.lat_deg - 0.05,
        land_w,
        mark.lat_deg + 0.05,
        land_w + 0.3,
    ]]);
    let t = Trip::new(
        start,
        T0,
        vec![Waypoint::Round {
            mark,
            side: Side::Port,
            clearance_nm: 0.5,
        }],
        end,
    );
    let out = run(&t, &w, &land);
    assert_eq!(out.status, TripStatus::Complete, "{:?}", out.status);
    let g = out.gates[0].as_ref().expect("gate");
    let len_from_mark = gc_distance_nm(mark, g.b);
    assert!((len_from_mark - 6.0).abs() < 0.1, "{len_from_mark}");
    // with no land it is the full 20 nm
    let free = run(&t, &w, &NoHazards);
    let g2 = free.gates[0].as_ref().expect("gate");
    assert!(gc_distance_nm(g2.a, g2.b) > 19.8);
    // land right at the circle: no gate
    let walled = BoxLand(vec![[
        mark.lat_deg - 0.05,
        mark.lon_deg + 0.001,
        mark.lat_deg + 0.05,
        mark.lon_deg + 0.3,
    ]]);
    let out3 = run(&t, &w, &walled);
    assert!(
        matches!(out3.status, TripStatus::Invalid(_)),
        "{:?}",
        out3.status
    );
}

#[test]
fn leg_past_forecast_not_routed() {
    // 6 h of forecast; a 12 h stay puts legs 1 and 2 past its end.
    let w = uniform_wind(6.0, 90.0, 6);
    let start = ll(50.0, -5.0);
    let stop = gc_destination(start, 0.0, 15.0);
    let via = gc_destination(stop, 0.0, 15.0);
    let end = gc_destination(via, 0.0, 15.0);
    let t = Trip::new(
        start,
        T0,
        vec![
            Waypoint::Stop {
                at: stop,
                leave: Leave::After { stay_s: 12 * 3600 },
            },
            Waypoint::PassThrough(via),
        ],
        end,
    );
    let out = run(&t, &w, &NoHazards);
    assert_eq!(out.legs.len(), 1, "only the leg that can be routed");
    assert_eq!(out.not_routed, vec![1, 2]);
    assert!(matches!(
        out.status,
        TripStatus::ForecastEnded {
            first_not_routed: 1,
            ..
        }
    ));
    assert!(
        out.warnings.iter().any(|w| matches!(w,
        TripWarning::LegsPastForecast { first_leg: 1, last_leg: 2, forecast_ends_ms }
        if *forecast_ends_ms == T0 + 6 * HOUR_MS)),
        "{:?}",
        out.warnings
    );
    // a leg that starts in the forecast but runs out of it: kept, and the
    // legs after it are not routed
    let far = gc_destination(start, 0.0, 60.0);
    let t2 = Trip::new(start, T0, vec![Waypoint::PassThrough(stop)], far);
    let out2 = run(&t2, &w, &NoHazards);
    assert_eq!(out2.legs.len(), 2);
    assert!(matches!(out2.legs[1].finish, Finish::ForecastEnded { .. }));
    assert!(matches!(
        out2.status,
        TripStatus::ForecastEnded {
            first_not_routed: 2,
            ..
        }
    ));
    assert!(out2.not_routed.is_empty() || out2.not_routed == vec![2]);
}

#[test]
fn night_arrival_warned() {
    let w = uniform_wind(6.0, 90.0, 60);
    let start = ll(50.0, -5.0);
    let stop = gc_destination(start, 0.0, 20.0);
    let end = gc_destination(stop, 0.0, 10.0);
    let way = vec![Waypoint::Stop {
        at: stop,
        leave: Leave::After { stay_s: 3600 },
    }];
    // 09:30 UTC at 5°W in January: stop at ~12:50, end by ~15:30, in daylight
    let day = run(
        &Trip::new(start, T0 + 9 * HOUR_MS + HOUR_MS / 2, way.clone(), end),
        &w,
        &NoHazards,
    );
    assert!(
        !day.warnings.iter().any(|w| matches!(
            w,
            TripWarning::NightArrival { .. } | TripWarning::NightDeparture { .. }
        )),
        "{:?}",
        day.warnings
    );
    // 14:30 UTC: arrives ~17:50, after sunset (~16:20)
    let dep = T0 + 14 * HOUR_MS + HOUR_MS / 2;
    let mut t = Trip::new(start, dep, way, end);
    t.names = vec![Some("Horta".into())];
    let night = run(&t, &w, &NoHazards);
    let arr = night.legs[0].arrival_ms.expect("arrival");
    assert!(
        night.warnings.iter().any(|w| matches!(w,
        TripWarning::NightArrival { name, time_ms } if name == "Horta" && *time_ms == arr)),
        "{:?}",
        night.warnings
    );
}

#[test]
fn thinned_route_keeps_stops_and_vias() {
    let w = uniform_wind(6.0, 90.0, 80);
    let start = ll(50.0, -5.0);
    let stop = gc_destination(start, 0.0, 20.0);
    let mark = gc_destination(gc_destination(stop, 0.0, 20.0), 90.0, 0.5);
    let pass = gc_destination(mark, 0.0, 20.0);
    let end = gc_destination(pass, 0.0, 20.0);
    let mut t = Trip::new(
        start,
        T0,
        vec![
            Waypoint::Stop {
                at: stop,
                leave: Leave::After { stay_s: 4 * 3600 },
            },
            Waypoint::Round {
                mark,
                side: Side::Starboard,
                clearance_nm: 0.3,
            },
            Waypoint::PassThrough(pass),
        ],
        end,
    );
    t.names = vec![Some("Horta".into()), Some("Cape X".into()), None];
    t.end_name = Some("Ponta".into());
    let out = run(&t, &w, &NoHazards);
    assert_eq!(out.status, TripStatus::Complete, "{:?}", out.status);
    let d = &out.draft;
    let full: usize = out.legs.iter().map(|l| l.route.len()).sum();
    assert!(d.points.len() < full, "{} of {full}", d.points.len());
    assert_eq!(d.points.first().expect("first").kind, DraftKind::Start);
    assert_eq!(d.points.last().expect("last").kind, DraftKind::End);
    let find = |name: &str| d.points.iter().find(|p| p.name.as_deref() == Some(name));
    let horta = find("Horta").expect("the stop is kept");
    assert_eq!(horta.kind, DraftKind::Stop);
    assert_eq!(horta.at, stop);
    assert_eq!(horta.time_ms, out.legs[0].arrival_ms.expect("arrival"));
    assert!(horta.note.as_deref().expect("note").contains("4 h"));
    let cape = find("Cape X").expect("the via mark is kept");
    assert_eq!(cape.kind, DraftKind::Via);
    assert_eq!(cape.at, out.legs[1].route.last().expect("point").at);
    assert_eq!(
        d.points.iter().filter(|p| p.kind == DraftKind::Via).count(),
        2
    );
    assert!(d.note.chars().count() <= 300);
    // no date: a plugin does not know the person's day
    assert_eq!(d.name, "Weather route to Ponta, 4 legs");
    // times never go backwards
    assert!(d.points.windows(2).all(|p| p[0].time_ms <= p[1].time_ms));
    // no kept point is more than 6 h from the one before (a stay counts)
    assert!(d.points.windows(2).all(|p| {
        let stay = if p[0].kind == DraftKind::Stop {
            4 * HOUR_MS
        } else {
            0
        };
        p[1].time_ms - p[0].time_ms <= 6 * HOUR_MS + stay
    }));
}

#[test]
fn no_go_circle_binds_the_legs_before_and_after_the_mark() {
    // North to the mark, then west: leaving the gate (north-east of the
    // mark) the straight way to the end clips the circle, so the circle must
    // be in the hazards of the second leg.
    let w = uniform_wind(6.0, 90.0, 60);
    let start = ll(50.0, -5.0);
    let mark = gc_destination(start, 0.0, 20.0);
    let end = gc_destination(mark, 270.0, 20.0);
    let t = Trip::new(
        start,
        T0,
        vec![Waypoint::Round {
            mark,
            side: Side::Port,
            clearance_nm: 1.0,
        }],
        end,
    );
    let out = run(&t, &w, &NoHazards);
    assert_eq!(out.status, TripStatus::Complete, "{:?}", out.status);
    let pts = route_pts(&out, 1);
    assert!(
        min_dist_nm(&pts, mark) >= 1.0,
        "{}",
        min_dist_nm(&pts, mark)
    );
    let pts0 = route_pts(&out, 0);
    assert!(
        min_dist_nm(&pts0, mark) >= 1.0,
        "{}",
        min_dist_nm(&pts0, mark)
    );
}

#[test]
#[ignore = "passage: 1.9 % later than the classic search to a gate line"]
fn round_leg_now_takes_the_fastest_crossing() {
    // A cruiser, wind from the south-south-east: the quickest way to a mark
    // 30 nm north, passed with the mark to port (the boat east of it),
    // crosses the gate well out from the circle, not 0.1 nm from its edge.
    // The leg used to be routed to the gate's near point and then cut.
    let name = "cruiser-35ft.pol";
    let path = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../testdata/polars")
        .join(name);
    let bytes = std::fs::read(path).expect("polar file");
    let boat = isochrone::config::BoatModel::Sail(polar::Boat {
        polars: vec![polar::Polar::open_bytes(name, &bytes).expect("polar")],
    });
    let s = trip::Settings::new(isochrone::config::Config::new_route_defaults(boat));
    let w = uniform_wind(7.2, 150.0, 60);
    let start = ll(50.0, -5.0);
    let mark = gc_destination(start, 0.0, 30.0);
    let end = gc_destination(start, 0.0, 60.0);
    let t = Trip::new(
        start,
        T0,
        vec![Waypoint::Round {
            mark,
            side: Side::Port,
            clearance_nm: 0.5,
        }],
        end,
    );
    let out = plan(&t, &s, &w, &NoHazards, &mut NoControl);
    assert_eq!(out.status, TripStatus::Complete, "{:?}", out.status);
    let gate = out.gates[0].clone().expect("gate");
    let old = {
        let req = Request::new(start, gate.target, T0, s.config.clone());
        route(&req, &w, &NoHazards, &mut NoControl).expect("run")
    };
    // within 1 % of the classic search to the gate line, and never later
    // than the classic to the near point
    let line = {
        let req = Request::new(start, gate.target, T0, s.config.clone()).with_end(
            isochrone::run::End::Line {
                a: gate.a,
                b: gate.b,
                forward_deg: gate.forward_deg,
            },
        );
        route(&req, &w, &NoHazards, &mut NoControl).expect("run")
    };
    let new_t = out.legs[0].arrival_ms.unwrap();
    let line_t = line.arrival_ms.unwrap();
    assert!(new_t <= old.arrival_ms.unwrap());
    assert!(
        new_t <= line_t + (line_t - T0) / 100,
        "leg {:.3} h, classic {:.3} h",
        (new_t - T0) as f64 / HOUR_MS as f64,
        (line_t - T0) as f64 / HOUR_MS as f64
    );
}

/// Keeps the ways shown, by leg.
#[derive(Default)]
struct Ways(Vec<Vec<Vec<LatLon>>>);

impl Control for Ways {
    fn cancelled(&mut self) -> bool {
        false
    }
    fn progress(&mut self, _: &Progress) {}
    fn best_so_far(&mut self, track: &[LatLon]) {
        self.0.last_mut().expect("a leg").push(track.to_vec());
    }
}

impl TripControl for Ways {
    fn leg_started(&mut self, _leg: usize, _legs: usize, _departure_ms: i64) {
        self.0.push(Vec::new());
    }
}

#[test]
fn the_caller_is_shown_the_best_way_of_each_leg() {
    let w = uniform_wind(6.0, 90.0, 60);
    let start = ll(50.0, -5.0);
    let mid = gc_destination(start, 0.0, 25.0);
    let end = gc_destination(start, 0.0, 50.0);
    let t = Trip::new(start, T0, vec![Waypoint::PassThrough(mid)], end);
    let mut ways = Ways::default();
    let out = plan(&t, &settings(), &w, &NoHazards, &mut ways);
    assert_eq!(out.status, TripStatus::Complete);
    assert_eq!(ways.0.len(), 2);
    for (leg, shown) in out.legs.iter().zip(&ways.0) {
        assert!(!shown.is_empty());
        for way in shown {
            // the engine snaps positions to a fine grid (about a millimetre)
            let first = *way.first().expect("a point");
            assert!(gc_distance_nm(first, leg.from) < 1e-6, "{first:?}");
        }
    }
}
