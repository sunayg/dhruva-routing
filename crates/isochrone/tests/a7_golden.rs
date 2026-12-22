// SPDX-License-Identifier: GPL-3.0-or-later
//
// Task A7: whole runs against the classic C++ (`reference/runner.cpp`, the
// weather_routing_pi v1.15.45.7 router built without OpenCPN).
//
// `testdata/a7/NAME.json` is a scenario, `NAME.ref.json` what the runner
// printed for it (regenerate with `reference/make-a7-cases.py` and the
// runner; see `reference/README.md`). Each test runs the same scenario with
// the Rust engine and compares isochrone by isochrone, and the best route
// point by point.

mod support;

use isochrone::config::{BoatModel, Config, Integrator};
use isochrone::geo::LatLon;
use isochrone::hazards::NoHazards;
use isochrone::result::{Finish, NoControl, Outcome};
use isochrone::run::{Request, route};
use isochrone::weather::GridWeather;
use isochrone::wgrid::Grid;
use polar::{Boat, Polar};
use std::path::PathBuf;
use support::json::{J, parse};

fn testdata() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../testdata")
}

fn read(path: &std::path::Path) -> Vec<u8> {
    std::fs::read(path).unwrap_or_else(|e| panic!("{}: {e}", path.display()))
}

/// The scenario as the runner reads it, run by the Rust engine.
fn run_scenario(name: &str) -> (J, Outcome) {
    let dir = testdata().join("a7");
    let sc = parse(&String::from_utf8(read(&dir.join(format!("{name}.json")))).unwrap());
    let st = sc.get("settings");
    let polar_path = dir.join(sc.get("polar").str());
    let polar = Polar::open_bytes(
        polar_path.file_name().unwrap().to_str().unwrap(),
        &read(&polar_path),
    )
    .expect("polar");
    let mut cfg = Config::new(BoatModel::Sail(Boat {
        polars: vec![polar],
    }));
    let d = |k: &str, def: f64| if st.has(k) { st.f(k) } else { def };
    cfg.step = isochrone::config::Step::Fixed(d("delta_time_s", 3600.0));
    cfg.integrator = if st.get("integrator").str() == "runge_kutta" {
        Integrator::RungeKutta
    } else {
        Integrator::Newton
    };
    cfg.max_diverted_course_deg = d("max_diverted_course_deg", 90.0);
    cfg.max_course_angle_deg = d("max_course_angle_deg", 180.0);
    cfg.max_search_angle_deg = d("max_search_angle_deg", 120.0);
    cfg.from_deg = d("from_deg", 0.0);
    cfg.to_deg = d("to_deg", 180.0);
    cfg.by_deg = d("by_deg", 5.0);
    cfg.tacking_time_s = d("tacking_time_s", 0.0);
    cfg.jibing_time_s = d("jibing_time_s", 0.0);
    cfg.sail_plan_change_time_s = d("sail_plan_change_time_s", 0.0);
    cfg.optimize_tacking = st.get("optimize_tacking").bool_or(false);
    cfg.inverted_regions = st.get("inverted_regions").bool_or(false);

    let wind = Grid::parse(&read(&dir.join(sc.get("wind").str()))).expect("wind");
    let mut w = GridWeather::new(wind).expect("weather");
    if sc.has("current") {
        let c = Grid::parse(&read(&dir.join(sc.get("current").str()))).expect("current");
        w = w.with_current(c).expect("current");
        cfg.currents = st.get("currents").bool_or(true);
    }
    let ll = |p: &J| LatLon {
        lat_deg: p.f("lat"),
        lon_deg: p.f("lon"),
    };
    let mut req = Request::new(
        ll(sc.get("start")),
        ll(sc.get("end")),
        sc.f("departure_ms") as i64,
        cfg,
    );
    req.max_points = 1_000_000;
    req.max_steps = sc.f("max_steps") as u32;
    let out = route(&req, &w, &NoHazards, &mut NoControl).expect("a run");
    (sc, out)
}

