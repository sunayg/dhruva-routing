// SPDX-License-Identifier: GPL-3.0-or-later
//
// Task A5 tests: one step from one point (the classic `Position::Propagate`).
//
// Reference numbers (`a5_golden_data.rs`) come from the classic
// weather_routing_pi v1.15.45.7 itself, run by `reference/propagate-harness`
// (g++ -O2 -ffp-contract=off, glibc libm); see that file for the cases.
//
// `position_constructor_basic` follows `test/Position_tests.cpp`
// (`PositionTest.ConstructorBasic`) of that release. The upstream file
// carries no copyright notice of its own; the plugin is
// Copyright (C) 2015 by OpenCPN development team (GPL-3.0-or-later).

mod a5_golden_data;

use a5_golden_data::{GOLDEN, Golden};
use isochrone::config::{BoatModel, Config, Integrator};
use isochrone::geo::{LatLon, gc_inverse};
use isochrone::position::{DataMask, Position, PropagationError};
use isochrone::propagate::{Counts, PropagateOutcome, propagate};
use isochrone::weather::{GridWeather, Waves, Weather};
use isochrone::wgrid::Grid;
use polar::{Boat, Polar, PowerProfile, Table};
use std::path::PathBuf;

const T0: i64 = 1_798_761_600_000; // 2027-01-01T00:00:00Z
const HOUR_MS: i64 = 3_600_000;

fn testdata() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../testdata")
}

fn grid(name: &str) -> Grid {
    let bytes = std::fs::read(testdata().join("a5").join(name)).expect("testdata/a5 file");
    Grid::parse(&bytes).expect("wgrid")
}

fn grid_weather(wind: &str, current: Option<&str>) -> GridWeather {
    let w = GridWeather::new(grid(wind)).expect("wind");
    match current {
        Some(c) => w.with_current(grid(c)).expect("current"),
        None => w,
    }
}

fn polar(name: &str) -> Polar {
    let bytes = std::fs::read(testdata().join("polars").join(name)).expect("polar file");
    Polar::open_bytes(name, &bytes).expect("polar")
}

/// Distance on the WGS84 ellipsoid, the figure the classic `ll_gc_ll` steps by.
fn dist_nm(a: LatLon, b: LatLon) -> f64 {
    gc_inverse(a, b).1
}

fn ll(lat_deg: f64, lon_deg: f64) -> LatLon {
    LatLon { lat_deg, lon_deg }
}

/// What `propagate-harness` builds for a case, except the weather.
struct Case {
    wind: &'static str,
    current: Option<&'static str>,
    polar: &'static str,
    t_ms: i64,
    cfg_tweak: fn(&mut Config),
    /// keep the classic 90° / 120° diverted and search limits (the
    /// harness otherwise opens both to 180 so a case shows one rule)
    classic_limits: bool,
    parent: Option<(f64, f64, usize)>, // (parent_heading, parent_bearing, polar)
    /// the point stepped from (the harness's `lat`, `lon`)
    point: (f64, f64),
    /// the route, start then end, as given to `set_route` (the harness's
    /// `slat`, `slon`, `elat`, `elon`)
    route: ((f64, f64), (f64, f64)),
    /// a boat file in testdata/polars instead of the one polar
    boat_xml: Option<&'static str>,
}

fn case(name: &str) -> Case {
    let mut c = Case {
        wind: "wind-uniform.wgrid",
        current: None,
        polar: "cruiser-35ft.pol",
        t_ms: T0,
        cfg_tweak: |_| {},
        classic_limits: false,
        parent: None,
        point: (50.0, -5.0),
        route: ((50.0, -5.0), (50.0, -3.0)),
        boat_xml: None,
    };
    match name {
        "fan_flat_w270" => {
            c.wind = "wind-w270.wgrid";
            c.polar = "flat-6kn.pol";
            c.cfg_tweak = |g| g.by_deg = 15.0;
        }
        "fan_cruiser_by5" | "newton_uniform" => {}
        "classic_defaults" => {
            c.classic_limits = true;
            c.parent = Some((60.0, 100.0, 0));
        }
        "newton_veering" => c.wind = "wind-veering.wgrid",
        "rk_veering" => {
            c.wind = "wind-veering.wgrid";
            c.cfg_tweak = |g| g.integrator = Integrator::RungeKutta;
        }
        "rk_uniform" => c.cfg_tweak = |g| g.integrator = Integrator::RungeKutta,
        "current_newton" => c.current = Some("current.wgrid"),
        "current_rk" => {
            c.current = Some("current.wgrid");
            c.wind = "wind-veering.wgrid";
            c.cfg_tweak = |g| g.integrator = Integrator::RungeKutta;
        }
        "tack_penalty" => {
            c.parent = Some((-50.0, 60.0, 0));
            c.cfg_tweak = |g| {
                g.tacking_time_s = 60.0;
                g.jibing_time_s = 90.0;
                g.by_deg = 15.0;
            };
        }
        "tack_none" => {
            c.parent = Some((-50.0, 60.0, 0));
            c.cfg_tweak = |g| g.by_deg = 15.0;
        }
        "motor" => {
            c.cfg_tweak = |g| {
                g.use_motor = true;
                g.motor_speed_threshold_kn = 6.0;
                g.motor_speed_kn = 5.0;
                g.by_deg = 15.0;
            }
        }
        "efficiency_day" | "efficiency_night" => {
            if name == "efficiency_day" {
                c.t_ms = T0 + 12 * HOUR_MS;
            }
            c.cfg_tweak = |g| {
                g.upwind_efficiency = 0.9;
                g.downwind_efficiency = 0.8;
                g.night_efficiency = 0.7;
                g.by_deg = 15.0;
            };
        }
        "optimize_tacking" => {
            c.cfg_tweak = |g| {
                g.optimize_tacking = true;
                g.by_deg = 15.0;
            }
        }
        "c_max_true_wind" => c.cfg_tweak = |g| g.max_true_wind_kn = 5.0,
        "c_max_latitude" => c.cfg_tweak = |g| g.max_latitude_deg = 40.0,
        "c_wind_vs_current" => {
            c.current = Some("current.wgrid");
            c.cfg_tweak = |g| g.wind_vs_current = -50.0;
        }
        "c_max_course_angle" => {
            c.wind = "wind-w270.wgrid";
            c.cfg_tweak = |g| {
                g.max_course_angle_deg = 40.0;
                g.by_deg = 15.0;
            };
        }
        "c_max_diverted_course" => {
            c.wind = "wind-w270.wgrid";
            c.cfg_tweak = |g| {
                g.max_diverted_course_deg = 30.0;
                g.by_deg = 15.0;
            };
        }
        "c_max_apparent_wind" => {
            c.cfg_tweak = |g| {
                g.max_apparent_wind_kn = 16.0;
                g.by_deg = 15.0;
            }
        }
        "c_search_angle" => {
            c.parent = Some((60.0, 90.0, 0));
            c.cfg_tweak = |g| {
                g.max_search_angle_deg = 60.0;
                g.by_deg = 15.0;
            };
        }
        "c_search_angle_wrap" => {
            c.parent = Some((60.0, 350.0, 0));
            c.cfg_tweak = |g| {
                g.max_search_angle_deg = 60.0;
                g.by_deg = 15.0;
            };
        }
        "light_no_parent" | "light_parent" => {
            c.parent = (name == "light_parent").then_some((-50.0, 60.0, 0));
            c.cfg_tweak = |g| {
                g.wind_strength = 0.15;
                g.by_deg = 15.0;
            };
        }
        "wind_above_polar" => {
            c.wind = "wind-w270.wgrid";
            c.polar = "racer-light.pol";
            c.cfg_tweak = |g| g.by_deg = 15.0;
        }
        // wind against current, with a positive threshold either side of the
        // dot product (-11.9024) at the start point
        "c_wind_vs_current_refuse" | "c_wind_vs_current_pass" => {
            c.current = Some("current-nw.wgrid");
            c.cfg_tweak = if name.ends_with("refuse") {
                |g| {
                    g.wind_vs_current = 11.9;
                    g.by_deg = 15.0;
                }
            } else {
                |g| {
                    g.wind_vs_current = 11.91;
                    g.by_deg = 15.0;
                }
            };
        }
        // night at other places
        "night_170e" | "day_170e" => {
            c.wind = "wind-170e.wgrid";
            c.point = (40.0, 170.0);
            c.route = ((40.0, 170.0), (40.0, 172.0));
            if name == "night_170e" {
                c.t_ms = T0 + 12 * HOUR_MS;
            }
            c.cfg_tweak = night_efficiencies;
        }
        "night_200e_positive" => {
            c.wind = "wind-200e.wgrid";
            c.point = (40.0, 200.0);
            c.route = ((40.0, -160.0), (40.0, -158.0));
            c.t_ms = T0 + 12 * HOUR_MS;
            c.cfg_tweak = night_efficiencies;
        }
        "night_70n_midnight_sun" => {
            c.wind = "wind-70n-summer.wgrid";
            c.point = (70.0, 6.0);
            c.route = ((70.0, 6.0), (70.0, 8.0));
            c.t_ms = T0 + 171 * 24 * HOUR_MS + 6 * HOUR_MS;
            c.cfg_tweak = night_efficiencies;
        }
        "motor_night" => {
            c.cfg_tweak = |g| {
                g.use_motor = true;
                g.motor_speed_threshold_kn = 6.0;
                g.motor_speed_kn = 5.0;
                night_efficiencies(g);
            }
        }
        // more coverage
        "c_diverted_course_near_end" => {
            c.point = (50.0, -3.08);
            c.cfg_tweak = |g| {
                g.max_diverted_course_deg = 30.0;
                g.by_deg = 15.0;
            };
        }
        "c_max_course_angle_near_end" => {
            c.point = (50.01, -3.3);
            c.cfg_tweak = |g| {
                g.max_course_angle_deg = 30.0;
                g.by_deg = 15.0;
            };
        }
        "sail_plan_change_two_polars" => {
            c.boat_xml = Some("two-sail.xml");
            c.parent = Some((60.0, 90.0, 1));
            c.cfg_tweak = |g| {
                g.sail_plan_change_time_s = 300.0;
                g.by_deg = 15.0;
            };
        }
        "antimeridian" => {
            c.wind = "wind-180.wgrid";
            c.point = (40.0, 179.98);
            c.route = ((40.0, 179.5), (40.0, -179.5));
            c.cfg_tweak = |g| g.by_deg = 15.0;
        }
        "fewer_than_three" => {
            c.wind = "wind-w270.wgrid";
            c.polar = "flat-6kn.pol";
            c.parent = Some((0.0, 270.0, 0));
            c.cfg_tweak = |g| {
                g.max_search_angle_deg = 10.0;
                g.by_deg = 15.0;
            };
        }
        "rk_tack_penalty" => {
            c.wind = "wind-veering.wgrid";
            c.parent = Some((-50.0, 60.0, 0));
            c.cfg_tweak = |g| {
                g.integrator = Integrator::RungeKutta;
                g.tacking_time_s = 60.0;
                g.jibing_time_s = 90.0;
                g.by_deg = 15.0;
            };
        }
        "rk_optimize_tacking" => {
            c.wind = "wind-veering.wgrid";
            c.cfg_tweak = |g| {
                g.integrator = Integrator::RungeKutta;
                g.optimize_tacking = true;
                g.by_deg = 15.0;
            };
        }
        other => panic!("no case {other}"),
    }
    c
}

