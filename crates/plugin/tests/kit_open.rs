// SPDX-License-Identifier: GPL-3.0-or-later
//! The `open-file` job in the wasm component under the Dhruva test kit, with
//! no weather plugin: a picked GRIB file is kept, published, routed with and
//! there again after a restart. Needs the wasm: `scripts/build-plugin.sh`
//! first.

mod common;

use common::*;
use dhruva_plugin_testkit::{Kit, KitBuilder, Permission, Value};
use routing_plugin::job::Summary;
use std::path::{Path, PathBuf};

#[path = "common/grib.rs"]
mod grib_build;
use grib_build::{HOUR_MS, Msg, REF_MS, file};

/// Forecast hours far from today, so the file never counts as ended.
const FROM_H: u32 = 20_000;

fn wasm(name: &str) -> Vec<u8> {
    let target = std::env::var_os("CARGO_TARGET_DIR")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../target"));
    Kit::read_wasm(&target.join(format!("plugins/{name}.wasm")))
        .unwrap_or_else(|e| panic!("{e} (run scripts/build-plugin.sh first)"))
}

fn builder(dir: &Path) -> KitBuilder {
    Kit::builder(wasm("routing-probe"))
        .plugin_id("org.dhruva.routing")
        .permissions(&[
            Permission::FieldsRead,
            Permission::ChartQuery,
            Permission::Position,
            Permission::Files,
        ])
        .data_dir(dir)
        .storage_bytes(256 << 20)
        // as the manifest asks
        .memory_bytes(256 << 20)
        .call_timeout(std::time::Duration::from_secs(600))
}

struct Dir(PathBuf);

impl Drop for Dir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn dir(name: &str) -> Dir {
    // Not in /tmp (RAM).
    let home = std::env::var_os("HOME").map(PathBuf::from).unwrap();
    let d = home
        .join(".cache/dhruva-scratch/routing-plugin-data")
        .join(format!("{name}-{}", std::process::id()));
    std::fs::create_dir_all(&d).unwrap();
    std::fs::write(
        d.join("cruiser-35ft.pol"),
        read("testdata/polars/cruiser-35ft.pol"),
    )
    .unwrap();
    Dir(d)
}

/// West wind of 10 m/s over 48-52 N, 8-2 W, for two days.
fn wind_file() -> Vec<u8> {
    let m: Vec<Msg> = (0..=48)
        .step_by(3)
        .flat_map(|h| {
            [(Msg::u as fn(u32, Vec<f32>) -> Msg, 10.0), (Msg::v, 0.0)].map(|(make, x)| {
                make(FROM_H + h, vec![x; 7 * 5]).grid(7, 5, 48.0, -8.0, 52.0, -2.0)
            })
        })
        .collect();
    file(&m)
}

fn text(v: Value) -> String {
    match v {
        Value::Text(t) => t,
        other => panic!("not a text: {other:?}"),
    }
}

fn dataset(kit: &Kit) -> String {
    let all = kit.published_fields();
    assert_eq!(all.len(), 1, "{all:?}");
    assert!(all[0].dataset.starts_with("file-"), "{all:?}");
    all[0].dataset.clone()
}

#[test]
fn a_picked_file_is_routed_with_and_is_there_after_a_restart() {
    let d = dir("ko-open");
    let first;
    {
        let mut kit = builder(&d.0)
            .picked_file("west.grb2", wind_file())
            .start()
            .unwrap();
        assert_eq!(text(kit.job(1, "open-file", &[]).unwrap()), "");
        first = dataset(&kit);
        // the plan's wind is the file
        let plan = std::fs::read_to_string(d.0.join("plan.json")).unwrap();
        assert!(plan.contains(&first), "{plan}");
        let id = kit.published_fields()[0].id.clone();
        let departure = REF_MS + i64::from(FROM_H) * HOUR_MS;
        let wind = format!(r#","wind":{{"field":"{id}"}}"#);
        let spec = format!(r#"{{"runs":[{}]}}"#, spec_at(departure, &wind));
        kit.job(2, "compute", &[("spec", Value::Text(spec))])
            .unwrap();
        let s: Summary =
            serde_json::from_str(&text(kit.command("test-summary", &[]).unwrap())).unwrap();
        assert_eq!(s.status, "reached", "{}", s.message);
        assert_eq!(s.wind.dataset, first);
        assert!(kit.problems().is_empty(), "{:?}", kit.problems());
        assert!(kit.faults().is_empty(), "{:?}", kit.faults());
    }
    // the store starts empty: published again at init
    let kit = builder(&d.0).start().unwrap();
    assert_eq!(dataset(&kit), first);
    assert!(kit.faults().is_empty(), "{:?}", kit.faults());
}

#[test]
fn a_file_that_is_not_grib_fails_the_job_in_words() {
    let d = dir("ko-junk");
    let mut kit = builder(&d.0)
        .picked_file("notes.grb", b"hello".to_vec())
        .start()
        .unwrap();
    let e = kit.job(1, "open-file", &[]).unwrap_err().to_string();
    assert!(e.contains("notes.grb is damaged"), "{e}");
    assert!(kit.published_fields().is_empty());
    // the window closed with nothing picked
    assert_eq!(text(kit.job(2, "open-file", &[]).unwrap()), "");
    assert!(kit.faults().is_empty(), "{:?}", kit.faults());
}

/// 48 MB, 24 million values: the most that opens. Two fields of 48 MB each.
/// `cargo test -p routing-plugin --test kit_open -- --ignored`
#[test]
#[ignore = "slow in a debug build: the most memory a file may need"]
fn the_biggest_file_fits_the_manifests_memory() {
    let n = 1000 * 1000;
    let grid = |m: Msg| {
        let mut m = m.grid(1000, 1000, 40.0, -10.0, 49.99, -0.01);
        m.step = 0.01;
        m
    };
    let mut m = Vec::new();
    for h in 0..6 {
        let v: Vec<f32> = (0..n).map(|i| (i % 500) as f32 / 100.0).collect();
        m.push(grid(Msg::u(FROM_H + h, v.clone())));
        m.push(grid(Msg::v(FROM_H + h, v.clone())));
        m.push(grid(
            Msg::new(10, 1, 2, FROM_H + h, v.clone()).at_level(1, 0),
        ));
        m.push(grid(Msg::new(10, 1, 3, FROM_H + h, v).at_level(1, 0)));
    }
    let bytes = file(&m);
    drop(m);
    assert!(
        (48_000_000..48 << 20).contains(&bytes.len()),
        "{}",
        bytes.len()
    );
    let d = dir("ko-big");
    {
        let mut kit = builder(&d.0)
            .picked_file("big.grb2", bytes)
            .start()
            .unwrap();
        let said = kit.job(1, "open-file", &[]);
        assert!(said.is_ok(), "{said:?} {:?}", kit.faults());
        assert_eq!(kit.published_fields().len(), 2, "{:?}", kit.logs());
        assert!(kit.faults().is_empty(), "{:?}", kit.faults());
    }
    // and again at a start, within its deadlines over a few calls
    let kit = builder(&d.0).start().unwrap();
    assert!(kit.faults().is_empty(), "{:?}", kit.faults());
    println!("published at start: {}", kit.published_fields().len());
}