/// What the comparison found.
#[derive(Debug, Default)]
struct Report {
    isochrones: (usize, usize),
    /// First isochrone whose time, step, ring count or point count differs.
    structure_diff: Option<String>,
    /// Largest difference of a step length, seconds.
    max_delta_diff_s: f64,
    /// Largest difference of a point of an isochrone, degrees.
    max_ring_diff_deg: f64,
    first_point_diff: Option<(usize, f64)>,
    arrival_diff_ms: i64,
    route_len: (usize, usize),
    max_route_diff_deg: f64,
    route_time_diffs: usize,
    /// Largest differences of the leg figures: cog, sog, ctw, stw, tws, twd,
    /// twa, current speed, current direction, dt.
    max_leg_diff: [f64; 10],
}

fn angle_diff(a: f64, b: f64) -> f64 {
    let mut d = (a - b) % 360.0;
    if d > 180.0 {
        d -= 360.0;
    }
    if d < -180.0 {
        d += 360.0;
    }
    d.abs()
}

fn compare(name: &str) -> Report {
    let (_, out) = run_scenario(name);
    let ref_path = testdata().join("a7").join(format!("{name}.ref.json"));
    let r = parse(&String::from_utf8(read(&ref_path)).unwrap());
    let mut rep = Report::default();
    let r_isos = r.get("isochrones").arr();
    rep.isochrones = (out.isochrones.len(), r_isos.len());
    for (k, (mine, theirs)) in out.isochrones.iter().zip(r_isos).enumerate() {
        let t = theirs.f("time_ms") as i64;
        let d = theirs.f("delta_s");
        let rings = theirs.get("rings").arr();
        let mut why = None;
        rep.max_delta_diff_s = rep.max_delta_diff_s.max((mine.delta_s - d).abs());
        if mine.time_ms != t {
            why = Some(format!("time {} vs {}", mine.time_ms, t));
        } else if (mine.delta_s - d).abs() > DELTA_TOL_S {
            why = Some(format!("delta {} vs {}", mine.delta_s, d));
        } else if mine.rings.len() != rings.len() {
            why = Some(format!("rings {} vs {}", mine.rings.len(), rings.len()));
        } else {
            for (i, (mr, tr)) in mine.rings.iter().zip(rings).enumerate() {
                let pts = tr.get("points").arr();
                if mr.points.len() != pts.len() {
                    why = Some(format!(
                        "ring {i}: {} vs {} points",
                        mr.points.len(),
                        pts.len()
                    ));
                    break;
                }
                if mr.inverted != tr.get("inverted").bool_or(false) {
                    why = Some(format!("ring {i}: inverted differs"));
                    break;
                }
                for (p, q) in mr.points.iter().zip(pts) {
                    let q = q.arr();
                    let dd = (p.lat_deg - q[0].num().unwrap())
                        .abs()
                        .max((p.lon_deg - q[1].num().unwrap()).abs());
                    if dd > rep.max_ring_diff_deg {
                        rep.max_ring_diff_deg = dd;
                    }
                    if dd > 0.0 && rep.first_point_diff.is_none() {
                        rep.first_point_diff = Some((k, dd));
                    }
                }
            }
        }
        if let Some(w) = why
            && rep.structure_diff.is_none()
        {
            rep.structure_diff = Some(format!("isochrone {k}: {w}"));
        }
    }
    let ref_arrival = r.f("arrival_ms") as i64;
    rep.arrival_diff_ms = out.arrival_ms.unwrap_or(-1) - ref_arrival;
    let r_route = r.get("route").arr();
    rep.route_len = (out.route.len(), r_route.len());
    for (mine, theirs) in out.route.iter().zip(r_route) {
        let dd = (mine.at.lat_deg - theirs.f("lat"))
            .abs()
            .max((mine.at.lon_deg - theirs.f("lon")).abs());
        rep.max_route_diff_deg = rep.max_route_diff_deg.max(dd);
        if mine.time_ms != theirs.f("time_ms") as i64 {
            rep.route_time_diffs += 1;
        }
        if let (Some(l), leg @ J::Obj(_)) = (&mine.leg, theirs.get("leg")) {
            let pairs = [
                (l.cog_deg, leg.f("cog"), true),
                (l.sog_kn, leg.f("sog"), false),
                (l.ctw_deg, leg.f("ctw"), true),
                (l.stw_kn, leg.f("stw"), false),
                (l.tws_kn, leg.f("tws"), false),
                (l.twd_deg, leg.f("twd"), true),
                (l.twa_deg, leg.f("twa"), true),
                (l.current_kn, leg.f("current_kn"), false),
                (l.current_dir_deg, leg.f("current_dir"), true),
                (l.dt_s, leg.f("dt_s"), false),
            ];
            for (i, (a, b, ang)) in pairs.into_iter().enumerate() {
                let dd = if ang { angle_diff(a, b) } else { (a - b).abs() };
                if dd.is_nan() {
                    rep.max_leg_diff[i] = f64::INFINITY;
                } else if dd > rep.max_leg_diff[i] {
                    rep.max_leg_diff[i] = dd;
                }
            }
        } else if mine.leg.is_some() != matches!(theirs.get("leg"), J::Obj(_)) {
            rep.max_leg_diff[0] = f64::INFINITY;
        }
    }
    rep
}