fn night_efficiencies(g: &mut Config) {
    g.upwind_efficiency = 0.9;
    g.downwind_efficiency = 0.8;
    g.night_efficiency = 0.7;
    g.by_deg = 15.0;
}

/// A config like the harness's: start (50, −5), end (50, −3).
fn base_config(model: BoatModel, classic_limits: bool) -> Config {
    base_config_route(model, classic_limits, ll(50.0, -5.0), ll(50.0, -3.0))
}

fn base_config_route(model: BoatModel, classic_limits: bool, start: LatLon, end: LatLon) -> Config {
    let mut cfg = Config::new(model);
    cfg.set_route(start, end);
    if !classic_limits {
        cfg.max_diverted_course_deg = 180.0;
        cfg.max_search_angle_deg = 180.0;
    }
    cfg
}

fn sail(polar_file: &str) -> BoatModel {
    BoatModel::Sail(Boat {
        polars: vec![polar(polar_file)],
    })
}

/// The point of most harness cases: 50°N 5°W, with the case's parent.
fn start_point(parent: Option<(f64, f64, usize)>) -> Position {
    start_point_at(ll(50.0, -5.0), parent)
}

fn start_point_at(at: LatLon, parent: Option<(f64, f64, usize)>) -> Position {
    let mut p = Position::start(at);
    if let Some((heading, bearing, polar)) = parent {
        p.parent = Some(0);
        p.parent_at = Some(ll(50.0, -5.1));
        p.parent_heading_deg = heading;
        p.parent_bearing_deg = bearing;
        p.polar = Some(polar);
    }
    p
}

fn run_case(name: &str) -> (Config, PropagateOutcome) {
    let c = case(name);
    let model = match c.boat_xml {
        Some(xml) => {
            let text = std::fs::read_to_string(testdata().join("polars").join(xml)).expect("xml");
            let mut load = |n: &str| std::fs::read(testdata().join("polars").join(n)).ok();
            BoatModel::Sail(Boat::parse(xml, &text, &mut load).expect("boat"))
        }
        None => sail(c.polar),
    };
    let ((slat, slon), (elat, elon)) = c.route;
    let mut cfg = base_config_route(model, c.classic_limits, ll(slat, slon), ll(elat, elon));
    cfg.currents = c.current.is_some();
    (c.cfg_tweak)(&mut cfg);
    let w = grid_weather(c.wind, c.current);
    let p = start_point_at(ll(c.point.0, c.point.1), c.parent);
    let out = propagate(&p, 0, 3600.0, c.t_ms, &cfg, &w);
    (cfg, out)
}

fn golden(name: &str) -> &'static Golden {
    GOLDEN.iter().find(|g| g.name == name).expect("golden case")
}

type Pick = fn(&Counts) -> u32;

/// Exact: the polar keeps its speeds as `f32` like the classic `float`, and
/// both sides use the same expression order, so every child is the same
/// double (checked with `-ffp-contract=off` on the C++ side).
const POS_TOL_DEG: f64 = 0.0;

fn same_angle(a: f64, b: f64) -> bool {
    (a.is_nan() && b.is_nan()) || (a - b).abs() < 1e-9
}

