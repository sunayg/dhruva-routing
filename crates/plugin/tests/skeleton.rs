// SPDX-License-Identifier: GPL-3.0-or-later
//! B2: the manifest and the component's shape under the Dhruva test kit.
//! Needs the wasm: `scripts/build-plugin.sh` first (CI does this before
//! `cargo test`).

use dhruva_plugin_testkit::protocol::{EffectClass, EventKind, UiKind};
use dhruva_plugin_testkit::{Kit, KitBuilder, Permission};
use std::path::PathBuf;

const ALL: &[Permission] = &[
    Permission::FieldsRead,
    Permission::ChartQuery,
    Permission::RoutesRead,
    Permission::Position,
    Permission::Propose,
    Permission::Files,
];

fn wasm_path(name: &str) -> PathBuf {
    let target = std::env::var_os("CARGO_TARGET_DIR")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../target"));
    target.join(format!("plugins/{name}.wasm"))
}

fn plugin(name: &str) -> KitBuilder {
    let wasm = Kit::read_wasm(&wasm_path(name))
        .unwrap_or_else(|e| panic!("{e} (run scripts/build-plugin.sh first)"));
    Kit::builder(wasm)
}

fn manifest() -> toml::Table {
    let path = concat!(env!("CARGO_MANIFEST_DIR"), "/../../plugin.toml");
    std::fs::read_to_string(path)
        .unwrap_or_else(|e| panic!("cannot read plugin.toml: {e}"))
        .parse()
        .expect("plugin.toml is valid TOML")
}

#[test]
fn manifest_names_the_six_permissions_and_no_network() {
    let m = manifest();
    assert_eq!(m["id"].as_str(), Some("org.dhruva.routing"));
    assert_eq!(m["name"].as_str(), Some("Routing"));
    assert_eq!(m["api"].as_str(), Some("0.2.0"));
    assert_eq!(m["licence"].as_str(), Some("GPL-3.0-or-later"));
    assert_eq!(m["memory_mib"].as_integer(), Some(256));
    assert_eq!(m["storage_mib"].as_integer(), Some(64));
    let perms = m["permissions"].as_table().expect("a [permissions] table");
    let mut names: Vec<_> = perms.keys().map(String::as_str).collect();
    names.sort();
    assert_eq!(
        names,
        [
            "chart_query",
            "fields_read",
            "files",
            "position",
            "propose",
            "routes_read"
        ]
    );
    assert!(!m.contains_key("network"), "routing never goes online");
    for (name, why) in perms {
        let why = why.as_str().expect("a reason is text");
        assert!(
            (10..=200).contains(&why.len()),
            "{name}: a plain reason of 10 to 200 characters"
        );
    }
}

#[test]
fn the_reason_for_reading_fields_says_what_and_not_from_whom() {
    let why = manifest()["permissions"]["fields_read"]
        .as_str()
        .unwrap()
        .to_string();
    assert_eq!(why, "Read wind, current and wave forecasts");
}

#[test]
fn compute_is_the_only_job_and_it_reads_and_computes() {
    let kit = plugin("routing").permissions(ALL).start().unwrap();
    let jobs: Vec<_> = kit
        .offers()
        .commands
        .iter()
        .filter(|c| c.is_job)
        .map(|c| (c.name.as_str(), c.effect))
        .collect();
    assert_eq!(jobs, [("compute", EffectClass::Computes)]);
}

#[test]
fn wants_field_events_so_a_result_can_go_stale() {
    let kit = plugin("routing").permissions(ALL).start().unwrap();
    assert!(kit.offers().wants.contains(&EventKind::FieldsChanged));
}

#[test]
fn a_minimal_panel_has_a_compute_button() {
    let kit = plugin("routing").permissions(ALL).start().unwrap();
    let panel = kit.panel("routing").expect("the routing panel is set");
    fn has_button(n: &dhruva_plugin_testkit::protocol::UiNode, id: &str) -> bool {
        (n.id == id && matches!(n.kind, UiKind::Button { .. }))
            || n.children.iter().any(|c| has_button(c, id))
    }
    assert!(has_button(&panel, "compute"), "{panel:?}");
    assert!(kit.problems().is_empty(), "{:?}", kit.problems());
}

#[test]
fn the_shipped_component_has_no_test_commands() {
    let kit = plugin("routing").permissions(ALL).start().unwrap();
    assert!(
        kit.offers()
            .commands
            .iter()
            .all(|c| !c.name.starts_with("test-")),
        "{:?}",
        kit.offers().commands
    );
}

#[test]
fn the_manifest_texts_the_person_reads_are_short() {
    let m = manifest();
    let words = |s: &str| s.split_whitespace().count();
    let d = m["description"].as_str().unwrap();
    assert!(words(d) <= 10, "{d}");
    for (name, why) in m["permissions"].as_table().unwrap() {
        let why = why.as_str().unwrap();
        assert!(words(why) <= 8 && !why.ends_with('.'), "{name}: {why}");
    }
}

#[test]
fn the_settings_page_is_offered_with_the_five_settings() {
    let kit = plugin("routing").start().unwrap();
    let schema = kit
        .offers()
        .settings_schema
        .clone()
        .expect("a settings schema");
    let v: serde_json::Value = serde_json::from_str(&schema).unwrap();
    let mut names: Vec<_> = v["properties"]
        .as_object()
        .expect("properties")
        .keys()
        .cloned()
        .collect();
    names.sort();
    assert_eq!(
        names,
        [
            "avoid_unknown",
            "clearance_nm",
            "currents",
            "min_depth_m",
            "waves"
        ]
    );
}
