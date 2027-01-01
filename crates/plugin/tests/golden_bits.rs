// SPDX-License-Identifier: GPL-3.0-or-later
//! B2, review focus 5: the same scenario gives bit-identical output on the
//! host and as the `wasm32-wasip2` component under Wasmtime. The probe
//! component runs a golden scenario inside the wasm and answers with a
//! fingerprint of every number the run made (`digest.rs`).
//!
//! Needs the wasm: `scripts/build-plugin.sh` first.

use dhruva_plugin_testkit::{Kit, Permission, Value};
use golden::json::J;
use golden::repo_root;
use golden::scenario::Scenario;
use routing_plugin::probe::{Params, Probe, golden_run, outcome_digest, probe_of};
use std::path::PathBuf;

/// Wind-only, polar-only scenarios with no extras: the run the probe
/// reproduces.
const SCENARIOS: &[&str] = &["uniform-w", "veering-rk4", "gradient"];

fn params_of(sc: &Scenario) -> Params {
    let j = &sc.json;
    let name = |key: &str| {
        let path = j.get(key).str();
        path.rsplit('/').next().unwrap().to_string()
    };
    let ll = |k: &str| [j.get(k).f("lat"), j.get(k).f("lon")];
    let st = j.get("settings");
    Params {
        polar: name("polar"),
        wgrid: name("wind"),
        start: ll("start"),
        end: ll("end"),
        departure_ms: j.f("departure_ms") as i64,
        delta_time_s: if st.has("delta_time_s") {
            st.f("delta_time_s")
        } else {
            3600.0
        },
        integrator: st.get("integrator").str().to_string(),
        max_steps: sc.max_isochrones(),
        passage: false,
    }
}

fn load(id: &str) -> (Scenario, Params, Vec<u8>, Vec<u8>) {
    let dir = repo_root().join("scenarios");
    let sc = Scenario::load(&dir.join(format!("{id}.json"))).unwrap();
    // only what the probe reproduces
    for k in ["current", "boat"] {
        assert!(!sc.json.has(k), "{id} has {k}: not for the probe");
    }
    let p = params_of(&sc);
    let read = |key: &str| std::fs::read(dir.join(sc.json.get(key).str())).unwrap();
    let (polar, wgrid) = (read("polar"), read("wind"));
    (sc, p, polar, wgrid)
}

#[test]
fn the_probe_run_on_the_host_is_the_golden_scenario_run() {
    // Guards the probe's own copy of the scenario's settings: if it drifts
    // from `Scenario::run`, this fails, not the wasm comparison.
    for id in SCENARIOS {
        let (sc, p, polar, wgrid) = load(id);
        let golden_out = sc.run().unwrap();
        let probe_out = golden_run(&p, &polar, &wgrid).unwrap();
        assert_eq!(
            outcome_digest(&probe_out),
            outcome_digest(&golden_out),
            "{id}: the probe's run differs from the golden crate's"
        );
    }
}

#[test]
fn a_different_wind_gives_a_different_fingerprint() {
    // The fingerprint sees the numbers (it is not constant).
    let (_, p, polar, wgrid) = load("uniform-w");
    let (_, p2, polar2, wgrid2) = load("uniform-e");
    let a = probe_of(&golden_run(&p, &polar, &wgrid).unwrap());
    let b = probe_of(&golden_run(&p2, &polar2, &wgrid2).unwrap());
    assert_ne!(a.digest, b.digest);
}

fn wasm_path() -> PathBuf {
    let target = std::env::var_os("CARGO_TARGET_DIR")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../target"));
    target.join("plugins/routing-probe.wasm")
}

fn data_dir(id: &str) -> PathBuf {
    // Not in /tmp (RAM).
    let home = std::env::var_os("HOME").map(PathBuf::from).unwrap();
    home.join(".cache/dhruva-scratch/routing-plugin-data")
        .join(format!("{id}-{}", std::process::id()))
}

#[test]
fn golden_scenarios_in_wasm_are_bit_identical_to_the_host() {
    // the classic search (the tests' yardstick) and the shipped one
    let classic = SCENARIOS.iter().map(|id| (id, false));
    // veering-rk4 ends inland, which the shipped search refuses
    let shipped = ["uniform-w", "gradient"].iter().map(|id| (id, true));
    let both = classic.chain(shipped);
    for (id, passage) in both {
        let (_sc, mut p, polar, wgrid) = load(id);
        p.passage = passage;
        let host = probe_of(&golden_run(&p, &polar, &wgrid).unwrap());
        assert_eq!(host.finish, "reached", "{id} {passage}: a real run");
        assert!(host.route_points > 10, "{id} {passage}: {host:?}");

        let dir = data_dir(id);
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join(&p.polar), &polar).unwrap();
        std::fs::write(dir.join(&p.wgrid), &wgrid).unwrap();
        let wasm = Kit::read_wasm(&wasm_path())
            .unwrap_or_else(|e| panic!("{e} (run scripts/build-plugin.sh first)"));
        let mut kit = Kit::builder(wasm)
            .permissions(&[Permission::ChartQuery, Permission::FieldsRead])
            .data_dir(&dir)
            .memory_bytes(256 * 1024 * 1024)
            .call_timeout(std::time::Duration::from_secs(600))
            .start()
            .unwrap();
        let answer = kit
            .job(
                1,
                "test-golden",
                &[("params", Value::Text(serde_json::to_string(&p).unwrap()))],
            )
            .unwrap_or_else(|e| panic!("{id}: {e}"));
        let Value::Text(text) = answer else {
            panic!("{id}: not text");
        };
        let wasm_probe: Probe = serde_json::from_str(&text).unwrap();
        assert_eq!(wasm_probe, host, "{id} {passage}: wasm and host differ");
        drop(kit);
        let _ = std::fs::remove_dir_all(&dir);
    }
}

#[allow(dead_code)]
fn _j(_: &J) {}