/// The candidates are the classic's children: same count, and (round the
/// ring to the same starting point) the same places, polars, counts, masks
/// and angles.
fn assert_matches_classic(name: &str, out: &PropagateOutcome) {
    let g = golden(name);
    assert_eq!(
        out.candidates.len(),
        g.points.len(),
        "{name}: number of children"
    );
    let err = match g.error {
        0 => PropagationError::NoError,
        3 => PropagationError::ExceededMaxLatitude,
        5 => PropagationError::ExceededMaxWind,
        6 => PropagationError::ExceededWindVsCurrent,
        15 => PropagationError::NoValidAngles,
        e => panic!("golden error {e}"),
    };
    assert_eq!(out.error, err, "{name}: error");
    if g.points.is_empty() {
        return;
    }
    // the classic ring starts at its first skip point; find that point here
    let first = &g.points[0];
    let start = out
        .candidates
        .iter()
        .position(|c| {
            (c.at.lat_deg - first[0]).abs() <= POS_TOL_DEG
                && (c.at.lon_deg - first[1]).abs() <= POS_TOL_DEG
                && same_angle(c.parent_heading_deg, first[6])
        })
        .unwrap_or_else(|| panic!("{name}: first classic point not among the children"));
    let n = out.candidates.len();
    for (k, want) in g.points.iter().enumerate() {
        let got = &out.candidates[(start + k) % n];
        let what = format!("{name} point {k}");
        if std::env::var("A5_DIFFS").is_ok() {
            eprintln!(
                "DIFF {name} {k} dlat={:e} dlon={:e}",
                got.at.lat_deg - want[0],
                got.at.lon_deg - want[1]
            );
        }
        assert!(
            (got.at.lat_deg - want[0]).abs() <= POS_TOL_DEG,
            "{what}: lat {} vs {}",
            got.at.lat_deg,
            want[0]
        );
        assert!(
            (got.at.lon_deg - want[1]).abs() <= POS_TOL_DEG,
            "{what}: lon {} vs {}",
            got.at.lon_deg,
            want[1]
        );
        assert_eq!(
            got.polar.map_or(-1.0, |p| p as f64),
            want[2],
            "{what}: polar"
        );
        assert_eq!(f64::from(got.tacks), want[3], "{what}: tacks");
        assert_eq!(f64::from(got.jibes), want[4], "{what}: jibes");
        assert_eq!(f64::from(got.data_mask.0), want[5], "{what}: data mask");
        assert!(
            same_angle(got.parent_heading_deg, want[6]),
            "{what}: parent heading {} vs {}",
            got.parent_heading_deg,
            want[6]
        );
        assert!(
            same_angle(got.parent_bearing_deg, want[7]),
            "{what}: parent bearing {} vs {}",
            got.parent_bearing_deg,
            want[7]
        );
        assert_eq!(
            f64::from(u8::from(got.propagated)),
            want[8],
            "{what}: propagated"
        );
    }
}

/// Every angle tried ends as a child or in one count, never both, never
/// neither.
fn assert_accounted(angles: usize, out: &PropagateOutcome) {
    let c = &out.rejections;
    let heading_counts = c.outside_search_angle
        + c.polar_constraints
        + c.boat_speed
        + c.power_limit
        + c.rk_step
        + c.max_course_angle
        + c.max_diverted_course
        + c.max_apparent_wind;
    if out.candidates.is_empty() && out.error != PropagationError::NoValidAngles {
        assert_eq!(c.total(), 1, "a refused point counts once: {c:?}");
        return;
    }
    // a dropped point (fewer than 3) loses its few children as well
    let kept = if out.error == PropagationError::NoValidAngles {
        angles - heading_counts as usize
    } else {
        out.candidates.len()
    };
    assert_eq!(
        kept + heading_counts as usize,
        angles,
        "children and counts must add up to the angles tried: {c:?}"
    );
}

// ---------------------------------------------------------------- tests ----

#[test]
fn position_constructor_basic() {
    // test/Position_tests.cpp, PositionTest.ConstructorBasic
    let p = Position::new(
        ll(10.0, 20.0),
        None,
        179.0,
        181.0,
        None,
        0,
        0,
        0,
        DataMask::NONE,
        false,
    );
    assert!((p.at.lat_deg - 10.0).abs() < 1e-12);
    assert!((p.at.lon_deg - 20.0).abs() < 1e-12);
    assert_eq!(p.parent_heading_deg, 179.0);
    assert_eq!(p.parent_bearing_deg, 181.0);
    assert_eq!(p.polar, None);
    assert_eq!((p.tacks, p.jibes, p.sail_plan_changes), (0, 0, 0));
    assert_eq!(p.data_mask, DataMask::NONE);
    assert!(!p.data_deficient);
    assert!(!p.propagated);
}

#[test]
fn position_is_snapped_to_the_classic_epsilon() {
    let p = Position::start(ll(50.000_000_000_004, -5.000_000_000_004));
    // 2e-11 grid: the offset 4e-12 rounds to the nearest grid point
    assert!((p.at.lat_deg - 50.0).abs() < 1e-11);
    assert!((p.at.lon_deg + 5.0).abs() < 1e-11);
}

#[test]
fn config_matches_the_classic_route_setup() {
    // DegreeSteps size and StartEndBearing, as the classic Update() makes them
    let cfg = base_config(sail("cruiser-35ft.pol"), true);
    assert_eq!(cfg.degree_steps().len(), golden("fan_cruiser_by5").steps);
    assert!((cfg.start_end_bearing_deg - golden("fan_cruiser_by5").bearing_deg).abs() < 1e-9);
    let mut c15 = cfg.clone();
    c15.by_deg = 15.0;
    assert_eq!(c15.degree_steps().len(), 24);
    // 0 and 180 once, the rest on both sides
    let s = c15.degree_steps();
    assert_eq!(s.first().copied(), Some(-165.0));
    assert!(s.contains(&0.0) && s.contains(&180.0) && !s.contains(&-180.0));
    // the classic defaults
    assert_eq!(cfg.max_search_angle_deg, 120.0);
    assert_eq!(cfg.max_diverted_course_deg, 90.0);
    assert_eq!(cfg.max_true_wind_kn, 50.0);
    assert_eq!(cfg.integrator, Integrator::Newton);
    assert!(!cfg.use_motor && cfg.motor_speed_threshold_kn == 2.0 && cfg.motor_speed_kn == 5.0);
}

#[test]
fn new_route_defaults_differ_from_the_struct_defaults() {
    let flat = || sail("flat-6kn.pol");
    // `Config::new`: the classic `RouteMapConfiguration` / `DefaultConfiguration`
    // values (0…180 by 5, diverted course 90°)
    let classic = Config::new(flat());
    assert_eq!(classic.step, isochrone::config::Step::Fixed(3600.0));
    assert_eq!(classic.integrator, Integrator::Newton);
    assert_eq!(
        (classic.from_deg, classic.to_deg, classic.by_deg),
        (0.0, 180.0, 5.0)
    );
    assert_eq!(classic.max_diverted_course_deg, 90.0);
    // `Config::new_route_defaults`: what a new route starts with (design §3.2)
    let n = Config::new_route_defaults(flat());
    assert_eq!(n.step, isochrone::config::Step::Fixed(3600.0));
    assert_eq!(n.integrator, Integrator::Newton);
    assert_eq!((n.from_deg, n.to_deg, n.by_deg), (40.0, 160.0, 10.0));
    assert_eq!(n.max_diverted_course_deg, 120.0);
    assert_eq!(n.max_course_angle_deg, 180.0);
    assert_eq!(n.max_search_angle_deg, 120.0);
    assert_eq!(n.max_true_wind_kn, 50.0);
    assert_eq!(n.max_apparent_wind_kn, 50.0);
    assert_eq!(n.max_swell_m, 20.0);
    assert_eq!(n.max_latitude_deg, 90.0);
    assert_eq!(
        (n.tacking_time_s, n.jibing_time_s, n.sail_plan_change_time_s),
        (0.0, 0.0, 0.0)
    );
    assert!(!n.use_motor && !n.currents && !n.optimize_tacking && !n.inverted_regions);
    // 40…160 by 10 on both tacks: 13 angles each side = 26 headings
    assert_eq!(n.degree_steps().len(), 26);
}

#[test]
fn flat_polar_uniform_wind_fans_24_headings() {
    let (_, out) = run_case("fan_flat_w270");
    assert_eq!(out.candidates.len(), 24);
    assert_eq!(out.error, PropagationError::NoError);
    assert_eq!(out.rejections, Counts::default());
    assert_matches_classic("fan_flat_w270", &out);
    // a flat 6 kn polar and an hour: every child is 6 nm from the start
    for c in &out.candidates {
        let d = dist_nm(ll(50.0, -5.0), c.at);
        assert!((d - 6.0).abs() < 0.02, "distance {d}");
    }
}