/// Achieved against the classic C++ (g++ -O2 -ffp-contract=off, glibc libm)
/// on the three scenarios: isochrone points within 8e-11° (one or two steps
/// of the 2e-11° snap: `libm` and glibc differ in the last bit now and then),
/// step lengths within 9e-7 s, the arrival to the millisecond, the route
/// within 4e-11° and its figures within 1e-6. These limits sit one order of
/// magnitude above that.
const POINT_TOL_DEG: f64 = 1e-9;
const DELTA_TOL_S: f64 = 1e-5;
const LEG_TOL: f64 = 1e-5;

fn assert_matches_classic(name: &str) {
    let rep = compare(name);
    assert_eq!(
        rep.isochrones.0, rep.isochrones.1,
        "{name}: number of isochrones"
    );
    assert!(
        rep.structure_diff.is_none(),
        "{name}: first isochrone that differs: {:?}",
        rep.structure_diff
    );
    assert!(
        rep.max_ring_diff_deg <= POINT_TOL_DEG,
        "{name}: a point is {} deg off",
        rep.max_ring_diff_deg
    );
    assert!(rep.max_delta_diff_s <= DELTA_TOL_S, "{name}: {rep:?}");
    assert_eq!(rep.arrival_diff_ms, 0, "{name}: arrival");
    assert_eq!(rep.route_len.0, rep.route_len.1, "{name}: route length");
    assert!(rep.max_route_diff_deg <= POINT_TOL_DEG, "{name}: {rep:?}");
    assert_eq!(rep.route_time_diffs, 0, "{name}: route times");
    for (i, d) in rep.max_leg_diff.iter().enumerate() {
        assert!(*d <= LEG_TOL, "{name}: leg figure {i} is {d} off: {rep:?}");
    }
}

#[test]
fn spike_matches_the_classic_arrival_10_0301_h() {
    // 60 nm east, wind from the west: the classic's arrival is 10.0301 h
    let (_, out) = run_scenario("spike");
    assert_eq!(out.finish, Finish::Reached);
    let h = (out.arrival_ms.unwrap() - 1_798_761_600_000) as f64 / 3_600_000.0;
    assert!((h - 10.0301).abs() < 5e-5, "{h}");
    assert_matches_classic("spike");
}

#[test]
fn veering_wind_matches_the_classic() {
    // the classic cannot sail the last leg here (its heading loop, see
    // `propagate_to_end`), so the arrival is the end of the step and the
    // route stops at the nearest point: both sides agree on that too
    let (_, out) = run_scenario("veering");
    assert_eq!(out.finish, Finish::Reached);
    assert!(
        out.warnings
            .contains(&isochrone::result::Warning::ArrivalEstimated)
    );
    assert_matches_classic("veering");
}

#[test]
fn cross_current_with_runge_kutta_matches_the_classic() {
    assert_matches_classic("current");
}
