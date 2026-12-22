// SPDX-License-Identifier: GPL-3.0-or-later
//! Each scenario exercises what its name says: the thing is on the route
//! (or in the counts), and turning it off changes the answer. Without this a
//! scenario could pass the comparison while testing nothing.

use golden::repo_root;
use golden::scenario::Scenario;

fn load(id: &str) -> Scenario {
    Scenario::load(&repo_root().join("scenarios").join(format!("{id}.json"))).unwrap()
}

fn without_penalties(c: &mut isochrone::config::Config) {
    c.tacking_time_s = 0.0;
    c.jibing_time_s = 0.0;
    c.upwind_efficiency = 1.0;
    c.downwind_efficiency = 1.0;
    c.night_efficiency = 1.0;
}

#[test]
fn tack_penalties_have_tacks_and_cost_time() {
    let sc = load("penalties-tack");
    let out = sc.run().unwrap();
    assert!(
        out.route.iter().filter(|p| p.tacked).count() >= 2,
        "no tacks"
    );
    let free = sc.run_with(without_penalties).unwrap();
    assert!(out.arrival_ms.unwrap() > free.arrival_ms.unwrap() + 60_000);
}

#[test]
fn jibe_penalties_have_jibes_and_cost_time() {
    let sc = load("penalties-jibe");
    let out = sc.run().unwrap();
    assert!(
        out.route.iter().filter(|p| p.jibed).count() >= 2,
        "no jibes"
    );
    let free = sc.run_with(without_penalties).unwrap();
    assert!(out.arrival_ms.unwrap() > free.arrival_ms.unwrap() + 60_000);
}

#[test]
fn motor_runs_in_the_calm_and_saves_time() {
    let sc = load("motor");
    let with = sc.run().unwrap();
    let without = sc.run_with(|c| c.use_motor = false).unwrap();
    assert!(with.arrival_ms.unwrap() + 600_000 < without.arrival_ms.unwrap());
    // the engine is on the best route itself, not only in some front
    let used = isochrone::position::DataMask::MOTOR_USED.0;
    assert!(
        with.route.iter().any(|p| p.data_mask & used != 0),
        "no point of the best route has the MOTOR_USED bit"
    );
    assert!(without.route.iter().all(|p| p.data_mask & used == 0));
}

#[test]
fn every_rk4_scenario_uses_runge_kutta() {
    use isochrone::config::Integrator;
    let mut seen = 0;
    for e in std::fs::read_dir(repo_root().join("scenarios")).unwrap() {
        let p = e.unwrap().path();
        let Some(id) = p.file_stem().and_then(|s| s.to_str()).map(str::to_string) else {
            continue;
        };
        if !id.ends_with("-rk4") || p.extension().is_none_or(|x| x != "json") {
            continue;
        }
        seen += 1;
        let sc = load(&id);
        let mut integrator = None;
        let with = sc
            .run_with(|c| integrator = Some(c.integrator == Integrator::RungeKutta))
            .unwrap();
        assert_eq!(integrator, Some(true), "{id}: not configured as RK4");
        let newton = sc.run_with(|c| c.integrator = Integrator::Newton).unwrap();
        assert_ne!(
            with.isochrones, newton.isochrones,
            "{id}: RK4 gives the same fronts as Newton, so it tests nothing"
        );
    }
    assert_eq!(seen, 5, "the five -rk4 scenarios");
}

#[test]
fn inverted_has_a_hole() {
    let out = load("inverted").run().unwrap();
    assert!(
        out.isochrones
            .iter()
            .flat_map(|i| &i.rings)
            .any(|r| r.inverted)
    );
}

#[test]
fn max_wind_binds() {
    let sc = load("max-wind");
    let out = sc.run().unwrap();
    assert!(out.counts.max_true_wind > 0, "{:?}", out.counts);
    let free = sc.run_with(|c| c.max_true_wind_kn = 50.0).unwrap();
    assert_eq!(free.counts.max_true_wind, 0);
    // the limit takes points out of the fronts, so the fronts differ
    assert_ne!(out.isochrones.last(), free.isochrones.last());
}

#[test]
fn two_polars_changes_sail_plan() {
    let sc = load("two-polars");
    let out = sc.run().unwrap();
    let free = sc.run_with(|c| c.sail_plan_change_time_s = 0.0).unwrap();
    assert!(
        out.route.iter().any(|p| p.sail_plan_changed),
        "the best route never changes sail plan"
    );
    assert!(out.arrival_ms.unwrap() > free.arrival_ms.unwrap());
}

#[test]
fn the_current_matters() {
    for id in ["current", "current-rk4"] {
        let sc = load(id);
        let with = sc.run().unwrap();
        let without = sc.run_with(|c| c.currents = false).unwrap();
        assert_ne!(with.arrival_ms, without.arrival_ms, "{id}");
    }
}

#[test]
fn the_light_wind_hole_slows_the_boat() {
    let sc = load("hole");
    let with = sc.run().unwrap();
    // the same run in the wind the hole is cut from: 7 m/s from 250
    let steady = load("uniform-w");
    assert!(with.isochrones.len() > steady.run().unwrap().isochrones.len() + 5);
}

#[test]
fn every_scenario_arrives() {
    for e in std::fs::read_dir(repo_root().join("scenarios")).unwrap() {
        let p = e.unwrap().path();
        if p.extension().is_some_and(|x| x == "json") {
            let sc = Scenario::load(&p).unwrap();
            let out = sc.run().unwrap();
            assert!(out.arrival_ms.is_some(), "{} does not reach the end", sc.id);
        }
    }
}