#[test]
fn newton_and_cruiser_fan_match_the_classic() {
    for name in [
        "fan_cruiser_by5",
        "newton_uniform",
        "newton_veering",
        "classic_defaults",
    ] {
        let (cfg, out) = run_case(name);
        assert_matches_classic(name, &out);
        assert_accounted(cfg.degree_steps().len(), &out);
    }
}

#[test]
fn rk4_equals_newton_in_uniform_wind() {
    let (_, newton) = run_case("newton_uniform");
    let (_, rk) = run_case("rk_uniform");
    assert_matches_classic("rk_uniform", &rk);
    assert_eq!(newton.candidates.len(), rk.candidates.len());
    for (a, b) in newton.candidates.iter().zip(&rk.candidates) {
        // the classic itself differs by up to 1.2e-6° (13 cm) here; cause not traced
        assert!((a.at.lat_deg - b.at.lat_deg).abs() < 1e-5, "lat");
        assert!((a.at.lon_deg - b.at.lon_deg).abs() < 1e-5, "lon");
    }
}

#[test]
fn rk4_differs_in_veering_wind() {
    let (_, newton) = run_case("newton_veering");
    let (_, rk) = run_case("rk_veering");
    assert_matches_classic("rk_veering", &rk);
    assert_matches_classic("newton_veering", &newton);
    let biggest = newton
        .candidates
        .iter()
        .zip(&rk.candidates)
        .map(|(a, b)| dist_nm(a.at, b.at))
        .fold(0.0, f64::max);
    assert!(
        biggest > 0.05,
        "RK4 should move a child by more than 0.05 nm, got {biggest}"
    );
}

#[test]
fn current_adds_to_ground_speed() {
    let (_, calm) = run_case("newton_uniform");
    let (_, flowing) = run_case("current_newton");
    assert_matches_classic("current_newton", &flowing);
    assert_matches_classic("current_rk", &run_case("current_rk").1);
    // the current in the grid is about 0.5 kn towards NE (0.4 east, 0.3
    // north m/s at the start, and the classic flips it): the middle of the
    // fan moves by about the current times an hour
    let mean = |o: &PropagateOutcome| {
        let n = o.candidates.len() as f64;
        (
            o.candidates.iter().map(|c| c.at.lat_deg).sum::<f64>() / n,
            o.candidates.iter().map(|c| c.at.lon_deg).sum::<f64>() / n,
        )
    };
    let (a, b) = (mean(&calm), mean(&flowing));
    let shift_nm = dist_nm(ll(a.0, a.1), ll(b.0, b.1));
    // |(0.4, 0.3)| m/s = 0.97 kn; the fan keeps a different shape, so only a band
    assert!(shift_nm > 0.2 && shift_nm < 2.5, "mean shift {shift_nm} nm");
    // and a child straight downstream really is further than without
    let far = |o: &PropagateOutcome| {
        o.candidates
            .iter()
            .map(|c| dist_nm(ll(50.0, -5.0), c.at))
            .fold(0.0, f64::max)
    };
    assert!(far(&flowing) > far(&calm));
}

#[test]
fn tack_penalty_shortens_step() {
    let (_, with) = run_case("tack_penalty");
    let (_, without) = run_case("tack_none");
    assert_matches_classic("tack_penalty", &with);
    assert_matches_classic("tack_none", &without);
    assert_eq!(with.candidates.len(), without.candidates.len());
    let mut tacks = 0;
    let mut jibes = 0;
    for (a, b) in with.candidates.iter().zip(&without.candidates) {
        let da = dist_nm(ll(50.0, -5.0), a.at);
        let db = dist_nm(ll(50.0, -5.0), b.at);
        let (expect_s, kind) = match (a.tacked, a.jibed) {
            (true, false) => (3600.0 - 60.0, "tack"),
            (false, true) => (3600.0 - 90.0, "jibe"),
            _ => (3600.0, "none"),
        };
        assert!(
            (da - db * expect_s / 3600.0).abs() < 0.01,
            "{kind}: {da} nm with, {db} nm without"
        );
        tacks += u32::from(a.tacked);
        jibes += u32::from(a.jibed);
        assert_eq!(a.tacks, u32::from(a.tacked));
        assert_eq!(a.jibes, u32::from(a.jibed));
        assert_eq!((a.tacks, a.jibes), (b.tacks, b.jibes));
    }
    assert!(
        tacks > 0 && jibes > 0,
        "both kinds must occur: {tacks}, {jibes}"
    );
}

#[test]
fn motor_below_threshold() {
    let (_, out) = run_case("motor");
    assert_matches_classic("motor", &out);
    let motored: Vec<_> = out
        .candidates
        .iter()
        .filter(|c| (dist_nm(ll(50.0, -5.0), c.at) - 5.0).abs() < 0.02)
        .collect();
    assert!(
        !motored.is_empty(),
        "some heading is slower than 6 kn and motors at 5 kn"
    );
    assert!(
        motored
            .iter()
            .all(|c| c.data_mask.contains(DataMask::MOTOR_USED))
    );
    // the mask is the classic's: once the engine ran it stays on the later children
    let first_motor = out
        .candidates
        .iter()
        .position(|c| c.data_mask.contains(DataMask::MOTOR_USED))
        .unwrap();
    assert!(
        out.candidates[first_motor..]
            .iter()
            .all(|c| c.data_mask.contains(DataMask::MOTOR_USED))
    );
}

#[test]
fn efficiencies_and_night() {
    let (_, day) = run_case("efficiency_day");
    let (_, night) = run_case("efficiency_night");
    assert_matches_classic("efficiency_day", &day);
    assert_matches_classic("efficiency_night", &night);
    assert!(
        night
            .candidates
            .iter()
            .all(|c| c.data_mask.contains(DataMask::NIGHT_TIME))
    );
    assert!(
        day.candidates
            .iter()
            .all(|c| !c.data_mask.contains(DataMask::NIGHT_TIME))
    );
}

#[test]
fn optimize_tacking_and_wind_above_the_polar() {
    for name in [
        "optimize_tacking",
        "wind_above_polar",
        "light_no_parent",
        "light_parent",
    ] {
        let (_, out) = run_case(name);
        assert_matches_classic(name, &out);
    }
}

#[test]
fn each_constraint_rejects_and_is_counted() {
    // the whole point refused
    let whole: [(&str, PropagationError, Pick); 4] = [
        (
            "c_wind_vs_current_refuse",
            PropagationError::ExceededWindVsCurrent,
            |c| c.wind_vs_current,
        ),
        ("c_max_true_wind", PropagationError::ExceededMaxWind, |c| {
            c.max_true_wind
        }),
        (
            "c_max_latitude",
            PropagationError::ExceededMaxLatitude,
            |c| c.max_latitude,
        ),
        (
            "c_wind_vs_current",
            PropagationError::ExceededWindVsCurrent,
            |c| c.wind_vs_current,
        ),
    ];
    for (name, err, pick) in whole {
        let (_, out) = run_case(name);
        assert_matches_classic(name, &out);
        assert!(out.candidates.is_empty(), "{name}");
        assert_eq!(out.error, err, "{name}");
        assert_eq!(pick(&out.rejections), 1, "{name}");
        assert_eq!(out.rejections.total(), 1, "{name}");
    }
    // one heading at a time
    let per_heading: [(&str, Pick); 5] = [
        ("c_max_course_angle", |c| c.max_course_angle),
        ("c_max_diverted_course", |c| c.max_diverted_course),
        ("c_max_apparent_wind", |c| c.max_apparent_wind),
        ("c_search_angle", |c| c.outside_search_angle),
        ("c_search_angle_wrap", |c| c.outside_search_angle),
    ];
    for (name, pick) in per_heading {
        let (cfg, out) = run_case(name);
        assert_matches_classic(name, &out);
        assert!(pick(&out.rejections) > 0, "{name}: {:?}", out.rejections);
        assert_accounted(cfg.degree_steps().len(), &out);
    }
    // the search-angle rule adds one point behind the parent that is not
    // propagated again
    let (_, out) = run_case("c_search_angle");
    let behind: Vec<_> = out.candidates.iter().filter(|c| c.propagated).collect();
    assert_eq!(behind.len(), 1);
    // 5 % of the way from the parent (50, -5.1) to here (50, -5.0)... as the
    // classic does it: 0.05 here + 0.95 parent
    assert!((behind[0].at.lon_deg - (0.05 * -5.0 + 0.95 * -5.1)).abs() < 1e-9);
    assert!((behind[0].at.lat_deg - 50.0).abs() < 1e-9);
}

/// A weather with a wind we choose and, optionally, waves.
struct Fixed {
    wind: Option<(f64, f64)>,
    waves: Option<Waves>,
}

impl Weather for Fixed {
    fn covers(&self, _: i64, _: bool) -> isochrone::weather::Coverage {
        isochrone::weather::Coverage::Covered
    }
    fn wind(&self, _: LatLon, _: i64) -> Option<(f64, f64)> {
        None // not used: propagate asks for the polar form
    }
    fn current(&self, _: LatLon, _: i64) -> Option<(f64, f64)> {
        None
    }
    fn waves(&self, _: LatLon, _: i64) -> Option<Waves> {
        self.waves
    }
    fn wind_polar(&self, _: LatLon, _: i64) -> Option<(f64, f64)> {
        self.wind
    }
    fn current_polar(&self, _: LatLon, _: i64) -> Option<(f64, f64)> {
        None
    }
}

fn flat_sail_config() -> Config {
    let mut cfg = base_config(sail("flat-6kn.pol"), false);
    cfg.by_deg = 15.0;
    cfg
}

#[test]
fn swell_over_the_limit_refuses_the_point() {
    let cfg = flat_sail_config();
    let w = Fixed {
        wind: Some((6.0, 270.0)),
        waves: Some(Waves {
            hs_m: 25.0,
            dir_from_deg: 270.0,
        }),
    };
    let out = propagate(&start_point(None), 0, 3600.0, T0, &cfg, &w);
    assert!(out.candidates.is_empty());
    assert_eq!(out.error, PropagationError::ExceededMaxSwell);
    assert_eq!(out.rejections.max_swell, 1);
    assert_eq!(out.rejections.total(), 1);
    // under the limit, and with no wave data at all (NaN passes, as classic)
    for waves in [
        Some(Waves {
            hs_m: 3.0,
            dir_from_deg: 270.0,
        }),
        None,
    ] {
        let w = Fixed {
            wind: Some((6.0, 270.0)),
            waves,
        };
        let out = propagate(&start_point(None), 0, 3600.0, T0, &cfg, &w);
        assert_eq!(out.candidates.len(), 24);
    }
}

#[test]
fn nan_wind_rejects_never_calm() {
    let cfg = flat_sail_config();
    for wind in [
        Some((f64::NAN, 270.0)),
        Some((6.0, f64::NAN)),
        Some((f64::INFINITY, 270.0)),
        Some((f64::NAN, f64::NAN)),
        None,
    ] {
        let w = Fixed { wind, waves: None };
        let out = propagate(&start_point(None), 0, 3600.0, T0, &cfg, &w);
        assert!(out.candidates.is_empty(), "{wind:?}");
        assert_eq!(out.error, PropagationError::WindDataFailed, "{wind:?}");
        assert_eq!(out.rejections.wind_data_missing, 1, "{wind:?}");
    }
    // a wind strength that is not a number is no wind either
    let mut cfg2 = flat_sail_config();
    cfg2.wind_strength = f64::NAN;
    let w = Fixed {
        wind: Some((6.0, 270.0)),
        waves: None,
    };
    let out = propagate(&start_point(None), 0, 3600.0, T0, &cfg2, &w);
    assert_eq!(out.error, PropagationError::WindDataFailed);
    // a grid with a NaN hole at the point
    let mut g = grid("wind-w270.wgrid");
    let mut values: Vec<f32> = Vec::new();
    for s in 0..g.steps() {
        for c in 0..g.components() {
            for r in 0..g.rows as usize {
                for col in 0..g.columns as usize {
                    values.push(if r == 8 && (11..=13).contains(&col) {
                        f32::NAN
                    } else {
                        g.value(s, c, r, col)
                    });
                }
            }
        }
    }
    g = Grid::new(
        g.quantity,
        [g.south_deg, g.west_deg, g.north_deg, g.east_deg],
        g.columns,
        g.rows,
        g.step_times_ms.clone(),
        values,
    )
    .unwrap();
    let w = GridWeather::new(g).unwrap();
    let out = propagate(&start_point(None), 0, 3600.0, T0, &cfg, &w);
    assert!(out.candidates.is_empty());
    assert_eq!(out.rejections.wind_data_missing, 1);
}

#[test]
fn odd_numbers_never_panic() {
    let w = Fixed {
        wind: Some((6.0, 270.0)),
        waves: None,
    };
    let mut cfg = flat_sail_config();
    for dt in [f64::NAN, f64::INFINITY, -3600.0, 0.0, 1e300] {
        let out = propagate(&start_point(None), 0, dt, T0, &cfg, &w);
        assert!(out.candidates.len() <= 24);
    }
    cfg.by_deg = f64::NAN;
    cfg.from_deg = f64::NAN;
    cfg.integrator = Integrator::RungeKutta;
    let _ = propagate(&start_point(None), 0, 3600.0, T0, &cfg, &w);
    let mut p = start_point(Some((f64::NAN, f64::NAN, 7)));
    p.at = ll(f64::NAN, f64::NAN);
    let _ = propagate(&p, 0, 3600.0, T0, &cfg, &w);
    // a boat with no polar at all
    let cfg = base_config(BoatModel::Sail(Boat { polars: vec![] }), false);
    let out = propagate(&start_point(None), 0, 3600.0, T0, &cfg, &w);
    assert!(out.candidates.is_empty());
    assert_eq!(out.error, PropagationError::NoValidAngles);
    assert_eq!(
        out.rejections.polar_constraints as usize,
        cfg.degree_steps().len()
    );
}

#[test]
fn already_propagated_point_is_refused() {
    let cfg = flat_sail_config();
    let w = Fixed {
        wind: Some((6.0, 270.0)),
        waves: None,
    };
    let mut p = start_point(None);
    p.propagated = true;
    let out = propagate(&p, 0, 3600.0, T0, &cfg, &w);
    assert!(out.candidates.is_empty());
    assert_eq!(out.error, PropagationError::AlreadyPropagated);
    assert_eq!(out.rejections.already_propagated, 1);
}

#[test]
fn fewer_than_three_children_drops_the_point() {
    // a search angle of 10° around a parent bearing keeps about two 15° headings
    let mut cfg = flat_sail_config();
    cfg.max_search_angle_deg = 10.0;
    let w = Fixed {
        wind: Some((6.0, 270.0)),
        waves: None,
    };
    let p = start_point(Some((0.0, 270.0, 0)));
    let out = propagate(&p, 0, 3600.0, T0, &cfg, &w);
    assert!(out.candidates.is_empty());
    assert_eq!(out.error, PropagationError::NoValidAngles);
    assert_eq!(out.rejections.fewer_than_three, 1);
    assert_accounted(cfg.degree_steps().len(), &out);
}

#[test]
fn sail_plan_change_costs_time() {
    // three polars with different flat speeds: the fastest is picked, and
    // moving from polar 1 to polar 2 costs the sail-plan-change time (the
    // classic only charges it when the polar being left has an index over 0)
    let flat = |kn: f64| {
        let text = format!("TWA/TWS\t0\t60\n0\t{kn}\t{kn}\n90\t{kn}\t{kn}\n180\t{kn}\t{kn}\n");
        Polar::parse("flat.pol", &text).expect("polar")
    };
    let boat = Boat {
        polars: vec![flat(4.0), flat(5.0), flat(8.0)],
    };
    let mut cfg = base_config(BoatModel::Sail(boat), false);
    cfg.by_deg = 45.0;
    cfg.sail_plan_change_time_s = 300.0;
    let w = Fixed {
        wind: Some((6.0, 270.0)),
        waves: None,
    };
    let mut p = start_point(None);
    p.polar = Some(1);
    let with = propagate(&p, 0, 3600.0, T0, &cfg, &w);
    assert!(with.candidates.len() >= 3);
    for c in &with.candidates {
        assert_eq!(c.polar, Some(2));
        assert!(c.sail_plan_changed);
        assert_eq!(c.sail_plan_changes, 1);
        let d = dist_nm(ll(50.0, -5.0), c.at);
        assert!((d - 8.0 * 3300.0 / 3600.0).abs() < 0.01, "distance {d}");
    }
    // from polar 0 (or none) there is no charge
    for from in [None, Some(0)] {
        p.polar = from;
        let out = propagate(&p, 0, 3600.0, T0, &cfg, &w);
        for c in &out.candidates {
            assert!(!c.sail_plan_changed);
            let d = dist_nm(ll(50.0, -5.0), c.at);
            assert!((d - 8.0).abs() < 0.01, "distance {d}");
        }
    }
}

// ---------------------------------------------------------------- power ----

fn power_config(profile: PowerProfile) -> Config {
    let mut cfg = base_config(BoatModel::Power(profile), false);
    cfg.currents = false;
    cfg
}

fn plain_power(cruise_kn: f64) -> PowerProfile {
    PowerProfile {
        cruise_kn,
        burn_l_h: 30.0,
        wave_table: None,
        wind_table: None,
        max_hs_m: None,
        max_hs_head_m: None,
        max_hs_beam_m: None,
        max_tws_kn: None,
        tank_l: 0.0,
        reserve_l: 0.0,
    }
}

#[test]
fn power_headings_all_round() {
    let w = grid_weather("wind-w270.wgrid", None);
    // 36 true headings, 0°, 10° … 350°
    let cfg = power_config(plain_power(6.0));
    let out = propagate(&start_point(None), 0, 3600.0, T0, &cfg, &w);
    assert_eq!(out.candidates.len(), 36);
    let heads: Vec<f64> = out
        .candidates
        .iter()
        .map(|c| c.parent_heading_deg)
        .collect();
    let want: Vec<f64> = (0..36).map(|k| f64::from(k) * 10.0).collect();
    assert_eq!(heads, want);
    for c in &out.candidates {
        assert_eq!(c.parent_bearing_deg, c.parent_heading_deg);
        assert_eq!((c.tacks, c.jibes, c.sail_plan_changes), (0, 0, 0));
        assert!(!c.tacked && !c.jibed);
        assert_eq!(c.polar, None);
        let d = dist_nm(ll(50.0, -5.0), c.at);
        assert!((d - 6.0).abs() < 0.02, "distance {d}");
    }
    // tack, jibe and sail-change times, and the angle efficiencies, do not apply
    let mut cfg2 = power_config(plain_power(6.0));
    cfg2.tacking_time_s = 600.0;
    cfg2.jibing_time_s = 600.0;
    cfg2.sail_plan_change_time_s = 600.0;
    cfg2.upwind_efficiency = 0.5;
    cfg2.downwind_efficiency = 0.5;
    let p = start_point(Some((-50.0, 60.0, 0)));
    let out2 = propagate(&p, 0, 3600.0, T0, &cfg2, &w);
    assert_eq!(out2.candidates.len(), 36);
    for c in &out2.candidates {
        let d = dist_nm(ll(50.0, -5.0), c.at);
        assert!((d - 6.0).abs() < 0.02, "distance {d}");
    }
    // every 15° gives the same ring as the classic flat 6 kn polar
    // in a wind from 270° (the headings are the same 24 directions)
    let mut cfg3 = power_config(plain_power(6.0));
    cfg3.power_heading_step_deg = 15.0;
    let out3 = propagate(&start_point(None), 0, 3600.0, T0, &cfg3, &w);
    assert_eq!(out3.candidates.len(), 24);
    let g = golden("fan_flat_w270");
    for want in g.points {
        assert!(
            out3.candidates.iter().any(|c| {
                (c.at.lat_deg - want[0]).abs() < 1e-8 && (c.at.lon_deg - want[1]).abs() < 1e-8
            }),
            "classic point {want:?} not found"
        );
    }
}

#[test]
fn power_limits_and_current() {
    let w = grid_weather("wind-w270.wgrid", None);
    // a wave limit of 2 m with 3 m waves: no heading allowed
    let mut prof = plain_power(6.0);
    prof.max_hs_m = Some(2.0);
    let cfg = power_config(prof);
    let fixed = Fixed {
        wind: Some((6.0, 270.0)),
        waves: Some(Waves {
            hs_m: 3.0,
            dir_from_deg: 270.0,
        }),
    };
    let out = propagate(&start_point(None), 0, 3600.0, T0, &cfg, &fixed);
    assert!(out.candidates.is_empty());
    assert_eq!(out.error, PropagationError::NoValidAngles);
    assert_eq!(out.rejections.power_limit, 36);
    assert_accounted(36, &out);
    // head seas limit only: waves from 270: headings within 45° of 270 refused
    let mut prof = plain_power(6.0);
    prof.max_hs_head_m = Some(2.0);
    let cfg = power_config(prof);
    let out = propagate(&start_point(None), 0, 3600.0, T0, &cfg, &fixed);
    // 230…310 by 10: 9 headings
    assert_eq!(out.rejections.power_limit, 9);
    assert_eq!(out.candidates.len(), 27);
    // a current adds to the ground speed
    let mut cfg = power_config(plain_power(6.0));
    cfg.currents = true;
    let wc = grid_weather("wind-w270.wgrid", Some("current.wgrid"));
    let out = propagate(&start_point(None), 0, 3600.0, T0, &cfg, &wc);
    let far = out
        .candidates
        .iter()
        .map(|c| dist_nm(ll(50.0, -5.0), c.at))
        .fold(0.0, f64::max);
    assert!(far > 6.5 && far < 7.2, "furthest child {far} nm");
    let _ = w;
}

#[test]
fn power_rk4_equals_newton_in_uniform_wind() {
    let w = grid_weather("wind-uniform.wgrid", Some("current.wgrid"));
    let mut a = power_config(plain_power(7.0));
    a.currents = true;
    let mut b = a.clone();
    b.integrator = Integrator::RungeKutta;
    let na = propagate(&start_point(None), 0, 3600.0, T0, &a, &w);
    let rk = propagate(&start_point(None), 0, 3600.0, T0, &b, &w);
    assert_eq!(na.candidates.len(), 36);
    assert_eq!(rk.candidates.len(), 36);
    // the current varies a little across the grid, so only close, not equal
    for (x, y) in na.candidates.iter().zip(&rk.candidates) {
        assert!(dist_nm(x.at, y.at) < 0.05);
    }
    // a heading table is wanted for tables too: a wave table slows the boat
    let table = Table::parse(
        "waves.txt",
        "Hs\\ANGLE\t0\t90\t180\n0\t1.0\t1.0\t1.0\n2\t0.8\t0.9\t1.0\n4\t0.5\t0.7\t0.9\n",
    )
    .expect("table");
    let mut prof = plain_power(10.0);
    prof.wave_table = Some(table);
    let cfg = power_config(prof);
    let fixed = Fixed {
        wind: Some((6.0, 270.0)),
        waves: Some(Waves {
            hs_m: 2.0,
            dir_from_deg: 0.0,
        }),
    };
    let out = propagate(&start_point(None), 0, 3600.0, T0, &cfg, &fixed);
    let d = |heading: f64| {
        let c = out
            .candidates
            .iter()
            .find(|c| c.parent_heading_deg == heading)
            .unwrap();
        dist_nm(ll(50.0, -5.0), c.at)
    };
    assert!((d(0.0) - 8.0).abs() < 0.02, "head seas: {}", d(0.0)); // factor 0.8
    assert!((d(90.0) - 9.0).abs() < 0.02, "beam seas: {}", d(90.0)); // 0.9
    assert!(
        (d(180.0) - 10.0).abs() < 0.02,
        "following seas: {}",
        d(180.0)
    ); // 1.0
}

#[test]
fn wind_against_current_passes_when_the_threshold_is_just_above_the_dot_product() {
    // wind . current at the start point is -11.9024 kn²: a threshold of
    // 11.9 still leaves the sum negative, 11.91 does not
    let (cfg, pass) = run_case("c_wind_vs_current_pass");
    assert_matches_classic("c_wind_vs_current_pass", &pass);
    assert_eq!(pass.error, PropagationError::NoError);
    assert_eq!(pass.candidates.len(), 19);
    assert_accounted(cfg.degree_steps().len(), &pass);
    // the current comes from 120° (under 180°): its direction is 300°, no wrap
    for c in &pass.candidates {
        assert!(c.data_mask.contains(DataMask::GRIB_CURRENT));
    }
    let (_, refuse) = run_case("c_wind_vs_current_refuse");
    assert_matches_classic("c_wind_vs_current_refuse", &refuse);
    assert!(refuse.candidates.is_empty());
    assert_eq!(refuse.error, PropagationError::ExceededWindVsCurrent);
    assert_eq!(refuse.rejections.wind_vs_current, 1);
}

#[test]
fn night_is_found_at_other_longitudes_and_in_the_midnight_sun() {
    let night = DataMask::NIGHT_TIME;
    for (name, is_night) in [
        ("night_170e", true),
        ("day_170e", false),
        ("night_200e_positive", true),
        // the classic counts midnight sun as night (its "never rises" flag is
        // also set when the sun never sets)
        ("night_70n_midnight_sun", true),
    ] {
        let (cfg, out) = run_case(name);
        assert_matches_classic(name, &out);
        assert_accounted(cfg.degree_steps().len(), &out);
        assert!(!out.candidates.is_empty(), "{name}");
        for c in &out.candidates {
            assert_eq!(c.data_mask.contains(night), is_night, "{name}");
        }
    }
    let (cfg, _) = run_case("night_200e_positive");
    assert!(cfg.positive_longitudes);
    // motor and night: the motor speed is not cut by the night efficiency,
    // and both bits are set
    let (_, out) = run_case("motor_night");
    assert_matches_classic("motor_night", &out);
    assert!(
        out.candidates
            .iter()
            .all(|c| { c.data_mask.contains(night) && c.data_mask.contains(DataMask::MOTOR_USED) })
    );
}

#[test]
fn coverage_cases_match_the_classic() {
    for name in [
        "c_diverted_course_near_end",
        "c_max_course_angle_near_end",
        "sail_plan_change_two_polars",
        "antimeridian",
        "fewer_than_three",
        "rk_tack_penalty",
        "rk_optimize_tacking",
    ] {
        let (cfg, out) = run_case(name);
        assert_matches_classic(name, &out);
        assert_accounted(cfg.degree_steps().len(), &out);
    }
    // near the end the diverted-course limit grows: with 30° it keeps
    // children that point far from the end, which it refuses further out
    let (_, near) = run_case("c_diverted_course_near_end");
    let (_, far) = run_case("c_max_diverted_course");
    assert!(
        near.candidates.len() > far.candidates.len(),
        "relaxed near the end"
    );
    // two polars: both appear among the children, and only the racer
    // headings (polar 0, left from polar 1) pay for the change
    let (_, out) = run_case("sail_plan_change_two_polars");
    let polars: std::collections::BTreeSet<_> = out.candidates.iter().map(|c| c.polar).collect();
    assert_eq!(polars, [Some(0), Some(1)].into_iter().collect());
    for c in &out.candidates {
        assert_eq!(c.sail_plan_changed, c.polar == Some(0));
    }
    // across 180°: longitudes are 0…360, children on both sides
    let (cfg, out) = run_case("antimeridian");
    assert!(cfg.positive_longitudes);
    assert!(out.candidates.iter().any(|c| c.at.lon_deg > 180.0));
    assert!(out.candidates.iter().any(|c| c.at.lon_deg < 180.0));
    // fewer than three children: dropped, as the classic
    let (_, out) = run_case("fewer_than_three");
    assert!(out.candidates.is_empty());
    assert_eq!(out.error, PropagationError::NoValidAngles);
    assert_eq!(out.rejections.fewer_than_three, 1);
}

#[test]
fn power_wave_height_without_direction_still_applies_the_limits() {
    let fixed = |hs_m: f64| Fixed {
        wind: Some((6.0, 270.0)),
        waves: Some(Waves {
            hs_m,
            dir_from_deg: f64::NAN,
        }),
    };
    let start = start_point(None);
    // 3 m with a 2 m limit: refused on every heading
    let mut prof = plain_power(6.0);
    prof.max_hs_m = Some(2.0);
    let out = propagate(&start, 0, 3600.0, T0, &power_config(prof), &fixed(3.0));
    assert!(out.candidates.is_empty());
    assert_eq!(out.error, PropagationError::NoValidAngles);
    assert_eq!(out.rejections.power_limit, 36);
    assert_accounted(36, &out);
    // 1.5 m with a head-seas limit of 1 m: direction unknown, so head seas
    let mut prof = plain_power(6.0);
    prof.max_hs_head_m = Some(1.0);
    let out = propagate(&start, 0, 3600.0, T0, &power_config(prof), &fixed(1.5));
    assert!(out.candidates.is_empty());
    assert_eq!(out.rejections.power_limit, 36);
    // under the limits the boat goes, and the wave table is read at head seas
    let table = Table::parse(
        "waves.txt",
        "Hs\\ANGLE\t0\t90\t180\n0\t1.0\t1.0\t1.0\n2\t0.8\t0.9\t1.0\n4\t0.5\t0.7\t0.9\n",
    )
    .expect("table");
    let mut prof = plain_power(10.0);
    prof.wave_table = Some(table);
    let out = propagate(&start, 0, 3600.0, T0, &power_config(prof), &fixed(2.0));
    assert_eq!(out.candidates.len(), 36);
    for c in &out.candidates {
        let d = dist_nm(ll(50.0, -5.0), c.at);
        assert!(
            (d - 8.0).abs() < 0.02,
            "heading {}: {d}",
            c.parent_heading_deg
        );
        // the height is known: nothing is missing
        assert!(!c.data_mask.contains(DataMask::WAVES_MISSING));
    }
    assert!(!out.waves_missing);
    // a height that is infinite is refused, not read as no data
    let mut prof = plain_power(6.0);
    prof.max_hs_m = Some(2.0);
    let out = propagate(
        &start,
        0,
        3600.0,
        T0,
        &power_config(prof),
        &fixed(f64::INFINITY),
    );
    assert!(out.candidates.is_empty());
    assert_eq!(out.rejections.power_limit, 36);
}

#[test]
fn power_without_a_wave_forecast_flags_it() {
    let start = start_point(None);
    let wind_only = Fixed {
        wind: Some((6.0, 270.0)),
        waves: None,
    };
    let with_waves = Fixed {
        wind: Some((6.0, 270.0)),
        waves: Some(Waves {
            hs_m: 1.0,
            dir_from_deg: 270.0,
        }),
    };
    let table = || {
        Table::parse(
            "waves.txt",
            "Hs\\ANGLE\t0\t90\t180\n0\t1.0\t1.0\t1.0\n2\t0.8\t0.9\t1.0\n",
        )
        .expect("table")
    };
    let mut with_table = plain_power(10.0);
    with_table.wave_table = Some(table());
    let mut with_limit = plain_power(10.0);
    with_limit.max_hs_beam_m = Some(2.0);
    for (what, prof) in [("table", with_table), ("limit", with_limit)] {
        // no waves: the speed is the cruise speed, and everything says so
        let out = propagate(
            &start,
            0,
            3600.0,
            T0,
            &power_config(prof.clone()),
            &wind_only,
        );
        assert_eq!(out.candidates.len(), 36, "{what}");
        assert!(out.waves_missing, "{what}");
        for c in &out.candidates {
            assert!(c.data_mask.contains(DataMask::WAVES_MISSING), "{what}");
            let d = dist_nm(ll(50.0, -5.0), c.at);
            assert!((d - 10.0).abs() < 0.02, "{what}: {d}");
        }
        // a wave height that is NaN is also no forecast
        let nan = Fixed {
            wind: Some((6.0, 270.0)),
            waves: Some(Waves {
                hs_m: f64::NAN,
                dir_from_deg: 0.0,
            }),
        };
        let out = propagate(&start, 0, 3600.0, T0, &power_config(prof.clone()), &nan);
        assert!(out.waves_missing, "{what}: NaN height");
        // waves present: nothing is missing
        let out = propagate(&start, 0, 3600.0, T0, &power_config(prof), &with_waves);
        assert!(!out.waves_missing, "{what}");
        assert!(
            out.candidates
                .iter()
                .all(|c| !c.data_mask.contains(DataMask::WAVES_MISSING))
        );
    }
    // a profile with no wave table and no wave limit has nothing to miss
    let out = propagate(
        &start,
        0,
        3600.0,
        T0,
        &power_config(plain_power(10.0)),
        &wind_only,
    );
    assert_eq!(out.candidates.len(), 36);
    assert!(!out.waves_missing);
    assert!(
        out.candidates
            .iter()
            .all(|c| !c.data_mask.contains(DataMask::WAVES_MISSING))
    );
    // a sail boat never sets it
    let out = propagate(&start, 0, 3600.0, T0, &flat_sail_config(), &wind_only);
    assert!(!out.waves_missing);
    assert!(
        out.candidates
            .iter()
            .all(|c| !c.data_mask.contains(DataMask::WAVES_MISSING))
    );
}

#[test]
fn power_needs_wind_only_for_a_wind_limit_or_table() {
    let start = start_point(None);
    let no_wind = Fixed {
        wind: None,
        waves: None,
    };
    let nan_wind = Fixed {
        wind: Some((f64::NAN, 270.0)),
        waves: None,
    };
    // nothing in the profile uses the wind: the point is not refused
    for w in [&no_wind, &nan_wind] {
        let out = propagate(&start, 0, 3600.0, T0, &power_config(plain_power(6.0)), w);
        assert_eq!(out.error, PropagationError::NoError);
        assert_eq!(out.candidates.len(), 36);
        assert_eq!(out.rejections, Counts::default());
        for c in &out.candidates {
            assert!(!c.data_mask.contains(DataMask::GRIB_WIND));
            let d = dist_nm(ll(50.0, -5.0), c.at);
            assert!((d - 6.0).abs() < 0.02, "{d}");
        }
    }
    // a wind limit needs it
    let mut limit = plain_power(6.0);
    limit.max_tws_kn = Some(30.0);
    // a wind table needs it
    let mut table = plain_power(6.0);
    table.wind_table =
        Some(Table::parse("w.txt", "Tws\\ANGLE;0;180\n0;1;1\n30;0.8;1.0\n").expect("table"));
    for prof in [limit, table] {
        for w in [&no_wind, &nan_wind] {
            let out = propagate(&start, 0, 3600.0, T0, &power_config(prof.clone()), w);
            assert!(out.candidates.is_empty());
            assert_eq!(out.error, PropagationError::WindDataFailed);
            assert_eq!(out.rejections.wind_data_missing, 1);
        }
    }
    // sail still needs it (also in `nan_wind_rejects_never_calm`)
    let out = propagate(&start, 0, 3600.0, T0, &flat_sail_config(), &no_wind);
    assert_eq!(out.error, PropagationError::WindDataFailed);
}

#[test]
fn power_head_and_beam_limits_hold_exactly_on_45_and_135_degrees() {
    // waves from 270°. Heading 225° and 315° are exactly 45° off the bow
    // (head seas, inclusive); 135° and 45° are exactly 135° off (beam
    // seas, inclusive); 90° is dead astern of the waves (following seas).
    let waves = Fixed {
        wind: Some((6.0, 270.0)),
        waves: Some(Waves {
            hs_m: 2.0,
            dir_from_deg: 270.0,
        }),
    };
    let headings_refused = |out: &PropagateOutcome, step: f64, n: usize| -> Vec<f64> {
        let kept: Vec<f64> = out
            .candidates
            .iter()
            .map(|c| c.parent_heading_deg)
            .collect();
        (0..n)
            .map(|k| f64::from(k as u32) * step)
            .filter(|h| !kept.contains(h))
            .collect()
    };
    for (step, n) in [(45.0, 8), (5.0, 72)] {
        // head limit only
        let mut prof = plain_power(6.0);
        prof.max_hs_head_m = Some(1.0);
        let mut cfg = power_config(prof);
        cfg.power_heading_step_deg = step;
        let out = propagate(&start_point(None), 0, 3600.0, T0, &cfg, &waves);
        let refused = headings_refused(&out, step, n);
        assert_eq!(refused.first().copied(), Some(225.0), "step {step}");
        assert_eq!(refused.last().copied(), Some(315.0), "step {step}");
        assert!(refused.iter().all(|h| (225.0..=315.0).contains(h)));
        assert_eq!(refused.len() as f64, 90.0 / step + 1.0, "step {step}");
        assert_eq!(out.rejections.power_limit as usize, refused.len());
        // beam limit only: 135° (inclusive) down to 46°… and the other side
        let mut prof = plain_power(6.0);
        prof.max_hs_beam_m = Some(1.0);
        let mut cfg = power_config(prof);
        cfg.power_heading_step_deg = step;
        let out = propagate(&start_point(None), 0, 3600.0, T0, &cfg, &waves);
        let refused = headings_refused(&out, step, n);
        assert!(
            refused.contains(&135.0),
            "135° off the bow is beam, step {step}"
        );
        assert!(
            refused.contains(&45.0),
            "135° off the bow is beam, step {step}"
        );
        assert!(
            !refused.contains(&225.0),
            "45° off the bow is head, step {step}"
        );
        assert!(
            !refused.contains(&315.0),
            "45° off the bow is head, step {step}"
        );
        assert!(!refused.contains(&90.0), "following seas, step {step}");
        // beam sector: 50…135 off the bow is 135…220 and 320…45 (by 5°)
        if step == 5.0 {
            assert_eq!(refused.len(), 36);
        } else {
            assert_eq!(refused, vec![0.0, 45.0, 135.0, 180.0]);
        }
    }
}

#[test]
fn error_numbers_are_the_classics() {
    // ConstraintChecker.h: PROPAGATION_ANGLE_ERROR ("no valid angles") is 15;
    // 11…14 are land, boundary and cyclone errors that are not ported
    assert_eq!(PropagationError::NoValidAngles as i32, 15);
    assert_eq!(PropagationError::ExceededWindVsCurrent as i32, 6);
    assert_eq!(PropagationError::ExceededApparentWind as i32, 10);
    // the new power error does not reuse a classic number
    assert_eq!(PropagationError::PowerLimit as i32, 16);
}
